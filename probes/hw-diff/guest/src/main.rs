//! Bare-metal STM32H723 differential verification guest.
//!
//! Boots once from flash (`0x0800_0000`), selects internal LDO, enables FPU and fault
//! handlers, publishes `HWD1` in DTCM (`0x2000_0000`), and serves host mailbox commands
//! over SWD (or directly under Keel + Plimsoll) without re-flashing.
#![no_std]
#![no_main]

mod isa;
mod suites;

use core::arch::{asm, naked_asm};
use core::panic::PanicInfo;

pub const MAILBOX: u32 = 0x2000_0000;
pub const PAYLOAD: u32 = 0x2000_0100;
pub const ITCM_SNIPPET: u32 = 0x0000_0000;
pub const SCRATCH_MEM: u32 = 0x2001_0000;
pub const ACTIVE_CASE: u32 = 0x2001_0100;
pub const SAVED_SP: u32 = 0x2001_0104;
pub const FAULT_FLAG: u32 = 0x2001_0108;
pub const IN_TEST: u32 = 0x2001_010c;
pub const FAULT_CFSR: u32 = 0x2001_0110;
pub const NVIC_STATE: u32 = 0x2001_0200;
pub const STREAM_CASE_BUF: u32 = 0x2001_0400;
pub const SCRATCH_STACK: u32 = 0x2001_1000;

pub const MAGIC: u32 = 0x4857_4431; // "HWD1"
pub const BUILD_ID: u32 = 0x0001_0005;

pub const CMD_PING: u32 = 1;
pub const CMD_ISA_BATCH: u32 = 2;
pub const CMD_PERIPH_SUITE: u32 = 3;
pub const CMD_MEM_SCRIPT: u32 = 4;
pub const CMD_ISA_STREAM: u32 = 5;

#[repr(C)]
pub union Vector {
    handler: unsafe extern "C" fn(),
    reserved: u32,
}

const VECTOR_COUNT: usize = 179; // 16 core + 163 external IRQs (0..=162)

const fn build_vector_table() -> [Vector; VECTOR_COUNT] {
    let mut table = [const { Vector { reserved: 0 } }; VECTOR_COUNT];
    table[0] = Vector {
        reserved: 0x2002_0000,
    };
    table[1] = Vector { handler: reset };
    table[2] = Vector {
        handler: fault_trampoline,
    };
    table[3] = Vector {
        handler: fault_trampoline,
    };
    table[4] = Vector {
        handler: fault_trampoline,
    };
    table[5] = Vector {
        handler: fault_trampoline,
    };
    table[6] = Vector {
        handler: fault_trampoline,
    };
    table[14] = Vector {
        handler: suites::irq_pendsv,
    };
    table[15] = Vector {
        handler: suites::irq_systick,
    };
    let mut i = 16;
    while i < VECTOR_COUNT {
        table[i] = Vector {
            handler: fault_trampoline,
        };
        i += 1;
    }
    table[16 + 110] = Vector {
        handler: suites::irq_110,
    };
    table[16 + 111] = Vector {
        handler: suites::irq_111,
    };
    table[16 + 112] = Vector {
        handler: suites::irq_112,
    };
    table[16 + 113] = Vector {
        handler: suites::irq_113,
    };
    table
}

#[unsafe(link_section = ".vector_table")]
#[used]
static VECTOR_TABLE: [Vector; VECTOR_COUNT] = build_vector_table();

// SAFETY: Reset entry selects internal LDO before first stack access (RM0468 §6.8.4).
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn reset() {
    naked_asm!(
        "ldr r0, =0x58024800",
        "ldr r1, [r0, #12]",
        "bic r1, r1, #5",
        "orr r1, r1, #2",
        "str r1, [r0, #12]",
        "movw r2, #65535",
        "2: ldr r1, [r0, #4]",
        "tst r1, #0x2000",
        "bne {main}",
        "subs r2, #1",
        "bne 2b",
        "bkpt #254",
        "b .",
        main = sym guest_main,
    );
}

