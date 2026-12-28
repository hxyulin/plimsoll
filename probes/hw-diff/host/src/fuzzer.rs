//! Deterministic Cortex-M7 Thumb-16/Thumb-32/DSP/FPv5-D16/Memory/System ISA fuzzer.
//!
//! Generates valid non-faulting Thumb instruction snippets ending in `bx lr` (`0x4770`),
//! verifies every instruction decodes in `keel-disasm`, and diffs hardware vs Keel state.

use keel_disasm::thumb::decode;

use crate::protocol::{IsaCase, SCRATCH_MEM};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    All,
    Alu,
    Dsp,
    Fpu32,
    Fpu64,
    Mem,
    Sys,
}

impl Category {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "all" => Ok(Self::All),
            "alu" => Ok(Self::Alu),
            "dsp" => Ok(Self::Dsp),
            "fpu32" => Ok(Self::Fpu32),
            "fpu64" => Ok(Self::Fpu64),
            "mem" => Ok(Self::Mem),
            "sys" => Ok(Self::Sys),
            _ => Err(format!(
                "unknown category '{s}' (expected all|alu|dsp|fpu32|fpu64|mem|sys)"
            )),
        }
    }
}

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn u32(&mut self) -> u32 {
        self.next_u64() as u32
    }

    pub fn range(&mut self, n: usize) -> usize {
        (self.next_u64() as usize) % n
    }

    pub fn bool(&mut self) -> bool {
        self.next_u64() & 1 != 0
    }

    /// Interesting corner-case + random 32-bit integer pool.
    fn int_val(&mut self) -> u32 {
        const CORNERS: &[u32] = &[
            0,
            1,
            2,
            3,
            7,
            8,
            15,
            16,
            31,
            32,
            0x7f,
            0x80,
            0xff,
            0x7fff,
            0x8000,
            0xffff,
            0x7fff_ffff,
            0x8000_0000,
            0xffff_fffe,
            0xffff_ffff,
            0x0080_0080,
            0x7f7f_7f7f,
            0x8080_8080,
            0x7fff_8000,
            0x8000_7fff,
            0x5555_aaaa,
            0x1234_5678,
        ];
        if self.range(3) == 0 {
            CORNERS[self.range(CORNERS.len())]
        } else {
            self.u32()
        }
    }

    /// Interesting corner-case + random IEEE-754 single-precision float bits.
    fn f32_val(&mut self) -> u32 {
        const CORNERS: &[u32] = &[
            0x0000_0000, // +0.0
            0x8000_0000, // -0.0
            0x3f80_0000, // +1.0
            0xbf80_0000, // -1.0
            0x3f00_0000, // +0.5
            0xbf00_0000, // -0.5
            0x4020_0000, // +2.5
            0xc020_0000, // -2.5
            0x4060_0000, // +3.5
            0xc060_0000, // -3.5
            0x4b00_0000, // 2^23
            0x4f00_0000, // 2^31
            0xcf00_0000, // -2^31
            0x4f80_0000, // 2^32
            0x7f7f_ffff, // max finite
            0x0080_0000, // min normal
            0x0000_0001, // min subnormal
            0x7f80_0000, // +Inf
            0xff80_0000, // -Inf
            0x7fc0_0000, // canonical qNaN
            0x42c8_0000, // 100.0
            0xc120_0000, // -10.0
        ];
        if self.range(2) == 0 {
            CORNERS[self.range(CORNERS.len())]
        } else {
            // Biased toward normal finite floats so arithmetic isn't mostly NaN/Inf.
            let sign = (self.u32() & 1) << 31;
            let exp = (100 + self.range(56) as u32) << 23;
            let mant = self.u32() & 0x7f_ffff;
            sign | exp | mant
        }
    }

    /// Interesting corner-case + random IEEE-754 double-precision float bits.
    fn f64_val(&mut self) -> u64 {
        const CORNERS: &[u64] = &[
            0x0000_0000_0000_0000, // +0.0
            0x8000_0000_0000_0000, // -0.0
            0x3ff0_0000_0000_0000, // +1.0
            0xbff0_0000_0000_0000, // -1.0
            0x3fe0_0000_0000_0000, // +0.5
            0xbfe0_0000_0000_0000, // -0.5
            0x4004_0000_0000_0000, // +2.5
            0xc004_0000_0000_0000, // -2.5
            0x400c_0000_0000_0000, // +3.5
            0x41e0_0000_0000_0000, // 2^31
            0xc1e0_0000_0000_0000, // -2^31
            0x41f0_0000_0000_0000, // 2^32
            0x7ff0_0000_0000_0000, // +Inf
            0xfff0_0000_0000_0000, // -Inf
            0x7ff8_0000_0000_0000, // canonical qNaN
        ];
        if self.range(2) == 0 {
            CORNERS[self.range(CORNERS.len())]
        } else {
            let sign = (self.next_u64() & 1) << 63;
            let exp = (990 + self.range(70) as u64) << 52;
            let mant = self.next_u64() & 0x000f_ffff_ffff_ffff;
            sign | exp | mant
        }
    }
}

struct CodeBuf {
    bytes: Vec<u8>,
}

impl CodeBuf {
    fn new() -> Self {
        Self {
            bytes: Vec::with_capacity(32),
        }
    }

    fn h16(&mut self, hw: u16) {
        self.bytes.extend_from_slice(&hw.to_le_bytes());
    }

