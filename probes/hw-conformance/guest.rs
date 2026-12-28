//! RM0468 Rev 3 Table 7. Reset from flash, no external inputs or runtime initialization.
#![no_std]
#![no_main]

use core::arch::{asm, naked_asm};
use core::panic::PanicInfo;

const LOG: u32 = 0x2000_0000;
const RCC: u32 = 0x5802_4400;
const PWR: u32 = 0x5802_4800;
const ISPR: u32 = 0xe000_e200;
const ICPR: u32 = 0xe000_e280;

// SAFETY: The reset vector enters here with HSI running. RM0468 §§6.4, 6.8.2, 6.8.4.
// Select the internal LDO before the first stack access. Only run on LDO boards.
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn reset() -> ! {
    naked_asm!(
        "ldr r0, =0x58024800",
        "ldr r1, [r0, #12]",
        "bic r1, r1, #5",
        "orr r1, r1, #2",
        "str r1, [r0, #12]",
        "movw r2, #65535",
        "2: ldr r1, [r0, #4]",
        "tst r1, #0x2000",
        "bne {probe}",
        "subs r2, #1",
        "bne 2b",
        "b {fault}",
        probe = sym probe,
        fault = sym fault,
    )
}

// SAFETY: Unique NMI and HardFault vector target. No transcript is published on failure.
#[unsafe(no_mangle)]
pub extern "C" fn fault() -> ! {
    // SAFETY: Debug stop with no return to a faulting instruction.
    unsafe { asm!("bkpt #255", "b .", options(noreturn, nostack)) }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    fault()
}

fn read(addr: u32) -> u32 {
    // SAFETY: All callers use aligned, readable MMIO words on this part.
    unsafe { (addr as *const u32).read_volatile() }
}

fn write(addr: u32, value: u32) {
    // SAFETY: The reset handler exclusively owns these MMIO words and reserved DTCM.
    unsafe { (addr as *mut u32).write_volatile(value) }
}

fn sync() {
    // SAFETY: Order peripheral and system control writes before observing their effects.
    unsafe { asm!("dsb sy", "isb sy", options(nostack, preserves_flags)) }
}

fn poll(addr: u32, mask: u32, want: u32) -> u32 {
    for _ in 0..100_000 {
        let value = read(addr) & mask;
        if value == want {
            return value;
        }
    }
    u32::MAX
}

struct Log {
    count: u32,
    crc: u32,
}

impl Log {
    fn push(&mut self, id: u32, value: u32) {
        assert!(self.count < 254);
        let addr = LOG + 12 + 8 * self.count;
        write(addr, id);
        write(addr + 4, value);
        self.count += 1;
        // CRC-32/ISO-HDLC over little-endian records, independent of the unit under test.
        for word in [id, value] {
            self.crc ^= word;
            for _ in 0..32 {
                self.crc = (self.crc >> 1) ^ (0xedb8_8320 & (self.crc & 1).wrapping_neg());
            }
        }
    }

    fn irq(&mut self, id: u32, irq: u32) {
        sync();
        self.push(id, read(ISPR + 4 * (irq / 32)) >> (irq % 32) & 1);
    }
}

fn clear_irq(irq: u32) {
    sync();
    write(ICPR + 4 * (irq / 32), 1 << (irq % 32));
    sync();
}

