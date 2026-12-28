//! DMA1/2 stream transactions, RM0468 Rev 3 §§15.3–5 and Tables 98, 108 and 118.

use plimsoll::stm32h723::RegisterError::{Configuration, State};
use plimsoll::stm32h723::soc::{DmaController, DmaMemory};

const CR: u32 = 0x4002_0010;
const ISR: u32 = 0x4002_0000;
const MUX: u32 = 0x4002_0800;
const RAM: u32 = 0x2400_0000;
const SPI1_RX: u32 = 0x4001_3030;

#[derive(Debug)]
struct Memory {
    bytes: [u8; 64],
    reads: Vec<(u32, usize)>,
    writes: Vec<(u32, usize)>,
    bad_read: Option<u32>,
    bad_write: Option<u32>,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            bytes: [0xaa; 64],
            reads: Vec::new(),
            writes: Vec::new(),
            bad_read: None,
            bad_write: None,
        }
    }
}

impl DmaMemory for Memory {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> bool {
        self.reads.push((addr, dst.len()));
        let start = (addr - RAM) as usize;
        if self.bad_read == Some(addr) {
            dst.fill(0xee);
            return false;
        }
        dst.copy_from_slice(&self.bytes[start..start + dst.len()]);
        true
    }

    fn write(&mut self, addr: u32, src: &[u8]) -> bool {
        self.writes.push((addr, src.len()));
        if self.bad_write == Some(addr) {
            return false;
        }
        let start = (addr - RAM) as usize;
        self.bytes[start..start + src.len()].copy_from_slice(src);
        true
    }
}

fn setup(dma: &mut DmaController, cr: u32, count: u32, par: u32, target: u32) {
    dma.write32(cr + 4, count).unwrap();
    dma.write32(cr + 8, par).unwrap();
    dma.write32(cr + 12, target).unwrap();
}

#[test]
fn word_grants_use_four_byte_callbacks_and_reject_unaligned_access() {
    let mut dma = DmaController::default();
    let mut mem = Memory::default();
    let word_increment = (2 << 13) | (2 << 11) | (1 << 10) | (1 << 9);
    setup(&mut dma, CR, 2, SPI1_RX, RAM);
    dma.write32(MUX, 37).unwrap();
    for invalid in [3 << 11, 3 << 13, 3 << 6] {
        assert_eq!(dma.write32(CR, invalid | 1), Err(Configuration));
        assert_eq!(dma.read32(CR), Ok(0));
        assert_eq!(dma.read32(CR + 4), Ok(2));
        assert_eq!(dma.read32(ISR), Ok(0));
    }
    dma.write32(CR, word_increment | 1).unwrap();
    assert_eq!(
        dma.receive_beat(37, SPI1_RX + 2, &[1, 2, 3, 4], &mut mem),
        Err(Configuration)
    );
    assert_eq!(dma.read32(CR + 4), Ok(2));
    assert!(
        dma.receive_beat(37, SPI1_RX, &[1, 2, 3, 4], &mut mem)
            .unwrap()
    );
    assert_eq!(
        dma.receive_beat(37, SPI1_RX, &[5, 6, 7, 8], &mut mem),
        Err(Configuration)
    );
    assert!(
        dma.receive_beat(37, SPI1_RX + 4, &[5, 6, 7, 8], &mut mem)
            .unwrap()
    );
    assert_eq!(mem.writes, [(RAM, 4), (RAM + 4, 4)]);
    assert_eq!(&mem.bytes[..8], &[1, 2, 3, 4, 5, 6, 7, 8]);

    let tx = 0x4001_3020;
    setup(&mut dma, CR + 24, 2, tx, RAM);
    dma.write32(MUX + 4, 38).unwrap();
    dma.write32(CR + 24, word_increment | 0x41).unwrap();
    let mut dst = [0; 4];
    assert!(dma.transmit_beat(38, tx, &mut dst, &mut mem).unwrap());
    assert_eq!(dst, [1, 2, 3, 4]);
    assert!(dma.transmit_beat(38, tx + 4, &mut dst, &mut mem).unwrap());
    assert_eq!(dst, [5, 6, 7, 8]);
    assert_eq!(mem.reads, [(RAM, 4), (RAM + 4, 4)]);

    setup(&mut dma, CR + 48, 1, SPI1_RX, RAM + 2);
    dma.write32(MUX + 8, 37).unwrap();
    dma.write32(CR + 48, word_increment | 1).unwrap();
    assert!(dma.receive_beat(37, SPI1_RX, &[0; 4], &mut mem).unwrap());
    assert_eq!(dma.read32(ISR).unwrap() & (8 << 16), 8 << 16);
    assert_eq!(dma.read32(CR + 52), Ok(1));
    assert_eq!(dma.read32(CR + 48).unwrap() & 1, 0);
    assert_eq!(mem.writes.len(), 2);
}

