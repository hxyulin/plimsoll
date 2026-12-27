use keel_thumb_interp::Cpu;
use plimsoll::stm32h723::GpioOutput;

const FLASH: u32 = 0x0800_0000;
const RAM: u32 = 0x2000_0000;
const WORDS: [u32; 6] = [
    0,
    0xffff,
    0xffff_0000,
    0x5555_aaaa,
    0x8001_8001,
    0xfeed_cafe,
];

fn check(name: &str, code: &[u8]) {
    // LDR r0,[pc,#8]; LDR r1,[pc,#12]; BL +12; BKPT #42; NOP.
    // Two literal arguments at offsets 12 and 16 precede the function at offset 20.
    let mut image = vec![2, 0x48, 3, 0x49, 0, 0xf0, 6, 0xf8, 42, 0xbe, 0, 0xbf];
    image.resize(20, 0);
    image.extend_from_slice(code);
    for word in WORDS {
        image[16..20].copy_from_slice(&word.to_le_bytes());
        for initial in 0..=u16::MAX {
            let mut port = GpioOutput::default();
            port.write(0x14, &initial.to_le_bytes()).unwrap();
            port.write(0x18, &word.to_le_bytes()).unwrap();
            let mut expected = [0; 4];
            port.read(0x14, &mut expected).unwrap();

            image[12..16].copy_from_slice(&u32::from(initial).to_le_bytes());
            let mut cpu = Cpu::new(FLASH | 1).unwrap();
            let mut stack = [0; 1024];
            let sp = RAM + stack.len() as u32;
            cpu.set_sp(sp).unwrap();
            let stop = cpu
                .run_with_ram(FLASH, &image, RAM, &mut stack, 512)
                .unwrap();
            assert_eq!(stop.imm, 42);
            assert_eq!(cpu.pc(), FLASH + 8);
            assert_eq!(cpu.registers()[13], sp);
            assert_eq!(
                cpu.registers()[0],
                u32::from_le_bytes(expected),
                "{name} initial={initial:#06x} word={word:#010x}"
            );
        }
    }
    eprintln!(
        "{name} passed {} cases with {} bytes of code",
        65536 * WORDS.len(),
        code.len()
    );
}

#[test]
fn both_compilers_preserve_the_latch_transition() {
    check("rustc", include_bytes!("rustc.bin"));
    check("Flux + Keel", include_bytes!("flux.bin"));
}