// RM0468 §§4.3.8, 4.9.1, 6.8, 8.5.10, 8.7. HCLK stays at 64 MHz and VOS3.
fn clocks(log: &mut Log) {
    log.push(0x100, read(RCC) & 0x1501_001d);
    log.push(0x101, read(RCC + 0x28));
    log.push(0x102, read(PWR) & 0xc100);
    log.push(0x103, read(PWR + 12) & 7);
    log.push(0x104, read(PWR + 4) & 0xe000);
    let acr = read(0x5200_2000) & 63;
    log.push(0x105, acr);
    log.push(0x106, u32::from(acr & 15 >= 1 && acr >> 4 >= 1));

    // PLL1Q = HSI / 10 * 60 / 8 = 48 MHz for FDCAN, SPI and the USB FS PHY.
    write(RCC + 0x28, 10 << 4);
    write(RCC + 0x2c, (1 << 17) | (2 << 2));
    write(RCC + 0x30, 0x0707_0e3b);
    write(RCC, read(RCC) | (1 << 24));
    log.push(0x107, poll(RCC, 1 << 25, 1 << 25));
    write(RCC + 0x28, 12 << 4);
    log.push(0x108, read(RCC + 0x28) & 0x3f3);
    write(RCC + 0x50, 1 << 28);
    write(RCC + 0x54, 1 << 20);
    for (i, (off, mask)) in [
        (0xe0, 0x80008),
        (0xf4, 0x10002),
        (0xe8, 0x20_004a),
        (0xf0, 0x1001),
        (0xec, 0x100),
        (0xd8, 1 << 25),
    ]
    .into_iter()
    .enumerate()
    {
        write(RCC + off, read(RCC + off) | mask);
        log.push(0x110 + i as u32, read(RCC + off) & mask);
    }
}

// RM0468 §§11.3–4, 12.4.2, 20.5–6, Tables 140 and 144. Never drive the pad.
fn gpio(log: &mut Log) {
    const D: u32 = 0x5802_0c00;
    const EXTI: u32 = 0x5800_0000;
    log.push(0x200, read(D));
    write(D, 0xffff_fffc);
    write(D + 4, 1);
    write(D + 0x14, 2);
    write(D + 0x18, 0x0003_0001);
    log.push(0x201, read(D));
    log.push(0x202, read(D + 4));
    log.push(0x203, read(D + 0x14));
    write(RCC + 0x88, 8);
    log.push(0x204, read(RCC + 0x88) & 8);
    write(RCC + 0x88, 0);
    log.push(0x205, read(RCC + 0x88) & 8);
    log.push(0x206, read(D));
    log.push(0x207, read(D + 0x14));

    write(EXTI + 0x408, 3);
    log.push(0x208, read(EXTI + 0x408) & 15);
    let masked = read(EXTI + 0x80) & !1;
    write(EXTI, 1);
    write(EXTI + 0x80, masked);
    write(EXTI + 8, 1);
    log.push(0x209, read(EXTI + 0x88) & 1);
    write(EXTI + 0x80, masked | 1);
    write(EXTI, 0);
    write(EXTI + 8, 1);
    log.push(0x20a, read(EXTI + 0x88) & 1);
    log.irq(0x20b, 6);
    write(EXTI, 1);
    write(EXTI + 8, 1);
    log.push(0x20c, read(EXTI + 0x88) & 1);
    log.irq(0x20d, 6);
    write(EXTI + 0x88, 1);
    log.push(0x20e, read(EXTI + 0x88) & 1);
    clear_irq(6);
    log.irq(0x20f, 6);
}

// RM0468 §§43.4, 44.4, 45.4. Keep CEN clear to isolate software update events.
fn timer(log: &mut Log, id: u32, base: u32, irq: u32) {
    log.push(id, read(base + 0x2c));
    write(base, 128);
    write(base + 0x18, 0x68);
    write(base + 0x28, 63);
    let high = if base == 0x4000_0c00 { 0x1234_0000 } else { 0 };
    write(base + 0x2c, high | 999);
    write(base + 0x34, high | 456);
    write(base + 0x24, 17);
    write(base + 12, 1);
    log.push(id + 1, read(base + 0x28));
    log.push(id + 2, read(base + 0x2c));
    log.push(id + 3, read(base + 0x34));
    log.push(id + 4, read(base + 0x10) & 1);
    write(base + 0x14, 1);
    log.push(id + 5, poll(base + 0x10, 1, 1));
    log.push(id + 6, read(base + 0x24));
    log.irq(id + 7, irq);
    write(base + 0x10, 0);
    log.push(id + 8, read(base + 0x10) & 1);
    clear_irq(irq);
    log.irq(id + 9, irq);
}

