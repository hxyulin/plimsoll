//! Check the same register implementation used by the Keel adapter.
//! ST RM0468 Rev 3 §§11.3.5 and 11.4.6–7 specify each bit independently.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/stm32h723/gpio.rs"]
mod gpio;

#[kani::proof]
fn every_set_reset_word_obeys_the_rule_on_every_pin() {
    let initial: u16 = kani::any();
    let request: u32 = kani::any();
    let pin: u8 = kani::any();
    kani::assume(pin < 16);

    let mut port = gpio::GpioOutput::default();
    port.write(0x14, &initial.to_le_bytes()).unwrap();
    port.write(0x18, &request.to_le_bytes()).unwrap();
    let mut result = [0; 2];
    port.read(0x14, &mut result).unwrap();

    let set = request & (1 << pin) != 0;
    let reset = request & (1 << (pin + 16)) != 0;
    let expected = match (set, reset) {
        (false, false) => initial & (1 << pin) != 0,
        (false, true) => false,
        (true, _) => true,
    };
    assert_eq!(u16::from_le_bytes(result) & (1 << pin) != 0, expected);

    let mut bsrr = [0xff; 4];
    port.read(0x18, &mut bsrr).unwrap();
    assert_eq!(bsrr, [0; 4]);
}