    fn h32(&mut self, hw1: u16, hw2: u16) {
        self.h16(hw1);
        self.h16(hw2);
    }

    fn finish(mut self) -> Option<([u8; 32], u32)> {
        // Append `bx lr` (0x4770).
        self.h16(0x4770);
        if self.bytes.len() > 32 {
            return None;
        }
        // Verify every emitted instruction is decoded & supported by Keel.
        let mut off = 0usize;
        while off < self.bytes.len() {
            let inst = decode(&self.bytes[off..], off as u64)?;
            inst.operation()?;
            off += inst.len();
        }
        let mut out = [0u8; 32];
        out[..self.bytes.len()].copy_from_slice(&self.bytes);
        // Pad remaining bytes with Thumb NOP (0xbf00).
        let mut p = self.bytes.len();
        while p + 2 <= 32 {
            out[p] = 0x00;
            out[p + 1] = 0xbf;
            p += 2;
        }
        Some((out, self.bytes.len() as u32))
    }
}

fn emit_alu(rng: &mut Rng, buf: &mut CodeBuf) {
    let rd = rng.range(10) as u16;
    let rn = rng.range(10) as u16;
    let rm = rng.range(10) as u16;
    let lo_d = rng.range(8) as u16;
    let lo_n = rng.range(8) as u16;
    let lo_m = rng.range(8) as u16;
    let s = u16::from(rng.bool());

    match rng.range(14) {
        // Thumb-16 ALU register ops (ANDS..MVNS)
        0 => {
            let op = rng.range(16) as u16;
            buf.h16(0x4000 | (op << 6) | (lo_m << 3) | lo_d);
        }
        // Thumb-16 shifts by imm5 (LSLS/LSRS/ASRS)
        1 => {
            let op = rng.range(3) as u16;
            let imm5 = rng.range(32) as u16;
            buf.h16((op << 11) | (imm5 << 6) | (lo_m << 3) | lo_d);
        }
        // Thumb-16 ADDS/SUBS reg
        2 => {
            let sub = u16::from(rng.bool());
            buf.h16(0x1800 | (sub << 9) | (lo_m << 6) | (lo_n << 3) | lo_d);
        }
        // Thumb-32 data-processing (shifted register): AND,BIC,ORR,ORN,EOR,ADD,ADC,SBC,SUB,RSB
        3 => {
            const OPS: &[u16] = &[0, 1, 2, 3, 4, 8, 10, 11, 13, 14];
            let op = OPS[rng.range(OPS.len())];
            let stype = rng.range(4) as u16;
            let imm5 = rng.range(32) as u16;
            let imm3 = (imm5 >> 2) & 7;
            let imm2 = imm5 & 3;
            buf.h32(
                0xea00 | (op << 5) | (s << 4) | rn,
                (imm3 << 12) | (rd << 8) | (imm2 << 6) | (stype << 4) | rm,
            );
        }
        // Thumb-32 data-processing (modified immediate)
        4 => {
            const OPS: &[u16] = &[0, 1, 2, 3, 4, 8, 10, 11, 13, 14];
            let op = OPS[rng.range(OPS.len())];
            let i = rng.range(2) as u16;
            let imm3 = rng.range(8) as u16;
            let imm8 = rng.range(256) as u16;
            buf.h32(
                0xf000 | (i << 10) | (op << 5) | (s << 4) | rn,
                (imm3 << 12) | (rd << 8) | imm8,
            );
        }
        // MOVW / MOVT
        5 => {
            let is_t = u16::from(rng.bool());
            let imm16 = rng.u32() as u16;
            let imm4 = (imm16 >> 12) & 0xf;
            let i = (imm16 >> 11) & 1;
            let imm3 = (imm16 >> 8) & 7;
            let imm8 = imm16 & 0xff;
            buf.h32(
                0xf240 | (is_t << 7) | (i << 10) | imm4,
                (imm3 << 12) | (rd << 8) | imm8,
            );
        }
        // UBFX / SBFX
        6 => {
            let unsigned = u16::from(rng.bool());
            let lsb = rng.range(32) as u16;
            let width = 1 + rng.range(32 - lsb as usize) as u16;
            let imm3 = (lsb >> 2) & 7;
            let imm2 = lsb & 3;
            buf.h32(
                0xf340 | (unsigned << 7) | rn,
                (imm3 << 12) | (rd << 8) | (imm2 << 6) | (width - 1),
            );
        }
        // BFI / BFC
        7 => {
            let lsb = rng.range(32) as u16;
            let msb = lsb + rng.range(32 - lsb as usize) as u16;
            let imm3 = (lsb >> 2) & 7;
            let imm2 = lsb & 3;
            let src = if rng.bool() { rn } else { 15 }; // 15 = BFC
            buf.h32(0xf360 | src, (imm3 << 12) | (rd << 8) | (imm2 << 6) | msb);
        }
        // CLZ, RBIT, REV.W, REV16.W, REVSH.W
        8 => {
            let (hw1_op, hw2_op) = match rng.range(5) {
                0 => (0xfab0, 0xf080), // CLZ
                1 => (0xfa90, 0xf0a0), // RBIT
                2 => (0xfa90, 0xf080), // REV.W
                3 => (0xfa90, 0xf090), // REV16.W
                _ => (0xfa90, 0xf0b0), // REVSH.W
            };
            buf.h32(hw1_op | rm, hw2_op | (rd << 8) | rm);
        }
        // MUL / MLA / MLS
        9 => {
            let ra = rng.range(10) as u16;
            match rng.range(3) {
                0 => buf.h32(0xfb00 | rn, 0xf000 | (rd << 8) | rm), // MUL
                1 => buf.h32(0xfb00 | rn, (ra << 12) | (rd << 8) | rm), // MLA
                _ => buf.h32(0xfb00 | rn, (ra << 12) | (rd << 8) | 0x0010 | rm), // MLS
            }
        }
        // SMULL / UMULL / SMLAL / UMLAL (distinct rdlo != rdhi)
        10 => {
            let rdlo = rng.range(9) as u16;
            let rdhi = rdlo + 1;
            let op = match rng.range(4) {
                0 => 0xfb80, // SMULL
                1 => 0xfba0, // UMULL
                2 => 0xfbc0, // SMLAL
                _ => 0xfbe0, // UMLAL
            };
            buf.h32(op | rn, (rdlo << 12) | (rdhi << 8) | rm);
        }
        // SDIV / UDIV (including zero divisor -> returns 0 when DIV_0_TRP=0!)
        11 => {
            let unsigned = u16::from(rng.bool());
            buf.h32(0xfb90 | (unsigned << 5) | rn, 0xf0f0 | (rd << 8) | rm);
        }
        // Thumb-16 SXTH/SXTB/UXTH/UXTB/REV/REV16/REVSH
        12 => {
            const OPS: &[u16] = &[0xb200, 0xb240, 0xb280, 0xb2c0, 0xba00, 0xba40, 0xbac0];
            let op = OPS[rng.range(OPS.len())];
            buf.h16(op | (lo_m << 3) | lo_d);
        }
        // IT / ITE conditional block with 2 Thumb-16 ALU instructions
        _ => {
            let cond = rng.range(14) as u16;
            let mask = if rng.bool() {
                0x04 | (((cond & 1) ^ 1) << 3) // ITE
            } else {
                0x04 | ((cond & 1) << 3) // ITT
            };
            buf.h16(0xbf00 | (cond << 4) | mask);
            // Inside IT block, 16-bit ALU ops do NOT set flags.
            buf.h16(0x1800 | (lo_m << 6) | (lo_n << 3) | lo_d);
            buf.h16(0x1a00 | (lo_n << 6) | (lo_m << 3) | lo_d);
        }
    }
}

