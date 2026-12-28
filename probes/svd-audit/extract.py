"""Extract the audited subset of ST's STM32H723.svd. Run only to rebuild registers.txt."""

import hashlib
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

raw = Path(sys.argv[1]).read_bytes()
digest = "148e24f03decd4c23dc746444b30d9b295733196492c81fb7103652762cd2e28"
if hashlib.sha256(raw).hexdigest() != digest:
    sys.exit("expected STM32H723.svd from STM32H7_svd_V2.8")
devices = {p.findtext("name"): p for p in ET.fromstring(raw).findall("peripherals/peripheral")}
aliases = {
    "FDCANCCU": "CAN_CCU",
    "FLASH": "Flash",
    "OCTOSPIM": "OctoSPII_O_Manager",
    "USB_OTG_HS": "OTG1_HS_GLOBAL",
}


def base(name):
    return int(devices[name].findtext("baseAddress"), 0)


def registers(name):
    p = devices[name]
    source = devices[p.get("derivedFrom", name)]
    return {
        base(name) + int(r.findtext("addressOffset"), 0):
        (r.findtext("name"), int(r.findtext("resetValue"), 0))
        for r in source.findall("registers/register")
        if not r.findtext("name").endswith("_Input")
    }


def block(names, offsets, corrections=None, subblocks=()):
    """Keep SVD names and values. Record RM0468 Rev 3 corrections in a separate column."""
    first = aliases.get(names.split()[0], names.split()[0])
    data = registers(first)
    for sub in subblocks:
        data.update(registers(sub))
    for name in names.split():
        device = aliases.get(name, name)
        print(f"@{name} {base(device):08x}")
        if device != first:
            assert devices[device].get("derivedFrom") == devices[first].get("derivedFrom", first)
    for off in sorted(offsets):
        reg, reset = data[base(first) + off]
        value = (corrections or {}).get(off, reset)
        override = f" {value:08x}" if value != reset else ""
        print(f"{off:03x} {reg} {reset:08x}{override}")
    print()


def words(start, end):
    return range(start, end + 1, 4)


# RM0468 §§11.4.1–5. SVD inherits GPIOA's debug pins on every port.
gpio = [*words(0, 24), 32, 36]
block("GPIOA", gpio, {12: 0x64000000})
block("GPIOB", gpio, {0: 0xFFFFFEBF, 8: 0xC0, 12: 0x100})
block("GPIOC GPIOD GPIOE GPIOF GPIOG GPIOH", gpio, {0: 0xFFFFFFFF, 8: 0, 12: 0})
block("DMA1 DMA2", [0, 4] + [16 + i * 24 + j for i in range(8) for j in (0, 4, 8, 12, 16, 20)])
block("DMAMUX1", words(0, 60))
block("BDMA", [0] + [8 + i * 20 + j for i in range(8) for j in (0, 4, 8, 12)])
block("DMAMUX2", words(0, 28))
block("USART1 USART2 USART3 USART10 UART5 UART7 UART8 UART9", [0, 4, 8, 12, 28, 36, 44])
# §§61.5.1–13 and 61.7.1–3. SVD lists zero throughout both blocks.
block("FDCAN1 FDCAN2 FDCAN3", [
    0, 4, 12, 16, *words(0x18, 0x24), 64, 68, 72, *words(0x50, 0x5C), 128, 132, 136, 0x8C,
    0x94, 0x98, 0x9C, *words(0xA0, 0xD0), 0xD8, 0xE0, 0xF0,
], {0: 0x32141218, 4: 0x87654321, 12: 0xA33, 24: 1, 28: 0x06000A03, 68: 0x707, 0x8C: 0x1FFFFFFF})
block("FDCANCCU", words(0, 20), {0: 0x11141218, 4: 4, 8: 0x0203FFFF})
block("SPI1 SPI2 SPI3", [*words(0, 20), 0x30])
block("I2C1", [0, 4, 16, 24, 28, 36])
block("OCTOSPI1", [0, 8, 12, 16, 20, 32, 64, 72, 80, 0x100, 0x108, 0x110, 0x120])
block("OCTOSPIM", [0, 4, 8])
# §§43.4.14, 44.4.15, 45.4.12. TIM3 and TIM12 have 16-bit ARR.
timer = [0, 12, 16, 36, 40, 44, *words(52, 64)]
pwm = timer + [4, 24, 28, 32]
block("TIM1", pwm + [68], {44: 0xFFFF})
block("TIM2", timer, {44: 0xFFFFFFFF})
block("TIM3", pwm, {44: 0xFFFF})
block("TIM5", pwm, {44: 0xFFFFFFFF})
block("TIM12", [0, 4, 12, 16, 24, 32, 36, 40, 44, 52, 56], {44: 0xFFFF})
block("IWDG1", words(0, 16))
block("WWDG1", words(0, 8))
# §§8.7.2, 8.7.38, 8.7.47 and 6.8.4. Use the power-on case.
block("RCC", [
    0, 16, 24, 28, 32, 40, 44, 48, 56, 64, *words(0x4C, 0x58), 0x70, 0x74,
    *words(0x7C, 0x9C), *words(0xD0, 0xF4), 0x100, *words(0x130, 0x154), 0x160,
], {0: 1, 0xD0: 0xFA0000, 0x130: 0xFA0000, 0xF4: 0x10000, 0x154: 0x10000})
block("PWR", [0, 4, 12, 24], {12: 0x46})
block("EXTI", [0, 4, 8, 128, 136])
block("SYSCFG", [*words(8, 20), 0x20, 0x348])
adc = [0, 4, 8, 12, 20, 24, 48, 64, 0x308]
block("ADC1", adc + [16, 28, 0xC0], subblocks=["ADC12_Common"])
block("ADC3", adc, subblocks=["ADC3_Common"])
block("RTC", [0, 4, 8, 12, 16, 28, 32, 36, 40, 64, *words(0x50, 0xCC)])
block("DCMI", [*words(0, 16), *words(24, 40)])
block("CRC", [0, 4, 8, 16, 20], {16: 0xFFFFFFFF})  # §21.4.4
block("RNG", [0, 4, 8, 16], {0: 0x800000})  # §39.7.1
block("CRS", [0, 4, 8])
block("DBGMCU", [4, 0x54])
block("FLASH", [0])
# §§62.14.1–16, 39–49, 66. Device mode. Endpoint arrays in Rust replace incomplete SVD rows.
block("USB_OTG_HS", [
    *words(0, 40), 56, 60, 0x800, 0x804, 0x808, *words(0x810, 0x81C), 0x834, 0xE00,
], {
    0: 0x10000, 12: 0x1400, 16: 0x80000000, 36: 0x400, 40: 0x02000200, 60: 0x2300,
    0x804: 2, 0xE00: 0x200B8000,
}, ["OTG1_HS_DEVICE", "OTG1_HS_PWRCLK"])

# §§8.7.27–35 and 39–47. Exclude CPU reset and crypto absent on H723 (DS13313 Table 1).
for r in devices["RCC"].findall("registers/register"):
    off = int(r.findtext("addressOffset"), 0)
    if 0x7C <= off <= 0x9C or 0xD4 <= off <= 0xF4:
        mask = 0
        for field in r.findall("fields/field"):
            if not field.findtext("name").startswith(("CPURST", "CRYP", "HASH", "OTFD")):
                assert field.findtext("bitWidth") == "1"
                mask |= 1 << int(field.findtext("bitOffset"))
        print(f"!{off:03x} {r.findtext('name')} {mask:08x}")
