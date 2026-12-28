//! Zero-clobber Cortex-M7 ISA differential trampoline.
//!
//! Copies a 32-byte Thumb code snippet into ITCM (`0x0000_0000`) and a 64-byte scratch
//! memory block into DTCM (`0x2001_0000`), loads exact `r0..r12`, `APSR` (NZCVQ + GE),
//! `s0..s31`, `FPSCR`, `BASEPRI`, and `FAULTMASK`, executes the snippet on a dedicated
//! test stack (`0x2001_1000`), and captures all post-execution state back into `IsaCase`.

use core::arch::naked_asm;

use hw_diff_gen::{
    FNV_OFFSET_BASIS, ISA_CASE_SIZE, IsaCase, MAX_STREAM_CHUNKS, STREAM_CHUNK_SIZE, generate_case,
    hash_case_post_state,
};

use crate::{
    ACTIVE_CASE, FAULT_CFSR, FAULT_FLAG, IN_TEST, ITCM_SNIPPET, SAVED_SP, SCRATCH_MEM,
    SCRATCH_STACK, STREAM_CASE_BUF, dsb_isb, read32, write32,
};

/// Maximum cases in one `CMD_ISA_BATCH` mailbox transfer.
pub const MAX_ISA_CASES: usize = 64;

pub fn run_isa_batch(buf_addr: u32, count: u32, skip_crc: bool) -> (u32, u32) {
    let n = count.min(MAX_ISA_CASES as u32);
    for i in 0..n {
        let case_addr = buf_addr + i * ISA_CASE_SIZE as u32;
        run_one_case(case_addr);
    }
    let crc = if skip_crc {
        0
    } else {
        crate::crc32_mem(buf_addr, n * ISA_CASE_SIZE as u32)
    };
    (n, crc)
}

/// Temporarily boost STM32H723 SYSCLK from 64 MHz HSI to 400 MHz (VOS1 + PLL1P,
/// HCLK = 200 MHz, 4 flash wait states) for maximum on-chip ISA fuzzing throughput.
fn enter_turbo_400mhz() {
    const RCC: u32 = 0x5802_4400;
    const PWR: u32 = 0x5802_4800;
    const FLASH_ACR: u32 = 0x5200_2000;

    // Raise voltage scaling to VOS1 (PWR_D3CR.VOS = 3 << 14) and wait for VOSRDY (bit 13).
    write32(PWR + 0x18, 3 << 14);
    for _ in 0..200_000 {
        if read32(PWR + 0x18) & (1 << 13) != 0 {
            break;
        }
    }
    // RM0468 Table 16: VOS1 at 200 MHz AXI requires 2 wait states; use 4 WS + WRHIGHFREQ=2
    // for generous margin before switching SYSCLK.
    write32(FLASH_ACR, (2 << 4) | 4);
    dsb_isb();

    // Ensure SYSCLK is on HSI (SW=0) before reconfiguring PLL1.
    write32(RCC + 0x10, read32(RCC + 0x10) & !7);
    for _ in 0..200_000 {
        if (read32(RCC + 0x10) >> 3) & 7 == 0 {
            break;
        }
    }
    // Disable PLL1 and wait for PLL1RDY=0.
    write32(RCC, read32(RCC) & !(1 << 24));
    for _ in 0..200_000 {
        if read32(RCC) & (1 << 25) == 0 {
            break;
        }
    }

    // HCLK = SYSCLK / 2 (200 MHz), APB1/2/3/4 = HCLK / 2 (100 MHz).
    write32(RCC + 0x18, (4 << 4) | 8); // D1CFGR: D1PPRE=/2, HPRE=/2
    write32(RCC + 0x1c, (4 << 8) | (4 << 4)); // D2CFGR: D2PPRE2=/2, D2PPRE1=/2
    write32(RCC + 0x20, 4 << 4); // D3CFGR: D3PPRE=/2

    // PLL1: HSI (64 MHz) / DIVM1=4 -> 16 MHz ref (RGE=3: 8..16 MHz),
    // * DIVN1=50 (reg 49) -> 800 MHz VCO, / DIVP1=2 (reg 1) -> 400 MHz SYSCLK,
    // / DIVQ1=16 (reg 15) -> 50 MHz.
    write32(RCC + 0x28, 4 << 4); // PLLCKSELR: PLLSRC=HSI (0), DIVM1=4
    write32(RCC + 0x2c, (1 << 17) | (1 << 16) | (3 << 2)); // PLLCFGR: DIVQ1EN|DIVP1EN|PLL1RGE=3
    write32(RCC + 0x30, (15 << 16) | (1 << 9) | 49); // PLL1DIVR: Q=16, P=2, N=50
    write32(RCC, read32(RCC) | (1 << 24)); // PLL1ON
    for _ in 0..400_000 {
        if read32(RCC) & (1 << 25) != 0 {
            break;
        }
    }

    // Switch SYSCLK to PLL1P (SW = 3) and wait for SWS = 3.
    write32(RCC + 0x10, (read32(RCC + 0x10) & !7) | 3);
    for _ in 0..200_000 {
        if (read32(RCC + 0x10) >> 3) & 7 == 3 {
            break;
        }
    }
    // Enable L1 I-cache (ICIALLU + SCB_CCR.IC) so `hw-diff-gen` runs from 0-WS I-cache
    // while ITCM snippets at 0x0000_0000 bypass I-cache cleanly.
    write32(0xe000_ef50, 0);
    dsb_isb();
    write32(0xe000_ed14, read32(0xe000_ed14) | (1 << 17));
    dsb_isb();
}

