//! RM0468 Rev 3 Tables 6, 114, 115, 121, §§16.4.5–7, 16.6.1–6, 17.3.3 and 17.6.2.
//! BDMA + DMAMUX2 routing, byte/halfword/word conservation, circular reload and TEIF isolation.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{Bdma, RegisterError};

const ISR: u32 = 0x5802_5400;
const IFCR: u32 = ISR + 4;
const CCR0: u32 = ISR + 8;
const MUX: u32 = 0x5802_5800;
const SRAM4: u32 = 0x3800_0000;

const EN: u32 = 1;
const TCIE: u32 = 2;
const TEIE: u32 = 8;
const DIR: u32 = 1 << 4;
const CIRC: u32 = 1 << 5;
const MINC: u32 = 1 << 7;
const MEM2MEM: u32 = 1 << 14;
const TCIF: u32 = 2;
const HTIF: u32 = 4;
const TEIF: u32 = 8;

const fn ch_reg(ch: u8, off: u32) -> u32 {
    CCR0 + 0x14 * (ch as u32) + off
}

const fn mux_reg(ch: u8) -> u32 {
    MUX + 4 * (ch as u32)
}

#[inline(always)]
fn check_route(
    ch: u8,
    req: u8,
    transmit: bool,
    endpoint: u32,
    psize: u32,
    msize: u32,
    raw_offset: u32,
) {
    let pwidth = 1u32 << psize;
    let mwidth = 1u32 << msize;
    let aligned_off = (raw_offset & !(mwidth - 1)) as usize;
    let data: u32 = kani::any();

    let mut bdma = Bdma::default();
    let mut sram = [0u8; 0x4000];
    bdma.write32(mux_reg(ch), u32::from(req)).unwrap();
    bdma.write32(ch_reg(ch, 4), 1).unwrap();
    bdma.write32(ch_reg(ch, 8), endpoint).unwrap();
    bdma.write32(ch_reg(ch, 12), SRAM4 + raw_offset).unwrap();
    let ccr = EN | if transmit { DIR } else { 0 } | (psize << 8) | (msize << 10);
    bdma.write32(ch_reg(ch, 0), ccr).unwrap();

    let pmask = u32::MAX >> (32 - 8 * pwidth);
    let mmask = u32::MAX >> (32 - 8 * mwidth);
    if transmit {
        let src_bytes = data.to_le_bytes();
        for i in 0..mwidth as usize {
            sram[aligned_off + i] = src_bytes[i];
        }
        let got = bdma.transmit(req, &sram).unwrap();
        assert_eq!(got, Some((data & mmask) & pmask));
    } else {
        assert_eq!(bdma.receive(req, data, &mut sram), Ok(true));
        let mut out = [0u8; 4];
        for i in 0..mwidth as usize {
            out[i] = sram[aligned_off + i];
        }
        assert_eq!(u32::from_le_bytes(out), (data & pmask) & mmask);
    }

    assert_eq!(bdma.read32(ch_reg(ch, 4)), Ok(0));
    let nibble = (bdma.read32(ISR).unwrap() >> (4 * u32::from(ch))) & 0xf;
    assert_eq!(nibble, 1 | TCIF | HTIF);
}

#[kani::proof]
#[kani::unwind(10)]
fn dmamux2_routing_conserves_byte_halfword_and_word_transfers() {
    // Cover all 7 DMAMUX2 routes across channels 0..=7, byte/halfword/word widths and
    // low/high SRAM4 boundaries.
    check_route(0, 9, false, 0x5800_0c24, 0, 0, 0); // LPUART1 RX, 8->8
    check_route(1, 10, true, 0x5800_0c28, 0, 1, 2); // LPUART1 TX, 16->8
    check_route(2, 11, false, 0x5800_1430, 1, 1, 0x3ffe); // SPI6 RX, 16->16 top
    check_route(3, 12, true, 0x5800_1420, 1, 2, 4); // SPI6 TX, 32->16
    check_route(4, 13, false, 0x5800_1c24, 0, 2, 0x3ffc); // I2C4 RX, 8->32 top
    check_route(5, 14, true, 0x5800_1c28, 2, 2, 0x3ffc); // I2C4 TX, 32->32 top
    check_route(7, 17, false, 0x5802_6040, 2, 1, 1); // ADC3 RX, 32->16 unaligned base
}

