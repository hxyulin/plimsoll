//! Automated hardware-vs-simulator differential verification tool for Keel + Plimsoll.
//!
//! Usage:
//!   hw-diff flash  [--ssh metis] [--probe VID:PID] [--chip STM32H723VG]
//!   hw-diff periph [--ssh metis] [--suites all|reset,dcache,dma,nvic,fdcan,deep] [--sim-only]
//!   hw-diff isa    [--ssh metis] [--seed 1] [--batches 10] [--cases 32] [--category all] [--sim-only]
//!   hw-diff all    [--ssh metis] [--seed 1] [--batches 10] [--cases 32] [--sim-only]

mod fuzzer;
mod protocol;
mod sim;
mod target;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

use fuzzer::{Category, Rng, diff_isa_case, disassemble_snippet, generate_batch};
use protocol::{
    CMD_ISA_BATCH, CMD_PERIPH_SUITE, ISA_CASE_SIZE, IsaCase, MAX_ISA_CASES, SUITE_ALL,
    SUITE_DCACHE, SUITE_DEEP, SUITE_DMA, SUITE_FDCAN, SUITE_NVIC, SUITE_RESET, decode_records,
    record_name,
};
use sim::SimRunner;
use target::HardwareTarget;

struct Config {
    subcmd: String,
    ssh: Option<String>,
    probe: String,
    chip: String,
    sim_only: bool,
    seed: u64,
    batches: usize,
    cases_per_batch: usize,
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
            other => return Err(format!("unknown suite '{other}'")),
        };
    }
    Ok(mask)
}

fn parse_args() -> Result<Config, String> {
    let mut args = env::args().skip(1);
    let subcmd = args
        .next()
        .ok_or("usage: hw-diff <flash|periph|isa|all> [options]")?;
    let mut cfg = Config {
        subcmd,
        ssh: None,
        probe: String::new(),
        chip: "STM32H723VG".into(),
        sim_only: false,
        seed: 1,
        batches: 10,
        cases_per_batch: 32,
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

fn run_isa(
    sim: &mut SimRunner,
    hw: Option<&HardwareTarget>,
    cfg: &Config,
) -> Result<usize, String> {
    let mut rng = Rng::new(cfg.seed);
    let mut total = 0usize;
    let mut mismatches = 0usize;
    let mut faults = 0usize;
    let t0 = Instant::now();

    for batch in 0..cfg.batches {
        let cases = generate_batch(&mut rng, cfg.category, cfg.cases_per_batch);
        let mut payload = Vec::with_capacity(cases.len() * ISA_CASE_SIZE);
        for c in &cases {
            payload.extend_from_slice(&c.to_bytes());
        }
        let (_, sim_out) =
            sim.exec_command(CMD_ISA_BATCH, cases.len() as u32, &payload, ISA_CASE_SIZE)?;
        let sim_cases: Vec<IsaCase> = sim_out
            .as_chunks::<ISA_CASE_SIZE>()
            .0
            .iter()
            .map(|c| IsaCase::from_bytes(c))
            .collect();

        if let Some(hw) = hw {
            let (_, hw_out) =
                hw.exec_command(CMD_ISA_BATCH, cases.len() as u32, &payload, ISA_CASE_SIZE)?;
            let hw_cases: Vec<IsaCase> = hw_out
                .as_chunks::<ISA_CASE_SIZE>()
                .0
                .iter()
                .map(|c| IsaCase::from_bytes(c))
                .collect();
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
                            "  ISA MISMATCH batch={batch} case={idx}: {}",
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
        let hw = HardwareTarget::new(cfg.ssh, cfg.probe, cfg.chip)?;
        let hdr = hw.flash(&elf)?;
        println!(
            "[hw-diff] flashed and booted HWD1: IDC={:#010x} CPUID={:#010x} FLASH={} KiB",
            hdr.chip_idcode, hdr.chip_cpuid, hdr.chip_flash_kb
        );
        return Ok(0);
    }

    let mut sim = SimRunner::boot(flash)?;
    let hw = if cfg.sim_only {
        None
    } else {
        let target = HardwareTarget::new(cfg.ssh.clone(), cfg.probe.clone(), cfg.chip.clone())?;
        let hdr = target.ensure_ready(&elf)?;
        println!(
            "[hw-diff] connected to silicon: IDC={:#010x} CPUID={:#010x} FLASH={} KiB seq={}",
            hdr.chip_idcode, hdr.chip_cpuid, hdr.chip_flash_kb, hdr.seq
        );
        Some(target)
    };

    let mut failures = 0usize;
    match cfg.subcmd.as_str() {
        "periph" => failures += run_periph(&mut sim, hw.as_ref(), cfg.suites)?,
        "isa" => failures += run_isa(&mut sim, hw.as_ref(), &cfg)?,
        "all" => {
            failures += run_periph(&mut sim, hw.as_ref(), cfg.suites)?;
            failures += run_isa(&mut sim, hw.as_ref(), &cfg)?;
        }
        other => return Err(format!("unknown subcommand '{other}'")),
    }
    Ok(failures)
}
