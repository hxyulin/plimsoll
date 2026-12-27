//! RM0468 Rev 3 §§53.5.20, 53.8.1–2, 53.8.4 and 53.8.13.

use plimsoll::stm32h723::UsartTx;

fn transmitter(guards: u32, polarity: u32) -> UsartTx {
    let mut tx = UsartTx::default();
    tx.write32(0x08, (1 << 14) | polarity).unwrap();
    tx.write32(0, guards | 8).unwrap();
    tx.write32(0, guards | 9).unwrap();
    tx
}

#[test]
fn every_pair_of_driver_guards_is_measured_in_samples_for_both_oversampling_modes() {
    for (over8, samples) in [(0, 16), (0x8000, 8)] {
        for before in 0..32 {
            for after in 0..32 {
                let mut tx = transmitter(over8 | before << 21 | after << 16, 0);
                assert_eq!(tx.de_high(), Some(false));
                tx.write32(0x28, 0xff).unwrap();
                for t in 0..=before + 10 * samples + after {
                    let start = (before..before + samples).contains(&t);
                    assert_eq!(
                        tx.tx_high(),
                        Some(!start),
                        "sample {t}, guards {before}/{after}"
                    );
                    assert_eq!(tx.de_high(), Some(t < before + 10 * samples + after));
                    tx.advance_samples(1);
                }
            }
        }
    }
}

#[test]
fn a_burst_sends_lsb_first_and_pays_the_active_low_guards_only_once() {
    // DEAT=3, DEDT=7. One start bit, eight data bits and one stop bit.
    let mut tx = transmitter(0x0067_0000, 0x8000);
    assert_eq!(tx.de_high(), Some(true));
    tx.write32(0x28, 0x85).unwrap();
    tx.advance_samples(3);
    tx.write32(0x28, 0x02).unwrap();
    for bit in [0, 1, 0, 1, 0, 0, 0, 0, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1] {
        assert_eq!(tx.de_high(), Some(false));
        assert_eq!(tx.tx_high(), Some(bit == 1));
        tx.advance_samples(16);
    }
    tx.advance_samples(6);
    assert_eq!(tx.de_high(), Some(false));
    tx.advance_samples(1);
    assert_eq!(tx.de_high(), Some(true));
}

#[test]
fn writing_during_deassertion_waits_out_both_guards() {
    let mut tx = transmitter(0x0067_0000, 0);
    tx.write32(0x28, 1).unwrap();
    tx.advance_samples(3 + 160 + 2);
    tx.write32(0x28, 2).unwrap();
    tx.advance_samples(5 + 3 - 1);
    assert_eq!(tx.tx_high(), Some(true));
    tx.advance_samples(1);
    assert_eq!(tx.tx_high(), Some(false));
    tx.advance_samples(u32::MAX);
    assert_eq!(tx.de_high(), Some(false));
}

#[test]
fn live_guard_changes_unsupported_framing_and_a_third_byte_are_rejected() {
    let mut tx = UsartTx::default();
    assert!(tx.write32(0, 1 << 10).is_err()); // parity
    assert!(tx.write32(0x28, 1).is_err());
    assert_eq!(tx.tx_high(), None);
    assert_eq!(tx.de_high(), None);
    let mut tx = transmitter(0x0067_0000, 0);
    tx.write32(0x28, 1).unwrap();
    tx.advance_samples(8);
    tx.write32(0x28, 2).unwrap();
    let before = tx;
    for (offset, value) in [(0, 0x0063_0009), (8, 0xc000), (0x28, 3), (0x0c, 130)] {
        assert!(tx.write32(offset, value).is_err());
        assert_eq!(tx, before);
    }
}
