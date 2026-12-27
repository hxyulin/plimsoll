use super::*;
use stm32_metapac::metadata::ir::BitOffset;

fn field(register: &str, bit: &str) -> (u32, u32) {
    let ir = peripheral("RCC").registers.as_ref().unwrap().ir;
    let item = ir.blocks[0]
        .items
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(register))
        .unwrap();
    let fields = ir
        .fieldsets
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(register))
        .unwrap();
    let f = fields
        .fields
        .iter()
        .find(|f| f.name.eq_ignore_ascii_case(bit))
        .unwrap_or_else(|| panic!("{register}.{bit}"));
    let BitOffset::Regular(offset) = &f.bit_offset else {
        panic!("{bit}")
    };
    (base("RCC") + item.byte_offset, 1 << offset.offset)
}

pub fn gate(name: &str, reset: bool) -> Option<(u32, u32)> {
    let name = match name {
        "FDCANCCU" => "FDCAN1",
        "DMAMUX1" => "DMA1",
        "OCTOSPIM" => {
            return Some(if reset {
                field("AHB3RSTR", "IOMNGRRST")
            } else {
                field("AHB3ENR", "IOMNGREN")
            });
        }
        _ => name,
    };
    let rcc = peripheral(name).rcc.as_ref()?;
    let bit = if reset {
        rcc.reset.as_ref()?
    } else {
        rcc.enable.as_ref()?
    };
    Some(field(bit.register, bit.field))
}

pub fn enable(bus: &mut Stm32h723, name: &str) {
    if let Some((addr, mask)) = gate(name, false) {
        let old = bus.read32(addr).unwrap();
        bus.write32(addr, old | mask)
            .unwrap_or_else(|e| panic!("{name} {addr:x} {mask:x} {e:?}"));
    }
    if name == "DMAMUX1" {
        enable(bus, "DMA2");
    }
}

// The cross-family metapac H7 field sets include unrelated devices. Use the chip SVD
// for the complete masks and the metapac peripheral links for individual gate tests.
#[test]
fn every_rcc_bus_bit_has_the_documented_write_mask() {
    let mut masks = 0;
    for row in include_str!("../registers.txt")
        .lines()
        .filter_map(|s| s.strip_prefix('!'))
    {
        masks += 1;
        let mut columns = row.split_whitespace();
        let off = u32::from_str_radix(columns.next().unwrap(), 16).unwrap();
        let reg = columns.next().unwrap();
        let mask = u32::from_str_radix(columns.next().unwrap(), 16).unwrap();
        for bit in 0..32 {
            let mut rcc = Rcc::new(0);
            let value = 1 << bit;
            let result = rcc.write32(off, value);
            if mask & value != 0 {
                assert_eq!(result, Ok(()), "{reg} bit {bit}");
                assert_eq!(rcc.read32(off), Ok(value), "{reg} bit {bit}");
                if off >= 0xd4 {
                    assert_eq!(rcc.read32(off + 0x60), Ok(value), "{reg} alias");
                }
            } else {
                assert_eq!(result, Err(RegisterError::Configuration), "{reg} bit {bit}");
            }
        }
    }
    assert_eq!(masks, 18);
}

pub fn check_gate(bus: &mut Stm32h723, name: &str, addr: u32) {
    let Some((enable_addr, enable_mask)) = gate(name, false) else {
        return;
    };
    bus.write32(enable_addr, 0).unwrap();
    assert_eq!(
        bus.read32(addr),
        Err(RegisterError::State),
        "{name} disabled"
    );
    bus.write32(enable_addr, enable_mask).unwrap();
    let initial = bus
        .read32(addr)
        .unwrap_or_else(|e| panic!("{name} enabled: {e}"));
    if let Some((reset_addr, reset_mask)) = gate(name, true) {
        bus.write32(reset_addr, reset_mask).unwrap();
        assert_eq!(
            bus.read32(addr),
            Err(RegisterError::State),
            "{name} held in reset"
        );
        bus.write32(reset_addr, 0).unwrap();
        assert_eq!(bus.read32(addr), Ok(initial), "{name} reset released");
    }
}
