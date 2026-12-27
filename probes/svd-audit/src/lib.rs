#![forbid(unsafe_code)]
#![cfg(test)]

use plimsoll::stm32h723::*;
use stm32_metapac::metadata::{METADATA, Peripheral};

fn peripheral(name: &str) -> &'static Peripheral {
    METADATA
        .peripherals
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

fn base(name: &str) -> u32 {
    if name == "FDCANCCU" {
        return 0x4000_a800;
    }
    peripheral(name).address.try_into().unwrap()
}

mod clocks;
mod dma;
mod interrupts;
mod registers;

const SERIAL: [&str; 8] = [
    "USART1", "USART2", "USART3", "UART5", "UART7", "UART8", "UART9", "USART10",
];