fn emit_dsp(rng: &mut Rng, buf: &mut CodeBuf) {
    let rd = rng.range(10) as u16;
    let rn = rng.range(10) as u16;
    let rm = rng.range(10) as u16;
    let ra = rng.range(10) as u16;

    match rng.range(10) {
        // QADD / QSUB / QDADD / QDSUB
        0 => {
            let op2 = match rng.range(4) {
                0 => 0x80, // QADD
                1 => 0x90, // QDADD
                2 => 0xa0, // QSUB
                _ => 0xb0, // QDSUB
            };
            buf.h32(0xfa80 | rn, 0xf000 | (rd << 8) | op2 | rm);
        }
        // All 36 parallel arithmetic instructions ({S,Q,SH,U,UQ,UH} x {ADD16,ASX,SAX,SUB16,ADD8,SUB8})
        1..=3 => {
            let op1 = rng.range(6) as u16; // 0=ADD16, 1=ASX, 2=SAX, 3=SUB16, 4=ADD8, 5=SUB8
            const OP2S: &[u16] = &[0x00, 0x10, 0x20, 0x40, 0x50, 0x60];
            let op2 = OP2S[rng.range(OP2S.len())];
            // Encoding: 1111 1010 1_op1[2:0] Rn | 1111 Rd 0_op2[2:0] Rm
            let hw1 = 0xfa90 + (op1 << 4) + rn;
            // Wait: RM/DDI 0403E.e exact op1 map:
            // 001=ADD16 (0xfa90), 010=ASX (0xfaa0), 110=SAX (0xfae0),
            // 101=SUB16 (0xfad0), 000=ADD8 (0xfa80), 100=SUB8 (0xfac0).
            const HW1_BASE: &[u16] = &[0xfa90, 0xfaa0, 0xfae0, 0xfad0, 0xfa80, 0xfac0];
            let _ = hw1;
            buf.h32(HW1_BASE[op1 as usize] | rn, 0xf000 | (rd << 8) | op2 | rm);
        }
        // SEL (uses APSR.GE[3:0])
        4 => {
            buf.h32(0xfaa0 | rn, 0xf080 | (rd << 8) | rm);
        }
        // SSAT / USAT / SSAT16 / USAT16
        5 => match rng.range(4) {
            0 => {
                // SSAT Rd, #sat, Rn {, LSL/ASR #sh}
                let sat = rng.range(32) as u16;
                let sh = u16::from(rng.bool());
                let shift = rng.range(32) as u16;
                let imm3 = (shift >> 2) & 7;
                let imm2 = shift & 3;
                buf.h32(
                    0xf300 | (sh << 5) | rn,
                    (imm3 << 12) | (rd << 8) | (imm2 << 6) | sat,
                );
            }
            1 => {
                // USAT
                let sat = rng.range(32) as u16;
                let sh = u16::from(rng.bool());
                let shift = rng.range(32) as u16;
                let imm3 = (shift >> 2) & 7;
                let imm2 = shift & 3;
                buf.h32(
                    0xf380 | (sh << 5) | rn,
                    (imm3 << 12) | (rd << 8) | (imm2 << 6) | sat,
                );
            }
            2 => {
                // SSAT16
                let sat = rng.range(16) as u16;
                buf.h32(0xf320 | rn, (rd << 8) | sat);
            }
            _ => {
                // USAT16
                let sat = rng.range(16) as u16;
                buf.h32(0xf3a0 | rn, (rd << 8) | sat);
            }
        },
        // USAD8 / USADA8
        6 => {
            let acc = if rng.bool() { ra } else { 15 };
            buf.h32(0xfb70 | rn, (acc << 12) | (rd << 8) | rm);
        }
        // PKHBT / PKHTB
        7 => {
            let tb = u16::from(rng.bool());
            let shift = rng.range(32) as u16;
            let imm3 = (shift >> 2) & 7;
            let imm2 = shift & 3;
            buf.h32(
                0xeac0 | rn,
                (imm3 << 12) | (rd << 8) | (imm2 << 6) | (tb << 5) | rm,
            );
        }
        // SXTAB/SXTAH/SXTAB16/UXTAB/UXTAH/UXTAB16/SXTB16/UXTB16
        8 => {
            let op = rng.range(6) as u16; // 0=SXTH,1=UXTH,2=SXTB16,3=UXTB16,4=SXTB,5=UXTB
            let rot = rng.range(4) as u16;
            let src = if rng.bool() { rn } else { 15 };
            buf.h32(
                0xfa00 | (op << 4) | src,
                0xf080 | (rd << 8) | (rot << 4) | rm,
            );
        }
        // Signed DSP multiplies: SMUL/SMLA/SMULW/SMLAW/SMUAD/SMLAD/SMUSD/SMLSD/SMMUL/SMMLA/SMMLS/SMLAL*/SMLALD/SMLSLD
        _ => match rng.range(6) {
            0 => {
                // SMULBB/BT/TB/TT or SMLABB/BT/TB/TT
                let acc = if rng.bool() { ra } else { 15 };
                let nm = rng.range(4) as u16;
                buf.h32(0xfb10 | rn, (acc << 12) | (rd << 8) | (nm << 4) | rm);
            }
            1 => {
                // SMULWB/WT or SMLAWB/WT
                let acc = if rng.bool() { ra } else { 15 };
                let m = rng.range(2) as u16;
                buf.h32(0xfb30 | rn, (acc << 12) | (rd << 8) | (m << 4) | rm);
            }
            2 => {
                // SMUAD/X, SMLAD/X, SMUSD/X, SMLSD/X
                let sub = u16::from(rng.bool());
                let x = u16::from(rng.bool());
                let acc = if rng.bool() { ra } else { 15 };
                buf.h32(
                    0xfb20 | (sub << 5) | rn,
                    (acc << 12) | (rd << 8) | (x << 4) | rm,
                );
            }
            3 => {
                // SMMUL/R, SMMLA/R, SMMLS/R
                let sub = u16::from(rng.bool());
                let round = u16::from(rng.bool());
                let acc = if sub == 1 || rng.bool() { ra } else { 15 };
                buf.h32(
                    0xfb50 | (sub << 4) | rn,
                    (acc << 12) | (rd << 8) | (round << 4) | rm,
                );
            }
            4 => {
                // SMLALBB/BT/TB/TT (distinct rdlo, rdhi)
                let rdlo = rng.range(9) as u16;
                let rdhi = rdlo + 1;
                let nm = rng.range(4) as u16;
                buf.h32(
                    0xfbc0 | rn,
                    (rdlo << 12) | (rdhi << 8) | 0x0080 | (nm << 4) | rm,
                );
            }
            _ => {
                // SMLALD/X, SMLSLD/X
                let rdlo = rng.range(9) as u16;
                let rdhi = rdlo + 1;
                let sub = u16::from(rng.bool());
                let x = u16::from(rng.bool());
                buf.h32(
                    0xfbc0 | (sub << 4) | rn,
                    (rdlo << 12) | (rdhi << 8) | 0x00c0 | (x << 4) | rm,
                );
            }
        },
    }
}

