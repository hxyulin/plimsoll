//! Shared `#![no_std]` deterministic Cortex-M7 ISA snippet generator and state hasher.
//!
//! Compiled into BOTH `hw-diff-guest` (running natively on STM32H723 silicon) and
//! `hw-diff` host (running under Keel), enabling 10,000+ differential ISA checks/sec
//! over CMSIS-DAP SWD with only a 16-byte command and chunk digests transferred.
#![no_std]

pub const SCRATCH_MEM: u32 = 0x2001_0000;
pub const ISA_CASE_SIZE: usize = 320;
pub const STREAM_CHUNK_SIZE: usize = 64;
pub const MAX_STREAM_CHUNKS: usize = 256; // 16,384 cases per single SWD round-trip!

pub const CAT_ALL: u32 = 0;
pub const CAT_ALU: u32 = 1;
pub const CAT_DSP: u32 = 2;
pub const CAT_FPU32: u32 = 3;
pub const CAT_FPU64: u32 = 4;
pub const CAT_MEM: u32 = 5;
pub const CAT_SYS: u32 = 6;
pub const CAT_FP_MODE: u32 = 7;
pub const CAT_BRANCH: u32 = 8;
pub const CAT_UNALIGNED: u32 = 9;
pub const CAT_IT_BLOCK: u32 = 10;
pub const CAT_MEM_ADV: u32 = 11;
pub const CAT_FPU_ADV: u32 = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsaCase {
    pub code: [u8; 32],
    pub code_len: u32,
    pub fault_status: u32,
    pub fault_cfsr: u32,
    pub apsr: u32,
    pub fpscr: u32,
    pub regs: [u32; 13],
    pub fpu: [u32; 32],
    pub mem: [u8; 64],
    pub basepri: u32,
    pub faultmask: u32,
}

impl Default for IsaCase {
    fn default() -> Self {
        Self {
            code: [0; 32],
            code_len: 0,
            fault_status: 0,
            fault_cfsr: 0,
            apsr: 0,
            fpscr: 0,
            regs: [0; 13],
            fpu: [0; 32],
            mem: [0; 64],
            basepri: 0,
            faultmask: 0,
        }
    }
}

impl IsaCase {
    pub fn to_bytes(&self) -> [u8; ISA_CASE_SIZE] {
        let mut out = [0u8; ISA_CASE_SIZE];
        out[0..32].copy_from_slice(&self.code);
        out[32..36].copy_from_slice(&self.code_len.to_le_bytes());
        out[36..40].copy_from_slice(&self.fault_status.to_le_bytes());
        out[40..44].copy_from_slice(&self.fault_cfsr.to_le_bytes());
        out[44..48].copy_from_slice(&self.apsr.to_le_bytes());
        out[48..52].copy_from_slice(&self.fpscr.to_le_bytes());
        for (i, &r) in self.regs.iter().enumerate() {
            out[52 + 4 * i..56 + 4 * i].copy_from_slice(&r.to_le_bytes());
        }
        for (i, &s) in self.fpu.iter().enumerate() {
            out[104 + 4 * i..108 + 4 * i].copy_from_slice(&s.to_le_bytes());
        }
        out[232..296].copy_from_slice(&self.mem);
        out[296..300].copy_from_slice(&self.basepri.to_le_bytes());
        out[300..304].copy_from_slice(&self.faultmask.to_le_bytes());
        out
    }

    pub fn from_bytes(b: &[u8]) -> Self {
        let u = |off: usize| u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]);
        let mut c = Self::default();
        c.code.copy_from_slice(&b[0..32]);
        c.code_len = u(32);
        c.fault_status = u(36);
        c.fault_cfsr = u(40);
        c.apsr = u(44);
        c.fpscr = u(48);
        for (i, reg) in c.regs.iter_mut().enumerate() {
            *reg = u(52 + 4 * i);
        }
        for (i, fp) in c.fpu.iter_mut().enumerate() {
            *fp = u(104 + 4 * i);
        }
        c.mem.copy_from_slice(&b[232..296]);
        c.basepri = u(296);
        c.faultmask = u(300);
        c
    }
}

pub fn f32_is_nan(bits: u32) -> bool {
    (bits & 0x7f80_0000) == 0x7f80_0000 && (bits & 0x007f_ffff) != 0
}

pub fn f64_is_nan(lo: u32, hi: u32) -> bool {
    let bits = u64::from(lo) | (u64::from(hi) << 32);
    (bits & 0x7ff0_0000_0000_0000) == 0x7ff0_0000_0000_0000 && (bits & 0x000f_ffff_ffff_ffff) != 0
}

/// Canonical FNV-1a 64-bit digest of an executed `IsaCase` post-state.
/// Masks architectural non-modeled bits identically on both STM32H723 silicon and Keel:
/// - `APSR`: NZCVQ (31:27) and GE[3:0] (19:16)
/// - `FPSCR`: NZCV (31:28) and RMode (23:22)
/// - `fpu`: canonicalizes NaN payloads so IEEE NaN propagation differences don't false-positive.
pub fn hash_case_post_state(h: &mut u64, c: &IsaCase) {
    #[inline(always)]
    fn mix32(h: &mut u64, v: u32) {
        *h ^= u64::from(v);
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    mix32(h, c.fault_status);
    if c.fault_status != 0 {
        return;
    }
    mix32(h, c.apsr & 0xf80f_0000);
    mix32(h, c.fpscr & 0xf0c0_0000);
    mix32(h, c.basepri);
    mix32(h, c.faultmask);
    for &r in &c.regs {
        mix32(h, r);
    }
    for d in 0..16 {
        let lo = c.fpu[2 * d];
        let hi = c.fpu[2 * d + 1];
        if f64_is_nan(lo, hi) {
            mix32(h, 0x0000_0000);
            mix32(h, 0x7ff8_0000);
        } else {
            mix32(h, if f32_is_nan(lo) { 0x7fc0_0000 } else { lo });
            mix32(h, if f32_is_nan(hi) { 0x7fc0_0000 } else { hi });
        }
    }
    let mut off = 0;
    while off < 64 {
        let w = u32::from_le_bytes([c.mem[off], c.mem[off + 1], c.mem[off + 2], c.mem[off + 3]]);
        mix32(h, w);
        off += 4;
    }
}

pub const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    /// Derive a deterministic per-case PRNG directly from `(seed, case_index)` so
    /// host bisect and on-chip streaming generate identical cases for any index `i`.
    pub fn for_case(seed: u64, index: u32) -> Self {
        let mut r = Self::new(seed ^ (u64::from(index).wrapping_mul(0xbf58_476d_1ce4_e5b9)));
        let _ = r.next_u64();
        r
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
        // Lemire 32x32->64 multiply-shift: single UMULL on Cortex-M7, identical on 32/64-bit.
        ((u64::from(self.next_u64() as u32) * (n as u64)) >> 32) as usize
    }

    pub fn bool(&mut self) -> bool {
        self.next_u64() & 1 != 0
    }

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
            let sign = (self.u32() & 1) << 31;
            let exp = (100 + self.range(56) as u32) << 23;
            let mant = self.u32() & 0x7f_ffff;
            sign | exp | mant
        }
    }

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
    bytes: [u8; 32],
    len: usize,
}

impl CodeBuf {
    fn new() -> Self {
        Self {
            bytes: [0; 32],
            len: 0,
        }
    }

