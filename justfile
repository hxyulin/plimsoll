set quiet

[default]
help:
    just --list

# Format Rust sources.
fmt:
    cargo fmt --all
    rustfmt probes/*/*.rs proofs/*.rs

# Run device tests and documentation examples without a guest image.
test:
    cargo test --workspace --locked --all-features

# Run the same checks as continuous integration.
ci:
    sh ci/check.sh

# Prove the word-wide GPIO set/reset rule without building a guest.
prove-gpio:
    just _prove gpio

# Prove GPIOD startup and reset across clock delays and pin selections.
prove-gpiod:
    just _prove gpiod

# Check DMA and SysTick preemption priorities, masking and retriggering.
prove-nvic:
    just _prove nvic

# Check the 24-bit SysTick transition and a full reload period.
prove-systick:
    just _prove systick

# Check a two-byte USART3 receive block with DMA bus faults.
prove-dma:
    just _prove dma

# Prove one TIM2 edge for every valid 32-bit count, reload and channel 1 compare.
prove-tim2:
    just _prove tim2

# Prove the TX bits and DE window for one or two contiguous 8N1 frames.
prove-usart:
    just _prove usart

# Check USART3 FIFO order, overrun, DMA cancellation and concurrent transmission.
prove-usart-rx:
    just _prove usart_rx

# Prove how a dominant gap affects FDCAN recovery.
prove-fdcan:
    just _prove fdcan

# Prove RCC PLL locks, RM0468 Table 16 flash latency and manual readiness gating.
prove-rcc:
    just _prove rcc

# Prove EXTI masked-edge non-latching, IRQ mapping and atomic rejection.
prove-exti:
    just _prove exti

# Prove IWDG1 LSI countdown and window-mode reset boundaries.
prove-iwdg:
    just _prove iwdg

# Prove RTC backup DBP write gating and warm/backup-domain reset behavior.
prove-rtc-backup:
    just _prove rtc_backup

# Prove TIM1 MOE gating, preload transfers and single-edge updates across PWM timers.
prove-pwm-timer:
    just _prove pwm_timer

# Prove ADC1 PCSEL preselection, resolution MSB extraction and atomic busy writes.
prove-adc:
    just _prove adc

# Prove SPI MODF teardown and simplex TX-only transfers without RX overrun.
prove-spi:
    just _prove spi

# Prove I2C v2 BUSY/ARLO, BERR, clock stretching and atomic CR2 rejection.
prove-i2c:
    just _prove i2c

# Prove MPU priority/subregion matching and DMA/D-cache coherency contracts.
prove-mpu-cache:
    just _prove mpu_cache

# Prove USB OTG_HS TXFFLSH EPENA protection and multi-packet transfer bounds.
prove-usb-flush:
    just _prove usb_flush

# Prove WWDG1 timeout and early-refresh window reset boundaries.
prove-wwdg:
    just _prove wwdg

# Prove hardware CRC agreement against a bitwise reference across reversal modes.
prove-crc:
    just _prove crc

# Prove Cortex-M7 L1 data cache set/way decoding, writeback and line isolation.
prove-dcache:
    just _prove dcache

# Prove DMA1/DMA2 double-buffer alternation, active-target protection and FIFO packing.
prove-dma-general:
    just _prove dma_general

# Prove CAN 11/29-bit arbitration ordering and Error-Passive missing-ACK TEC ceiling.
prove-can-extended:
    just _prove can_extended

# Prove NVIC BASEPRI, FAULTMASK, PRIMASK and PRIGROUP preemption invariants.
prove-nvic-basepri:
    just _prove nvic_basepri

# Prove OCTOSPI busy lock, indirect/memory-mapped transitions and FIFO byte conservation.
prove-octospi:
    just _prove octospi

# Prove ADC3 calibration, resolution masking, analog watchdog and internal channels.
prove-adc3:
    just _prove adc3

# Prove BDMA SRAM4 address bounds, circular reload, width packing and TEIF halting.
prove-bdma:
    just _prove bdma

# Prove DCMI capture lock, cropping, byte-order packing and overrun isolation.
prove-dcmi:
    just _prove dcmi

# Prove RTC write-protection unlock/relock, BCD calendar fields and tamper backup wipe.
prove-rtc-calendar:
    just _prove rtc_calendar

# Prove unified SoC clock-gating atomicity and AHB4/APB1L peripheral reset isolation.
prove-soc-bus:
    just _prove soc_bus

_prove model:
    #!/bin/sh
    set -eu
    tmp=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-proof.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    RUSTFLAGS=--edition=2024 kani --target-dir "$tmp" --output-format terse proofs/{{model}}.rs

# Execute a CMSIS guest with relocated vectors, nested handlers and DMA recovery.
interrupts:
    sh probes/interrupts/run.sh

# Execute the STM32CubeH7 GPIO driver with a local Keel checkout.
hal-gpio:
    sh probes/st-gpio/run.sh

# Exercise GPIOD clock enable, reset and pin configuration using STM32CubeH7.
hal-gpio-startup:
    sh probes/st-gpio-startup/run.sh

# Run one volatile GPIO startup sequence compiled with both Flux and stock rustc.
flux-gpio-startup:
    sh probes/flux-gpio-startup/run.sh

# Run Embassy GPIO through the same Keel adapter.
embassy-gpio:
    sh probes/embassy-gpio/run.sh

# Replay the Embassy USART3 and DMA drivers with interrupt scheduling and fault injection.
embassy-usart:
    sh probes/embassy-usart/run.sh

# Check Keel-assembled arithmetic against Rattle's Lean definitions.
rattle-x86:
    sh probes/rattle-x86/run.sh

# Compare a fixed-width Rust function through stock rustc and Flux plus Keel.
flux-thumb:
    sh probes/flux-thumb/run.sh

# Run the buffered Embassy FDCAN1 driver at both optimization levels.
embassy-can:
    sh probes/embassy-can/run.sh

# Audit Plimsoll bases, offsets, reset values, IRQs and DMAMUX routes against STM32H723 SVD/metapac.
svd-audit:
    SVD_AUDIT_STRICT=1 sh probes/svd-audit/run.sh

# Audit docs/spec-claims.toml against proof files, peripheral modules and hw-diff observations.
spec-audit:
    sh probes/spec-audit/run.sh

# Build and run the bare-metal STM32H723 hardware-vs-Plimsoll conformance probe under Keel.
hw-conformance:
    sh probes/hw-conformance/run.sh

# Replay unmodified embassy-stm32 0.6.0 SPI, I2C, ADC1, PWM, EXTI, USB and IWDG drivers on Plimsoll.
embassy-peripherals:
    sh probes/embassy-peripherals/run.sh
