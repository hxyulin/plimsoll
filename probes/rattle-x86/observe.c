#include <inttypes.h>
#include <stdio.h>

/* RDI, RSI and RDX in the x86-64 System V calling convention. */
extern uint64_t exercise(uint64_t a, uint64_t b, uint64_t out[5]);

int main(void) {
    /* ADD, ADC and SBB define CF, PF, AF, ZF, SF and OF. */
    const uint64_t mask = 0x8d5;
    uint64_t a, b, cell;
    while (scanf("%" SCNu64 " %" SCNu64 " %" SCNu64, &a, &b, &cell) == 3) {
        uint64_t out[5] = {0, cell, 0, 0, 0};
        uint64_t rax = exercise(a, b, out);
        printf("%" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64
               " %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 "\n",
               a, b, cell, out[0], out[2] & mask, out[1], out[3] & mask, rax, out[4] & mask);
    }
    return !feof(stdin);
}
