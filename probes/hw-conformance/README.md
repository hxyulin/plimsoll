# STM32H723 hardware comparison

The [guest](guest.rs) boots from flash on a bare STM32H723. The [driver](driver.rs) replays
the same flash bytes under Keel and checks 244 ordered observations against literal expectations.
Verified bit-for-bit (244/244, `HWC1 crc32=13f05d48`) on physical STM32H723VG Rev Z silicon
(`DBGMCU_IDC = 0x1001_6483`, `CPUID = 0x411f_c272`, 1024 KiB flash, internal LDO) via CMSIS-DAP
with `probe-rs 0.32.0` and `rustc 1.100.1`.

## Build and replay

Run from the Plimsoll root with the pinned Rust toolchain, the `thumbv7em-none-eabihf` target,
`shasum` and either `arm-none-eabi-objcopy` or the toolchain's `rust-objcopy`.

```sh
export KEEL=/path/to/keel
sh probes/hw-conformance/run.sh
```

For a board comparison, save the exact ELF that passed replay. The following commands use the
same shell and temporary directory throughout. The final command is a local round trip.

```sh
d=$(mktemp -d "${RAMTMP:-/tmp}/h723.XXXXXXXX")
sh probes/hw-conformance/run.sh --save-elf "$d/guest.elf" --dump "$d/keel.bin"
sh probes/hw-conformance/run.sh --elf "$d/guest.elf" --diff "$d/keel.bin"
```

The script uses locked release builds, size optimization, LTO, one codegen unit and overflow
checks. It prints rustc and the SHA-256 of both the ELF and the extracted flash image.
`--elf` skips guest compilation. Keep the ELF, hashes, board and silicon revisions, tool versions,
Keel and Plimsoll revisions, and raw capture together when reporting a difference.

## Capture via SWD

**These commands erase the flash sectors containing the image at 0x08000000.** Use a test board
with the internal LDO supply, normal flash boot, the USB PHY supply connected and no application
USB cable. Disconnect actuators. The debug probe can remain connected. The probe selects the LDO
before using the stack. Supply selection persists until power-on reset. All 32 RTC backup words
are temporarily overwritten and restored. An interruption can lose their contents.

Use either method below. Both invalidate the previous completion marker before the final reset.
The guest loops at `probe_done` after publishing the transcript. A debugger can break there.
An early fault or a supply timeout reaches `fault` instead. If the magic is missing, halt and
check the PC before resetting again.

### probe-rs 0.32

Use `STM32H723VG` for a DM-MC02 with that part or `STM32H723ZG` for a Nucleo-H723ZG.

```sh
chip=STM32H723VG
probe-rs download --chip "$chip" --verify "$d/guest.elf"
probe-rs write --chip "$chip" b32 0x20000000 0
probe-rs reset --chip "$chip"
sleep 1
probe-rs read --chip "$chip" --format binary --output "$d/board.bin" b32 0x20000000 512
```

### OpenOCD with ST-LINK

Use an external ST-LINK on the DM-MC02 or the onboard ST-LINK on the Nucleo.
See the OpenOCD [flash commands][flash] and [image commands][image].

```sh
openocd -f interface/stlink.cfg -f target/stm32h7x.cfg \
  -c 'init' -c 'reset halt' \
  -c "flash write_image erase {$d/guest.elf}" -c "verify_image {$d/guest.elf}" \
  -c 'mww 0x20000000 0' -c 'reset run' -c 'sleep 1000' -c 'halt' \
  -c "dump_image {$d/board.bin} 0x20000000 2048" -c 'shutdown'
```

### Compare

```sh
sh probes/hw-conformance/run.sh --elf "$d/guest.elf" --diff "$d/board.bin"
```

The runner checks the simulated transcript first. A valid capture with different records prints
every mismatched index, case name and both pairs in hexadecimal. Differences, extra or missing
records, malformed captures, unexpected MMIO, CPU faults and the 10 million instruction limit
all produce a nonzero exit. The script never opens a debug probe.

## Transcript

Read exactly 2048 bytes of DTCM at 0x20000000. DTCM bypasses D-cache. All words are little-endian.

| Byte offset | Contents |
|---|---|
| 0 | ASCII `HWC1` (0x31435748), written last |
| 4 | Record count, at most 254 |
| 8 | CRC-32/ISO-HDLC of the next count × 8 bytes, computed in software |
| 12 | Repeated pairs of u32 case ID and u32 observed value, then unused padding |

The CRC unit under test never computes the transcript checksum. Polls record the masked result
or 0xffffffff on timeout. The guest skips unsafe USB teardown steps after a timeout.
NVIC observations sample pending bits with exception delivery disabled. A peripheral flag is
acknowledged before clearing the corresponding NVIC bit. No external interrupt or bus peer is
injected. Keel uses synchronous peripheral transitions and does not model instruction timing.

## Cases and limits

References are to [RM0468 Rev 3][rm], Tables 7 and 140, and [PM0253 Rev 6][pm].
The case IDs are hexadecimal. The driver checks order as well as values.

| IDs | Observations | Sections |
|---|---|---|
| 100–115 | HSI, LDO, FLASH_ACR, DIVM1 lock and gates | §§4.3.8, 4.9.1, 6.8, 8.7, Table 16 |
| 200–20f | GPIOD reset, EXTI masking, W1C, IRQ 6 | §§11.3–4, 12.4.2, 20.5–6, Table 144 |
| 300–339 | TIM1, 3, 5 and 12 preloads, UG, UIF, IRQs and MOE | §§43.4, 44.4, 45.4 |
| 400–409 | CRC-32 polynomial, reversals, INIT and IDR across RESET | §§21.3–4 |
| 500–570 | DBP, writes, protection and restore XOR for BKP0–31 | §§6.8.1, 8.7.47, 51.7.20 |
| 600–608 | FDCAN1 INIT, CCE, DBTP, layout and RAM | §§61.4.1–2, 61.5.3–7, 26, 34 |
| 700–715 | SPI1 mode fault (`SPE=0`, `SSOE`, `SSIOP`) and IRQ 35, I2C1 timing and PE | §§55.4.12, 55.11, 52.7 |
| 800–807 | MPU subregions, CCSIDRs, 256 × 4 DCISW before CCR.DC | PM §§4.3, 4.5–8 |
| 900–935 | USB reset retention, EP1, NAK, disable, IRQ 77 and flush | §§62.14, 62.15.6 |

The GPIO test keeps PD0 in input or analog mode. Timer counters stay stopped. The MPU stays
disabled. USB clock gates stay open across reset so the core can complete it. The test checks
that state on both sides of reset. It excludes gated reset, USB enumeration and packet traffic.
The guest waits at least 25 ms after each FDMOD write (§62.14.4).

The SoC bus maps `CRC` directly at `0x5802_4c00` under `AHB4ENR` bit 19. The first DBTP store
with CCE clear must return `RegisterError::State` in Plimsoll. The adapter accepts only that
specific rejection and the guest records the unchanged register. No other unsupported access is
ignored.

[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[pm]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf
[flash]: https://openocd.org/doc/html/Flash-Commands.html
[image]: https://openocd.org/doc/html/General-Commands.html