fn s_bits(reg: u16) -> (u16, u16) {
    (reg >> 1, reg & 1)
}

fn emit_fpu32(rng: &mut Rng, buf: &mut CodeBuf) {
    let sd = rng.range(16) as u16;
    let sn = rng.range(16) as u16;
    let sm = rng.range(16) as u16;
    let (vd, d) = s_bits(sd);
    let (vn, n) = s_bits(sn);
    let (vm, m) = s_bits(sm);

    match rng.range(12) {
        // VADD, VSUB, VMUL, VNMUL, VDIV
        0..=1 => {
            let (hw1_op, hw2_op) = match rng.range(5) {
                0 => (0xee30, 0x0a00), // VADD
                1 => (0xee30, 0x0a40), // VSUB
                2 => (0xee20, 0x0a00), // VMUL
                3 => (0xee20, 0x0a40), // VNMUL
                _ => (0xee80, 0x0a00), // VDIV
            };
            buf.h32(
                hw1_op | (d << 6) | vn,
                hw2_op | (vd << 12) | (n << 7) | (m << 5) | vm,
            );
        }
        // VMLA, VMLS, VNMLA, VNMLS, VFMA, VFMS, VFNMA, VFNMS
        2..=3 => {
            let (hw1_op, hw2_op) = match rng.range(8) {
                0 => (0xee00, 0x0a00), // VMLA
                1 => (0xee00, 0x0a40), // VMLS
                2 => (0xee10, 0x0a40), // VNMLA
                3 => (0xee10, 0x0a00), // VNMLS
                4 => (0xeea0, 0x0a00), // VFMA
                5 => (0xeea0, 0x0a40), // VFMS
                6 => (0xee90, 0x0a40), // VFNMA
                _ => (0xee90, 0x0a00), // VFNMS
            };
            buf.h32(
                hw1_op | (d << 6) | vn,
                hw2_op | (vd << 12) | (n << 7) | (m << 5) | vm,
            );
        }
        // VABS, VNEG, VSQRT, VMOV.F32 reg
        4 => {
            let (opc2, o3) = match rng.range(4) {
                0 => (0, 0x00c0), // VABS
                1 => (1, 0x0040), // VNEG
                2 => (1, 0x00c0), // VSQRT
                _ => (0, 0x0040), // VMOV
            };
            buf.h32(
                0xeeb0 | (d << 6) | opc2,
                0x0a00 | (vd << 12) | o3 | (m << 5) | vm,
            );
        }
        // VMINNM.F32 / VMAXNM.F32
        5 => {
            let op = u16::from(rng.bool()); // 0 = VMAXNM, 1 = VMINNM
            buf.h32(
                0xfe80 | (d << 6) | vn,
                0x0a00 | (vd << 12) | (n << 7) | (op << 6) | (m << 5) | vm,
            );
        }
        // VSEL{EQ,VS,GE,GT}.F32
        6 => {
            let cc = rng.range(4) as u16;
            buf.h32(
                0xfe00 | (d << 6) | (cc << 4) | vn,
                0x0a00 | (vd << 12) | (n << 7) | (m << 5) | vm,
            );
        }
        // VRINT{Z,R,X}.F32 & VRINT{A,N,P,M}.F32
        7 => match rng.range(2) {
            0 => {
                // VRINTZ (opc2=6, op=1), VRINTR (opc2=6, op=0), VRINTX (opc2=7, op=0)
                let (opc2, op) = match rng.range(3) {
                    0 => (6, 1),
                    1 => (6, 0),
                    _ => (7, 0),
                };
                buf.h32(
                    0xeeb0 | (d << 6) | opc2,
                    0x0a40 | (vd << 12) | (op << 7) | (m << 5) | vm,
                );
            }
            _ => {
                // VRINT{A,N,P,M}.F32: 0xfeb8..0xfebb
                let rm_mode = rng.range(4) as u16;
                buf.h32(
                    0xfeb8 | (d << 6) | rm_mode,
                    0x0a40 | (vd << 12) | (m << 5) | vm,
                );
            }
        },
        // VCVT{,R}.{S32,U32}.F32 and VCVT{A,N,P,M}.{S32,U32}.F32
        8 => match rng.range(3) {
            0 => {
                // VCVT{,R}.{U32,S32}.F32
                let signed = u16::from(rng.bool());
                let round_zero = u16::from(rng.bool());
                buf.h32(
                    0xeebc | (d << 6) | signed,
                    0x0a40 | (vd << 12) | (round_zero << 7) | (m << 5) | vm,
                );
            }
            1 => {
                // VCVT{A,N,P,M}.{U32,S32}.F32
                let rm_mode = rng.range(4) as u16;
                let signed = u16::from(rng.bool());
                buf.h32(
                    0xfebc | (d << 6) | rm_mode,
                    0x0a40 | (vd << 12) | (signed << 7) | (m << 5) | vm,
                );
            }
            _ => {
                // VCVT.F32.{U32,S32}
                let signed = u16::from(rng.bool());
                buf.h32(
                    0xeeb8 | (d << 6),
                    0x0a40 | (vd << 12) | (signed << 7) | (m << 5) | vm,
                );
            }
        },
        // VCMP.F32 + VMRS APSR_nzcv, FPSCR
        9 => {
            buf.h32(0xeeb4 | (d << 6), 0x0a40 | (vd << 12) | (m << 5) | vm);
            buf.h32(0xeef1, 0xfa10); // VMRS APSR_nzcv, FPSCR
        }
        // VMOV Sn, Rt / VMOV Rt, Sn
        10 => {
            let rt = rng.range(10) as u16;
            let to_core = u16::from(rng.bool());
            buf.h32(0xee00 | (to_core << 4) | vn, 0x0a10 | (rt << 12) | (n << 7));
        }
        // VCVT.F64.F32 / VCVT.F32.F64
        _ => {
            let dd = rng.range(8) as u16;
            if rng.bool() {
                // VCVT.F64.F32 Dd, Sm
                buf.h32(0xeeb7, 0x0ac0 | (dd << 12) | (m << 5) | vm);
            } else {
                // VCVT.F32.F64 Sd, Dm
                buf.h32(0xeeb7 | (d << 6), 0x0bc0 | (vd << 12) | dd);
            }
        }
    }
}