#[inline(always)]
fn check_circular(ch: u8, size_code: u32, base_off: u32) {
    let width = 1u32 << size_code;
    let values: [u32; 3] = kani::any();

    let mut bdma = Bdma::default();
    let mut sram = [0u8; 0x4000];
    bdma.write32(mux_reg(ch), 17).unwrap(); // ADC3
    bdma.write32(ch_reg(ch, 4), 2).unwrap();
    bdma.write32(ch_reg(ch, 8), 0x5802_6040).unwrap();
    bdma.write32(ch_reg(ch, 12), SRAM4 + base_off).unwrap();
    bdma.write32(
        ch_reg(ch, 0),
        EN | CIRC | MINC | (size_code << 8) | (size_code << 10),
    )
    .unwrap();

    let mask = u32::MAX >> (32 - 8 * width);
    let read_slot = |mem: &[u8; 0x4000], slot: usize| -> u32 {
        let mut buf = [0u8; 4];
        let start = base_off as usize + slot * width as usize;
        for i in 0..width as usize {
            buf[i] = mem[start + i];
        }
        u32::from_le_bytes(buf)
    };

    assert_eq!(bdma.receive(17, values[0], &mut sram), Ok(true));
    assert_eq!(bdma.read32(ch_reg(ch, 4)), Ok(1));
    assert_eq!(read_slot(&sram, 0), values[0] & mask);
    let flags1 = (bdma.read32(ISR).unwrap() >> (4 * u32::from(ch))) & 0xf;
    assert_eq!(flags1, 1 | HTIF);

    assert_eq!(bdma.receive(17, values[1], &mut sram), Ok(true));
    assert_eq!(bdma.read32(ch_reg(ch, 4)), Ok(2));
    assert_eq!(read_slot(&sram, 1), values[1] & mask);
    let flags2 = (bdma.read32(ISR).unwrap() >> (4 * u32::from(ch))) & 0xf;
    assert_eq!(flags2, 1 | HTIF | TCIF);

    assert_eq!(bdma.receive(17, values[2], &mut sram), Ok(true));
    assert_eq!(bdma.read32(ch_reg(ch, 4)), Ok(1));
    assert_eq!(read_slot(&sram, 0), values[2] & mask);
    assert_eq!(read_slot(&sram, 1), values[1] & mask);
}

#[kani::proof]
#[kani::unwind(10)]
fn circular_mode_reloads_cndtr_and_wraps_memory_slots() {
    check_circular(0, 0, 0);
    check_circular(3, 1, 0x3ffc);
    check_circular(7, 2, 0x3ff8);
}

#[inline(always)]
fn check_teif(ch_a: u8, ch_b: u8, size_code: u32, bad_addr: u32) {
    let width = 1u32 << size_code;
    let payload: u32 = kani::any();
    let mask = u32::MAX >> (32 - 8 * width);

    let mut bdma = Bdma::default();
    let mut sram = [0u8; 0x4000];
    let src_bytes = payload.to_le_bytes();
    for i in 0..width as usize {
        sram[i] = src_bytes[i];
    }

    bdma.write32(ch_reg(ch_a, 4), 2).unwrap();
    bdma.write32(ch_reg(ch_a, 8), SRAM4).unwrap();
    bdma.write32(ch_reg(ch_a, 12), bad_addr).unwrap();
    bdma.write32(
        ch_reg(ch_a, 0),
        MEM2MEM | TEIE | EN | (size_code << 8) | (size_code << 10),
    )
    .unwrap();

    bdma.write32(ch_reg(ch_b, 4), 1).unwrap();
    bdma.write32(ch_reg(ch_b, 8), SRAM4).unwrap();
    bdma.write32(ch_reg(ch_b, 12), SRAM4 + 0x10).unwrap();
    let b_ccr = MEM2MEM | TCIE | EN | (size_code << 8) | (size_code << 10);
    bdma.write32(ch_reg(ch_b, 0), b_ccr).unwrap();

    assert_eq!(bdma.memory_to_memory(ch_a, &mut sram), Ok(false));
    assert_eq!(bdma.read32(ch_reg(ch_a, 0)).unwrap() & EN, 0);
    assert_eq!(bdma.read32(ch_reg(ch_a, 4)), Ok(2));
    assert_eq!(
        (bdma.read32(ISR).unwrap() >> (4 * u32::from(ch_a))) & 0xf,
        1 | TEIF
    );
    assert_eq!(bdma.pending_irqs(), 1 << ch_a);
    assert_eq!(bdma.read32(ch_reg(ch_b, 0)), Ok(b_ccr));
    assert_eq!(bdma.read32(ch_reg(ch_b, 4)), Ok(1));
    assert_eq!(
        (bdma.read32(ISR).unwrap() >> (4 * u32::from(ch_b))) & 0xf,
        0
    );

    assert_eq!(
        bdma.write32(ch_reg(ch_a, 0), MEM2MEM | TEIE | EN),
        Err(RegisterError::State)
    );

    assert_eq!(bdma.memory_to_memory(ch_b, &mut sram), Ok(true));
    let mut dst = [0u8; 4];
    for i in 0..width as usize {
        dst[i] = sram[0x10 + i];
    }
    assert_eq!(u32::from_le_bytes(dst), payload & mask);
    assert_eq!(bdma.pending_irqs(), (1 << ch_a) | (1 << ch_b));

    bdma.write32(IFCR, 1 << (4 * u32::from(ch_a))).unwrap();
    assert_eq!(
        (bdma.read32(ISR).unwrap() >> (4 * u32::from(ch_a))) & 0xf,
        0
    );
    assert_eq!(
        (bdma.read32(ISR).unwrap() >> (4 * u32::from(ch_b))) & 0xf,
        1 | TCIF | HTIF
    );
    assert_eq!(bdma.pending_irqs(), 1 << ch_b);
}

#[kani::proof]
#[kani::unwind(10)]
fn teif_bus_fault_disables_faulting_channel_without_disturbing_sibling() {
    check_teif(0, 7, 0, SRAM4 - 1);
    check_teif(2, 5, 1, SRAM4 + 0x4000);
    check_teif(6, 1, 2, 0x2400_0000);
}
