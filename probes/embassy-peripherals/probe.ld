ENTRY(probe)
SECTIONS {
    .text 0x08000000 : {
        LONG(0x20008000)
        LONG(probe | 1)
        /* RM0468 Rev 3 Table 140 */
        . = 0x08000000 + 22 * 4;
        LONG(EXTI0 | 1)
        . = 0x08000000 + 93 * 4;
        LONG(OTG_HS | 1)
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
