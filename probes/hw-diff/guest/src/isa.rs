//! Zero-clobber Cortex-M7 ISA differential trampoline.
//!
//! Copies a 32-byte Thumb code snippet into ITCM (`0x0000_0000`) and a 64-byte scratch
//! memory block into DTCM (`0x2001_0000`), loads exact `r0..r12`, `APSR` (NZCVQ + GE),
//! `s0..s31`, `FPSCR`, `BASEPRI`, and `FAULTMASK`, executes the snippet on a dedicated
//! test stack (`0x2001_1000`), and captures all post-execution state back into `IsaCase`.

use core::arch::naked_asm;

use crate::{
    ACTIVE_CASE, FAULT_CFSR, FAULT_FLAG, IN_TEST, ITCM_SNIPPET, SAVED_SP, SCRATCH_MEM,
    SCRATCH_STACK, dsb_isb, read32, write32,
};

/// Size of one serialized `IsaCase` record in bytes (80 words).
pub const ISA_CASE_SIZE: usize = 320;
/// Maximum cases in one `CMD_ISA_BATCH` mailbox transfer.
pub const MAX_ISA_CASES: usize = 64;

pub fn run_isa_batch(buf_addr: u32, count: u32) -> (u32, u32) {
    let n = count.min(MAX_ISA_CASES as u32);
    for i in 0..n {
        let case_addr = buf_addr + i * ISA_CASE_SIZE as u32;
        run_one_case(case_addr);
    }
    let crc = crate::crc32_mem(buf_addr, n * ISA_CASE_SIZE as u32);
    (n, crc)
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
