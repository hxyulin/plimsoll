// RM0468 Rev 3 Tables 118 and 121. Table 119 describes DMAMUX1 trigger inputs.
use super::*;

pub fn request(mux: &str, name: &str, signal: &str) -> u8 {
    peripheral(name)
        .dma_channels
        .iter()
        .find(|d| d.dmamux == Some(mux) && d.signal == signal)
        .unwrap_or_else(|| panic!("missing {mux} {name}.{signal}"))
        .request
        .unwrap()
        .try_into()
        .unwrap()
}

#[test]
fn each_serial_port_issues_its_rx_and_tx_requests() {
    for name in SERIAL {
        let mut bus = Stm32h723::default();
        clocks::enable(&mut bus, name);
        let addr = base(name);
        bus.write32(addr + 12, 64).unwrap();
        bus.write32(addr + 8, 0xc0).unwrap();
        bus.write32(addr, 0x2d).unwrap();
        bus.serial_input(addr, RxEvent::Byte(1)).unwrap();
        interrupts::pending(&mut bus, name);
        let rx = request("DMAMUX1", name, "RX");
        let tx = request("DMAMUX1", name, "TX");
        assert_eq!(
            bus.serial.dma_requests(addr),
            Ok([Some(rx), Some(tx)]),
            "{name}"
        );
    }
    // The separate interrupt replay only accepts these three direct requests.
    for (name, signal) in [("USART3", "RX"), ("USART3", "TX"), ("UART5", "RX")] {
        let id = request("DMAMUX1", name, signal);
        let mut dma = Dma1::default();
        dma.write(base("DMAMUX1"), &u32::from(id).to_le_bytes())
            .unwrap();
    }
}

struct Memory;

impl DmaMemory for Memory {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> bool {
        assert_eq!(addr, 0x2400_0000);
        dst.copy_from_slice(&42_u16.to_le_bytes());
        true
    }
    fn write(&mut self, _: u32, _: &[u8]) -> bool {
        panic!("expected a read")
    }
}

#[test]
fn both_tim3_requests_transfer_a_halfword_and_pend_each_stream_irq() {
    let tim = base("TIM3");
    for dma in ["DMA1", "DMA2"] {
        for stream in 0..8 {
            let channel = METADATA
                .dma_channels
                .iter()
                .find(|d| d.dma == dma && d.channel == stream && d.dmamux == Some("DMAMUX1"))
                .unwrap()
                .dmamux_channel
                .unwrap();
            for (signal, enable) in [("CH2", 1 << 10), ("UP", 1 << 8)] {
                let mut bus = Stm32h723::default();
                clocks::enable(&mut bus, dma);
                clocks::enable(&mut bus, "TIM3");
                let id = request("DMAMUX1", "TIM3", signal);
                bus.write32(base("DMAMUX1") + channel * 4, id.into())
                    .unwrap();
                let cr = base(dma) + 16 + 24 * stream;
                bus.write32(cr + 4, 1).unwrap();
                bus.write32(cr + 8, tim + 0x38).unwrap();
                bus.write32(cr + 12, 0x2400_0000).unwrap();
                bus.write32(cr, 0x2851).unwrap();
                bus.write32(tim + 0x2c, 63).unwrap();
                bus.write32(tim + 0x38, 1).unwrap();
                bus.write32(tim + 12, enable).unwrap();
                bus.write32(tim, 1).unwrap();
                assert_eq!(bus.pump_dma(&mut Memory), Ok(false));
                bus.advance_us(1);
                assert_eq!(bus.pump_dma(&mut Memory), Ok(true), "TIM3.{signal} ID {id}");
                assert_eq!(bus.read32(tim + 0x38), Ok(42));
                interrupts::pending(&mut bus, &format!("{dma}_STREAM{stream}"));
            }
        }
    }
}

#[test]
fn every_direct_bdma_request_reaches_the_documented_data_register() {
    for (name, signal, offset) in [
        ("LPUART1", "RX", 0x24),
        ("LPUART1", "TX", 0x28),
        ("SPI6", "RX", 0x30),
        ("SPI6", "TX", 0x20),
        ("I2C4", "RX", 0x24),
        ("I2C4", "TX", 0x28),
        ("ADC3", "ADC3", 0x40),
    ] {
        let id = request("DMAMUX2", name, signal);
        for ch in 0..8 {
            let mut dma = Bdma::default();
            let mut ram = [0; 0x4000];
            let cr = base("BDMA") + 8 + ch * 20;
            let tx = signal == "TX";
            dma.write32(base("DMAMUX2") + ch * 4, id.into()).unwrap();
            dma.write32(cr + 4, 1).unwrap();
            dma.write32(cr + 8, base(name) + offset).unwrap();
            dma.write32(cr + 12, 0x3800_0000).unwrap();
            dma.write32(cr, if tx { 19 } else { 3 }).unwrap();
            if tx {
                ram[0] = 42;
                assert_eq!(
                    dma.transmit(id, &ram),
                    Ok(Some(42)),
                    "{name}.{signal} ID {id}"
                );
            } else {
                assert_eq!(
                    dma.receive(id, 42, &mut ram),
                    Ok(true),
                    "{name}.{signal} ID {id}"
                );
                assert_eq!(ram[0], 42);
            }
            assert_eq!(dma.pending_irqs(), 1 << ch);
        }
    }
}
