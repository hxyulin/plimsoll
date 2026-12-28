# STM32H723 data cache

[DataCache](../crates/plimsoll/src/stm32h723/soc/dcache.rs) models the 32 KiB L1 data
cache in [DS13313 Rev 5 §3.1][ds]. The cache has 256 sets, four ways and 32-byte lines
([PM0253 Rev 6 §4.5, Table 81][pm]). Address bits [12:5] select the set and bits
[31:13] give the tag. Fills prefer an invalid way, then evict the least recently used
line. Deterministic LRU is a simulation choice.

## CPU and DMA access

Pass the MPU, current `CCR.DC` setting and shared backing memory to `cpu_read` and
`cpu_write`. The caller handles MPU permissions. CPU accesses split at line boundaries,
and fills and writebacks transfer whole lines. The `CacheMemory` adapter breaks
these transfers into byte beats on `DmaMemory`. DMA accesses the same backing
memory directly.

With no matching MPU region, Code defaults to write-through and SRAM to write-back
with write allocation ([PM0253 Rev 6 §2.3.3, Table 17][pm]). TCM and addresses from
0x4000_0000 up bypass by model definition. A matching MPU region uses its inner policy
from Tables 91–92. Shareable memory bypasses with the reset value of `CACR.SIWT`.
Unsupported encodings bypass. [PM0253 Rev 6 §§4.6.6 and 4.9.3][pm]

- For DMA RX, a resident CPU line can still return old bytes after DMA updates memory.
  Invalidate the affected lines before CPU consumption.
- For DMA TX, clean the dirty lines containing CPU output before DMA reads backing memory.
  Write-through CPU stores reach memory immediately. A cached CPU read can still be stale after RX.
- Align and isolate DMA buffers to whole cache lines. Invalidating a shared dirty line
  discards unrelated CPU stores. Cleaning or evicting that line can overwrite DMA data.

## Maintenance

`maintain` decodes the following register writes. An address selects its containing
line. A set/way operand selects the way in [31:30] and set in [12:5].
[PM0253 Rev 6 §4.8, Tables 100–102][pm]

| Register | Address | Effect |
| --- | --- | --- |
| DCIMVAC | 0xE000EF5C | Invalidate by address |
| DCISW | 0xE000EF60 | Invalidate by set and way |
| DCCMVAC | 0xE000EF68 | Clean by address |
| DCCSW | 0xE000EF6C | Clean by set and way |
| DCCIMVAC | 0xE000EF70 | Clean and invalidate by address |
| DCCISW | 0xE000EF74 | Clean and invalidate by set and way |

Use `new_poisoned(seed)` to exercise reset code. It places seeded dirty data at AXI
SRAM tags so skipped initialization can produce false hits or write back garbage.
After reset, invalidate all 1,024 set/way combinations with DCISW before enabling
`CCR.DC`. Clean dirty lines before disabling an in-use cache. [PM0253 Rev 6 §4.8.5][pm]

A completed clean writes dirty data to backing memory and keeps the line valid unless
the operation includes invalidation. A failed writeback retains the dirty line for
retry. The backing-memory interface allows a completed byte prefix to remain visible
after a failure. The model handles these operations synchronously and leaves timing,
barriers, speculation, CACR overrides, ECC, instruction caching and DCCMVAU outside
its scope. Software must perform cache maintenance when changing cacheability.

## Verification

Run `cargo test --locked --test soc_dcache` for DMA grants, policy decisions,
replacement, startup state, unaligned transfers and failure handling.
`RUSTFLAGS=--edition=2024 kani proofs/dcache.rs` checks all set/way operands,
dirty writeback before a conflicting fill, and isolation between ways for
address-based clean and invalidate operations in a four-way set.

[ds]: https://www.st.com/resource/en/datasheet/stm32h723zg.pdf
[pm]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf
