//! PM0253 Rev 6 §§2.4.4–7 and 4.3–4, RM0468 Rev 3 Tables 7 and 140.
use plimsoll::stm32h723::{Exception, Interrupts, RegisterError};

const TICK: Exception = Exception::SysTick;
const DMA: Exception = Exception::External(11);

fn write(device: &mut Interrupts, addr: u32, value: u32) {
    device.write(addr, &value.to_le_bytes()).unwrap();
}

fn read(device: &mut Interrupts, addr: u32) -> u32 {
    let mut bytes = [0; 4];
    device.read(addr, &mut bytes).unwrap();
    u32::from_le_bytes(bytes)
}

fn start() -> Interrupts {
    let mut device = Interrupts::default();
    for (addr, value) in [
        (0xe000_ed08, 0x0800_0400), // VTOR
        (0xe000_ed20, 0x80f0_0000), // SysTick priority 8, PendSV 15
        (0xe000_e014, 3),
        (0xe000_e018, 0),
        (0xe000_e010, 7),
        (0xe000_e100, 1 << 11), // DMA1 stream 0 priority 0
        (0x4002_0800, 45),
        (0x4002_0018, 0x4000_4824),
        (0x4002_001c, 0x3000_0000),
        (0x4002_0014, 4),
        (0x4002_0010, 0x0010_041d),
    ] {
        write(&mut device, addr, value);
    }
    device
}

#[test]
fn the_relocated_vector_is_read_only_after_selection_and_pending_survives_a_failed_entry() {
    let mut d = Interrupts::default();
    assert_eq!(read(&mut d, 0xe000_ed08), 0);
    write(&mut d, 0xe000_ed04, 1 << 28);
    assert_eq!(d.select(false), Some((Exception::PendSv, 0x38)));
    for addr in [0x0800_0000u32, 0xffff_fc00] {
        write(&mut d, 0xe000_ed08, addr);
        assert_eq!(
            d.write(0xe000_ed08, &(addr | 0x200).to_le_bytes()),
            Err(RegisterError::Configuration)
        );
        assert_eq!(d.write(0xe000_ed08, &[1]), Err(RegisterError::Access));
        assert_eq!(read(&mut d, 0xe000_ed08), addr);
        assert_eq!(d.select(false), Some((Exception::PendSv, addr + 0x38)));
        assert_eq!(d.accept(Exception::PendSv, true), Err(RegisterError::State));
        assert_eq!(d.active(), None);
    }
}

#[test]
fn timer_requests_coalesce_but_a_second_wrap_during_service_survives_return() {
    let mut d = start();
    d.advance(3, 0).unwrap();
    assert_eq!(d.select(false), None);
    d.advance(9, 0).unwrap();
    assert_eq!(d.select(true), None);
    assert_eq!(read(&mut d, 0xe000_e010), 0x10007);
    assert_eq!(read(&mut d, 0xe000_e010), 7);
    assert_eq!(d.select(false), Some((TICK, 0x0800_043c)));
    d.accept(TICK, false).unwrap();
    d.advance(4, 0).unwrap();
    assert_eq!(d.select(false), None);
    d.complete(TICK).unwrap();
    d.accept(TICK, false).unwrap();
    d.complete(TICK).unwrap();
    assert_eq!(d.select(false), None);
    assert_eq!(read(&mut d, 0xe000_e010), 0x10007);
}

#[test]
fn half_transfer_preempts_systick_and_a_held_level_repends_until_cleared() {
    let mut d = start();
    d.advance(4, 0).unwrap();
    d.accept(TICK, false).unwrap();
    write(&mut d, 0xe000_ed04, 1 << 28);
    let mut written = Vec::new();
    for byte in [0xaa, 0x55] {
        assert_eq!(d.select(false), None);
        assert!(
            d.usart3_rx(byte, |addr, v| {
                written.push((addr, v));
                true
            })
            .unwrap()
        );
    }
    assert_eq!(written, [(0x3000_0000, 0xaa), (0x3000_0001, 0x55)]);
    assert_eq!(d.select(false), Some((DMA, 0x0800_046c)));
    d.accept(DMA, false).unwrap();
    assert_eq!(d.complete(TICK), Err(RegisterError::State));
    assert_eq!(read(&mut d, 0xe000_ed04) & 0x1ff, 27);
    d.complete(DMA).unwrap();
    assert_eq!(d.active(), Some(TICK));
    d.accept(DMA, false).unwrap();
    write(&mut d, 0x4002_0008, 0x10);
    d.complete(DMA).unwrap();
    assert_eq!(d.select(false), None);
    d.complete(TICK).unwrap();
    assert_eq!(d.select(false), Some((Exception::PendSv, 0x0800_0438)));
}

#[test]
fn a_failed_dma_write_pends_even_while_masked_and_clearing_its_flag_does_not_clear_nvic() {
    let mut d = start();
    assert!(d.usart3_rx(42, |_, _| false).unwrap());
    assert_eq!(d.select(true), None);
    assert_eq!(read(&mut d, 0x4002_0000), 8);
    write(&mut d, 0x4002_0008, 8);
    assert_eq!(read(&mut d, 0x4002_0000), 0);
    assert_eq!(d.select(false), Some((DMA, 0x0800_046c)));
    d.accept(DMA, false).unwrap();
    d.complete(DMA).unwrap();
    assert_eq!(d.select(false), None);
}
