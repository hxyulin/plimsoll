//! RM0468 Rev 3 §§55.4.7, 55.5.2 and 55.11.1–9. Master mode faults and single-byte frames.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use core::cell::Cell;
use plimsoll::stm32h723;
use stm32h723::{RegisterError, Spi};

const SPE: u32 = 1;
const CSTART: u32 = 1 << 9;
const SSI: u32 = 1 << 12;
const MASTER: u32 = 1 << 22;
const SSM: u32 = 1 << 26;
const SSIOP: u32 = 1 << 28;
const SSOE: u32 = 1 << 29;
const RXP: u32 = 1;
const EOT: u32 = 8;
const OVR: u32 = 64;
const MODF: u32 = 1 << 9;

#[kani::proof]
#[kani::unwind(2)]
fn modf_disables_master_and_clears_spe_for_both_ssm_and_hardware_nss() {
    let ssm: bool = kani::any();
    let ssi: bool = kani::any();
    let ssoe: bool = kani::any();
    let active_high: bool = kani::any();
    let nss_low: bool = kani::any();
    let mut spi = Spi::new(|byte| byte);
    spi.set_nss_low(nss_low);
    spi.write32(0, if ssi { SSI } else { 0 }).unwrap();
    spi.write32(
        0x0c,
        MASTER
            | if ssm { SSM } else { 0 }
            | if active_high { SSIOP } else { 0 }
            | if ssoe { SSOE } else { 0 },
    )
    .unwrap();

    let fault = !ssoe
        && match (ssm, active_high) {
            (true, false) => !ssi,
            (true, true) => ssi,
            (false, false) => nss_low,
            (false, true) => !nss_low,
        };
    assert_eq!(spi.read32(0x14).unwrap() & MODF != 0, fault);
    assert_eq!(spi.read32(0x0c).unwrap() & MASTER != 0, !fault);

    spi.write32(0, SPE | CSTART | if ssi { SSI } else { 0 })
        .unwrap();
    assert_eq!(spi.read32(0).unwrap() & SPE != 0, !fault);
    assert_eq!(spi.read32(0).unwrap() & CSTART != 0, !fault);
    assert_eq!(spi.read32(0x0c).unwrap() & MASTER != 0, !fault);

    // Also trip the fault with SPE and CSTART already set when SSOE = 0.
    if !fault && !ssoe {
        if ssm {
            spi.write32(0, SPE | if active_high { SSI } else { 0 })
                .unwrap();
        } else {
            spi.set_nss_low(!active_high);
        }
        assert_ne!(spi.read32(0x14).unwrap() & MODF, 0);
        assert_eq!(spi.read32(0).unwrap() & (SPE | CSTART), 0);
        assert_eq!(spi.read32(0x0c).unwrap() & MASTER, 0);
    }
}

#[kani::proof]
#[kani::unwind(2)]
fn simplex_tx_only_transfers_symbolic_byte_without_rx_fifo_or_ovr() {
    let byte: u8 = kani::any();
    let reply: u8 = kani::any();
    let mbr: u8 = kani::any();
    let simplex: bool = kani::any();
    kani::assume(mbr < 8);

    let received = Cell::new(None);
    let mut spi = Spi::new(|mosi| {
        assert!(received.replace(Some(mosi)).is_none());
        reply
    });
    spi.write32(4, 1).unwrap(); // TSIZE
    spi.write32(8, 0x0007_0007 | u32::from(mbr) << 28).unwrap();
    spi.write32(0x0c, MASTER | u32::from(simplex) << 17)
        .unwrap();
    spi.write32(0, SPE).unwrap();
    spi.write8(0x20, byte).unwrap();
    spi.write32(0, SPE | CSTART).unwrap();

    let period = 16 << mbr;
    let clocks: u32 = kani::any();
    kani::assume(clocks <= period);
    spi.advance_kernel_clocks(clocks);
    let status = spi.read32(0x14).unwrap();
    assert_eq!(status & OVR, 0);
    assert_eq!(status & EOT != 0, clocks == period);
    assert_eq!(status & RXP != 0, clocks == period && !simplex);
    if clocks < period {
        assert_eq!(received.get(), None);
        assert_eq!(spi.read8(0x30), Err(RegisterError::State));
        return;
    }
    assert_eq!(received.get(), Some(byte));
    if !simplex {
        assert_eq!(spi.read8(0x30), Ok(reply));
    }
    assert_eq!(spi.read8(0x30), Err(RegisterError::State));
    assert_eq!(spi.read32(0x14).unwrap() & (RXP | OVR), 0);
}