// RM0468 §§21.3.3, 21.4.1–5.
fn crc(log: &mut Log) {
    const CRC: u32 = 0x5802_4c00;
    log.push(0x400, read(CRC + 0x14));
    log.push(0x401, read(CRC + 0x10));
    write(CRC + 4, 0xa5);
    for mode in 0..5 {
        write(CRC + 8, 1 | (mode << 5));
        write(CRC, 0x1234_5678);
        log.push(0x402 + mode, read(CRC));
    }
    write(CRC + 0x10, 0xabcd_1234);
    write(CRC + 8, 1);
    log.push(0x407, read(CRC));
    log.push(0x408, read(CRC + 4));
    write(CRC, 0x1234_5678);
    log.push(0x409, read(CRC));
}

// RM0468 §§6.8.1, 8.7.47, 51.7.20. Preserve unknown battery-backed values.
fn backup(log: &mut Log) {
    let cr1 = read(PWR) & !256;
    let mut saved = [0; 32];
    for (i, slot) in saved.iter_mut().enumerate() {
        *slot = read(0x5800_4050 + 4 * i as u32);
    }
    for phase in 0..3 {
        let dbp = if phase == 1 { 0 } else { 256 };
        write(PWR, cr1 | dbp);
        log.push(0x500 + phase, poll(PWR, 256, dbp));
        for i in 0..32 {
            let addr = 0x5800_4050 + 4 * i;
            let pattern = 0x5a00_1234 + i;
            let old = saved[i as usize];
            let value = match phase {
                0 => pattern,
                1 => !pattern,
                _ => old,
            };
            write(addr, value);
            let observed = read(addr);
            let result = if phase == 2 { observed ^ old } else { observed };
            log.push(0x510 + 32 * phase + i, result);
        }
    }
    write(PWR, cr1);
    log.push(0x570, poll(PWR, 256, 0));
}

// RM0468 §§61.4.1–2, 61.5.3–7, 61.5.26, 61.5.34. Remain in INIT throughout.
fn fdcan(log: &mut Log) {
    const CAN: u32 = 0x4000_a000;
    log.push(0x600, read(CAN + 0x18) & 3);
    write(CAN + 12, 0xc11);
    log.push(0x601, read(CAN + 12));
    write(CAN + 0x18, 3);
    log.push(0x602, poll(CAN + 0x18, 3, 3));
    write(CAN + 12, 0xc11);
    write(CAN + 0xc0, 0x0300_0200);
    write(CAN + 0xa0, 0x0004_0100);
    write(0x4000_ae00, 0x0123_4567);
    write(0x4000_ad00, 0x89ab_cdef);
    log.push(0x603, read(CAN + 12));
    log.push(0x604, read(CAN + 0xc0));
    log.push(0x605, read(CAN + 0xa0));
    log.push(0x606, read(0x4000_ae00));
    log.push(0x607, read(0x4000_ad00));
    write(CAN + 0x18, 1);
    log.push(0x608, poll(CAN + 0x18, 3, 1));
}

