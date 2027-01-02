//! Automated hardware-vs-simulator differential verification tool for Keel + Plimsoll.
//!
//! Usage:
//!   hw-diff flash  [--ssh metis] [--probe VID:PID] [--speed 10000] [--chip STM32H723VG]
//!   hw-diff periph [--ssh metis] [--speed 10000] [--suites all|reset,dcache,dma,nvic,fdcan,deep,dma-adv,dcache-adv,fdcan-tim,extra] [--sim-only]
//!   hw-diff isa    [--ssh metis] [--speed 10000] [--seed 1] [--batches 10] [--cases 32] [--category all] [--sim-only]
//!   hw-diff stream [--ssh metis] [--speed 10000] [--seed 1] [--count 16384] [--category all|alu|dsp|fpu32|fpu64|mem|sys|fp-mode|branch|unaligned] [--sim-only]
//!   hw-diff all    [--ssh metis] [--speed 10000] [--seed 1] [--count 16384] [--sim-only]

mod fuzzer;
mod protocol;
mod sim;
mod target;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::thread;
use std::time::Instant;

use fuzzer::{Category, diff_isa_case, disassemble_snippet, generate_range};
use hw_diff_gen::hash_case_post_state;
use protocol::{
    CMD_ISA_BATCH, CMD_ISA_STREAM, CMD_PERIPH_SUITE, FNV_OFFSET_BASIS, ISA_CASE_SIZE, IsaCase,
    MAX_ISA_CASES, MAX_STREAM_CHUNKS, STREAM_CHUNK_SIZE, SUITE_ALL, SUITE_CAN_WIRE, SUITE_DCACHE,
    SUITE_DCACHE_ADV, SUITE_DEEP, SUITE_DMA, SUITE_DMA_ADV, SUITE_ERRATA, SUITE_EXTRA, SUITE_FDCAN,
    SUITE_FDCAN_TIM, SUITE_NVIC, SUITE_RESET, decode_digests, decode_records, record_name,
};
use sim::SimRunner;
use target::HardwareTarget;

struct Config {
    subcmd: String,
    ssh: Option<String>,
    probe: String,
    chip: String,
    speed_khz: u32,
    sim_only: bool,
    seed: u64,
    batches: usize,
    cases_per_batch: usize,
    count: usize,
    category: Category,
    suites: u32,
}

fn parse_suites(s: &str) -> Result<u32, String> {
    if s == "all" {
        return Ok(SUITE_ALL);
    }
    let mut mask = 0u32;
    for part in s.split(',') {
        mask |= match part.trim() {
            "reset" => SUITE_RESET,
            "dcache" => SUITE_DCACHE,
            "dma" => SUITE_DMA,
            "nvic" => SUITE_NVIC,
            "fdcan" => SUITE_FDCAN,
            "deep" => SUITE_DEEP,
            "dma-adv" => SUITE_DMA_ADV,
            "dcache-adv" => SUITE_DCACHE_ADV,
            "fdcan-tim" => SUITE_FDCAN_TIM,
            "extra" => SUITE_EXTRA,
            "can-wire" => SUITE_CAN_WIRE,
            "errata" => SUITE_ERRATA,
            other => return Err(format!("unknown suite '{other}'")),
        };
    }
    Ok(mask)
}

fn parse_args() -> Result<Config, String> {
    let mut args = env::args().skip(1);
    let subcmd = args
        .next()
        .ok_or("usage: hw-diff <flash|periph|isa|stream|all> [options]")?;
    let mut cfg = Config {
        subcmd,
        ssh: None,
        probe: String::new(),
        chip: "STM32H723VG".into(),
        speed_khz: 10_000,
        sim_only: false,
        seed: 1,
        batches: 10,
        cases_per_batch: 32,
        count: STREAM_CHUNK_SIZE * MAX_STREAM_CHUNKS,
        category: Category::All,
        suites: SUITE_ALL,
    };
    while let Some(arg) = args.next() {
        let next = |args: &mut std::iter::Skip<env::Args>, flag: &str| {
            args.next()
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match arg.as_str() {
            "--ssh" => cfg.ssh = Some(next(&mut args, "--ssh")?),
            "--probe" => cfg.probe = next(&mut args, "--probe")?,
            "--chip" => cfg.chip = next(&mut args, "--chip")?,
            "--speed" => {
                cfg.speed_khz = next(&mut args, "--speed")?
                    .parse()
                    .map_err(|_| "invalid --speed")?
            }
            "--sim-only" => cfg.sim_only = true,
            "--seed" => {
                cfg.seed = next(&mut args, "--seed")?
                    .parse()
                    .map_err(|_| "invalid --seed")?
            }
            "--batches" => {
                cfg.batches = next(&mut args, "--batches")?
                    .parse()
                    .map_err(|_| "invalid --batches")?
            }
            "--cases" => {
                cfg.cases_per_batch = next(&mut args, "--cases")?
                    .parse::<usize>()
                    .map_err(|_| "invalid --cases")?
                    .clamp(1, MAX_ISA_CASES);
            }
            "--count" => {
                cfg.count = next(&mut args, "--count")?
                    .parse::<usize>()
                    .map_err(|_| "invalid --count")?
                    .max(1);
            }
            "--category" => cfg.category = Category::parse(&next(&mut args, "--category")?)?,
            "--suites" => cfg.suites = parse_suites(&next(&mut args, "--suites")?)?,
            other => return Err(format!("unknown argument '{other}'")),
        }
    }
    Ok(cfg)
}

fn guest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("guest")
}

