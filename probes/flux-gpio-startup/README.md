# Rust GPIOD startup on Thumb

Compile [one freestanding Rust program](startup.rs) with Flux and stock rustc. Run both
images through the [same Keel adapter](../keel/gpio.rs) and
[startup assertions](../st-gpio-startup/driver.rs) as the STM32CubeH7 GPIO driver.

Use the [Flux comparison prerequisites](../flux-thumb/README.md) plus Arm GNU GCC.
Run from the Plimsoll root.

```sh
FLUX=/path/to/flux-lang KEEL=/path/to/keel just flux-gpio-startup
```

Flux produces a linked `thumbv7em-none-eabi` executable. Stock rustc emits a
`thumbv7em-none-eabihf` object at optimization level 2. Arm GNU GCC links the object
with a Thumb call stub. Both entries take no arguments and return unit. Neither guest
uses floating point. The script checks the entry address and extracts the text section.
This probe has no initialized data or zero-fill storage.

The guest uses volatile reads and writes to enable GPIOD, perform the readback and dummy
read, dirty PD15, pulse reset, preload PD3 and select the pin modes. The test checks
intermediate latch and drive states as well as final register values. See the
[ST startup scenario](../st-gpio-startup/README.md) for the manual references, the
two explicit AHB4 periods and the limits of this comparison. Both binaries run on the
same interpreter and device model. A shared error can affect both results.
