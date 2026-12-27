//! Check STM32CubeH7's GPIO driver at two optimization levels.
use plimsoll_gpio_probe::{Store, replay};
use std::fs;

#[test]
fn each_hal_call_uses_one_bsrr_store_and_only_changes_the_requested_pins() {
    for image in ["probe-O0.bin", "probe-O2.bin"] {
        let flash = fs::read(image).unwrap();
        for initial in 0..=u16::MAX {
            // The expected latch sequence follows the operations requested by probe.c.
            // No HAL macros or simulated register contents determine these values.
            let set = initial | 1;
            let cleared = set & !0x8000;
            let toggled = cleared ^ 0x1008;
            let expected = [set, cleared, toggled, toggled ^ 0x8001];
            let trace = replay(&flash, initial)
                .unwrap_or_else(|e| panic!("{image}, initial {initial:#06x}: {e}"));
            assert_eq!(
                trace,
                expected.map(|latch| Store {
                    addr: 0x5802_0c18,
                    width: 4,
                    latch
                }),
                "{image}, initial {initial:#06x}"
            );
        }
        println!("{image} passed all 65,536 initial GPIOD latch values");
    }
}
