ENTRY(probe)
SECTIONS {
    .text 0x08000000 : {
        LONG(0x20008000)
        LONG(probe | 1)
        /* RM0468 Rev 3 Table 140 */
        . = 0x08000000 + 35 * 4;
        LONG(FDCAN1_IT0 | 1)
        . = 0x08000000 + 37 * 4;
        LONG(FDCAN1_IT1 | 1)
        /* Simulation metadata after the last vector. */
        . = 0x080003f4;
        LONG(LOADADDR(.data))
        LONG(SIZEOF(.data))
        LONG(SIZEOF(.bss))
        *(.text .text.*)
        *(.rodata .rodata.*)
    }
    .data 0x20000000 : AT(LOADADDR(.text) + SIZEOF(.text)) { *(.data .data.*) }
    .bss (NOLOAD) : { *(.bss .bss.* COMMON) }
    ASSERT(. <= 0x20003f00, "leave 16 KiB for stack")
    /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
}