fn emit_fpu64(rng: &mut Rng, buf: &mut CodeBuf) {
    let dd = rng.range(12) as u16;
    let dn = rng.range(12) as u16;
    let dm = rng.range(12) as u16;

    match rng.range(10) {
        // VADD, VSUB, VMUL, VNMUL, VDIV (.F64)
        0..=1 => {
            let (hw1_op, hw2_op) = match rng.range(5) {
                0 => (0xee30, 0x0b00),
                1 => (0xee30, 0x0b40),
                2 => (0xee20, 0x0b00),
                3 => (0xee20, 0x0b40),
                _ => (0xee80, 0x0b00),
            };
            buf.h32(hw1_op | dn, hw2_op | (dd << 12) | dm);
        }
        // VMLA, VMLS, VNMLA, VNMLS, VFMA, VFMS, VFNMA, VFNMS (.F64)
        2..=3 => {
            let (hw1_op, hw2_op) = match rng.range(8) {
                0 => (0xee00, 0x0b00),
                1 => (0xee00, 0x0b40),
                2 => (0xee10, 0x0b40),
                3 => (0xee10, 0x0b00),
                4 => (0xeea0, 0x0b00),
                5 => (0xeea0, 0x0b40),
                6 => (0xee90, 0x0b40),
                _ => (0xee90, 0x0b00),
            };
            buf.h32(hw1_op | dn, hw2_op | (dd << 12) | dm);
        }
        // VABS, VNEG, VSQRT, VMOV (.F64)
        4 => {
            let (opc2, o3) = match rng.range(4) {
                0 => (0, 0x00c0),
                1 => (1, 0x0040),
                2 => (1, 0x00c0),
                _ => (0, 0x0040),
            };
            buf.h32(0xeeb0 | opc2, 0x0b00 | (dd << 12) | o3 | dm);
        }
        // VMINNM.F64 / VMAXNM.F64
        5 => {
            let op = u16::from(rng.bool());
            buf.h32(0xfe80 | dn, 0x0b00 | (dd << 12) | (op << 6) | dm);
        }
        // VSEL.F64
        6 => {
            let cc = rng.range(4) as u16;
            buf.h32(0xfe00 | (cc << 4) | dn, 0x0b00 | (dd << 12) | dm);
        }
        // VRINT{Z,R,X,A,N,P,M}.F64
        7 => match rng.range(2) {
            0 => {
                let (opc2, op) = match rng.range(3) {
                    0 => (6, 1),
                    1 => (6, 0),
                    _ => (7, 0),
                };
                buf.h32(0xeeb0 | opc2, 0x0b40 | (dd << 12) | (op << 7) | dm);
            }
            _ => {
                let rm_mode = rng.range(4) as u16;
                buf.h32(0xfeb8 | rm_mode, 0x0b40 | (dd << 12) | dm);
            }
        },
        // VCVT.{S32,U32}.F64 and VCVT.F64.{S32,U32}
        8 => {
            let sd = rng.range(16) as u16;
            let (vd, d) = s_bits(sd);
            if rng.bool() {
                let signed = u16::from(rng.bool());
                let rz = u16::from(rng.bool());
                buf.h32(
                    0xeebc | (d << 6) | signed,
                    0x0b40 | (vd << 12) | (rz << 7) | dm,
                );
            } else {
                let signed = u16::from(rng.bool());
                let (vm, m) = s_bits(sd);
                buf.h32(0xeeb8, 0x0b40 | (dd << 12) | (signed << 7) | (m << 5) | vm);
            }
        }
        // VCMP.F64 + VMRS APSR_nzcv, FPSCR
        _ => {
            buf.h32(0xeeb4, 0x0b40 | (dd << 12) | dm);
            buf.h32(0xeef1, 0xfa10);
        }
    }
}