#[test]
fn double_buffering_protects_the_current_target_and_reloads_on_both_controllers() {
    for (cr, isr, mux) in [(CR, ISR, MUX), (CR + 0x400, ISR + 0x400, MUX + 32)] {
        let mut dma = DmaController::default();
        let mut mem = Memory::default();
        let (dbm, ct) = (1 << 18, 1 << 19);
        setup(&mut dma, cr, 2, SPI1_RX, RAM);
        dma.write32(cr + 16, RAM + 8).unwrap();
        dma.write32(cr, ct).unwrap();
        assert_eq!(dma.read32(cr), Ok(ct));
        dma.write32(mux, 37).unwrap();
        dma.write32(cr, dbm | ct | 0x411).unwrap();
        assert_eq!(dma.write32(cr + 16, RAM + 24), Err(State));
        dma.write32(cr + 12, RAM + 16).unwrap();
        // A live CR write cannot move the working target.
        dma.write32(cr, dbm | 0x411).unwrap();
        assert_eq!(dma.read32(cr).unwrap() & ct, ct);
        for byte in [1, 2] {
            assert!(dma.receive_beat(37, SPI1_RX, &[byte], &mut mem).unwrap());
        }
        assert_eq!(dma.read32(cr).unwrap() & (ct | 1), 1);
        assert_eq!(dma.read32(cr + 4), Ok(2));
        assert_eq!(dma.read32(isr), Ok(0x30));
        assert_eq!(
            dma.pending_irqs().next(),
            Some(if cr == CR { 11 } else { 56 })
        );
        assert_eq!(dma.write32(cr + 12, RAM + 24), Err(State));
        dma.write32(cr + 16, RAM + 24).unwrap();
        dma.write32(isr + 8, 0x30).unwrap();
        for byte in [3, 4, 5, 6] {
            assert!(dma.receive_beat(37, SPI1_RX, &[byte], &mut mem).unwrap());
        }
        assert_eq!(&mem.bytes[8..10], &[1, 2]);
        assert_eq!(&mem.bytes[16..18], &[3, 4]);
        assert_eq!(&mem.bytes[24..26], &[5, 6]);
        assert_eq!(dma.read32(cr).unwrap() & (ct | 1), 1);
        assert_eq!(dma.read32(cr + 16), Ok(RAM + 24));
    }
}