// RM0468 §§55.4.12, 55.11, 52.7. No AF routing, SPI start or I2C START.
fn serial(log: &mut Log) {
    const SPI: u32 = 0x4001_3000;
    const I2C: u32 = 0x4000_5400;
    write(SPI + 12, (1 << 26) | (1 << 22));
    log.push(0x700, read(SPI + 12) & 0x0440_0000);
    write(SPI + 16, 512);
    write(SPI, 1);
    log.push(0x701, poll(SPI + 20, 512, 512));
    log.push(0x702, read(SPI) & 1);
    log.push(0x703, read(SPI + 12) & (1 << 22));
    log.irq(0x704, 35);
    write(SPI + 24, 512);
    log.push(0x705, read(SPI + 20) & 512);
    clear_irq(35);
    log.irq(0x706, 35);
    write(SPI, 0x1000);
    write(SPI + 12, (1 << 26) | (1 << 22));
    log.push(0x707, read(SPI + 12) & 0x0440_0000);
    write(SPI + 12, (1 << 29) | (1 << 28) | (1 << 26) | (1 << 22));
    write(SPI, 0x1001);
    log.push(0x708, (read(SPI) & 1) | (read(SPI + 20) & 512));
    write(SPI, 0);
    write(SPI + 12, (1 << 28) | (1 << 26) | (1 << 22));
    log.push(0x709, read(SPI + 12) & 0x1440_0000);
    write(SPI, 0x1000);
    log.push(0x70a, (read(SPI + 12) & (1 << 22)) | (read(SPI + 20) & 512));
    write(SPI + 24, 512);
    clear_irq(35);

    log.push(0x710, read(I2C));
    log.push(0x711, read(I2C + 16));
    write(I2C + 16, 0x1070_7dbc);
    write(I2C, 1);
    log.push(0x712, read(I2C));
    log.push(0x713, read(I2C + 16));
    write(I2C, 0);
    log.push(0x714, read(I2C));
    log.push(0x715, read(I2C + 16));
}

// PM0253 Rev 6 §§4.3, 4.5–8. The MPU stays disabled. DTCM bypasses D-cache.
fn core_registers(log: &mut Log) {
    const MPU: u32 = 0xe000_ed90;
    const CCR: u32 = 0xe000_ed14;
    log.push(0x800, read(MPU));
    write(MPU + 8, 7);
    write(MPU + 12, 0x3000_0000);
    write(MPU + 16, 0x1308_8121);
    write(MPU + 8, 0);
    write(MPU + 8, 7);
    log.push(0x801, read(MPU + 8));
    log.push(0x802, read(MPU + 12) & !31);
    log.push(0x803, read(MPU + 16));
    for cache in [1, 0] {
        write(0xe000_ed84, cache);
        sync();
        log.push(0x805 - cache, read(0xe000_ed80) & 0x0fff_ffff);
    }
    log.push(0x806, read(CCR) & 0x10000);
    for way in 0..4 {
        for set in 0..256 {
            write(0xe000_ef60, (way << 30) | (set << 5));
        }
    }
    sync();
    write(CCR, read(CCR) | 0x10000);
    sync();
    log.push(0x807, read(CCR) & 0x10000);
}

fn force_device_mode() {
    write(0x4004_000c, 0x4000_1440);
    // RM0468 §62.14.4 requires 25 ms after FDMOD. At 64 MHz even one cycle per
    // dependent decrement leaves margin. GINTSTS.CMOD can already read as zero.
    // SAFETY: Only the scratch counter and condition flags change.
    unsafe {
        asm!(
            "2: subs {n}, #1",
            "bne 2b",
            n = inout(reg) 1_800_000u32 => _,
            options(nostack),
        )
    }
}