fn emit_mem(rng: &mut Rng, buf: &mut CodeBuf) {
    // Base pointers: r11 = SCRATCH_MEM (0x2001_0000), r10 = SCRATCH_MEM + 32.
    let rt = rng.range(8) as u16;
    match rng.range(8) {
        // LDR/STR/LDRH/STRH/LDRB/STRB/LDRSH/LDRSB [r11, #imm]
        0..=1 => {
            let off = (rng.range(15) * 4) as u16;
            let op = match rng.range(8) {
                0 => 0xf8d0, // LDR.W
                1 => 0xf8c0, // STR.W
                2 => 0xf8b0, // LDRH.W
                3 => 0xf8a0, // STRH.W
                4 => 0xf890, // LDRB.W
                5 => 0xf880, // STRB.W
                6 => 0xf9b0, // LDRSH.W
                _ => 0xf990, // LDRSB.W
            };
            buf.h32(op | 11, (rt << 12) | off);
        }
        // LDRD / STRD [r11, #imm]
        2 => {
            let rt2 = (rt + 1) & 7;
            let off_words = rng.range(14) as u16; // *4 <= 52
            let load = u16::from(rng.bool());
            buf.h32(
                0xe9c0 | (load << 4) | 11,
                (rt << 12) | (rt2 << 8) | off_words,
            );
        }
        // LDMIA / STMIA r11, {r0-r3} (no writeback so r11 stays in window)
        3 => {
            let load = u16::from(rng.bool());
            let mask = 1 | ((rng.u32() as u16) & 0x00ff);
            buf.h32(0xe880 | (load << 4) | 11, mask);
        }
        // LDREX + (optional CLREX) + STREX on [r11, #off]
        4 => {
            let off_words = rng.range(15) as u16;
            let rd_status = (rt + 1) & 7;
            let val_reg = (rt + 2) & 7;
            // LDREX rt, [r11, #off*4]
            buf.h32(0xe85b, (rt << 12) | 0x0f00 | off_words);
            if rng.bool() {
                buf.h32(0xf3bf, 0x8f2f); // CLREX -> STREX must return 1!
            }
            // STREX rd_status, val_reg, [r11, #off*4]
            buf.h32(0xe84b, (val_reg << 12) | (rd_status << 8) | off_words);
        }
        // LDREXB/STREXB or LDREXH/STREXH on [r11]
        5 => {
            let half = u16::from(rng.bool());
            let rd_status = (rt + 1) & 7;
            let val_reg = (rt + 2) & 7;
            let subop = 4 + half; // 4 = byte, 5 = halfword
            buf.h32(0xe8db, (rt << 12) | 0x0f0f | (subop << 4));
            if rng.bool() {
                buf.h32(0xf3bf, 0x8f2f); // CLREX
            }
            buf.h32(0xe8cb, (val_reg << 12) | 0x0f00 | (subop << 4) | rd_status);
        }
        // VLDR.32 / VSTR.32 / VLDR.64 / VSTR.64 [r11, #off]
        6 => {
            let load = u16::from(rng.bool());
            let f64 = u16::from(rng.bool());
            let off_words = rng.range(14) as u16;
            let dd = rng.range(8) as u16;
            buf.h32(
                0xed80 | (load << 4) | 11,
                0x0a00 | (f64 << 8) | (dd << 12) | off_words,
            );
        }
        // PLD / PLI hints + balanced PUSH/POP
        _ => {
            buf.h32(0xf89b, 0xf000); // PLD [r11, #0]
            buf.h16(0xb40f); // PUSH {r0-r3}
            buf.h16(0xbc0f); // POP {r0-r3}
        }
    }
}

