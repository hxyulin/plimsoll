//! Check Embassy's single-pin operations after each bus write, including the intermediate states
//! hidden inside the C driver's two multi-pin calls.
use plimsoll_gpio_probe::{Store, replay};
use std::fs;

#[test]
fn embassy_changes_only_the_requested_pin_at_each_step() {
    let flash = fs::read("embassy.bin").unwrap();
    for initial in 0..=u16::MAX {
        let set = initial | 1;
        let cleared = set & !0x8000;
        let first = cleared ^ 0x0008;
        let second = first ^ 0x1000;
        let third = second ^ 0x0001;
        let fourth = third ^ 0x8000;
        let expected = [set, cleared, first, second, third, fourth];
        let trace =
            replay(&flash, initial).unwrap_or_else(|e| panic!("initial {initial:#06x}: {e}"));
        assert_eq!(
            trace,
            expected.map(|latch| Store {
                addr: 0x5802_0c18,
                width: 4,
                latch
            }),
            "initial {initial:#06x}"
        );
    }
    println!("Embassy passed all 65,536 initial GPIOD latch values");
}
