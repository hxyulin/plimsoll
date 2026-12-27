//! STM32CubeH7 and Rust startup. RM0468 Rev 3 Table 7, §§8.5.10, 8.7.30, 8.7.42 and 11.4.
//! DS13313 Rev 5 Tables 7–8 identify PD3 and PD12 on the LQFP100 and PD12 AF2.
use keel_thumb_interp::{Bus, Fault};
use plimsoll::stm32h723::{GpioDrive, Gpiod};
use plimsoll_gpio_probe::run;
use std::fs;

#[derive(Debug, Eq, PartialEq)]
enum Event {
    EnableReadback,
    DummyRead,
    Latch(u32),
    Reset,
    ReleasedReset,
}

#[derive(Default)]
struct Startup {
    port: Gpiod,
    events: Vec<Event>,
}

impl Startup {
    fn word(&self, addr: u32) -> u32 {
        let mut bytes = [0; 4];
        self.port.read(addr, &mut bytes).unwrap();
        u32::from_le_bytes(bytes)
    }
}

impl Bus for Startup {
    fn read(&mut self, addr: u32, data: &mut [u8]) -> Result<(), Fault> {
        if addr == 0x5802_0c00 && self.events.last() == Some(&Event::EnableReadback) {
            // RM0468 §8.5.10 step d. Supply two AHB4 periods during the dummy
            // peripheral read. The RCC readback alone advances no simulated time.
            self.port.advance_ahb_clocks(2);
            self.events.push(Event::DummyRead);
        }
        self.port.read(addr, data).map_err(|_| Fault::Read(addr))?;
        if addr == 0x5802_44e0 && data == [8, 0, 0, 0] {
            self.events.push(Event::EnableReadback);
        }
        Ok(())
    }

    fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), Fault> {
        self.port
            .write(addr, data)
            .map_err(|_| Fault::Write(addr))?;
        match addr {
            0x5802_0c18 => {
                assert_eq!(self.port.drive(3), Ok(GpioDrive::Released));
                self.events.push(Event::Latch(self.word(0x5802_0c14)));
            }
            0x5802_4488 if self.word(addr) == 8 => self.events.push(Event::Reset),
            0x5802_4488 => {
                assert_eq!(self.word(0x5802_0c14), 0);
                self.events.push(Event::ReleasedReset);
            }
            _ => {}
        }
        assert!(
            matches!(
                self.port.drive(3),
                Ok(GpioDrive::Released | GpioDrive::High)
            ),
            "unexpected PD3 drive after {addr:#x}"
        );
        Ok(())
    }
}

#[test]
fn startup_resets_a_dirty_latch_preloads_pd3_and_selects_tim4_on_pd12() {
    let images = match std::env::var("PLIMSOLL_STARTUP").as_deref() {
        Ok("st") => ["probe-O0.bin", "probe-O2.bin"],
        Ok("rust") => ["flux.bin", "rustc.bin"],
        other => panic!("unknown startup probe {other:?}"),
    };
    for image in images {
        let flash = fs::read(image).unwrap();
        let mut board = Startup::default();
        run(&flash, &mut board, 4096).unwrap_or_else(|e| panic!("{image}: {e}"));
        assert_eq!(
            board.events,
            [
                Event::EnableReadback,
                Event::DummyRead,
                Event::Latch(0x8000),
                Event::Reset,
                Event::ReleasedReset,
                Event::Latch(8),
            ],
            "{image}"
        );
        // Check neighboring fields and untouched pins as well as both requested pins.
        assert_eq!(board.word(0x5802_44e0), 8);
        assert_eq!(board.word(0x5802_4488), 0);
        assert_eq!(board.word(0x5802_0c00), 0xfeff_ff7f); // PD12 alternate, PD3 output
        assert_eq!(board.word(0x5802_0c04), 0); // push-pull
        assert_eq!(board.word(0x5802_0c08), 0x0100_0080); // medium and high speed
        assert_eq!(board.word(0x5802_0c0c), 0x0200_0000); // PD12 pull-down
        assert_eq!(board.word(0x5802_0c14), 8); // PD3 set, PD15 cleared by reset
        assert_eq!(board.word(0x5802_0c20), 0);
        assert_eq!(board.word(0x5802_0c24), 0x0002_0000); // PD12 AF2
        assert_eq!(board.port.drive(3), Ok(GpioDrive::High));
        println!("{image} passed RCC enable, reset, PD3 preload and PD12 AF2 setup");
    }
}
