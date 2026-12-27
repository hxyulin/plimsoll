#![no_std]

// RM0468 Rev 3 Table 7 and §§8.5.10, 8.7.30, 8.7.42, 11.4.
const ENABLE: usize = 0x5802_44e0;
const RESET: usize = 0x5802_4488;
const PORT: usize = 0x5802_0c00;

fn read(address: usize) -> u32 {
    // SAFETY: Callers use aligned, readable words on the simulated RCC or clocked GPIOD.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn write(address: usize, word: u32) {
    // SAFETY: Callers use aligned, writable words on the exclusively owned simulated bus.
    unsafe { core::ptr::write_volatile(address as *mut u32, word) }
}

fn update(address: usize, clear: u32, set: u32) {
    write(address, (read(address) & !clear) | set);
}

#[unsafe(no_mangle)]
pub extern "C" fn startup() {
    update(ENABLE, 0, 1 << 3);
    let _ = read(ENABLE);
    let _ = read(PORT);

    write(PORT + 0x18, 1 << 15);
    update(RESET, 0, 1 << 3);
    update(RESET, 1 << 3, 0);
    write(PORT + 0x18, 1 << 3);

    configure_pd3();
    configure_pd12();
}

fn configure_pd3() {
    update(PORT + 4, 1 << 3, 0);
    update(PORT + 8, 3 << 6, 2 << 6);
    update(PORT + 12, 3 << 6, 0);
    update(PORT, 3 << 6, 1 << 6);
}

fn configure_pd12() {
    update(PORT + 4, 1 << 12, 0);
    update(PORT + 8, 3 << 24, 1 << 24);
    update(PORT + 12, 3 << 24, 2 << 24);
    update(PORT + 0x24, 15 << 16, 2 << 16);
    update(PORT, 3 << 24, 2 << 24);
}
