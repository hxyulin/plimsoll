ENTRY(probe)

SECTIONS {
    .text 0x08000000 : {
        *(.text.probe)
        *(.text .text.*)
        *(.rodata .rodata.*)
    }
    .data : { *(.data .data.*) }
    .bss : { *(.bss .bss.*) }
    /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
    ASSERT((probe & ~1) == ADDR(.text), "the guest must start at probe")
    ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the guest has no RAM startup")
}