fn emit_sys(rng: &mut Rng, buf: &mut CodeBuf) {
    let rd = rng.range(8) as u16;
    let rn = rng.range(8) as u16;
    match rng.range(4) {
        // MSR BASEPRI / BASEPRI_MAX + MRS BASEPRI
        0 => {
            let sysm = if rng.bool() { 0x11 } else { 0x12 }; // BASEPRI or BASEPRI_MAX
            buf.h32(0xf380 | rn, 0x8800 | sysm);
            buf.h32(0xf3ef, 0x8011 | (rd << 8));
        }
        // MRS APSR -> rd
        1 => {
            buf.h32(0xf3ef, 0x8000 | (rd << 8));
        }
        // CBZ / CBNZ skipping 1 Thumb-16 instruction (+0 from PC+4 -> lands on BX LR at addr+4!)
        2 => {
            let nz = u16::from(rng.bool());
            buf.h16(0xb100 | (nz << 11) | rn);
            buf.h16(0x3001 | (rd << 8)); // ADDS rd, #1
        }
        // Conditional B<cond> skipping 1 Thumb-16 instruction
        _ => {
            let cond = rng.range(14) as u16;
            // B<cond> +2 (target = addr + 4 + 0 = addr + 4 -> skips 2 bytes at addr+2!)
            buf.h16(0xd000 | (cond << 8));
            buf.h16(0x3007 | (rd << 8)); // ADDS rd, #7
        }
    }
}

pub fn generate_batch(rng: &mut Rng, cat: Category, count: usize) -> Vec<IsaCase> {
    let mut cases = Vec::with_capacity(count);
    while cases.len() < count {
        let mut case = IsaCase::default();
        for r in &mut case.regs {
            *r = rng.int_val();
        }
        // Keep r10/r11 anchored in the 64-byte DTCM scratch window for memory ops.
        case.regs[10] = SCRATCH_MEM + 32;
        case.regs[11] = SCRATCH_MEM;
        // Randomize APSR NZCVQ (bits 31:27) and GE[3:0] (bits 19:16).
        case.apsr = (rng.u32() & 0xf800_0000) | (rng.u32() & 0x000f_0000);
        // Keep FPSCR in default round-to-nearest-even (RMode=0, DN=0, FZ=0) + random NZCV.
        case.fpscr = rng.u32() & 0xf000_0000;
        // Initialize FPU registers with mixed f32 and f64 corner values.
        if cat == Category::Fpu64 || (cat == Category::All && rng.bool()) {
            for d in 0..16 {
                let bits = rng.f64_val();
                case.fpu[2 * d] = bits as u32;
                case.fpu[2 * d + 1] = (bits >> 32) as u32;
            }
        } else {
            for s in &mut case.fpu {
                *s = rng.f32_val();
            }
        }
        for b in &mut case.mem {
            *b = rng.u32() as u8;
        }
        case.basepri = if cat == Category::Sys {
            (rng.range(16) as u32) << 4
        } else {
            0
        };

        let chosen = match cat {
            Category::All => match rng.range(10) {
                0..=2 => Category::Alu,
                3..=5 => Category::Dsp,
                6..=7 => Category::Fpu32,
                8 => Category::Fpu64,
                _ => {
                    if rng.bool() {
                        Category::Mem
                    } else {
                        Category::Sys
                    }
                }
            },
            other => other,
        };

        // Emit 1..=4 instructions per snippet to catch multi-instruction flag/Q/GE interactions.
        let n_insts = match chosen {
            Category::Sys => 1,
            Category::Mem => 1 + rng.range(2),
            _ => 1 + rng.range(4),
        };
        let mut buf = CodeBuf::new();
        for _ in 0..n_insts {
            if buf.bytes.len() + 8 > 30 {
                break;
            }
            match chosen {
                Category::Alu => emit_alu(rng, &mut buf),
                Category::Dsp => emit_dsp(rng, &mut buf),
                Category::Fpu32 => emit_fpu32(rng, &mut buf),
                Category::Fpu64 => emit_fpu64(rng, &mut buf),
                Category::Mem => emit_mem(rng, &mut buf),
                Category::Sys => emit_sys(rng, &mut buf),
                Category::All => unreachable!(),
            }
        }
        if let Some((code, code_len)) = buf.finish() {
            case.code = code;
            case.code_len = code_len;
            cases.push(case);
        }
    }
    cases
}

