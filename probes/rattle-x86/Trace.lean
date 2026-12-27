import X86.Arith.Scalar

open X86 X86.Insn

-- Sample boundaries for parity, nibble carry, signed overflow, wrap and EAX truncation.
def edges : List (Bits 64) :=
  [0, 1, 2, 15, 16, 0x7f, 0xff, 0x7fffffff, 0x80000000, 0xffffffff,
   0x100000000, 0x7fffffffffffffff, 0x8000000000000000, 0xffffffffffffffff]

-- Operand routing is part of this test. The operations and flag rules are Rattle's
-- X86.Insn.Arithmetic.run scalar helpers. No other writer can change the memory cell.
def trace (a b cell : Bits 64) : List (Bits 64) :=
  let sum := AluOp.add.apply a b
  let first := addFlags a b sum (Flags.ofBits 0)
  let stored := CarryOp.adc.apply first.cf cell a
  let second := CarryOp.adc.flags cell a stored first
  let eax := Bits.zext 32 sum
  let esi := Bits.zext 32 b
  let low := CarryOp.sbb.apply second.cf eax esi
  let third := CarryOp.sbb.flags eax esi low second
  [a, b, cell, sum, first.toBits, stored, second.toBits, Bits.zext 64 low, third.toBits]

def main : IO Unit := do
  for a in edges do
    for b in edges do
      for cell in edges do
        IO.println (String.intercalate " " ((trace a b cell).map fun x => toString x.toNat))