#[test]
fn memory_to_memory_arbitrates_grants_and_faults_leave_the_failing_destination_intact() {
    let mut dma = DmaController::default();
    let mut mem = Memory::default();
    mem.bytes[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    setup(&mut dma, CR, 2, RAM, RAM + 16);
    setup(&mut dma, CR + 0x400, 2, RAM, RAM + 32);
    let move_words = 0x5681;
    for mode in [1 << 8, 1 << 18] {
        assert_eq!(dma.write32(CR, move_words | mode), Err(Configuration));
        assert_eq!(dma.read32(CR), Ok(0));
    }
    dma.write32(CR, move_words).unwrap();
    dma.write32(CR + 0x400, move_words | (3 << 16)).unwrap();
    assert_eq!(dma.read32(CR + 0x414), Ok(0x25));
    assert!(dma.pump_m2m(&mut mem));
    assert_eq!(dma.read32(CR + 4), Ok(2));
    assert_eq!(dma.read32(CR + 0x404), Ok(1));
    assert!(dma.pump_m2m(&mut mem));
    assert_eq!(&mem.bytes[32..40], &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(&mem.bytes[16..24], &[0xaa; 8]);

    assert!(dma.pump_m2m(&mut mem));
    mem.bad_read = Some(RAM + 4);
    assert!(dma.pump_m2m(&mut mem));
    assert_eq!(&mem.bytes[16..24], &[0xaa; 8]);
    assert_eq!(dma.read32(CR + 4), Ok(1));
    assert_eq!(dma.read32(ISR).unwrap() & 0x28, 8);
    assert_eq!(dma.read32(CR).unwrap() & 1, 0);
    assert!(!dma.pump_m2m(&mut mem));
}

#[test]
fn memory_to_memory_bursts_pack_source_bytes_and_leave_a_failed_write_unchanged() {
    let mut dma = DmaController::default();
    let mut mem = Memory::default();
    mem.bytes[..5].copy_from_slice(&[1, 2, 3, 4, 5]);
    setup(&mut dma, CR, 5, RAM, RAM + 16);
    dma.write32(CR + 20, 4).unwrap();
    dma.write32(CR, (1 << 21) | 0x4681).unwrap();

    assert!(dma.pump_m2m(&mut mem));
    assert_eq!(dma.read32(CR + 4), Ok(1));
    assert_eq!(
        mem.reads,
        [(RAM, 1), (RAM + 1, 1), (RAM + 2, 1), (RAM + 3, 1)]
    );
    assert_eq!(mem.writes, [(RAM + 16, 4)]);
    assert_eq!(&mem.bytes[16..24], &[1, 2, 3, 4, 0xaa, 0xaa, 0xaa, 0xaa]);

    mem.bad_write = Some(RAM + 20);
    assert!(dma.pump_m2m(&mut mem));
    assert_eq!(mem.reads.last(), Some(&(RAM + 4, 1)));
    assert_eq!(mem.writes.last(), Some(&(RAM + 20, 4)));
    assert_eq!(&mem.bytes[16..24], &[1, 2, 3, 4, 0xaa, 0xaa, 0xaa, 0xaa]);
    assert_eq!(dma.read32(ISR), Ok(0x18));
    assert_eq!(dma.read32(CR + 4), Ok(1));
    assert!(!dma.pump_m2m(&mut mem));
}

#[test]
fn a_failed_fifo_refill_leaves_the_peripheral_data_unchanged() {
    let mut dma = DmaController::default();
    let mut mem = Memory::default();
    let tx = 0x4001_3020;
    setup(&mut dma, CR, 2, tx, RAM);
    dma.write32(MUX, 38).unwrap();
    dma.write32(CR + 20, 5).unwrap();
    dma.write32(CR, 0x1441).unwrap();
    mem.bad_read = Some(RAM + 6);
    let mut data = [7; 4];

    assert!(!dma.transmit_beat(38, tx, &mut data, &mut mem).unwrap());
    assert_eq!(data, [7; 4]);
    assert_eq!(mem.reads.len(), 7);
    assert_eq!(dma.read32(CR + 4), Ok(2));
    assert_eq!(dma.read32(CR + 20), Ok(0x25));
    assert_eq!(dma.read32(ISR), Ok(8));
}

#[test]
fn fifo_packs_bytes_and_halfwords_and_reports_the_queued_byte_ranges() {
    let mut dma = DmaController::default();
    let mut mem = Memory::default();
    setup(&mut dma, CR, 17, SPI1_RX, RAM);
    dma.write32(MUX, 37).unwrap();
    dma.write32(CR + 20, 0x3f).unwrap();
    assert_eq!(dma.read32(CR + 20), Ok(0x27));
    dma.write32(CR, 0x4401).unwrap();
    for byte in 1..=17 {
        assert!(dma.receive_beat(37, SPI1_RX, &[byte], &mut mem).unwrap());
        let fs = match byte {
            1..=3 => 0,
            4..=7 => 1,
            8..=11 => 2,
            12..=15 => 3,
            _ => 4,
        };
        assert_eq!(dma.read32(CR + 20), Ok(7 | (fs << 3)), "after byte {byte}");
        assert_eq!(
            mem.writes.len(),
            if byte < 16 { 0 } else { usize::from(byte) - 12 }
        );
    }
    assert_eq!(
        &mem.bytes[..20],
        &[
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 0, 0, 0
        ]
    );
    assert!(mem.writes.iter().all(|(_, width)| *width == 4));
    assert_eq!(dma.read32(ISR), Ok(0x30));

    dma.write32(ISR + 8, 0x30).unwrap();
    setup(&mut dma, CR, 3, SPI1_RX, RAM + 24);
    dma.write32(CR + 20, 4).unwrap();
    dma.write32(CR, 0x4c01).unwrap();
    for data in [[1, 2], [3, 4], [5, 6]] {
        assert!(dma.receive_beat(37, SPI1_RX, &data, &mut mem).unwrap());
    }
    assert_eq!(&mem.bytes[24..32], &[1, 2, 3, 4, 5, 6, 0, 0]);
}

#[test]
fn fifo_unpacks_in_both_directions_and_flushes_a_software_stop() {
    let mut dma = DmaController::default();
    let mut mem = Memory::default();
    setup(&mut dma, CR, 2, SPI1_RX, RAM);
    dma.write32(MUX, 37).unwrap();
    dma.write32(CR + 20, 5).unwrap();
    dma.write32(CR, 0x1401).unwrap();
    assert!(
        dma.receive_beat(37, SPI1_RX, &[1, 2, 3, 4], &mut mem)
            .unwrap()
    );
    assert_eq!(dma.read32(CR + 20), Ok(0x0d));
    dma.write32(CR, 0).unwrap();
    assert_eq!(dma.read32(CR).unwrap() & 1, 1);
    assert_eq!(dma.read32(ISR), Ok(0));
    assert!(
        !dma.receive_beat(37, SPI1_RX, &[5, 6, 7, 8], &mut mem)
            .unwrap()
    );
    assert!(dma.pump_flush(&mut mem));
    assert_eq!(dma.read32(CR).unwrap() & 1, 0);
    assert!(!dma.pump_flush(&mut mem));
    assert_eq!(dma.read32(CR + 4), Ok(1));
    assert_eq!(dma.read32(CR + 20), Ok(0x25));
    assert_eq!(dma.read32(ISR).unwrap() & 0x20, 0x20);
    assert_eq!(
        mem.writes,
        [(RAM, 1), (RAM + 1, 1), (RAM + 2, 1), (RAM + 3, 1)]
    );

    dma.write32(ISR + 8, 0x30).unwrap();
    setup(&mut dma, CR, 2, SPI1_RX, RAM + 8);
    dma.write32(CR, 0x4401).unwrap();
    assert!(dma.receive_beat(37, SPI1_RX, &[9], &mut mem).unwrap());
    dma.write32(CR, 0).unwrap();
    assert!(dma.pump_flush(&mut mem));
    assert_eq!(&mem.bytes[8..12], &[9, 0, 0, 0]);
    assert_eq!(mem.writes.last(), Some(&(RAM + 8, 4)));

    let mut dma = DmaController::default();
    let tx = 0x4001_3020;
    setup(&mut dma, CR, 3, tx, RAM);
    dma.write32(MUX, 38).unwrap();
    dma.write32(CR + 20, 5).unwrap();
    dma.write32(CR, 0x4441).unwrap();
    let mut byte = [0];
    for expected in [1, 2, 3] {
        assert!(dma.transmit_beat(38, tx, &mut byte, &mut mem).unwrap());
        assert_eq!(byte, [expected]);
    }
    assert_eq!(mem.reads, [(RAM, 4)]);
    assert_eq!(dma.read32(CR + 20), Ok(0x25));
}

#[test]
fn fifo_threshold_accepts_only_whole_memory_bursts_and_fifo_errors_raise_the_stream_irq() {
    for (msize, allowed) in [
        (0, [0b1111, 0b1010, 0b1000]),
        (1, [0b1010, 0b1000, 0]),
        (2, [0b1000, 0, 0]),
    ] {
        for (burst, thresholds) in (1..=3).zip(allowed) {
            for fth in 0..=3 {
                let mut dma = DmaController::default();
                setup(&mut dma, CR, 4, SPI1_RX, RAM);
                dma.write32(CR + 20, 4 | fth).unwrap();
                let cr = (burst << 23) | (msize << 13) | 1;
                let ok = thresholds & (1 << fth) != 0;
                assert_eq!(
                    dma.write32(CR, cr),
                    if ok { Ok(()) } else { Err(Configuration) }
                );
                assert_eq!(dma.read32(CR), Ok(if ok { cr } else { 0 }));
                assert_eq!(dma.read32(ISR), Ok(0));
            }
        }
    }
    let mut dma = DmaController::default();
    setup(&mut dma, CR, 4, SPI1_RX, RAM);
    dma.write32(MUX, 37).unwrap();
    for cr in [0x4001, 0x20_0001, 0x80_0001] {
        assert_eq!(dma.write32(CR, cr), Err(Configuration));
    }
    dma.write32(CR + 20, 4).unwrap();
    dma.write32(CR, 1).unwrap();
    assert!(dma.signal_fifo_error(37));
    assert_eq!(dma.read32(ISR), Ok(1));
    assert_eq!(dma.pending_irqs().next(), None);
    dma.write32(CR + 20, 0x83).unwrap();
    assert_eq!(dma.read32(CR + 20), Ok(0xa4));
    assert_eq!(dma.pending_irqs().next(), Some(11));
    dma.write32(ISR + 8, 1).unwrap();
    assert_eq!(dma.pending_irqs().next(), None);
}

#[test]
fn spi_and_adc_request_ids_route_peripheral_beats_on_both_dma_banks() {
    for (cr, mux, rx, tx, base) in [
        (CR, MUX, 37, 38, 0x4001_3000),
        (CR + 24, MUX + 4, 39, 40, 0x4000_3800),
        (CR + 0x400, MUX + 32, 61, 62, 0x4000_3c00),
    ] {
        let mut dma = DmaController::default();
        let mut mem = Memory::default();
        setup(&mut dma, cr, 1, base + 0x30, RAM);
        setup(&mut dma, cr + 24, 1, base + 0x20, RAM);
        dma.write32(mux, rx).unwrap();
        dma.write32(mux + 4, tx).unwrap();
        dma.write32(cr, 0x5001).unwrap();
        dma.write32(cr + 24, 0x5041).unwrap();
        assert!(
            !dma.receive_beat(9, base + 0x30, &[1, 2, 3, 4], &mut mem)
                .unwrap()
        );
        assert!(
            dma.receive_beat(rx as u8, base + 0x30, &[1, 2, 3, 4], &mut mem)
                .unwrap()
        );
        let mut dst = [0; 4];
        assert!(
            dma.transmit_beat(tx as u8, base + 0x20, &mut dst, &mut mem)
                .unwrap()
        );
        assert_eq!(dst, [1, 2, 3, 4]);
        assert!(
            !dma.transmit_beat(tx as u8, base + 0x20, &mut dst, &mut mem)
                .unwrap()
        );
    }
    let mut dma = DmaController::default();
    let mut mem = Memory::default();
    let adc1_dr = 0x4002_2040;
    setup(&mut dma, CR, 1, adc1_dr, RAM);
    dma.write32(MUX, 9).unwrap();
    dma.write32(CR, 0x2801).unwrap();
    assert!(
        dma.receive_beat(9, adc1_dr, &[0x34, 0x12], &mut mem)
            .unwrap()
    );
    assert_eq!(dma.read32(ISR).unwrap() & 0x30, 0x30); // NDTR=1 raises both HTIF and TCIF
    assert_eq!(mem.writes, [(RAM, 2)]);
    assert_eq!(&mem.bytes[..2], &[0x34, 0x12]);
}