pub fn disassemble_snippet(code: &[u8], len: u32) -> String {
    let mut parts = Vec::new();
    let mut off = 0usize;
    let end = (len as usize).min(code.len());
    while off < end {
        match decode(&code[off..end], off as u64) {
            Some(inst) => {
                parts.push(format!("{off:02x}: {inst:?}"));
                off += inst.len();
            }
            None => {
                parts.push(format!("{off:02x}: <bad {:02x?}>", &code[off..end]));
                break;
            }
        }
    }
    parts.join("; ")
}

fn f32_is_nan(bits: u32) -> bool {
    (bits & 0x7f80_0000) == 0x7f80_0000 && (bits & 0x007f_ffff) != 0
}

fn f64_is_nan(lo: u32, hi: u32) -> bool {
    let bits = u64::from(lo) | (u64::from(hi) << 32);
    (bits & 0x7ff0_0000_0000_0000) == 0x7ff0_0000_0000_0000 && (bits & 0x000f_ffff_ffff_ffff) != 0
}

/// Compare Keel vs STM32H723 hardware outputs for a single ISA case.
/// Returns a list of human-readable differences (empty = bit-exact match).
pub fn diff_isa_case(sim: &IsaCase, hw: &IsaCase) -> Vec<String> {
    let mut diffs = Vec::new();
    if sim.fault_status != hw.fault_status {
        diffs.push(format!(
            "fault: sim={} hw={} (cfsr={:#010x})",
            sim.fault_status, hw.fault_status, hw.fault_cfsr
        ));
        return diffs;
    }
    // Compare APSR NZCVQ (31:27) and GE[3:0] (19:16).
    const APSR_MASK: u32 = 0xf80f_0000;
    if (sim.apsr & APSR_MASK) != (hw.apsr & APSR_MASK) {
        diffs.push(format!(
            "APSR: sim={:#010x} hw={:#010x} (diff={:#010x})",
            sim.apsr & APSR_MASK,
            hw.apsr & APSR_MASK,
            (sim.apsr ^ hw.apsr) & APSR_MASK
        ));
    }
    // Compare FPSCR NZCV (31:28) and RMode (23:22); exception flags (7:0) are unmodeled in Keel.
    const FPSCR_MASK: u32 = 0xf0c0_0000;
    if (sim.fpscr & FPSCR_MASK) != (hw.fpscr & FPSCR_MASK) {
        diffs.push(format!(
            "FPSCR: sim={:#010x} hw={:#010x}",
            sim.fpscr & FPSCR_MASK,
            hw.fpscr & FPSCR_MASK
        ));
    }
    if sim.basepri != hw.basepri {
        diffs.push(format!(
            "BASEPRI: sim={:#x} hw={:#x}",
            sim.basepri, hw.basepri
        ));
    }
    if sim.faultmask != hw.faultmask {
        diffs.push(format!(
            "FAULTMASK: sim={:#x} hw={:#x}",
            sim.faultmask, hw.faultmask
        ));
    }
    for i in 0..13 {
        if sim.regs[i] != hw.regs[i] {
            diffs.push(format!(
                "r{i}: sim={:#010x} hw={:#010x}",
                sim.regs[i], hw.regs[i]
            ));
        }
    }
    // Compare s0..s31 (allow NaN payload difference only when both are NaN).
    for d in 0..16 {
        let lo_i = 2 * d;
        let hi_i = 2 * d + 1;
        let both_d_nan =
            f64_is_nan(sim.fpu[lo_i], sim.fpu[hi_i]) && f64_is_nan(hw.fpu[lo_i], hw.fpu[hi_i]);
        if both_d_nan {
            continue;
        }
        for s in [lo_i, hi_i] {
            if sim.fpu[s] != hw.fpu[s] && !(f32_is_nan(sim.fpu[s]) && f32_is_nan(hw.fpu[s])) {
                diffs.push(format!(
                    "s{s}: sim={:#010x} hw={:#010x}",
                    sim.fpu[s], hw.fpu[s]
                ));
            }
        }
    }
    if sim.mem != hw.mem {
        for off in (0..64).step_by(4) {
            let sw = u32::from_le_bytes(sim.mem[off..off + 4].try_into().unwrap());
            let hw_w = u32::from_le_bytes(hw.mem[off..off + 4].try_into().unwrap());
            if sw != hw_w {
                diffs.push(format!("mem[+{off:#04x}]: sim={sw:#010x} hw={hw_w:#010x}"));
            }
        }
    }
    diffs
}
