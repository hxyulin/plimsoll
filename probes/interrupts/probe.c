#include "stm32h723xx.h"

// A DTCM observation word lets the harness supply external stimuli at reproducible boundaries.
#define EVENT (*(volatile uint32_t *)0x20000000u)
#define RX ((volatile uint8_t *)0x30000000u)

static void arm_receiver(void) {
    DMAMUX1_Channel0->CCR = 45u; // RM0468 Rev 3 Table 98, USART3_RX
    DMA1_Stream0->PAR = (uint32_t)&USART3->RDR;
    DMA1_Stream0->M0AR = (uint32_t)RX;
    DMA1_Stream0->NDTR = 4;
    // ES0491 Rev 9 §2.5.1 requires the alternate DMA channel protocol.
    DMA1_Stream0->CR = DMA_SxCR_TRBUFF | DMA_SxCR_MINC | DMA_SxCR_TEIE |
                       DMA_SxCR_HTIE | DMA_SxCR_TCIE | DMA_SxCR_EN;
}

void DMA1_Stream0_IRQHandler(void) {
    if (__get_IPSR() != 27 || !NVIC_GetActive(DMA1_Stream0_IRQn)) {
        __BKPT(70);
    }
    uint32_t status = DMA1->LISR;
    if (status == DMA_LISR_HTIF0 && DMA1_Stream0->NDTR == 2) {
        DMA1->LIFCR = DMA_LIFCR_CHTIF0;
        EVENT = 4;
    } else if (status == DMA_LISR_TCIF0 && DMA1_Stream0->NDTR == 0) {
        DMA1->LIFCR = DMA_LIFCR_CTCIF0;
        EVENT = 6;
    } else if (status == DMA_LISR_TEIF0 && !(DMA1_Stream0->CR & DMA_SxCR_EN)) {
        DMA1->LIFCR = DMA_LIFCR_CTEIF0;
        EVENT = 10;
    } else {
        __BKPT(71);
    }
    __DSB();
}

void SysTick_Handler(void) {
    if (__get_IPSR() != 15 || EVENT != 2) {
        __BKPT(72);
    }
    SysTick->CTRL = 0;
    SCB->ICSR = SCB_ICSR_PENDSVSET_Msk;
    for (unsigned attempt = 0; attempt < 2; attempt++) {
        EVENT = 3;
        while (EVENT == 3) {}
        if (EVENT != 4 || __get_IPSR() != 15) {
            __BKPT(73);
        }
        EVENT = 5;
        while (EVENT == 5) {}
        if (EVENT == 6) {
            if (RX[0] != 0x51 || RX[1] != 0xc0 || RX[2] != 0x73 || RX[3] != 0x84) {
                __BKPT(74);
            }
            EVENT = 7;
            return;
        }
        if (EVENT != 10 || attempt != 0) {
            __BKPT(75);
        }
        // Discard the partial frame. The peer supplies one fresh frame after rearming.
        arm_receiver();
    }
    __BKPT(76);
}

void PendSV_Handler(void) {
    if (__get_IPSR() != 14 || EVENT != 7 || DMA1->LISR != 0) {
        __BKPT(77);
    }
    EVENT = 8;
}

void probe(void) {
    __disable_irq();
    SCB->VTOR = 0x08000400u;
    __DSB();
    __ISB();
    if (SysTick_Config(4)) {
        __BKPT(78);
    }
    NVIC_SetPriority(SysTick_IRQn, 8);
    NVIC_SetPriority(PendSV_IRQn, 15);
    NVIC_SetPriority(DMA1_Stream0_IRQn, 2);
    NVIC_EnableIRQ(DMA1_Stream0_IRQn);
    arm_receiver();
    EVENT = 1;
    if (!(SysTick->CTRL & SysTick_CTRL_COUNTFLAG_Msk) ||
        !(SCB->ICSR & SCB_ICSR_PENDSTSET_Msk) || __get_IPSR() != 0) {
        __BKPT(79);
    }
    EVENT = 2;
    __enable_irq();
    __ISB();
    while (EVENT != 8) {}
    if (__get_IPSR() || (SCB->ICSR & SCB_ICSR_VECTPENDING_Msk)) {
        __BKPT(80);
    }
}
