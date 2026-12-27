//! RM0468 Rev 3 Table 7, PM0253 Rev 6 §§4.2–8. See README for register references.
#![forbid(unsafe_code)]

use keel_thumb_interp::{Bus, Cpu, Fault};
use plimsoll::stm32h723::{RegisterError, Stm32h723, extra::CrcUnit};
use std::{env, fs};

const FLASH: u32 = 0x0800_0000;
const IMAGE: &[u8] = include_bytes!("guest.bin");
const DTCM: u32 = 0x2000_0000;
const CRC: u32 = 0x5802_4c00;
const MAGIC: u32 = 0x3143_5748;
const SIZE: usize = 2048;
type Record = (u32, u32);

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

struct Board {
    ram: [u8; 0x8000],
    soc: Stm32h723,
    crc: CrcUnit,
    rejected_dbtp: bool,
}

impl Board {
    fn crc_enabled(&self) -> bool {
        let rcc = self.soc.rcc();
        rcc.read32(0xe0).unwrap() & !rcc.read32(0x88).unwrap() & (1 << 19) != 0
    }
}

impl Bus for Board {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> Result<(), Fault> {
        let len = dst.len();
        for (base, mem) in [(DTCM, self.ram.as_slice()), (FLASH, IMAGE)] {
            let i = addr.wrapping_sub(base) as usize;
            if let Some(src) = mem.get(i..i + len) {
                dst.copy_from_slice(src);
                return Ok(());
            }
        }
        assert_eq!(len, 4, "MMIO read at {addr:#x}");
        let result = if (CRC..CRC + 0x400).contains(&addr) {
            assert!(self.crc_enabled());
            self.crc.read32(addr - CRC)
        } else {
            self.soc.read32(addr)
        };
        let value = result.unwrap_or_else(|e| panic!("read {addr:#x}: {e}"));
        dst.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), Fault> {
        let i = addr.wrapping_sub(DTCM) as usize;
        if let Some(dst) = self.ram.get_mut(i..i + src.len()) {
            dst.copy_from_slice(src);
            return Ok(());
        }
        assert_eq!(src.len(), 4, "MMIO write at {addr:#x}");
        let value = word(src);
        let result = if (CRC..CRC + 0x400).contains(&addr) {
            assert!(self.crc_enabled());
            self.crc.write32(addr - CRC, value)
        } else {
            self.soc.write32(addr, value)
        };
        // RM0468 §61.5.3. The bus reports a protected DBTP store as State.
        // Require that diagnostic once and let the guest check the actual retained value.
        if addr == 0x4000_a00c && !self.rejected_dbtp {
            assert_eq!(value, 0xc11);
            assert_eq!(self.soc.read32(0x4000_a018), Ok(1));
            assert_eq!(result, Err(RegisterError::State));
            self.rejected_dbtp = true;
            return Ok(());
        }
        result.unwrap_or_else(|e| panic!("write {addr:#x} <- {value:#x}: {e}"));
        Ok(())
    }
}

fn replay() -> [u8; SIZE] {
    let mut board = Board {
        ram: [0xa5; 0x8000],
        soc: Stm32h723::default(),
        crc: CrcUnit::default(),
        rejected_dbtp: false,
    };
    let mut cpu = Cpu::new(word(&IMAGE[4..])).unwrap();
    assert_eq!(word(IMAGE), DTCM + board.ram.len() as u32);
    cpu.set_sp(word(IMAGE)).unwrap();
    for steps in 1..=10_000_000 {
        let pc = cpu.pc();
        let code = &IMAGE[pc.wrapping_sub(FLASH) as usize..];
        let stop = cpu
            .step_with_bus(code, &mut board)
            .unwrap_or_else(|e| panic!("pc {pc:#x}: {e:?}"));
        assert_eq!(stop, None, "unexpected breakpoint at {pc:#x}");
        if word(&board.ram) == MAGIC {
            let soc = &board.soc;
            assert!(board.rejected_dbtp);
            soc.rcc().check_flash_acr(soc.system.flash.acr()).unwrap();
            soc.rcc().check_pll_bounds(0).unwrap();
            assert_eq!(soc.rcc().hclk_hz(), 64_000_000);
            assert_eq!(soc.rcc().fdcan_ker_hz(), 48_000_000);
            assert_eq!(soc.rcc().usb_ker_hz(), 48_000_000);
            assert!(soc.system.scb.dcache_enabled());
            assert!(soc.system.scb.dcache_fully_invalidated());
            assert!(!soc.system.scb.dcache_enabled_without_invalidation());
            println!("{steps} instructions, CRC mapped separately, one protected DBTP rejection");
            return board.ram[..SIZE].try_into().unwrap();
        }
    }
    panic!("instruction limit at {:#x}", cpu.pc())
}

fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 };
        }
    }
    !crc
}

fn decode(bytes: &[u8]) -> Result<Vec<Record>, &'static str> {
    if bytes.len() != SIZE {
        return Err("expected exactly 2048 bytes");
    }
    if word(bytes) != MAGIC {
        return Err("missing HWC1 completion marker");
    }
    let count = word(&bytes[4..]) as usize;
    if !(1..=(SIZE - 12) / 8).contains(&count) {
        return Err("invalid record count");
    }
    let payload = &bytes[12..12 + 8 * count];
    if checksum(payload) != word(&bytes[8..]) {
        return Err("CRC-32 mismatch");
    }
    let (records, _) = payload.as_chunks::<8>();
    Ok(records.iter().map(|r| (word(r), word(&r[4..]))).collect())
}

// Literal expectations independent of the guest and peripheral implementations.
fn expected() -> Vec<(u32, &'static str, u32)> {
    let mut cases = Vec::new();
    let mut group = |base, entries: &[(&'static str, u32)]| {
        for (i, &(name, value)) in entries.iter().enumerate() {
            cases.push((base + i as u32, name, value));
        }
    };
    group(
        0x100,
        &[
            ("RCC_CR HSI", 5),
            ("PLLCKSELR reset", 0x0202_0200),
            ("PWR_CR1 reset", 0xc000),
            ("CR3 LDO", 2),
            ("CSR1 ACTVOS", 0x6000),
            ("FLASH_ACR", 0x37),
            ("Table 16", 1),
            ("PLL1RDY", 0x0200_0000),
            ("DIVM1 locked", 0xa0),
        ],
    );
    group(
        0x110,
        &[
            ("AHB4ENR", 0x80008),
            ("APB4ENR", 0x10002),
            ("APB1LENR", 0x20_004a),
            ("APB2ENR", 0x1001),
            ("APB1HENR", 0x100),
            ("AHB1ENR", 0x0200_0000),
        ],
    );
    group(
        0x200,
        &[
            ("GPIOD reset", u32::MAX),
            ("MODER", 0xffff_fffc),
            ("OTYPER", 1),
            ("BSRR -> ODR", 1),
            ("GPIODRST asserted", 8),
            ("GPIODRST released", 0),
            ("MODER reset", u32::MAX),
            ("ODR reset", 0),
            ("EXTICR1", 3),
            ("masked CPUPR1", 0),
            ("unmasked CPUPR1", 0),
            ("EXTI0 IRQ idle", 0),
            ("SWIER1 -> CPUPR1", 1),
            ("EXTI0 IRQ", 1),
            ("CPUPR1 W1C", 0),
            ("EXTI0 IRQ cleared", 0),
        ],
    );
    for (id, upper) in [(0x300, 0), (0x310, 0), (0x320, 0x1234_0000), (0x330, 0)] {
        group(
            id,
            &[
                ("ARR reset", if id == 0x320 { u32::MAX } else { 65535 }),
                ("PSC", 63),
                ("ARR", upper + 999),
                ("CCR1", upper + 456),
                ("UIF idle", 0),
                ("UG -> UIF", 1),
                ("CNT reloaded", 0),
                ("update IRQ", 1),
                ("UIF cleared", 0),
                ("update IRQ cleared", 0),
            ],
        );
        if id == 0x300 {
            group(0x30a, &[("TIM1 MOE", 0x8000)]);
        }
    }
    // Polynomial division of (INIT XOR input) * x^32 by 0x104c11db7.
    group(
        0x400,
        &[
            ("CRC_POL", 0x04c1_1db7),
            ("CRC_INIT", u32::MAX),
            ("CRC word", 0xdf8a_8a2b),
            ("REV_IN byte", 0xe68f_6fad),
            ("REV_IN half", 0x2cfc_7ddb),
            ("REV_IN word", 0xb41e_490a),
            ("REV_OUT", 0xd451_51fb),
            ("CRC reset seed", 0xabcd_1234),
            ("IDR retained", 0xa5),
            ("seeded CRC", 0x288b_006b),
        ],
    );
    for (phase, dbp) in [256, 0, 256].into_iter().enumerate() {
        group(0x500 + phase as u32, &[("DBP", dbp)]);
        let name = ["BKP written", "BKP protected", "BKP restore XOR"][phase];
        for i in 0..32 {
            let value = if phase == 2 { 0 } else { 0x5a00_1234 + i };
            group(0x510 + phase as u32 * 32 + i, &[(name, value)]);
        }
    }
    group(0x570, &[("DBP restored", 0)]);
    group(
        0x600,
        &[
            ("INIT", 1),
            ("protected DBTP", 0xa33),
            ("INIT + CCE", 3),
            ("DBTP", 0xc11),
            ("TXBC", 0x0300_0200),
            ("RXF0C", 0x0004_0100),
            ("TX RAM", 0x0123_4567),
            ("RX RAM", 0x89ab_cdef),
            ("CCE cleared", 1),
        ],
    );
    group(
        0x700,
        &[
            ("SSM + MASTER", 0x0440_0000),
            ("MODF", 512),
            ("SPE", 0),
            ("MASTER", 0),
            ("SPI1 IRQ", 1),
            ("MODF cleared", 0),
            ("SPI1 IRQ cleared", 0),
        ],
    );
    group(
        0x710,
        &[
            ("I2C CR1 reset", 0),
            ("TIMINGR reset", 0),
            ("PE", 1),
            ("TIMINGR", 0x1070_7dbc),
            ("PE cleared", 0),
            ("TIMINGR retained", 0x1070_7dbc),
        ],
    );
    group(
        0x800,
        &[
            ("MPU_TYPE", 0x1000),
            ("RNR", 7),
            ("RBAR", 0x3000_0000),
            ("RASR", 0x1308_8121),
            ("I CCSIDR", 0x003f_e009),
            ("D CCSIDR", 0x001f_e019),
            ("DC reset", 0),
            ("DC set", 65536),
        ],
    );
    group(0x900, &[("device mode", 0)]);
    group(
        0x920,
        &[
            ("GCCFG before", 65536),
            ("PCGCCTL before", 0),
            ("DCFG before", 0x73),
            ("DCTL before", 0),
        ],
    );
    group(
        0x901,
        &[
            ("AHBIDL", 1 << 31),
            ("CSRST", 0),
            ("GCCFG", 65536),
            ("PCGCCTL", 0),
            ("device mode restored", 0),
            ("DCFG", 3),
            ("DCTL", 0),
            ("DOEPCTL1", 0x88040),
            ("DOEPTSIZ1", 0x80040),
            ("DIEPTSIZ1", 0x80004),
            ("DIEPCTL1", 0x8048_8040),
            ("FIFO free", 31),
            ("INEPNE", 64),
        ],
    );
    group(0x930, &[("USB IRQ idle", 0)]);
    group(0x90e, &[("EPDISD", 2), ("EPENA", 0)]);
    group(
        0x931,
        &[
            ("DAINT IN1", 2),
            ("IEPINT", 1 << 18),
            ("USB IRQ", 1),
            ("EPDISD W1C", 0),
            ("USB IRQ cleared", 0),
        ],
    );
    group(0x910, &[("TXFFLSH", 0), ("FIFO drained", 32)]);
    cases
}

#[test]
fn the_guest_matches_each_register_contract_and_optional_capture() {
    let raw = replay();
    let sim = decode(&raw).expect("Keel transcript");
    let expected = expected();
    println!("HWC1 count={} crc32={:08x}", sim.len(), word(&raw[8..]));
    let mut mismatches = 0;
    for (i, &(id, name, value)) in expected.iter().enumerate() {
        if let Some(&(actual, observed)) = sim.get(i) {
            println!("{actual:04x} {observed:08x} {name}");
        }
        if sim.get(i) != Some(&(id, value)) {
            eprintln!("record {i}: expected {id:04x} {value:08x} {name}");
            mismatches += 1;
        }
    }
    assert_eq!(
        sim.len(),
        expected.len(),
        "unexpected number of simulated records"
    );
    assert_eq!(mismatches, 0, "register contract failures");
    println!("all {} observations passed", sim.len());

    if let Some(path) = env::var_os("HW_DIFF") {
        let hw = decode(&fs::read(path).expect("read dump")).expect("hardware transcript");
        for i in 0..hw.len().max(sim.len()) {
            if sim.get(i) != hw.get(i) {
                let name = expected.get(i).map_or("extra", |c| c.1);
                eprintln!(
                    "record {i} {name}: Keel {:08x?}, board {:08x?}",
                    sim.get(i),
                    hw.get(i)
                );
                mismatches += 1;
            }
        }
        assert_eq!(mismatches, 0, "hardware differences");
        println!("all {} records in the supplied dump match", hw.len());
    }
    if let Some(path) = env::var_os("HW_DUMP") {
        fs::write(path, raw).expect("write simulated capture");
    }
}
