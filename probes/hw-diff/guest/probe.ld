ENTRY(reset)
SECTIONS {
    .text 0x08000000 : {
        KEEP(*(.vector_table))
        . = 0x08000400;
        *(.text .text.*)
        *(.rodata .rodata.*)
    }
    .data 0x20018000 : { *(.data .data.*) }
    .bss (NOLOAD) : { *(.bss .bss.* COMMON) }
    ASSERT(SIZEOF(.data) + SIZEOF(.bss) == 0, "guest uses explicit DTCM layout with no .data/.bss")
    /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
}