// RM0468 §§62.14.4–5, 62.14.33–66, 62.15.6. No USB host or cable.
fn usb(log: &mut Log) {
    const USB: u32 = 0x4004_0000;
    const GRSTCTL: u32 = USB + 16;
    const EP: u32 = USB + 0x920;
    const BULK: u32 = 0x0048_8040;
    write(PWR + 12, read(PWR + 12) | (1 << 24));
    force_device_mode();
    write(USB + 0x38, 0x10000);
    write(USB + 0xe00, 0);
    log.push(0x900, poll(USB + 20, 1, 0));
    write(USB + 0x800, 0x0220_0073);
    write(USB + 0x804, 0);
    log.push(0x920, read(USB + 0x38) & 0x10000);
    log.push(0x921, read(USB + 0xe00) & 3);
    log.push(0x922, read(USB + 0x800) & 0x7f3);
    log.push(0x923, read(USB + 0x804) & 2);
    log.push(0x901, poll(GRSTCTL, 1 << 31, 1 << 31));
    write(GRSTCTL, 1);
    log.push(0x902, poll(GRSTCTL, 1, 0));
    sync();
    log.push(0x903, read(USB + 0x38) & 0x10000);
    log.push(0x904, read(USB + 0xe00) & 3);
    force_device_mode();
    log.push(0x905, poll(USB + 20, 1, 0));
    log.push(0x906, read(USB + 0x800) & 0x7f3);
    log.push(0x907, read(USB + 0x804) & 2);

    write(USB, 0xc0);
    write(USB + 0x24, 128);
    write(USB + 0x28, 0x0020_0080);
    write(USB + 0x104, 0x0020_00a0);
    write(USB + 0xb20, 0x0008_8040);
    write(USB + 0xb30, 0x80040);
    log.push(0x908, read(USB + 0xb20) & 0x000c_87ff);
    log.push(0x909, read(USB + 0xb30) & 0x1fff_ffff);
    write(EP, BULK);
    write(EP + 16, 0x80004);
    log.push(0x90a, read(EP + 16) & 0x1fff_ffff);
    write(EP, BULK | 0x8400_0000);
    log.push(0x90b, read(EP) & 0x83cc_87ff);
    write(USB + 0x2000, 0x1234_5678);
    log.push(0x90c, read(EP + 24) & 0xffff);
    write(EP, BULK | (1 << 27));
    let nak = poll(EP + 8, 64, 64);
    log.push(0x90d, nak);
    if nak != 64 {
        write(USB + 0x804, 2);
        return;
    }
    // Route only IN endpoint 1's disable-complete interrupt.
    write(USB + 0x810, 2);
    write(USB + 0x81c, 2);
    write(USB + 0x18, 1 << 18);
    write(USB + 8, 1);
    log.irq(0x930, 77);
    write(EP, BULK | (1 << 27) | (1 << 30));
    let disabled = poll(EP + 8, 2, 2);
    log.push(0x90e, disabled);
    let enabled = read(EP) >> 31;
    log.push(0x90f, enabled);
    log.push(0x931, read(USB + 0x818) & 2);
    log.push(0x932, read(USB + 20) & (1 << 18));
    log.irq(0x933, 77);
    write(EP + 8, 2);
    log.push(0x934, read(EP + 8) & 2);
    clear_irq(77);
    log.irq(0x935, 77);
    if disabled == 2 && enabled == 0 {
        write(GRSTCTL, 0x60);
        log.push(0x910, poll(GRSTCTL, 32, 0));
        log.push(0x911, read(EP + 24) & 0xffff);
    }
    write(USB + 0x804, 2);
}

extern "C" fn probe() -> ! {
    for i in 0..512 {
        write(LOG + 4 * i, 0);
    }
    let mut log = Log {
        count: 0,
        crc: u32::MAX,
    };
    clocks(&mut log);
    gpio(&mut log);
    write(0x4001_0044, 0x8000);
    timer(&mut log, 0x300, 0x4001_0000, 25);
    log.push(0x30a, read(0x4001_0044) & 0x8000);
    timer(&mut log, 0x310, 0x4000_0400, 29);
    timer(&mut log, 0x320, 0x4000_0c00, 50);
    timer(&mut log, 0x330, 0x4000_1800, 43);
    crc(&mut log);
    backup(&mut log);
    fdcan(&mut log);
    serial(&mut log);
    core_registers(&mut log);
    usb(&mut log);
    write(LOG + 4, log.count);
    write(LOG + 8, !log.crc);
    sync();
    write(LOG, 0x3143_5748);
    probe_done()
}

// SAFETY: Unique debugger breakpoint target. Detached runs also leave a stable dump.
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn probe_done() -> ! {
    sync();
    // SAFETY: No further execution or memory accesses are required.
    unsafe { asm!("b .", options(noreturn, nostack)) }
}