fn build_guest() -> Result<(PathBuf, Vec<u8>), String> {
    let gdir = guest_dir();
    let ld = gdir.join("probe.ld");
    let st = Command::new("cargo")
        .current_dir(&gdir)
        .args([
            "rustc",
            "--release",
            "--target",
            "thumbv7em-none-eabihf",
            "--",
            "-C",
            &format!("link-arg=-T{}", ld.display()),
        ])
        .status()
        .map_err(|e| format!("failed to build guest: {e}"))?;
    if !st.success() {
        return Err("guest build failed".into());
    }
    let elf = gdir.join("target/thumbv7em-none-eabihf/release/hw-diff-guest");
    let bin = elf.with_extension("bin");
    extract_bin(&elf, &bin)?;
    let flash = fs::read(&bin).map_err(|e| format!("read guest.bin: {e}"))?;
    Ok((elf, flash))
}

fn extract_bin(elf: &Path, bin: &Path) -> Result<(), String> {
    if Command::new("arm-none-eabi-objcopy")
        .args(["-O", "binary"])
        .arg(elf)
        .arg(bin)
        .status()
        .is_ok_and(|s| s.success())
    {
        return Ok(());
    }
    let vv = Command::new("rustc")
        .arg("-vV")
        .output()
        .map_err(|e| format!("rustc -vV: {e}"))?;
    let host = String::from_utf8_lossy(&vv.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("host: "))
        .ok_or("could not detect rustc host")?
        .to_string();
    let sysroot_out = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .map_err(|e| format!("rustc --print sysroot: {e}"))?;
    let sysroot = String::from_utf8_lossy(&sysroot_out.stdout)
        .trim()
        .to_string();
    let objcopy = PathBuf::from(&sysroot)
        .join("lib/rustlib")
        .join(&host)
        .join("bin/rust-objcopy");
    let lib_dir = PathBuf::from(&sysroot).join("lib");
    let st = Command::new(&objcopy)
        .env("DYLD_LIBRARY_PATH", &lib_dir)
        .env("LD_LIBRARY_PATH", &lib_dir)
        .args(["-O", "binary"])
        .arg(elf)
        .arg(bin)
        .status()
        .map_err(|e| format!("rust-objcopy failed: {e}"))?;
    if !st.success() {
        return Err("rust-objcopy returned nonzero".into());
    }
    Ok(())
}

fn run_periph(
    sim: &mut SimRunner,
    hw: Option<&HardwareTarget>,
    suites: u32,
) -> Result<usize, String> {
    let t0 = Instant::now();
    let (sim_hdr, sim_bytes) = sim.exec_command(CMD_PERIPH_SUITE, suites, &[], 8)?;
    let sim_recs = decode_records(&sim_bytes);
    println!(
        "[periph] sim completed {} observations (crc={:#010x}) in {:.2}s",
        sim_recs.len(),
        sim_hdr.out_crc32,
        t0.elapsed().as_secs_f64()
    );
    let Some(hw) = hw else {
        for &(id, val) in &sim_recs {
            println!("  {id:04x} {val:08x} {}", record_name(id));
        }
        return Ok(0);
    };
    let t1 = Instant::now();
    let (hw_hdr, hw_bytes) = hw.exec_command(CMD_PERIPH_SUITE, suites, &[], 8)?;
    let hw_recs = decode_records(&hw_bytes);
    println!(
        "[periph] silicon completed {} observations (crc={:#010x}) in {:.2}s",
        hw_recs.len(),
        hw_hdr.out_crc32,
        t1.elapsed().as_secs_f64()
    );
    let mut mismatches = 0usize;
    let max_len = sim_recs.len().max(hw_recs.len());
    for i in 0..max_len {
        let s = sim_recs.get(i).copied();
        let h = hw_recs.get(i).copied();
        if s != h {
            let id = s.or(h).map_or(0, |r| r.0);
            println!(
                "  MISMATCH #{i} ({id:04x} {}): sim={s:08x?} hw={h:08x?}",
                record_name(id)
            );
            mismatches += 1;
        }
    }
    if mismatches == 0 {
        println!(
            "[periph] PASS: {}/{} peripheral observations match STM32H723 silicon bit-for-bit",
            hw_recs.len(),
            hw_recs.len()
        );
    } else {
        println!(
            "[periph] FAIL: {mismatches}/{} observations differed from silicon",
            max_len
        );
    }
    Ok(mismatches)
}

