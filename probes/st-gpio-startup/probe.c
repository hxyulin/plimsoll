#include "stm32h7xx_hal.h"

void probe(void) {
    __HAL_RCC_GPIOD_CLK_ENABLE();
    (void)GPIOD->MODER; // RM0468 Rev 3 §8.5.10, dummy read after RCC readback.

    HAL_GPIO_WritePin(GPIOD, GPIO_PIN_15, GPIO_PIN_SET);
    __HAL_RCC_GPIOD_FORCE_RESET();
    __HAL_RCC_GPIOD_RELEASE_RESET();

    HAL_GPIO_WritePin(GPIOD, GPIO_PIN_3, GPIO_PIN_SET);
    GPIO_InitTypeDef init;
    init.Pin = GPIO_PIN_3;
    init.Mode = GPIO_MODE_OUTPUT_PP;
    init.Pull = GPIO_NOPULL;
    init.Speed = GPIO_SPEED_FREQ_HIGH;
    init.Alternate = 0;
    HAL_GPIO_Init(GPIOD, &init);

    init.Pin = GPIO_PIN_12;
    init.Mode = GPIO_MODE_AF_PP;
    init.Pull = GPIO_PULLDOWN;
    init.Speed = GPIO_SPEED_FREQ_MEDIUM;
    init.Alternate = GPIO_AF2_TIM4;
    HAL_GPIO_Init(GPIOD, &init);
    __BKPT(42);
}
