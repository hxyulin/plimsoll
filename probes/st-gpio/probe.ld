ENTRY(probe)

SECTIONS {
    .text 0x08000000 : {
        *(.text.probe)
        *(.text .text.*)
        *(.rodata .rodata.*)
    }
    ASSERT((probe & ~1) == ADDR(.text), "the guest must start at probe")
}