/// Restore deterministic 64 MHz HSI SYSCLK so peripheral suites keep identical clocks.
fn exit_turbo_64mhz() {
    const RCC: u32 = 0x5802_4400;
    const FLASH_ACR: u32 = 0x5200_2000;

    write32(0xe000_ed14, read32(0xe000_ed14) & !(1 << 17));
    write32(0xe000_ef50, 0);
    dsb_isb();

    write32(RCC + 0x10, read32(RCC + 0x10) & !7); // SW = HSI
    for _ in 0..200_000 {
        if (read32(RCC + 0x10) >> 3) & 7 == 0 {
            break;
        }
    }
    write32(RCC + 0x18, 0);
    write32(RCC + 0x1c, 0);
    write32(RCC + 0x20, 0);
    write32(RCC, read32(RCC) & !(1 << 24)); // PLL1OFF so suites configure their own 48 MHz PLL1Q
    for _ in 0..200_000 {
        if read32(RCC) & (1 << 25) == 0 {
            break;
        }
    }
    write32(FLASH_ACR, (2 << 4) | 1);
    dsb_isb();
}

/// Generate and execute up to 16,384 deterministic ISA cases entirely on-chip, writing one
/// 64-bit FNV-1a post-state digest per 64-case chunk into `buf_addr`.
pub fn run_isa_stream(buf_addr: u32, seed: u64, category: u32, count: u32) -> (u32, u32) {
    let max_cases = (STREAM_CHUNK_SIZE * MAX_STREAM_CHUNKS) as u32;
    let total = count.min(max_cases);
    let num_chunks = total.div_ceil(STREAM_CHUNK_SIZE as u32);

    let turbo = total >= 256;
    if turbo {
        enter_turbo_400mhz();
    }

    for chunk in 0..num_chunks {
        let start = chunk * STREAM_CHUNK_SIZE as u32;
        let end = (start + STREAM_CHUNK_SIZE as u32).min(total);
        let mut digest = FNV_OFFSET_BASIS;

        for idx in start..end {
            let input = generate_case(seed, category, idx);
            let bytes = input.to_bytes();
            for w in 0..(ISA_CASE_SIZE / 4) {
                let off = 4 * w;
                let word = u32::from_le_bytes([
                    bytes[off],
                    bytes[off + 1],
                    bytes[off + 2],
                    bytes[off + 3],
                ]);
                write32(STREAM_CASE_BUF + off as u32, word);
            }
            run_one_case(STREAM_CASE_BUF);

            let mut out_bytes = [0u8; ISA_CASE_SIZE];
            for w in 0..(ISA_CASE_SIZE / 4) {
                let off = 4 * w;
                let word = read32(STREAM_CASE_BUF + off as u32).to_le_bytes();
                out_bytes[off..off + 4].copy_from_slice(&word);
            }
            let out = IsaCase::from_bytes(&out_bytes);
            hash_case_post_state(&mut digest, &out);
        }

        write32(buf_addr + 8 * chunk, digest as u32);
        write32(buf_addr + 8 * chunk + 4, (digest >> 32) as u32);
    }

    if turbo {
        exit_turbo_64mhz();
    }

    let crc = crate::crc32_mem(buf_addr, num_chunks * 8);
    (num_chunks, crc)
}

fn run_one_case(case_addr: u32) {
    // Copy 32-byte code snippet into ITCM (0x0000_0000).
    for w in 0..8u32 {
        write32(ITCM_SNIPPET + 4 * w, read32(case_addr + 4 * w));
    }
    // Copy 64-byte scratch memory into 0x2001_0000.
    for w in 0..16u32 {
        write32(SCRATCH_MEM + 4 * w, read32(case_addr + 232 + 4 * w));
    }
    write32(case_addr + 36, 0);
    write32(case_addr + 40, 0);
    write32(FAULT_FLAG, 0);
    write32(FAULT_CFSR, 0);
    write32(ACTIVE_CASE, case_addr);
    dsb_isb();

    // SAFETY: Executes the prepared snippet in ITCM on an isolated test stack while
    // `fault_trampoline` catches any synchronous architectural fault on real silicon.
    unsafe {
        isa_exec_trampoline(case_addr);
    }

    // Copy scratch memory back into the case output buffer.
    for w in 0..16u32 {
        write32(case_addr + 232 + 4 * w, read32(SCRATCH_MEM + 4 * w));
    }
    if read32(FAULT_FLAG) != 0 {
        write32(case_addr + 36, 1);
        write32(case_addr + 40, read32(FAULT_CFSR));
    }
}

