#[unsafe(no_mangle)]
pub extern "C" fn latch(old: u32, word: u32) -> u32 {
    ((old & !(word >> 16)) | word) & 0xffff
}
