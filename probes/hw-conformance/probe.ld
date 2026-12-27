ENTRY(reset)
SECTIONS {
    .text 0x08000000 : {
        LONG(0x20008000)
        LONG(reset | 1)
        LONG(fault | 1)
        LONG(fault | 1)
        /* No configurable exception is enabled. */
        . = 0x08000400;
        *(.text .text.*)
        *(.rodata .rodata.*)
    }
    /* 0x20000000..0x20000800 is the transcript. The stack grows down from 0x20008000. */
    .data 0x20000800 : { *(.data .data.*) }
    .bss (NOLOAD) : { *(.bss .bss.* COMMON) }
    ASSERT(SIZEOF(.data) + SIZEOF(.bss) == 0, "reset has no RAM initialization")
    /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
}