    fn h16(&mut self, hw: u16) {
        if self.len + 2 <= 32 {
            let b = hw.to_le_bytes();
            self.bytes[self.len] = b[0];
            self.bytes[self.len + 1] = b[1];
            self.len += 2;
        }
    }

    fn h32(&mut self, hw1: u16, hw2: u16) {
        if self.len + 4 <= 32 {
            self.h16(hw1);
            self.h16(hw2);
        }
    }

    fn finish(mut self) -> ([u8; 32], u32) {
        self.h16(0x4770); // bx lr
        let final_len = self.len as u32;
        let mut p = self.len;
        while p + 2 <= 32 {
            self.bytes[p] = 0x00;
            self.bytes[p + 1] = 0xbf; // nop
            p += 2;
        }
        (self.bytes, final_len)
    }

    fn finish_raw(mut self) -> ([u8; 32], u32) {
        let final_len = self.len as u32;
        let mut p = self.len;
        while p + 2 <= 32 {
            self.bytes[p] = 0x00;
            self.bytes[p + 1] = 0xbf;
            p += 2;
        }
        (self.bytes, final_len)
    }
}

fn s_bits(reg: u16) -> (u16, u16) {
    (reg >> 1, reg & 1)
}

fn emit_alu(rng: &mut Rng, buf: &mut CodeBuf) {
    let rd = rng.range(10) as u16;
    let rn = rng.range(10) as u16;
    let rm = rng.range(10) as u16;
    let lo_d = rng.range(8) as u16;
    let lo_n = rng.range(8) as u16;
    let lo_m = rng.range(8) as u16;
    let s = u16::from(rng.bool());

    match rng.range(19) {
        0 => {
            let op = rng.range(16) as u16;
            buf.h16(0x4000 | (op << 6) | (lo_m << 3) | lo_d);
        }
        1 => {
            let op = rng.range(3) as u16;
            let imm5 = rng.range(32) as u16;
            buf.h16((op << 11) | (imm5 << 6) | (lo_m << 3) | lo_d);
        }
        2 => {
            let sub = u16::from(rng.bool());
            buf.h16(0x1800 | (sub << 9) | (lo_m << 6) | (lo_n << 3) | lo_d);
        }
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
        4 => {
            const OPS: &[u16] = &[0, 1, 2, 3, 4, 8, 10, 11, 13, 14];
            let op = OPS[rng.range(OPS.len())];
            let i = rng.range(2) as u16;
            let imm3 = rng.range(8) as u16;
            // ARMv7-M §A5.3.2: replicated-byte ThumbExpandImm (i=0, imm3=1..=3) forbids imm8=0.
            let imm8 = if i == 0 && (1..=3).contains(&imm3) {
                1 + rng.range(255) as u16
            } else {
                rng.range(256) as u16
            };
            buf.h32(
                0xf000 | (i << 10) | (op << 5) | (s << 4) | rn,
                (imm3 << 12) | (rd << 8) | imm8,
            );
        }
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
        7 => {
            let lsb = rng.range(32) as u16;
            let msb = lsb + rng.range(32 - lsb as usize) as u16;
            let imm3 = (lsb >> 2) & 7;
            let imm2 = lsb & 3;
            let src = if rng.bool() { rn } else { 15 };
            buf.h32(0xf360 | src, (imm3 << 12) | (rd << 8) | (imm2 << 6) | msb);
        }
        8 => {
            let (hw1_op, hw2_op) = match rng.range(5) {
                0 => (0xfab0, 0xf080),
                1 => (0xfa90, 0xf0a0),
                2 => (0xfa90, 0xf080),
                3 => (0xfa90, 0xf090),
                _ => (0xfa90, 0xf0b0),
            };
            buf.h32(hw1_op | rm, hw2_op | (rd << 8) | rm);
        }
        9 => {
            let ra = rng.range(10) as u16;
            match rng.range(3) {
                0 => buf.h32(0xfb00 | rn, 0xf000 | (rd << 8) | rm),
                1 => buf.h32(0xfb00 | rn, (ra << 12) | (rd << 8) | rm),
                _ => buf.h32(0xfb00 | rn, (ra << 12) | (rd << 8) | 0x0010 | rm),
            }
        }
        10 => {
            let rdlo = rng.range(9) as u16;
            let rdhi = rdlo + 1;
            match rng.range(5) {
                0 => buf.h32(0xfb80 | rn, (rdlo << 12) | (rdhi << 8) | rm), // SMULL
                1 => buf.h32(0xfba0 | rn, (rdlo << 12) | (rdhi << 8) | rm), // UMULL
                2 => buf.h32(0xfbc0 | rn, (rdlo << 12) | (rdhi << 8) | rm), // SMLAL
                3 => buf.h32(0xfbe0 | rn, (rdlo << 12) | (rdhi << 8) | rm), // UMLAL
                _ => buf.h32(0xfbe0 | rn, (rdlo << 12) | (rdhi << 8) | 0x0060 | rm), // UMAAL
            }
        }
        11 => {
            let unsigned = u16::from(rng.bool());
            buf.h32(0xfb90 | (unsigned << 5) | rn, 0xf0f0 | (rd << 8) | rm);
        }
        12 => {
            const OPS: &[u16] = &[0xb200, 0xb240, 0xb280, 0xb2c0, 0xba00, 0xba40, 0xbac0];
            let op = OPS[rng.range(OPS.len())];
            buf.h16(op | (lo_m << 3) | lo_d);
        }
        // 32-bit register-controlled shifts: LSL.W / LSR.W / ASR.W / ROR.W (S=0 or S=1)
        13 => {
            let op = rng.range(4) as u16;
            buf.h32(0xfa00 | (op << 5) | (s << 4) | rn, 0xf000 | (rd << 8) | rm);
        }
        // ADDW / SUBW (12-bit immediate) and ADR.W (PC-relative +/- imm12)
        14 => {
            let imm12 = (rng.u32() as u16) & 0x0fff;
            let i = (imm12 >> 11) & 1;
            let imm3 = (imm12 >> 8) & 7;
            let imm8 = imm12 & 0xff;
            let sub = u16::from(rng.bool());
            let base = if sub == 0 { 0xf200 } else { 0xf2a0 };
            let src = if rng.range(4) == 0 { 15 } else { rn };
            buf.h32(base | (i << 10) | src, (imm3 << 12) | (rd << 8) | imm8);
        }
        // Wide comparisons (TST / TEQ / CMN.W / CMP.W: rd=15, S=1) & MOV.W / MVN.W (rn=15) & RRX
        15 => match rng.range(3) {
            0 => {
                // TST (0), TEQ (4), CMN (8), CMP (13) with shifted reg (including RRX: stype=3, imm5=0)
                const CMP_OPS: &[u16] = &[0, 4, 8, 13];
                let op = CMP_OPS[rng.range(CMP_OPS.len())];
                let stype = rng.range(4) as u16;
                let imm5 = if stype == 3 && rng.bool() {
                    0 // RRX
                } else {
                    rng.range(32) as u16
                };
                let imm3 = (imm5 >> 2) & 7;
                let imm2 = imm5 & 3;
                buf.h32(
                    0xea10 | (op << 5) | rn,
                    (imm3 << 12) | (15 << 8) | (imm2 << 6) | (stype << 4) | rm,
                );
            }
            1 => {
                // MOV.W (op=2, rn=15) / MVN.W (op=3, rn=15) with RRX or shifted reg
                let op = if rng.bool() { 2 } else { 3 };
                let stype = rng.range(4) as u16;
                let imm5 = if stype == 3 && rng.bool() {
                    0
                } else {
                    rng.range(32) as u16
                };
                let imm3 = (imm5 >> 2) & 7;
                let imm2 = imm5 & 3;
                buf.h32(
                    0xea00 | (op << 5) | (s << 4) | 15,
                    (imm3 << 12) | (rd << 8) | (imm2 << 6) | (stype << 4) | rm,
                );
            }
            _ => {
                // TST/TEQ/CMN/CMP immediate
                const CMP_OPS: &[u16] = &[0, 4, 8, 13];
                let op = CMP_OPS[rng.range(CMP_OPS.len())];
                let i = rng.range(2) as u16;
                let imm3 = rng.range(8) as u16;
                let imm8 = if i == 0 && (1..=3).contains(&imm3) {
                    1 + rng.range(255) as u16
                } else {
                    rng.range(256) as u16
                };
                buf.h32(
                    0xf010 | (i << 10) | (op << 5) | rn,
                    (imm3 << 12) | (15 << 8) | imm8,
                );
            }
        },
        // 16-bit high-register ADD / CMP / MOV (0x4400 / 0x4500 / 0x4600) and narrow ADR (0xa000)
        16 => match rng.range(4) {
            0 => {
                let d_hi = (rd >> 3) & 1;
                buf.h16(0x4400 | (d_hi << 7) | (rm << 3) | (rd & 7));
            }
            1 => {
                // ARMv7-M §A7.7.28: CMP T2 (0x4500) requires at least one high register (>= 8).
                let hi_n = if rn < 8 && rm < 8 {
                    8 + rng.range(2) as u16
                } else {
                    rn
                };
                let n_hi = (hi_n >> 3) & 1;
                buf.h16(0x4500 | (n_hi << 7) | (rm << 3) | (hi_n & 7));
            }
            2 => {
                let d_hi = (rd >> 3) & 1;
                buf.h16(0x4600 | (d_hi << 7) | (rm << 3) | (rd & 7));
            }
            _ => {
                let imm8 = rng.range(256) as u16;
                buf.h16(0xa000 | (lo_d << 8) | imm8); // ADR Rd, label
            }
        },
        // 16-bit narrow MOVS / CMP / ADDS / SUBS imm8
        17 => {
            let op = rng.range(4) as u16;
            let imm8 = rng.range(256) as u16;
            buf.h16(0x2000 | (op << 11) | (lo_d << 8) | imm8);
        }
        _ => {
            let cond = rng.range(14) as u16;
            let mask = if rng.bool() {
                0x04 | (((cond & 1) ^ 1) << 3)
            } else {
                0x04 | ((cond & 1) << 3)
            };
            buf.h16(0xbf00 | (cond << 4) | mask);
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
        0 => {
            let op2 = match rng.range(4) {
                0 => 0x80,
                1 => 0x90,
                2 => 0xa0,
                _ => 0xb0,
            };
            buf.h32(0xfa80 | rn, 0xf000 | (rd << 8) | op2 | rm);
        }
        1..=3 => {
            let op1 = rng.range(6);
            const OP2S: &[u16] = &[0x00, 0x10, 0x20, 0x40, 0x50, 0x60];
            const HW1_BASE: &[u16] = &[0xfa90, 0xfaa0, 0xfae0, 0xfad0, 0xfa80, 0xfac0];
            let op2 = OP2S[rng.range(OP2S.len())];
            buf.h32(HW1_BASE[op1] | rn, 0xf000 | (rd << 8) | op2 | rm);
        }
        4 => {
            buf.h32(0xfaa0 | rn, 0xf080 | (rd << 8) | rm);
        }
        5 => match rng.range(4) {
            0 => {
                let sat = rng.range(32) as u16;
                let sh = u16::from(rng.bool());
                // sh=1 with shift=0 encodes SSAT16 (where sat must be < 16); ASR uses shift 1..31.
                let shift = if sh == 1 {
                    1 + rng.range(31) as u16
                } else {
                    rng.range(32) as u16
                };
                let imm3 = (shift >> 2) & 7;
                let imm2 = shift & 3;
                buf.h32(
                    0xf300 | (sh << 5) | rn,
                    (imm3 << 12) | (rd << 8) | (imm2 << 6) | sat,
                );
            }
            1 => {
                let sat = rng.range(32) as u16;
                let sh = u16::from(rng.bool());
                // sh=1 with shift=0 encodes USAT16; ASR uses shift 1..31.
                let shift = if sh == 1 {
                    1 + rng.range(31) as u16
                } else {
                    rng.range(32) as u16
                };
                let imm3 = (shift >> 2) & 7;
                let imm2 = shift & 3;
                buf.h32(
                    0xf380 | (sh << 5) | rn,
                    (imm3 << 12) | (rd << 8) | (imm2 << 6) | sat,
                );
            }
            2 => {
                let sat = rng.range(16) as u16;
                buf.h32(0xf320 | rn, (rd << 8) | sat);
            }
            _ => {
                let sat = rng.range(16) as u16;
                buf.h32(0xf3a0 | rn, (rd << 8) | sat);
            }
        },
        6 => {
            let acc = if rng.bool() { ra } else { 15 };
            buf.h32(0xfb70 | rn, (acc << 12) | (rd << 8) | rm);
        }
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
        8 => {
            let op = rng.range(6) as u16;
            let rot = rng.range(4) as u16;
            let src = if rng.bool() { rn } else { 15 };
            buf.h32(
                0xfa00 | (op << 4) | src,
                0xf080 | (rd << 8) | (rot << 4) | rm,
            );
        }
        _ => match rng.range(6) {
            0 => {
                let acc = if rng.bool() { ra } else { 15 };
                let nm = rng.range(4) as u16;
                buf.h32(0xfb10 | rn, (acc << 12) | (rd << 8) | (nm << 4) | rm);
            }
            1 => {
                let acc = if rng.bool() { ra } else { 15 };
                let m = rng.range(2) as u16;
                buf.h32(0xfb30 | rn, (acc << 12) | (rd << 8) | (m << 4) | rm);
            }
            2 => {
                let sub = u16::from(rng.bool());
                let x = u16::from(rng.bool());
                let acc = if rng.bool() { ra } else { 15 };
                buf.h32(
                    0xfb20 | (sub << 5) | rn,
                    (acc << 12) | (rd << 8) | (x << 4) | rm,
                );
            }
            3 => {
                let sub = u16::from(rng.bool());
                let round = u16::from(rng.bool());
                let acc = if sub == 1 || rng.bool() { ra } else { 15 };
                buf.h32(
                    0xfb50 | (sub << 4) | rn,
                    (acc << 12) | (rd << 8) | (round << 4) | rm,
                );
            }
            4 => {
                let rdlo = rng.range(9) as u16;
                let rdhi = rdlo + 1;
                let nm = rng.range(4) as u16;
                buf.h32(
                    0xfbc0 | rn,
                    (rdlo << 12) | (rdhi << 8) | 0x0080 | (nm << 4) | rm,
                );
            }
            _ => {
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

fn emit_fpu32(rng: &mut Rng, buf: &mut CodeBuf) {
    let sd = rng.range(16) as u16;
    let sn = rng.range(16) as u16;
    let sm = rng.range(16) as u16;
    let (vd, d) = s_bits(sd);
    let (vn, n) = s_bits(sn);
    let (vm, m) = s_bits(sm);

    match rng.range(12) {
        0..=1 => {
            let (hw1_op, hw2_op) = match rng.range(5) {
                0 => (0xee30, 0x0a00),
                1 => (0xee30, 0x0a40),
                2 => (0xee20, 0x0a00),
                3 => (0xee20, 0x0a40),
                _ => (0xee80, 0x0a00),
            };
            buf.h32(
                hw1_op | (d << 6) | vn,
                hw2_op | (vd << 12) | (n << 7) | (m << 5) | vm,
            );
        }
        2..=3 => {
            let (hw1_op, hw2_op) = match rng.range(8) {
                0 => (0xee00, 0x0a00),
                1 => (0xee00, 0x0a40),
                2 => (0xee10, 0x0a40),
                3 => (0xee10, 0x0a00),
                4 => (0xeea0, 0x0a00),
                5 => (0xeea0, 0x0a40),
                6 => (0xee90, 0x0a40),
                _ => (0xee90, 0x0a00),
            };
            buf.h32(
                hw1_op | (d << 6) | vn,
                hw2_op | (vd << 12) | (n << 7) | (m << 5) | vm,
            );
        }
        4 => {
            let (opc2, o3) = match rng.range(4) {
                0 => (0, 0x00c0),
                1 => (1, 0x0040),
                2 => (1, 0x00c0),
                _ => (0, 0x0040),
            };
            buf.h32(
                0xeeb0 | (d << 6) | opc2,
                0x0a00 | (vd << 12) | o3 | (m << 5) | vm,
            );
        }
        5 => {
            let op = u16::from(rng.bool());
            buf.h32(
                0xfe80 | (d << 6) | vn,
                0x0a00 | (vd << 12) | (n << 7) | (op << 6) | (m << 5) | vm,
            );
        }
        6 => {
            let cc = rng.range(4) as u16;
            buf.h32(
                0xfe00 | (d << 6) | (cc << 4) | vn,
                0x0a00 | (vd << 12) | (n << 7) | (m << 5) | vm,
            );
        }
        7 => match rng.range(2) {
            0 => {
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
                let rm_mode = rng.range(4) as u16;
                buf.h32(
                    0xfeb8 | (d << 6) | rm_mode,
                    0x0a40 | (vd << 12) | (m << 5) | vm,
                );
            }
        },
        8 => match rng.range(3) {
            0 => {
                let signed = u16::from(rng.bool());
                let round_zero = u16::from(rng.bool());
                buf.h32(
                    0xeebc | (d << 6) | signed,
                    0x0a40 | (vd << 12) | (round_zero << 7) | (m << 5) | vm,
                );
            }
            1 => {
                let rm_mode = rng.range(4) as u16;
                let signed = u16::from(rng.bool());
                buf.h32(
                    0xfebc | (d << 6) | rm_mode,
                    0x0a40 | (vd << 12) | (signed << 7) | (m << 5) | vm,
                );
            }
            _ => {
                let signed = u16::from(rng.bool());
                buf.h32(
                    0xeeb8 | (d << 6),
                    0x0a40 | (vd << 12) | (signed << 7) | (m << 5) | vm,
                );
            }
        },
        9 => {
            buf.h32(0xeeb4 | (d << 6), 0x0a40 | (vd << 12) | (m << 5) | vm);
            buf.h32(0xeef1, 0xfa10);
        }
        10 => {
            let rt = rng.range(10) as u16;
            let to_core = u16::from(rng.bool());
            buf.h32(0xee00 | (to_core << 4) | vn, 0x0a10 | (rt << 12) | (n << 7));
        }
        _ => {
            let dd = rng.range(8) as u16;
            if rng.bool() {
                buf.h32(0xeeb7, 0x0ac0 | (dd << 12) | (m << 5) | vm);
            } else {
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
        4 => {
            let (opc2, o3) = match rng.range(4) {
                0 => (0, 0x00c0),
                1 => (1, 0x0040),
                2 => (1, 0x00c0),
                _ => (0, 0x0040),
            };
            buf.h32(0xeeb0 | opc2, 0x0b00 | (dd << 12) | o3 | dm);
        }
        5 => {
            let op = u16::from(rng.bool());
            buf.h32(0xfe80 | dn, 0x0b00 | (dd << 12) | (op << 6) | dm);
        }
        6 => {
            let cc = rng.range(4) as u16;
            buf.h32(0xfe00 | (cc << 4) | dn, 0x0b00 | (dd << 12) | dm);
        }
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
        _ => {
            buf.h32(0xeeb4, 0x0b40 | (dd << 12) | dm);
            buf.h32(0xeef1, 0xfa10);
        }
    }
}

/// Extended FP modes: FPSCR RMode (RN/RP/RM/RZ) with VRINTR/VRINTX/VCVTR, fixed-point VCVT,
/// and VLDMIA/VSTMIA/VPUSH/VPOP register bank transfers.
fn emit_fp_mode(rng: &mut Rng, buf: &mut CodeBuf) {
    let sd = rng.range(16) as u16;
    let sm = rng.range(16) as u16;
    let (vd, d) = s_bits(sd);
    let (vm, m) = s_bits(sm);
    let dd = rng.range(12) as u16;
    let dm = rng.range(12) as u16;

    match rng.range(5) {
        // VRINTR / VRINTX (uses current FPSCR.RMode!) on f32 or f64
        0 => {
            let is_x = u16::from(rng.bool());
            let opc2 = 6 + is_x;
            if rng.bool() {
                buf.h32(
                    0xeeb0 | (d << 6) | opc2,
                    0x0a40 | (vd << 12) | (m << 5) | vm,
                );
            } else {
                buf.h32(0xeeb0 | opc2, 0x0b40 | (dd << 12) | dm);
            }
        }
        // VCVTR.{S32,U32}.{F32,F64} (uses current FPSCR.RMode!)
        1 => {
            let signed = u16::from(rng.bool());
            if rng.bool() {
                buf.h32(
                    0xeebc | (d << 6) | signed,
                    0x0a40 | (vd << 12) | (m << 5) | vm,
                );
            } else {
                buf.h32(0xeebc | (d << 6) | signed, 0x0b40 | (vd << 12) | dm);
            }
        }
        // Fixed-point VCVT between F32/F64 and S16/U16/S32/U32 (#fbits 1..15)
        2 => {
            let to_fixed = u16::from(rng.bool());
            let unsigned = u16::from(rng.bool());
            let sx = u16::from(rng.bool()); // 0 = 16-bit, 1 = 32-bit
            let max_fbits = if sx == 0 { 16 } else { 32 };
            let fbits = 1 + rng.range(max_fbits - 1) as u16;
            let imm = max_fbits as u16 - fbits;
            let imm4 = imm >> 1;
            let i_bit = imm & 1;
            let op = (to_fixed << 2) | (1 << 1) | unsigned;
            // Encoding T1: 1110 1110 1 D 11 1 op[2:0] | Vd 101 sf sx 1 i imm4
            if rng.bool() {
                // F32
                buf.h32(
                    0xeeb8 | (d << 6) | op,
                    0x0a40 | (vd << 12) | (sx << 7) | (i_bit << 5) | imm4,
                );
            } else {
                // F64
                buf.h32(
                    0xeeb8 | op,
                    0x0b40 | (dd << 12) | (sx << 7) | (i_bit << 5) | imm4,
                );
            }
        }
        // Balanced VPUSH / VPOP {s0..sN} or {d0..dN}
        3 => {
            let count = 1 + rng.range(4) as u16;
            if rng.bool() {
                buf.h32(0xed2d, 0x0a00 | count); // VPUSH {s0..}
                buf.h32(0xecbd, 0x0a00 | count); // VPOP  {s0..}
            } else {
                buf.h32(0xed2d, 0x0b00 | (count * 2)); // VPUSH {d0..}
                buf.h32(0xecbd, 0x0b00 | (count * 2)); // VPOP  {d0..}
            }
        }
        // VLDMIA / VSTMIA on [r11] (no writeback, 1..4 words/doubles)
        _ => {
            let load = u16::from(rng.bool());
            let count = 1 + rng.range(4) as u16;
            if rng.bool() {
                buf.h32(0xec8b | (load << 4), 0x0a00 | count);
            } else {
                buf.h32(0xec8b | (load << 4), 0x0b00 | (count * 2));
            }
        }
    }
}

fn emit_mem(rng: &mut Rng, buf: &mut CodeBuf) {
    let rt = rng.range(8) as u16;
    match rng.range(8) {
        0..=1 => {
            let off = (rng.range(15) * 4) as u16;
            let op = match rng.range(8) {
                0 => 0xf8d0,
                1 => 0xf8c0,
                2 => 0xf8b0,
                3 => 0xf8a0,
                4 => 0xf890,
                5 => 0xf880,
                6 => 0xf9b0,
                _ => 0xf990,
            };
            buf.h32(op | 11, (rt << 12) | off);
        }
        2 => {
            let rt2 = (rt + 1) & 7;
            let off_words = rng.range(14) as u16;
            let load = u16::from(rng.bool());
            buf.h32(
                0xe9c0 | (load << 4) | 11,
                (rt << 12) | (rt2 << 8) | off_words,
            );
        }
        3 => {
            let load = u16::from(rng.bool());
            let mask = 3 | ((rng.u32() as u16) & 0x00ff);
            buf.h32(0xe880 | (load << 4) | 11, mask);
        }
        4 => {
            let off_words = rng.range(15) as u16;
            let rd_status = (rt + 1) & 7;
            let val_reg = (rt + 2) & 7;
            buf.h32(0xe85b, (rt << 12) | 0x0f00 | off_words);
            if rng.bool() {
                buf.h32(0xf3bf, 0x8f2f); // CLREX
            }
            buf.h32(0xe84b, (val_reg << 12) | (rd_status << 8) | off_words);
        }
        5 => {
            let half = u16::from(rng.bool());
            let rd_status = (rt + 1) & 7;
            let val_reg = (rt + 2) & 7;
            let subop = 4 + half;
            buf.h32(0xe8db, (rt << 12) | 0x0f0f | (subop << 4));
            if rng.bool() {
                buf.h32(0xf3bf, 0x8f2f);
            }
            buf.h32(0xe8cb, (val_reg << 12) | 0x0f00 | (subop << 4) | rd_status);
        }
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
        _ => {
            buf.h32(0xf89b, 0xf000); // PLD [r11, #0]
            buf.h16(0xb40f); // PUSH {r0-r3}
            buf.h16(0xbc0f); // POP {r0-r3}
        }
    }
}

/// Unaligned LDR/STR/LDRH/STRH/LDRSH on normal DTCM (offset 1, 2, or 3 mod 4) + pre/post-indexed.
fn emit_unaligned(rng: &mut Rng, buf: &mut CodeBuf) {
    let rt = rng.range(8) as u16;
    let base = (rng.range(12) * 4) as u16;
    let unalign = 1 + rng.range(3) as u16; // +1, +2, +3
    let off = base + unalign;
    let op = match rng.range(5) {
        0 => 0xf8d0, // LDR.W (unaligned)
        1 => 0xf8c0, // STR.W (unaligned)
        2 => 0xf8b0, // LDRH.W (unaligned)
        3 => 0xf8a0, // STRH.W (unaligned)
        _ => 0xf9b0, // LDRSH.W (unaligned)
    };
    buf.h32(op | 11, (rt << 12) | off);
}

fn emit_sys(rng: &mut Rng, buf: &mut CodeBuf) {
    let rd = rng.range(8) as u16;
    let rn = rng.range(8) as u16;
    match rng.range(4) {
        0 => {
            let sysm = if rng.bool() { 0x11 } else { 0x12 };
            buf.h32(0xf380 | rn, 0x8800 | sysm);
            buf.h32(0xf3ef, 0x8011 | (rd << 8));
        }
        1 => {
            buf.h32(0xf3ef, 0x8000 | (rd << 8));
        }
        2 => {
            let nz = u16::from(rng.bool());
            buf.h16(0xb100 | (nz << 11) | rn);
            buf.h16(0x3001 | (rd << 8));
        }
        _ => {
            let cond = rng.range(14) as u16;
            buf.h16(0xd000 | (cond << 8));
            buf.h16(0x3007 | (rd << 8));
        }
    }
}

/// Full 1..4-instruction IT blocks mixing narrow ALU (flag suppression!), narrow CMP
/// (mid-IT flag update!), wide ALU, DSP, FPU, and memory accesses.
fn emit_it_block(rng: &mut Rng, buf: &mut CodeBuf) {
    let cond = rng.range(14) as u16;
    let c0 = cond & 1;
    // Choose 1..=4 instructions in the IT block, capping so the entire block fits before `bx lr`.
    let max_n = ((30usize.saturating_sub(buf.len + 2)) / 4).clamp(1, 4);
    let n = 1 + rng.range(max_n);
    let mask: u16 = match n {
        1 => 0x08,
        2 => {
            let b3 = if rng.bool() { c0 } else { c0 ^ 1 };
            (b3 << 3) | 0x04
        }
        3 => {
            let b3 = if rng.bool() { c0 } else { c0 ^ 1 };
            let b2 = if rng.bool() { c0 } else { c0 ^ 1 };
            (b3 << 3) | (b2 << 2) | 0x02
        }
        _ => {
            let b3 = if rng.bool() { c0 } else { c0 ^ 1 };
            let b2 = if rng.bool() { c0 } else { c0 ^ 1 };
            let b1 = if rng.bool() { c0 } else { c0 ^ 1 };
            (b3 << 3) | (b2 << 2) | (b1 << 1) | 0x01
        }
    };
    buf.h16(0xbf00 | (cond << 4) | mask);

    for _ in 0..n {
        let rd = rng.range(8) as u16;
        let rn = rng.range(8) as u16;
        let rm = rng.range(8) as u16;
        match rng.range(8) {
            // Narrow 16-bit ADD/SUB/MOV/LSL (MUST NOT update APSR flags inside IT!)
            0 => {
                let sub = u16::from(rng.bool());
                buf.h16(0x1800 | (sub << 9) | (rm << 6) | (rn << 3) | rd);
            }
            1 => {
                let imm8 = rng.range(256) as u16;
                // MOV (0), ADD (2), SUB (3) imm8 (flag-suppressed in IT)
                let op = [0u16, 2, 3][rng.range(3)];
                buf.h16(0x2000 | (op << 11) | (rd << 8) | imm8);
            }
            2 => {
                // Narrow 16-bit bitwise/shift/mul (AND, EOR, LSL, LSR, ASR, ORR, BIC, MVN)
                const OPS: &[u16] = &[0, 1, 2, 3, 4, 12, 13, 14, 15];
                let op = OPS[rng.range(OPS.len())];
                buf.h16(0x4000 | (op << 6) | (rm << 3) | rd);
            }
            // Narrow CMP inside IT (DOES update APSR flags when condition passes!)
            3 => {
                if rng.bool() {
                    let imm8 = rng.range(256) as u16;
                    buf.h16(0x2800 | (rd << 8) | imm8);
                } else {
                    buf.h16(0x4280 | (rm << 3) | rd);
                }
            }
            // Wide 32-bit ALU (ADD/SUB/EOR/ORR with S=0 or S=1)
            4 => {
                const OPS: &[u16] = &[0, 2, 4, 8, 13];
                let op = OPS[rng.range(OPS.len())];
                let s = u16::from(rng.bool());
                buf.h32(0xea00 | (op << 5) | (s << 4) | rn, (rd << 8) | rm);
            }
            // Conditional DSP (QADD / SADD16 / UQADD8)
            5 => match rng.range(3) {
                0 => buf.h32(0xfa80 | rn, 0xf080 | (rd << 8) | rm), // QADD
                1 => buf.h32(0xfa90 | rn, 0xf000 | (rd << 8) | rm), // SADD16
                _ => buf.h32(0xfa80 | rn, 0xf050 | (rd << 8) | rm), // UQADD8
            },
            // Conditional FPU (VADD.F32 / VSUB.F32 / VMUL.F32 / VABS.F32 / VNEG.F32)
            6 => {
                let sd = rng.range(16) as u16;
                let sn = rng.range(16) as u16;
                let sm = rng.range(16) as u16;
                let (vd, d) = s_bits(sd);
                let (vn, n_bit) = s_bits(sn);
                let (vm, m_bit) = s_bits(sm);
                match rng.range(4) {
                    0 => buf.h32(
                        0xee30 | (d << 6) | vn,
                        0x0a00 | (vd << 12) | (n_bit << 7) | (m_bit << 5) | vm,
                    ),
                    1 => buf.h32(
                        0xee30 | (d << 6) | vn,
                        0x0a40 | (vd << 12) | (n_bit << 7) | (m_bit << 5) | vm,
                    ),
                    2 => buf.h32(
                        0xee20 | (d << 6) | vn,
                        0x0a00 | (vd << 12) | (n_bit << 7) | (m_bit << 5) | vm,
                    ),
                    _ => buf.h32(
                        0xeeb0 | (d << 6),
                        0x0ac0 | (vd << 12) | (m_bit << 5) | vm, // VABS.F32
                    ),
                }
            }
            // Conditional LDR.W / STR.W on [r11, #off]
            _ => {
                let off = (rng.range(15) * 4) as u16;
                let op = if rng.bool() { 0xf8db } else { 0xf8cb };
                buf.h32(op, (rd << 12) | off);
            }
        }
    }
}

/// Advanced memory addressing: pre/post-indexed, negative offset, shifted register offset,
/// unprivileged (`LDRT`/`STRT`...), `LDRD`/`STRD` indexed, `LDMDB`/`STMDB`, writeback `LDM`/`STM`,
/// narrow `LDMIA`/`STMIA`, and `PLI`/`PLD`.
fn emit_mem_adv(rng: &mut Rng, buf: &mut CodeBuf) {
    // Keep r8 as a safe working base initialized from r10 (SCRATCH_MEM + 32) so multi-step
    // writeback never drifts outside [SCRATCH_MEM, SCRATCH_MEM + 64).
    let rt = rng.range(8) as u16;
    match rng.range(8) {
        // Pre-indexed / Post-indexed / Negative-offset single transfers around r10 (+32)
        0..=1 => {
            buf.h16(0x46d0); // mov r8, r10  (r8 = SCRATCH_MEM + 32)
            let op = match rng.range(8) {
                0 => 0xf850, // LDR
                1 => 0xf840, // STR
                2 => 0xf830, // LDRH
                3 => 0xf820, // STRH
                4 => 0xf810, // LDRB
                5 => 0xf800, // STRB
                6 => 0xf910, // LDRSB
                _ => 0xf930, // LDRSH
            };
            let imm8 = (rng.range(7) * 4) as u16; // 0..=24 (fits in +/-32)
            let mode = match rng.range(5) {
                0 => 0x0c00, // negative offset [r8, #-imm8]
                1 => 0x0f00, // pre-index + [r8, #+imm8]!
                2 => 0x0d00, // pre-index - [r8, #-imm8]!
                3 => 0x0b00, // post-index + [r8], #+imm8
                _ => 0x0900, // post-index - [r8], #-imm8
            };
            buf.h32(op | 8, (rt << 12) | mode | imm8);
        }
        // Register-indexed shifted [r11, rm, LSL #0..3]
        2 => {
            let rm = (rt + 1) & 7;
            let shift = rng.range(4) as u16;
            let max_idx = (56 >> shift).max(1) as usize;
            let idx = rng.range(max_idx) as u16;
            buf.h16(0x2000 | (rm << 8) | idx); // movs rm, #idx
            let op = match rng.range(8) {
                0 => 0xf850,
                1 => 0xf840,
                2 => 0xf830,
                3 => 0xf820,
                4 => 0xf810,
                5 => 0xf800,
                6 => 0xf910,
                _ => 0xf930,
            };
            buf.h32(op | 11, (rt << 12) | (shift << 4) | rm);
        }
        // Unprivileged LDRT/STRT/LDRHT/STRHT/LDRBT/STRBT/LDRSBT/LDRSHT on [r11, #off]
        3 => {
            let off = (rng.range(15) * 4) as u16;
            let op = match rng.range(8) {
                0 => 0xf850,
                1 => 0xf840,
                2 => 0xf830,
                3 => 0xf820,
                4 => 0xf810,
                5 => 0xf800,
                6 => 0xf910,
                _ => 0xf930,
            };
            buf.h32(op | 11, (rt << 12) | 0x0e00 | off);
        }
        // LDRD / STRD with negative offset, Pre-index, or Post-index on r8 (= r10)
        4 => {
            buf.h16(0x46d0); // mov r8, r10
            let rt2 = (rt + 1) & 7;
            let load = u16::from(rng.bool());
            let off_words = rng.range(6) as u16; // 0..=20 bytes
            let puw = match rng.range(5) {
                0 => 0x0100, // P=1, U=0, W=0 (negative offset)
                1 => 0x01a0, // P=1, U=1, W=1 (pre +)
                2 => 0x0120, // P=1, U=0, W=1 (pre -)
                3 => 0x00a0, // P=0, U=1, W=1 (post +)
                _ => 0x0020, // P=0, U=0, W=1 (post -)
            };
            buf.h32(
                0xe840 | puw | (load << 4) | 8,
                (rt << 12) | (rt2 << 8) | off_words,
            );
        }
        // LDMDB / STMDB (decrement before, with or without writeback) on r8 (= r10)
        5 => {
            buf.h16(0x46d0); // mov r8, r10
            let load = u16::from(rng.bool());
            let wb = u16::from(rng.bool());
            // At most 6 registers from r0..r7 (<= 24 bytes below SCRATCH_MEM + 32)
            let mask = 3 | ((rng.u32() as u16) & 0x003f);
            buf.h32(0xe900 | (wb << 5) | (load << 4) | 8, mask);
        }
        // LDMIA! / STMIA! (wide writeback on r8 = r11) or narrow 16-bit LDMIA/STMIA
        6 => {
            if rng.bool() {
                buf.h16(0x46d8); // mov r8, r11
                let load = u16::from(rng.bool());
                let mask = 3 | ((rng.u32() as u16) & 0x007f);
                buf.h32(0xe8a0 | (load << 4) | 8, mask);
            } else {
                buf.h16(0x46d8); // mov r8, r11
                buf.h16(0x4647); // mov r7, r8  (narrow base must be r0..r7)
                let load = u16::from(rng.bool());
                // Narrow LDMIA/STMIA r7!, {r0..r6 subset}: keep r7 out of mask so no edge ambiguity
                let mask = 1 | ((rng.u32() as u16) & 0x003f);
                buf.h16(0xc000 | (load << 11) | (7 << 8) | mask);
            }
        }
        // PLI / PLD preload hints (immediate, negative offset, register offset)
        _ => {
            buf.h32(0xf99b, 0xf008); // PLI [r11, #8]
            buf.h32(0xf81a, 0xfc04); // PLD [r10, #-4]
            buf.h16(0x2004); // movs r0, #4
            buf.h32(0xf91b, 0xf010); // PLI [r11, r0, lsl #1]
        }
    }
}

/// Advanced FPv5-D16: `VMOV` immediate (all 256 `VFPExpandImm` constants), 2-core-register `VMOV`,
/// `VCMP`/`VCMPE` `#0.0`, directed `F64 -> int` (`VCVTA`/`N`/`P`/`M`), negative-offset `VLDR`/`VSTR`,
/// `VLDMDB`/`VSTMDB` and writeback `VLDMIA!`/`VSTMIA!`, and `VMRS`/`VMSR` core transfers.
fn emit_fpu_adv(rng: &mut Rng, buf: &mut CodeBuf) {
    let sd = rng.range(16) as u16;
    let (vd, d) = s_bits(sd);
    let dd = rng.range(12) as u16;
    let dm = rng.range(12) as u16;

    match rng.range(7) {
        // VMOV.F32 / VMOV.F64 #imm8 (VFPExpandImm)
        0 => {
            let imm8 = rng.range(256) as u16;
            let imm4h = imm8 >> 4;
            let imm4l = imm8 & 0xf;
            if rng.bool() {
                buf.h32(0xeeb0 | (d << 6) | imm4h, 0x0a00 | (vd << 12) | imm4l);
            } else {
                buf.h32(0xeeb0 | imm4h, 0x0b00 | (dd << 12) | imm4l);
            }
        }
        // VMOV between two core registers and Dm or Sm, Sm+1
        1 => {
            let to_core = u16::from(rng.bool());
            let rt = rng.range(8) as u16;
            let rt2 = (rt + 1 + rng.range(7) as u16) & 7; // guaranteed rt != rt2
            if rng.bool() {
                let s_start = rng.range(30) as u16;
                let (vm, m) = s_bits(s_start);
                buf.h32(
                    0xec40 | (to_core << 4) | rt2,
                    0x0a10 | (rt << 12) | (m << 5) | vm,
                );
            } else {
                buf.h32(0xec40 | (to_core << 4) | rt2, 0x0b10 | (rt << 12) | dm);
            }
        }
        // VCMP / VCMPE with #0.0 (F32 or F64) + VMRS APSR_nzcv, FPSCR
        2 => {
            let signaling = u16::from(rng.bool());
            if rng.bool() {
                buf.h32(0xeeb5 | (d << 6), 0x0a40 | (vd << 12) | (signaling << 7));
            } else {
                buf.h32(0xeeb5, 0x0b40 | (dd << 12) | (signaling << 7));
            }
            buf.h32(0xeef1, 0xfa10);
        }
        // Directed F64 -> S32/U32 (VCVTA / VCVTN / VCVTP / VCVTM .S32/.U32.F64)
        3 => {
            let rm_mode = rng.range(4) as u16;
            let signed = u16::from(rng.bool());
            buf.h32(
                0xfebc | (d << 6) | rm_mode,
                0x0b40 | (vd << 12) | (signed << 7) | dm,
            );
        }
        // Negative-offset VLDR / VSTR on r10 (SCRATCH_MEM + 32)
        4 => {
            let load = u16::from(rng.bool());
            let off_words = rng.range(7) as u16; // -24..=0 bytes
            if rng.bool() {
                buf.h32(
                    0xed00 | (d << 6) | (load << 4) | 10,
                    0x0a00 | (vd << 12) | off_words,
                );
            } else {
                buf.h32(0xed00 | (load << 4) | 10, 0x0b00 | (dd << 12) | off_words);
            }
        }
        // VLDMDB! / VSTMDB! (on r8 = r10) or VLDMIA! / VSTMIA! (on r8 = r11)
        5 => {
            let load = u16::from(rng.bool());
            let count = 1 + rng.range(4) as u16;
            if rng.bool() {
                // VLDMDB! / VSTMDB! (P=1, U=0, W=1 -> 0xed20) on r8 = r10 (up to 32 bytes below +32)
                buf.h16(0x46d0); // mov r8, r10
                if rng.bool() {
                    buf.h32(0xed28 | (load << 4), 0x0a00 | count);
                } else {
                    buf.h32(0xed28 | (load << 4), 0x0b00 | (count * 2));
                }
            } else {
                // VLDMIA! / VSTMIA! (P=0, U=1, W=1 -> 0xeca0) on r8 = r11
                buf.h16(0x46d8); // mov r8, r11
                if rng.bool() {
                    buf.h32(0xeca8 | (load << 4), 0x0a00 | count);
                } else {
                    buf.h32(0xeca8 | (load << 4), 0x0b00 | (count * 2));
                }
            }
        }
        // VMRS Rt, FPSCR (masked to NZCV) + VMSR FPSCR, Rt
        _ => {
            let rt = rng.range(8) as u16;
            buf.h32(0xeef1, 0x0a10 | (rt << 12)); // VMRS rt, FPSCR
            // Keep only NZCV (bits 31:28) so unmodeled cumulative exception bits don't diverge
            buf.h32(0xf000 | rt, 0x000f | (rt << 8)); // AND rt, rt, #0x0f (zeroes non-NZCV)
            buf.h32(0xea4f, 0x7000 | (rt << 8) | rt); // LSL rt, rt, #28 -> NZCV bits
            buf.h32(0xeee1, 0x0a10 | (rt << 12)); // VMSR FPSCR, rt
        }
    }
}

/// Branches (`TBB`/`TBH`, wide `B.W` T3/T4, `BL` + `BX LR`, and `DMB`/`DSB`/`ISB` barriers).
fn emit_branch_snippet(rng: &mut Rng) -> ([u8; 32], u32) {
    let mut buf = CodeBuf::new();
    match rng.range(5) {
        0 => {
            let idx = rng.range(4) as u16;
            buf.h16(0x2000 | idx); // movs r0, #idx
            buf.h32(0xe8df, 0xf000); // tbb [pc, r0]
            buf.h16(0x0402); // entries 0, 1: 2, 4
            buf.h16(0x0806); // entries 2, 3: 6, 8
            buf.h16(0x3101);
            buf.h16(0x4770);
            buf.h16(0x3102);
            buf.h16(0x4770);
            buf.h16(0x3103);
            buf.h16(0x4770);
            buf.h16(0x3104);
            buf.h16(0x4770);
        }
        1 => {
            let idx = rng.range(4) as u16;
            buf.h16(0x2000 | idx);
            buf.h32(0xe8df, 0xf010); // tbh [pc, r0, lsl #1]
            buf.h16(4);
            buf.h16(6);
            buf.h16(8);
            buf.h16(10);
            buf.h16(0x320b);
            buf.h16(0x4770);
            buf.h16(0x3216);
            buf.h16(0x4770);
            buf.h16(0x3221);
            buf.h16(0x4770);
            buf.h16(0x322c);
            buf.h16(0x4770);
        }
        // Conditional B.W (T3) forward jump + unconditional B.W (T4) forward jump
        2 => {
            let cond = rng.range(14) as u16;
            // 00: b<cond>.w +8 (target = 0x04 + 8 = 0x0c)
            //     T3: 11110 S cond imm6 | 10 J1 0 J2 imm11 -> imm11 = 4 (offset = 8)
            buf.h32(0xf000 | (cond << 6), 0x8004);
            // 04: adds r1, #5 (2B)
            buf.h16(0x3105);
            // 06: b.w +6 (target = 0x0a + 6 = 0x10)
            //     T4: 11110 S imm10 | 10 J1 1 J2 imm11 -> J1=1, J2=1, S=0, imm11=3 (offset = 6)
            buf.h32(0xf000, 0xb803);
            // 0a: nop (2B)
            buf.h16(0xbf00);
            // 0c: adds r1, #13 (2B)
            buf.h16(0x310d);
            // 0e: adds r2, #3 (2B)
            buf.h16(0x3203);
            // 10: bx lr
            buf.h16(0x4770);
        }
        // BL local subroutine + BX LR (saves/restores snippet LR on isolated scratch stack)
        3 => {
            let imm = 1 + rng.range(127) as u16;
            // 00: push {r4, lr}  (2B)
            buf.h16(0xb510);
            // 02: bl +4          (4B -> PC=0x06, target = 0x06 + 4 = 0x0a)
            //     T1: 11110 S imm10 | 11 J1 1 J2 imm11 -> J1=1, J2=1, S=0, imm11=2 (offset=4)
            buf.h32(0xf000, 0xf802);
            // 06: adds r3, #7    (2B)
            buf.h16(0x3307);
            // 08: pop {r4, pc}   (2B -> returns to trampoline!)
            buf.h16(0xbd10);
            // 0a: adds r0, #imm  (2B)
            buf.h16(0x3000 | imm);
            // 0c: eors r0, r1    (2B)
            buf.h16(0x4048);
            // 0e: bx lr          (2B -> returns to 0x06)
            buf.h16(0x4770);
        }
        // DMB / DSB / ISB memory barriers interleaved with ALU
        _ => {
            let imm = 1 + rng.range(63) as u16;
            buf.h16(0x3000 | imm); // adds r0, #imm
            buf.h32(0xf3bf, 0x8f5f); // dmb sy
            buf.h16(0x3100 | imm); // adds r1, #imm
            buf.h32(0xf3bf, 0x8f4f); // dsb sy
            buf.h16(0x3200 | imm); // adds r2, #imm
            buf.h32(0xf3bf, 0x8f6f); // isb sy
            buf.h16(0x4770); // bx lr
        }
    }
    buf.finish_raw()
}

/// Deterministically generate case `index` for `(seed, category)`.
pub fn generate_case(seed: u64, category: u32, index: u32) -> IsaCase {
    let mut rng = Rng::for_case(seed, index);
    let mut case = IsaCase::default();
    for r in &mut case.regs {
        *r = rng.int_val();
    }
    case.regs[10] = SCRATCH_MEM + 32;
    case.regs[11] = SCRATCH_MEM;
    case.apsr = (rng.u32() & 0xf800_0000) | (rng.u32() & 0x000f_0000);

    let chosen = if category == CAT_ALL {
        match rng.range(24) {
            0..=3 => CAT_ALU,
            4..=7 => CAT_DSP,
            8..=9 => CAT_FPU32,
            10..=11 => CAT_FPU64,
            12..=13 => CAT_MEM,
            14..=15 => CAT_FP_MODE,
            16 => CAT_SYS,
            17 => CAT_BRANCH,
            18 => CAT_UNALIGNED,
            19..=20 => CAT_IT_BLOCK,
            21..=22 => CAT_MEM_ADV,
            _ => CAT_FPU_ADV,
        }
    } else {
        category
    };

    // In CAT_FP_MODE, also randomize FPSCR.RMode (bits 23:22 = RN/RP/RM/RZ)!
    // In other categories keep RMode=0 (default round-to-nearest-even) so regular FPU ops
    // match Keel's default rounding contract.
    let rmode = if chosen == CAT_FP_MODE {
        (rng.range(4) as u32) << 22
    } else {
        0
    };
    case.fpscr = (rng.u32() & 0xf000_0000) | rmode;

    if chosen == CAT_FPU64 || ((chosen == CAT_FP_MODE || chosen == CAT_FPU_ADV) && rng.bool()) {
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
    case.basepri = if chosen == CAT_SYS {
        (rng.range(16) as u32) << 4
    } else {
        0
    };

    if chosen == CAT_BRANCH {
        let (code, code_len) = emit_branch_snippet(&mut rng);
        case.code = code;
        case.code_len = code_len;
        return case;
    }

    let n_insts = match chosen {
        CAT_SYS | CAT_IT_BLOCK | CAT_MEM_ADV | CAT_FPU_ADV => 1,
        CAT_MEM | CAT_UNALIGNED | CAT_FP_MODE => 1 + rng.range(2),
        _ => 1 + rng.range(4),
    };
    let mut buf = CodeBuf::new();
    for _ in 0..n_insts {
        if buf.len + 12 > 30 {
            break;
        }
        match chosen {
            CAT_ALU => emit_alu(&mut rng, &mut buf),
            CAT_DSP => emit_dsp(&mut rng, &mut buf),
            CAT_FPU32 => emit_fpu32(&mut rng, &mut buf),
            CAT_FPU64 => emit_fpu64(&mut rng, &mut buf),
            CAT_MEM => emit_mem(&mut rng, &mut buf),
            CAT_SYS => emit_sys(&mut rng, &mut buf),
            CAT_FP_MODE => emit_fp_mode(&mut rng, &mut buf),
            CAT_UNALIGNED => emit_unaligned(&mut rng, &mut buf),
            CAT_IT_BLOCK => emit_it_block(&mut rng, &mut buf),
            CAT_MEM_ADV => emit_mem_adv(&mut rng, &mut buf),
            CAT_FPU_ADV => emit_fpu_adv(&mut rng, &mut buf),
            _ => emit_alu(&mut rng, &mut buf),
        }
    }
    let (code, code_len) = buf.finish();
    case.code = code;
    case.code_len = code_len;
    case
}