// SAFETY: Catches synchronous faults during ISA execution (`IN_TEST == 1`), clears
// CFSR/HFSR, and rewrites the stacked return PC to `isa_fault_return` before EXC_RETURN.
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fault_trampoline() {
    naked_asm!(
        "movw r0, #{in_test_lo}",
        "movt r0, #{in_test_hi}",
        "ldr r1, [r0]",
        "cmp r1, #0",
        "bne 2f",
        "bkpt #255",
        "b .",
        "2:",
        "movs r1, #1",
        "movw r0, #{flag_lo}",
        "movt r0, #{flag_hi}",
        "str r1, [r0]",
        // Capture and clear CFSR (0xe000_ed28) and HFSR (0xe000_ed2c).
        "ldr r0, =0xe000ed28",
        "ldr r1, [r0]",
        "str r1, [r0]",
        "movw r2, #{cfsr_lo}",
        "movt r2, #{cfsr_hi}",
        "str r1, [r2]",
        "ldr r1, [r0, #4]",
        "str r1, [r0, #4]",
        // Rewrite stacked PC and xPSR to resume cleanly in Thread Mode at isa_fault_return.
        "ldr r0, =isa_fault_return",
        "bic r0, r0, #1",
        "str r0, [sp, #24]",
        "mov r0, #0x01000000",
        "str r0, [sp, #28]",
        "dsb sy",
        "bx lr",
        in_test_lo = const (IN_TEST & 0xffff),
        in_test_hi = const (IN_TEST >> 16),
        flag_lo = const (FAULT_FLAG & 0xffff),
        flag_hi = const (FAULT_FLAG >> 16),
        cfsr_lo = const (FAULT_CFSR & 0xffff),
        cfsr_hi = const (FAULT_CFSR >> 16),
    );
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    // SAFETY: Halt on unexpected panic.
    unsafe { asm!("bkpt #253", "b .", options(noreturn, nostack)) }
}

pub fn read32(addr: u32) -> u32 {
    // SAFETY: Caller passes valid aligned MMIO/RAM addresses.
    unsafe { (addr as *const u32).read_volatile() }
}

pub fn write32(addr: u32, val: u32) {
    // SAFETY: Caller passes valid aligned MMIO/RAM addresses.
    unsafe { (addr as *mut u32).write_volatile(val) }
}

pub fn read16(addr: u32) -> u16 {
    // SAFETY: Caller passes valid aligned MMIO/RAM addresses.
    unsafe { (addr as *const u16).read_volatile() }
}

pub fn write16(addr: u32, val: u16) {
    // SAFETY: Caller passes valid aligned MMIO/RAM addresses.
    unsafe { (addr as *mut u16).write_volatile(val) }
}

pub fn read8(addr: u32) -> u8 {
    // SAFETY: Caller passes valid MMIO/RAM addresses.
    unsafe { (addr as *const u8).read_volatile() }
}

pub fn write8(addr: u32, val: u8) {
    // SAFETY: Caller passes valid aligned MMIO/RAM addresses.
    unsafe { (addr as *mut u8).write_volatile(val) }
}

pub fn read64(addr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: Uses architectural LDRD for aligned 64-bit access (FDCAN message RAM).
    unsafe {
        asm!(
            "ldrd {lo}, {hi}, [{addr}]",
            addr = in(reg) addr,
            lo = out(reg) lo,
            hi = out(reg) hi,
            options(nostack, preserves_flags),
        );
    }
    u64::from(lo) | (u64::from(hi) << 32)
}

pub fn write64(addr: u32, val: u64) {
    let lo = val as u32;
    let hi = (val >> 32) as u32;
    // SAFETY: Uses architectural STRD for aligned 64-bit access (FDCAN message RAM).
    unsafe {
        asm!(
            "strd {lo}, {hi}, [{addr}]",
            addr = in(reg) addr,
            lo = in(reg) lo,
            hi = in(reg) hi,
            options(nostack, preserves_flags),
        );
    }
}

pub fn dsb_isb() {
    // SAFETY: Architectural memory and instruction barriers.
    unsafe { asm!("dsb sy", "isb sy", options(nostack, preserves_flags)) }
}

