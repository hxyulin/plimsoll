//! RM0468 Rev 3 §§36.3.5–8, 36.3.10–11, 36.4 and 36.5, Tables 140 and 295–299.

use plimsoll::stm32h723::{RegisterError, extra::Dcmi};

#[test]
fn a_snapshot_crops_in_pixel_clocks_and_masks_raw_interrupts() {
    let mut camera = Dcmi::default();
    assert_eq!(Dcmi::IRQ, 78);
    for offset in [0, 4, 8, 12, 16, 24, 28, 32, 36] {
        assert_eq!(camera.read32(offset), Ok(0));
    }
    camera.write32(0x20, 0x0001_0002).unwrap();
    camera.write32(0x24, 0x0001_0003).unwrap();
    camera.write32(0, 0x4007).unwrap();
    let image: Vec<u8> = (0..32).collect();
    camera.feed_frame(8, 4, &image).unwrap();
    assert_eq!(camera.read32(0), Ok(0x4006));
    assert_eq!(camera.read32(4), Ok(7));
    assert_eq!(camera.read32(8), Ok(0x19));
    assert!(!camera.interrupt_pending());
    camera.write32(12, 9).unwrap();
    assert_eq!(camera.read32(16), Ok(9));
    assert!(camera.interrupt_pending());
    camera.write32(20, 9).unwrap();
    assert!(!camera.interrupt_pending());
    assert_eq!(camera.read32(8), Ok(16));
    assert_eq!(camera.feed_frame(8, 4, &image), Err(RegisterError::State));
    assert_eq!(camera.read32(0x28), Ok(0x0d0c_0b0a));
    assert_eq!(camera.read32(0x28), Ok(0x1514_1312));
    assert_eq!(camera.read32(4), Ok(3));
    assert_eq!(camera.read32(0x28), Err(RegisterError::State));
}

#[test]
fn continuous_capture_resumes_at_the_next_frame_after_fifo_overrun() {
    let mut camera = Dcmi::default();
    camera.write32(0, 0x4001).unwrap();
    camera.write32(12, 2).unwrap();
    camera.feed_frame(8, 4, &[1; 32]).unwrap();
    assert_eq!(camera.read32(8), Ok(25));
    camera.write32(20, 31).unwrap();
    camera.feed_frame(4, 1, &[2; 4]).unwrap();
    assert_eq!(camera.read32(8), Ok(26));
    assert_eq!(camera.read32(4), Ok(3));
    assert!(camera.interrupt_pending());
    camera.feed_frame(4, 1, &[3; 4]).unwrap();
    assert_eq!(camera.read32(0x28), Ok(0x0303_0303));
    assert_eq!(camera.read32(0), Ok(0x4001));
}

#[test]
fn extended_pixels_use_zero_extended_little_endian_halfwords() {
    for (mode, expected) in [
        (0x400, 0x03ff_0234),
        (0x800, 0x0fff_0234),
        (0xc00, 0x3fff_1234),
    ] {
        let mut camera = Dcmi::default();
        camera.write32(0, 0x4001 | mode).unwrap();
        camera.feed_frame(2, 1, &[0x34, 0x12, 0xff, 0xff]).unwrap();
        assert_eq!(camera.read32(0x28), Ok(expected));
    }
}

#[test]
fn sync_levels_follow_polarity_and_empty_crops_still_complete() {
    let mut camera = Dcmi::default();
    camera.write32(0x20, 99).unwrap();
    camera.write32(0x24, 3).unwrap();
    camera.write32(0, 0x4065).unwrap();
    camera.set_sync_levels(true, true);
    assert_eq!(camera.read32(4), Ok(1));
    assert_eq!(camera.read32(8), Ok(16));
    camera.set_sync_levels(false, false);
    assert_eq!(camera.read32(4), Ok(2));
    assert_eq!(camera.read32(8), Ok(24));
    camera.feed_frame(4, 1, &[1; 4]).unwrap();
    assert_eq!(camera.read32(8), Ok(25));
    assert_eq!(camera.read32(4), Ok(3));
}

#[test]
fn malformed_frames_and_unsupported_configuration_leave_the_fifo_intact() {
    let mut camera = Dcmi::default();
    camera.write32(0x18, 0x1234_5678).unwrap();
    camera.write32(0x1c, u32::MAX).unwrap();
    camera.write32(0, 0x4001).unwrap();
    camera.feed_frame(4, 1, &[1; 4]).unwrap();
    let before = camera.clone();
    assert_eq!(
        camera.feed_frame(4, 2, &[1; 4]),
        Err(RegisterError::Configuration)
    );
    assert_eq!(
        camera.feed_frame(3, 1, &[1; 3]),
        Err(RegisterError::Configuration)
    );
    assert_eq!(camera.write32(0, 0x4011), Err(RegisterError::Configuration));
    assert_eq!(camera.write32(0x20, 1), Err(RegisterError::State));
    assert_eq!(camera.read32(0x14), Err(RegisterError::Access));
    assert_eq!(camera, before);
}
