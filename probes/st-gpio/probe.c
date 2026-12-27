#include "stm32h7xx_hal.h"

void probe(void) {
    HAL_GPIO_WritePin(GPIOD, GPIO_PIN_0, GPIO_PIN_SET);
    HAL_GPIO_WritePin(GPIOD, GPIO_PIN_15, GPIO_PIN_RESET);
    HAL_GPIO_TogglePin(GPIOD, GPIO_PIN_3 | GPIO_PIN_12);
    HAL_GPIO_TogglePin(GPIOD, GPIO_PIN_0 | GPIO_PIN_15);
    __BKPT(42);
}