pub fn crc32_mem(addr: u32, len: u32) -> u32 {
    const TABLE: [u32; 16] = [
        0x0000_0000,
        0x1db7_1064,
        0x3b6e_20c8,
        0x26d9_30ac,
        0x76dc_4190,
        0x6b6b_51f4,
        0x4db2_6158,
        0x5005_713c,
        0xedb8_8320,
        0xf00f_9344,
        0xd6d6_a3e8,
        0xcb61_b38c,
        0x9b64_c2b0,
        0x86d3_d2d4,
        0xa00a_e278,
        0xbdbd_f21c,
    ];
    let mut crc = u32::MAX;
    for i in 0..len {
        let b = u32::from(read8(addr + i));
        crc ^= b;
        crc = (crc >> 4) ^ TABLE[(crc & 0xf) as usize];
        crc = (crc >> 4) ^ TABLE[(crc & 0xf) as usize];
    }
    !crc
}

fn run_mem_script(buf_addr: u32, count: u32) -> (u32, u32) {
    let n = count.min(256);
    for i in 0..n {
        let base = buf_addr + i * 16;
        let op = read32(base);
        let addr = read32(base + 4);
        let val = read32(base + 8);
        let out = match op {
            0 => read32(addr),
            1 => {
                write32(addr, val);
                0
            }
            2 => u32::from(read16(addr)),
            3 => {
                write16(addr, val as u16);
                0
            }
            4 => u32::from(read8(addr)),
            5 => {
                write8(addr, val as u8);
                0
            }
            _ => u32::MAX,
        };
        write32(base + 12, out);
    }
    let crc = crc32_mem(buf_addr, n * 16);
    (n, crc)
}

extern "C" fn guest_main() -> ! {
    // Enable CP10/CP11 full access for FPv5-D16 (SCB_CPACR = 0xe000_ed88).
    write32(0xe000_ed88, read32(0xe000_ed88) | (0xf << 20));
    // Enable MemManage, BusFault, UsageFault handlers (SCB_SHCSR = 0xe000_ed24).
    write32(0xe000_ed24, read32(0xe000_ed24) | (7 << 16));
    dsb_isb();

    // Clear mailbox header and harness state.
    for i in 0..16u32 {
        write32(MAILBOX + 4 * i, 0);
    }
    write32(IN_TEST, 0);
    write32(FAULT_FLAG, 0);

    // Publish chip identity and protocol version.
    write32(MAILBOX + 0x20, read32(0x5c00_1000)); // DBGMCU_IDC
    write32(MAILBOX + 0x24, read32(0xe000_ed00)); // CPUID
    write32(MAILBOX + 0x28, read32(0x1ff1_e880) & 0xffff); // FLASH_SIZE KiB
    write32(MAILBOX + 0x2c, BUILD_ID);
    dsb_isb();
    write32(MAILBOX, MAGIC);

    let mut seq = 0u32;
    loop {
        let cmd = read32(MAILBOX + 4);
        if cmd == 0 {
            continue;
        }
        let arg0 = read32(MAILBOX + 8);
        let arg1 = read32(MAILBOX + 12);
        let (out_count, out_crc, status) = match cmd {
            CMD_PING => (0, 0, 0),
            CMD_ISA_BATCH => {
                let (n, crc) = isa::run_isa_batch(PAYLOAD, arg0, arg1 != 0);
                (n, crc, 0)
            }
            CMD_PERIPH_SUITE => {
                let (n, crc) = suites::run_periph_suites(PAYLOAD, arg0);
                (n, crc, 0)
            }
            CMD_MEM_SCRIPT => {
                let (n, crc) = run_mem_script(PAYLOAD, arg0);
                (n, crc, 0)
            }
            CMD_ISA_STREAM => {
                let seed_lo = read32(PAYLOAD);
                let seed_hi = read32(PAYLOAD + 4);
                let category = read32(PAYLOAD + 8);
                let count = read32(PAYLOAD + 12);
                let seed = u64::from(seed_lo) | (u64::from(seed_hi) << 32);
                let (chunks, crc) = isa::run_isa_stream(PAYLOAD, seed, category, count);
                (chunks, crc, 0)
            }
            _ => (0, 0, 0xbad0_0001),
        };
        seq = seq.wrapping_add(1);
        write32(MAILBOX + 0x14, status);
        write32(MAILBOX + 0x18, out_count);
        write32(MAILBOX + 0x1c, out_crc);
        write32(MAILBOX + 0x10, seq);
        dsb_isb();
        write32(MAILBOX + 4, 0);
    }
}
