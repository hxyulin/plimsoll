/* Host envelope for the relocation-free .text bytes that Keel assembled. */
.text
#ifdef __APPLE__
.globl _exercise
_exercise:
#else
.globl exercise
exercise:
#endif
.incbin "probe.bin"
#ifndef __APPLE__
.section .note.GNU-stack,"",@progbits
#endif