fn run_batch_on_sim(sim: &mut SimRunner, cases: &[IsaCase]) -> Result<Vec<IsaCase>, String> {
    sim.exec_isa_batch_fast(cases)
}

fn run_batch_on_hw(hw: &HardwareTarget, cases: &[IsaCase]) -> Result<Vec<IsaCase>, String> {
    let mut payload = Vec::with_capacity(cases.len() * ISA_CASE_SIZE);
    for c in cases {
        payload.extend_from_slice(&c.to_bytes());
    }
    let (_, hw_out) =
        hw.exec_command(CMD_ISA_BATCH, cases.len() as u32, &payload, ISA_CASE_SIZE)?;
    Ok(hw_out
        .as_chunks::<ISA_CASE_SIZE>()
        .0
        .iter()
        .map(|c| IsaCase::from_bytes(c))
        .collect())
}

fn run_isa(
    sim: &mut SimRunner,
    hw: Option<&HardwareTarget>,
    cfg: &Config,
) -> Result<usize, String> {
    let mut total = 0usize;
    let mut mismatches = 0usize;
    let mut faults = 0usize;
    let t0 = Instant::now();

    for batch in 0..cfg.batches {
        let start = (batch * cfg.cases_per_batch) as u32;
        let cases = generate_range(cfg.seed, cfg.category, start, cfg.cases_per_batch);
        let sim_cases = run_batch_on_sim(sim, &cases)?;

        if let Some(hw) = hw {
            let hw_cases = run_batch_on_hw(hw, &cases)?;
            for (idx, ((input, sc), hc)) in cases.iter().zip(&sim_cases).zip(&hw_cases).enumerate()
            {
                total += 1;
                if hc.fault_status != 0 {
                    faults += 1;
                }
                let diffs = diff_isa_case(sc, hc);
                if !diffs.is_empty() {
                    mismatches += 1;
                    if mismatches <= 20 {
                        println!(
                            "  ISA MISMATCH batch={batch} case={idx} (index={}): {}",
                            start + idx as u32,
                            disassemble_snippet(&input.code, input.code_len)
                        );
                        println!(
                            "    code={:02x?} in_apsr={:#010x} in_fpscr={:#010x} in_basepri={:#x} in_regs[0..8]={:08x?}",
                            &input.code[..input.code_len as usize],
                            input.apsr,
                            input.fpscr,
                            input.basepri,
                            &input.regs[..8]
                        );
                        for d in &diffs {
                            println!("    {d}");
                        }
                    }
                }
            }
        } else {
            total += sim_cases.len();
        }
        if (batch + 1) % 5 == 0 || batch + 1 == cfg.batches {
            println!(
                "[isa] batch {}/{}: {} cases tested ({:.1} cases/s), {} mismatches, {} hw faults",
                batch + 1,
                cfg.batches,
                total,
                total as f64 / t0.elapsed().as_secs_f64().max(1e-6),
                mismatches,
                faults
            );
        }
    }
    if mismatches == 0 {
        println!(
            "[isa] PASS: {total}/{total} randomized Cortex-M7 snippets match{} (seed={}, category={:?})",
            if hw.is_some() {
                " real STM32H723 silicon bit-for-bit"
            } else {
                " in sim-only smoke check"
            },
            cfg.seed,
            cfg.category
        );
    } else {
        println!("[isa] FAIL: {mismatches}/{total} snippets differed from silicon");
    }
    Ok(mismatches)
}

