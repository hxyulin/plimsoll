//! Host-side wrapper over the shared `#![no_std]` `hw-diff-gen` Cortex-M7 ISA fuzzer.
//!
//! Guarantees 100% identical snippet generation and chunk digest hashing between the host
//! Keel reference runner and the bare-metal STM32H723 on-chip streaming engine.

use hw_diff_gen::{
    CAT_ALL, CAT_ALU, CAT_BRANCH, CAT_DSP, CAT_FP_MODE, CAT_FPU_ADV, CAT_FPU32, CAT_FPU64,
    CAT_IT_BLOCK, CAT_MEM, CAT_MEM_ADV, CAT_SYS, CAT_UNALIGNED, IsaCase, f32_is_nan, f64_is_nan,
    generate_case,
};
use keel_disasm::thumb::decode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    All,
    Alu,
    Dsp,
    Fpu32,
    Fpu64,
    Mem,
    Sys,
    FpMode,
    Branch,
    Unaligned,
    ItBlock,
    MemAdv,
    FpuAdv,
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
            "fp-mode" => Ok(Self::FpMode),
            "branch" => Ok(Self::Branch),
            "unaligned" => Ok(Self::Unaligned),
            "it-block" => Ok(Self::ItBlock),
            "mem-adv" => Ok(Self::MemAdv),
            "fpu-adv" => Ok(Self::FpuAdv),
            _ => Err(format!(
                "unknown category '{s}' (expected all|alu|dsp|fpu32|fpu64|mem|sys|fp-mode|branch|unaligned|it-block|mem-adv|fpu-adv)"
            )),
        }
    }

    pub fn as_u32(self) -> u32 {
        match self {
            Self::All => CAT_ALL,
            Self::Alu => CAT_ALU,
            Self::Dsp => CAT_DSP,
            Self::Fpu32 => CAT_FPU32,
            Self::Fpu64 => CAT_FPU64,
            Self::Mem => CAT_MEM,
            Self::Sys => CAT_SYS,
            Self::FpMode => CAT_FP_MODE,
            Self::Branch => CAT_BRANCH,
            Self::Unaligned => CAT_UNALIGNED,
            Self::ItBlock => CAT_IT_BLOCK,
            Self::MemAdv => CAT_MEM_ADV,
            Self::FpuAdv => CAT_FPU_ADV,
        }
    }
}

pub fn generate_range(seed: u64, cat: Category, start: u32, count: usize) -> Vec<IsaCase> {
    let cat_id = cat.as_u32();
    (0..count)
        .map(|i| generate_case(seed, cat_id, start + i as u32))
        .collect()
}

pub fn disassemble_snippet(code: &[u8], len: u32) -> String {
    let mut parts = Vec::new();
    let mut off = 0usize;
    let end = (len as usize).min(code.len());
    while off < end {
        match decode(&code[off..end], off as u64) {
            Some(inst) => {
                parts.push(format!("{off:02x}: {:?}", inst.operation()));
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
    const APSR_MASK: u32 = 0xf80f_0000;
    if (sim.apsr & APSR_MASK) != (hw.apsr & APSR_MASK) {
        diffs.push(format!(
            "APSR: sim={:#010x} hw={:#010x} (diff={:#010x})",
            sim.apsr & APSR_MASK,
            hw.apsr & APSR_MASK,
            (sim.apsr ^ hw.apsr) & APSR_MASK
        ));
    }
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
