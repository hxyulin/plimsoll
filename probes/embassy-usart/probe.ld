ENTRY(probe)
SECTIONS {
    .text 0x08000000 : {
        LONG(0x20008000)
        LONG(probe | 1)
        /* RM0468 Rev 3 Table 140 */
        . = 0x08000000 + 27 * 4;
        LONG(DEFINED(DMA1_STREAM0) ? (DMA1_STREAM0 | 1) : 0)
        LONG(DEFINED(DMA1_STREAM1) ? (DMA1_STREAM1 | 1) : 0)
        . = 0x08000000 + 32 * 4;
        LONG(DEFINED(DMA1_STREAM5) ? (DMA1_STREAM5 | 1) : 0)
        . = 0x08000000 + serial_vector * 4;
        LONG(serial_handler | 1)
        /* Simulation metadata after the last vector. */
        . = 0x080003fc;
        LONG(SIZEOF(.bss))
        *(.text .text.*)
        *(.rodata .rodata.*)
    }
    .data 0x20000000 : AT(LOADADDR(.text) + SIZEOF(.text)) { *(.data .data.*) }
    .bss 0x20000000 (NOLOAD) : { *(.bss .bss.* COMMON) }
    ASSERT(SIZEOF(.data) == 0, "guest would need initialized data copied from flash")
    ASSERT(. <= 0x20003f00, "leave 16 KiB for stack")
    /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
}