#[unsafe(naked)]
unsafe extern "C" fn isa_exec_trampoline(_case_addr: u32) {
    naked_asm!(
        "push {{r4-r11, lr}}",
        "vpush {{s16-s31}}",
        // Save harness SP and mark IN_TEST = 1.
        "movw r1, #{saved_sp_lo}",
        "movt r1, #{saved_sp_hi}",
        "str sp, [r1]",
        "movw r1, #{in_test_lo}",
        "movt r1, #{in_test_hi}",
        "movs r2, #1",
        "str r2, [r1]",
        // Clear any stale local exclusive monitor reservation before the snippet.
        "clrex",
        // Load FPU s0..s31 from case_addr + 104.
        "add r12, r0, #104",
        "vldmia r12!, {{s0-s15}}",
        "vldmia r12, {{s16-s31}}",
        // Load FPSCR from case_addr + 48.
        "ldr r1, [r0, #48]",
        "vmsr fpscr, r1",
        // Load BASEPRI (offset 296) and FAULTMASK (offset 300).
        "ldr r1, [r0, #296]",
        "msr basepri, r1",
        "ldr r1, [r0, #300]",
        "msr faultmask, r1",
        // Load APSR (NZCVQ + GE) from case_addr + 44.
        "ldr r1, [r0, #44]",
        "msr apsr_nzcvqg, r1",
        // Set up isolated test stack at SCRATCH_STACK - 4 with entry 0x0000_0001.
        "movw r1, #{tstack_lo}",
        "movt r1, #{tstack_hi}",
        "movs r2, #1",
        "str r2, [r1]",
        "mov sp, r1",
        // LR = 3f | 1.
        "adr r1, 3f",
        "orr r1, r1, #1",
        "mov lr, r1",
        // Load r0..r12 from case_addr + 52 without disturbing APSR.
        "add r12, r0, #52",
        "ldmia r12, {{r0-r11}}",
        "ldr r12, [r12, #48]",
        // Enter snippet at 0x0000_0001 with SP = SCRATCH_STACK and zero clobbered regs/flags.
        "pop {{pc}}",

        ".balign 4",
        "3:",
        // Save r0, r1 on test stack without altering APSR.
        "push {{r0, r1}}",
        "mrs r0, apsr",
        "movw r1, #{active_lo}",
        "movt r1, #{active_hi}",
        "ldr r1, [r1]",
        "str r0, [r1, #44]",
        // Capture BASEPRI and FAULTMASK, then unmask.
        "mrs r0, basepri",
        "str r0, [r1, #296]",
        "mrs r0, faultmask",
        "str r0, [r1, #300]",
        "movs r0, #0",
        "msr basepri, r0",
        "msr faultmask, r0",
        "cpsie i",
        // Recover r0 and r1 from test stack and store r0..r12.
        "pop {{r0}}",
        "str r0, [r1, #52]",
        "pop {{r0}}",
        "str r0, [r1, #56]",
        "add r0, r1, #60",
        "stmia r0, {{r2-r12}}",
        // Save FPSCR and s0..s31.
        "vmrs r0, fpscr",
        "str r0, [r1, #48]",
        "add r0, r1, #104",
        "vstmia r0!, {{s0-s15}}",
        "vstmia r0, {{s16-s31}}",

        ".global isa_fault_return",
        ".balign 4",
        "isa_fault_return:",
        "movs r0, #0",
        "msr basepri, r0",
        "msr faultmask, r0",
        "cpsie i",
        "movw r1, #{in_test_lo}",
        "movt r1, #{in_test_hi}",
        "str r0, [r1]",
        "movw r1, #{saved_sp_lo}",
        "movt r1, #{saved_sp_hi}",
        "ldr sp, [r1]",
        "vpop {{s16-s31}}",
        "pop {{r4-r11, pc}}",
        saved_sp_lo = const (SAVED_SP & 0xffff),
        saved_sp_hi = const (SAVED_SP >> 16),
        in_test_lo = const (IN_TEST & 0xffff),
        in_test_hi = const (IN_TEST >> 16),
        active_lo = const (ACTIVE_CASE & 0xffff),
        active_hi = const (ACTIVE_CASE >> 16),
        tstack_lo = const ((SCRATCH_STACK - 4) & 0xffff),
        tstack_hi = const ((SCRATCH_STACK - 4) >> 16),
    );
}
