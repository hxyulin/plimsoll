ENTRY(start)
SECTIONS {
    .text 0x08000000 : {
        LONG(0x20001000)
        LONG(start | 1)
        /* RM0468 Rev 3 Table 140. Relocate to the next 1 KiB boundary. */
        . = 0x400 + 14 * 4;
        LONG(PendSV_Handler | 1)
        LONG(SysTick_Handler | 1)
        . = 0x400 + 27 * 4;
        LONG(DMA1_Stream0_IRQHandler | 1)
        . = 0x800;
        *(.text .text.*)
        *(.rodata .rodata.*)
    }
    .data : { *(.data .data.*) }
    .bss : { *(.bss .bss.* COMMON) }
    ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "guest requires a C startup routine")
}