/// Compute chunk digests in parallel across host CPU cores using Keel `SimRunner` instances.
fn compute_sim_digests_parallel(
    flash: &[u8],
    seed: u64,
    cat: Category,
    slice_count: usize,
) -> Result<Vec<u64>, String> {
    let num_chunks = slice_count.div_ceil(STREAM_CHUNK_SIZE);
    let workers = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(num_chunks.max(1));
    let mut results = vec![0u64; num_chunks];

    let chunks_per_worker = num_chunks.div_ceil(workers);
    let errs: Vec<Result<(), String>> = thread::scope(|s| {
        let mut handles = Vec::with_capacity(workers);
        for (w, out_slice) in results.chunks_mut(chunks_per_worker).enumerate() {
            let start_chunk = w * chunks_per_worker;
            handles.push(s.spawn(move || {
                let mut runner = SimRunner::boot(flash.to_vec())?;
                for (local_idx, slot) in out_slice.iter_mut().enumerate() {
                    let chunk_idx = start_chunk + local_idx;
                    let case_start = chunk_idx * STREAM_CHUNK_SIZE;
                    let case_len = STREAM_CHUNK_SIZE.min(slice_count - case_start);
                    let cases = generate_range(seed, cat, case_start as u32, case_len);
                    let sim_cases = run_batch_on_sim(&mut runner, &cases)?;
                    let mut digest = FNV_OFFSET_BASIS;
                    for sc in &sim_cases {
                        hash_case_post_state(&mut digest, sc);
                    }
                    *slot = digest;
                }
                Ok(())
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().map_err(|_| "sim worker panicked".to_string())?)
            .collect()
    });
    for e in errs {
        e?;
    }
    Ok(results)
}

/// High-throughput on-chip streaming ISA fuzzer with parallel Keel verification and auto-bisect.
fn run_stream(
    flash: &[u8],
    sim: &mut SimRunner,
    hw: Option<&HardwareTarget>,
    cfg: &Config,
) -> Result<usize, String> {
    let max_slice = STREAM_CHUNK_SIZE * MAX_STREAM_CHUNKS;
    let total_t0 = Instant::now();
    let mut done = 0usize;
    let mut slice_idx = 0u64;
    let mut total_mismatches = 0usize;
    let mut printed_mismatches = 0usize;

    while done < cfg.count {
        let slice_count = (cfg.count - done).min(max_slice);
        let slice_seed = cfg.seed.wrapping_add(slice_idx.wrapping_mul(0x9e37_79b9));
        let num_chunks = slice_count.div_ceil(STREAM_CHUNK_SIZE);
        let slice_t0 = Instant::now();

        // Overlap silicon on-chip stream execution with parallel host Keel execution!
        let (sim_digests, hw_digests) = thread::scope(|s| {
            let hw_handle = hw.map(|target| {
                s.spawn(move || {
                    let mut req = [0u8; 16];
                    req[0..4].copy_from_slice(&(slice_seed as u32).to_le_bytes());
                    req[4..8].copy_from_slice(&((slice_seed >> 32) as u32).to_le_bytes());
                    req[8..12].copy_from_slice(&cfg.category.as_u32().to_le_bytes());
                    req[12..16].copy_from_slice(&(slice_count as u32).to_le_bytes());
                    let (_, bytes) = target.exec_command(CMD_ISA_STREAM, 0, &req, 8)?;
                    let digests = decode_digests(&bytes);
                    if digests.len() != num_chunks {
                        return Err(format!(
                            "silicon stream returned {} chunks, expected {num_chunks}",
                            digests.len()
                        ));
                    }
                    Ok(digests)
                })
            });
            let sim_res =
                compute_sim_digests_parallel(flash, slice_seed, cfg.category, slice_count);
            let hw_res = hw_handle.map(|h| {
                h.join()
                    .map_err(|_| "hw stream thread panicked".to_string())?
            });
            (sim_res, hw_res)
        });

        let sim_digests = sim_digests?;
        if let Some(hw_res) = hw_digests {
            let hw_digests = hw_res?;
            let hw = hw.unwrap();
            let mut bad_chunks = Vec::new();
            for (c, (&sd, &hd)) in sim_digests.iter().zip(&hw_digests).enumerate() {
                if sd != hd {
                    bad_chunks.push(c);
                }
            }
            if !bad_chunks.is_empty() {
                println!(
                    "[stream] slice {slice_idx}: {}/{} chunk digests differed — bisecting exact cases...",
                    bad_chunks.len(),
                    num_chunks
                );
                for &chunk_idx in bad_chunks.iter().take(8) {
                    let case_start = chunk_idx * STREAM_CHUNK_SIZE;
                    let case_len = STREAM_CHUNK_SIZE.min(slice_count - case_start);
                    let cases =
                        generate_range(slice_seed, cfg.category, case_start as u32, case_len);
                    let sim_cases = run_batch_on_sim(sim, &cases)?;
                    let hw_cases = run_batch_on_hw(hw, &cases)?;
                    for (local_i, ((input, sc), hc)) in
                        cases.iter().zip(&sim_cases).zip(&hw_cases).enumerate()
                    {
                        let diffs = diff_isa_case(sc, hc);
                        if !diffs.is_empty() {
                            total_mismatches += 1;
                            printed_mismatches += 1;
                            if printed_mismatches <= 25 {
                                println!(
                                    "  STREAM MISMATCH slice={slice_idx} seed={slice_seed:#x} index={}: {}",
                                    case_start + local_i,
                                    disassemble_snippet(&input.code, input.code_len)
                                );
                                println!(
                                    "    code={:02x?} in_apsr={:#010x} in_fpscr={:#010x} in_basepri={:#x} in_regs[0..8]={:08x?}",
                                    &input.code[..input.code_len as usize],
                                    input.apsr,
                                    input.fpscr,
                                    input.basepri,
                                    &input.regs[..8]
                                );
                                println!("    in_fpu[0..16]={:08x?}", &input.fpu[..16]);
                                for d in &diffs {
                                    println!("    {d}");
                                }
                            }
                        }
                    }
                }
            }
        }

        done += slice_count;
        slice_idx += 1;
        let elapsed = slice_t0.elapsed().as_secs_f64().max(1e-6);
        println!(
            "[stream] {done}/{} cases verified ({:.0} cases/s slice, {:.0} cases/s avg), {} mismatches",
            cfg.count,
            slice_count as f64 / elapsed,
            done as f64 / total_t0.elapsed().as_secs_f64().max(1e-6),
            total_mismatches
        );
    }

    if total_mismatches == 0 {
        println!(
            "[stream] PASS: {}/{} randomized Cortex-M7 snippets match{} (seed={}, category={:?}, {:.0} cases/s)",
            done,
            done,
            if hw.is_some() {
                " STM32H723 silicon bit-for-bit"
            } else {
                " in sim-only check"
            },
            cfg.seed,
            cfg.category,
            done as f64 / total_t0.elapsed().as_secs_f64().max(1e-6)
        );
    } else {
        println!("[stream] FAIL: {total_mismatches}/{done} snippets differed from silicon");
    }
    Ok(total_mismatches)
}

fn main() -> ExitCode {
    match real_main() {
        Ok(0) => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn real_main() -> Result<usize, String> {
    let cfg = parse_args()?;
    let (elf, flash) = build_guest()?;
    println!(
        "[hw-diff] built guest {} ({} bytes flash)",
        elf.display(),
        flash.len()
    );

    if cfg.subcmd == "flash" {
        let hw = HardwareTarget::new(cfg.ssh, cfg.probe, cfg.chip, cfg.speed_khz)?;
        let hdr = hw.flash(&elf)?;
        println!(
            "[hw-diff] flashed and booted HWD1 (build {:#010x}): IDC={:#010x} CPUID={:#010x} FLASH={} KiB",
            hdr.build_id, hdr.chip_idcode, hdr.chip_cpuid, hdr.chip_flash_kb
        );
        return Ok(0);
    }

    let mut sim = SimRunner::boot(flash.clone())?;
    let hw = if cfg.sim_only {
        None
    } else {
        let target = HardwareTarget::new(
            cfg.ssh.clone(),
            cfg.probe.clone(),
            cfg.chip.clone(),
            cfg.speed_khz,
        )?;
        let hdr = target.ensure_ready(&elf)?;
        println!(
            "[hw-diff] connected to silicon ({} kHz SWD, {}): IDC={:#010x} CPUID={:#010x} FLASH={} KiB seq={}",
            cfg.speed_khz,
            if target.using_mem_ap_bridge() {
                "Verlet MEM-AP bridge"
            } else {
                "probe-rs CLI"
            },
            hdr.chip_idcode,
            hdr.chip_cpuid,
            hdr.chip_flash_kb,
            hdr.seq
        );
        Some(target)
    };

    let mut failures = 0usize;
    match cfg.subcmd.as_str() {
        "periph" => failures += run_periph(&mut sim, hw.as_ref(), cfg.suites)?,
        "isa" => failures += run_isa(&mut sim, hw.as_ref(), &cfg)?,
        "stream" => failures += run_stream(&flash, &mut sim, hw.as_ref(), &cfg)?,
        "all" => {
            failures += run_periph(&mut sim, hw.as_ref(), cfg.suites)?;
            failures += run_stream(&flash, &mut sim, hw.as_ref(), &cfg)?;
        }
        other => return Err(format!("unknown subcommand '{other}'")),
    }
    Ok(failures)
}
