//! Persistent halt-free MEM-AP SWD bridge using Verlet's patched `probe-rs` fork.
//!
//! Keeps one CMSIS-DAP MEM-AP interface open for the lifetime of an `hw-diff` session,
//! eliminating per-command `probe-rs` process startup, CPU halts, and SSH round trips
//! during mailbox polling.
//!
//! Binary stdin/stdout protocol (little-endian):
//! - Request:  `[op: u8][len: u32][payload: len bytes]`
//! - Response: `[status: u8 (0=ok, 1=err)][len: u32][payload: len bytes]`
//!   - `OP_READ  = 1`: req `[addr: u32][nbytes: u32]` -> resp `[nbytes bytes]`
//!   - `OP_WRITE = 2`: req `[addr: u32][bytes...]` -> resp `[]`
//!   - `OP_EXEC  = 3`: req `[cmd: u32][arg0: u32][out_elem: u32][payload_in...]`
//!     -> resp `[header: 48 bytes][out_payload...]`

use std::env;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use probe_rs::architecture::arm::FullyQualifiedApAddress;
use probe_rs::architecture::arm::dp::DpAddress;
use probe_rs::config::{DebugSequence, Registry};
use probe_rs::probe::list::Lister;
use probe_rs::probe::{DebugProbeSelector, WireProtocol};

const MAILBOX: u32 = 0x2000_0000;
const PAYLOAD: u32 = 0x2000_0100;

const OP_READ: u8 = 1;
const OP_WRITE: u8 = 2;
const OP_EXEC: u8 = 3;

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn read_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
}

fn write_response(out: &mut impl Write, status: u8, payload: &[u8]) -> io::Result<()> {
    out.write_all(&[status])?;
    out.write_all(&(payload.len() as u32).to_le_bytes())?;
    out.write_all(payload)?;
    out.flush()
}

fn main() -> ExitCode {
    if let Err(e) = run() {
        eprintln!("hw-diff-bridge error: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run() -> Result<(), String> {
    let mut probe_sel = String::new();
    let mut chip = String::from("STM32H723VG");
    let mut speed_khz: u32 = 10_000;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--probe" => probe_sel = args.next().ok_or("missing --probe")?,
            "--chip" => chip = args.next().ok_or("missing --chip")?,
            "--speed" => {
                speed_khz = args
                    .next()
                    .ok_or("missing --speed")?
                    .parse()
                    .map_err(|_| "invalid --speed")?;
            }
            other => return Err(format!("unknown arg '{other}'")),
        }
    }

    let lister = Lister::new();
    let mut probe = if probe_sel.is_empty() {
        let probes = lister.list_all();
        probes
            .first()
            .ok_or("no debug probes found")?
            .open()
            .map_err(|e| format!("open probe: {e}"))?
    } else {
        let sel: DebugProbeSelector = probe_sel
            .parse()
            .map_err(|e| format!("invalid probe selector '{probe_sel}': {e}"))?;
        lister
            .open(sel)
            .map_err(|e| format!("open probe {probe_sel}: {e}"))?
    };

    probe
        .select_protocol(WireProtocol::Swd)
        .map_err(|e| format!("select SWD: {e}"))?;
    if speed_khz > 0 {
        let _ = probe.set_speed(speed_khz);
    }

    let registry = Registry::from_builtin_families();
    let target = registry
        .get_target_by_name(&chip)
        .map_err(|e| format!("lookup target {chip}: {e}"))?;
    let DebugSequence::Arm(sequence) = target.debug_sequence else {
        return Err("target has no Arm debug sequence".into());
    };

    // Halt-free MEM-AP attachment (same strategy as Verlet).
    probe
        .attach_to_unspecified()
        .map_err(|e| format!("attach_to_unspecified: {e}"))?;
    let mut arm = probe
        .try_into_arm_debug_interface(sequence)
        .map_err(|(_, e)| format!("try_into_arm_debug_interface: {e}"))?;
    arm.select_debug_port(DpAddress::Default)
        .map_err(|e| format!("select_debug_port: {e}"))?;
    let ap = FullyQualifiedApAddress::v1_with_default_dp(0);
    let mut mem = arm
        .memory_interface(&ap)
        .map_err(|e| format!("memory_interface: {e}"))?;

    let mut stdin = BufReader::new(io::stdin().lock());
    let mut stdout = BufWriter::new(io::stdout().lock());

    loop {
        let mut hdr = [0u8; 5];
        match stdin.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("read stdin: {e}")),
        }
        let op = hdr[0];
        let len = u32::from_le_bytes(hdr[1..5].try_into().unwrap()) as usize;
        let mut req = vec![0u8; len];
        if len > 0 {
            stdin
                .read_exact(&mut req)
                .map_err(|e| format!("read req payload: {e}"))?;
        }

        let res: Result<Vec<u8>, String> = match op {
            OP_READ if req.len() == 8 => {
                let addr = read_u32(&req, 0);
                let nbytes = read_u32(&req, 4) as usize;
                let mut words = vec![0u32; nbytes / 4];
                mem.read_32(u64::from(addr), &mut words)
                    .map_err(|e| format!("read_32({addr:#x}, {}): {e}", words.len()))?;
                let mut out = Vec::with_capacity(nbytes);
                for w in words {
                    out.extend_from_slice(&w.to_le_bytes());
                }
                Ok(out)
            }
            OP_WRITE if req.len() >= 4 && (req.len() - 4).is_multiple_of(4) => {
                let addr = read_u32(&req, 0);
                let words: Vec<u32> = req[4..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&c| u32::from_le_bytes(c))
                    .collect();
                mem.write_32(u64::from(addr), &words)
                    .map_err(|e| format!("write_32({addr:#x}, {}): {e}", words.len()))?;
                Ok(Vec::new())
            }
            OP_EXEC if req.len() >= 12 && (req.len() - 12).is_multiple_of(4) => {
                let cmd = read_u32(&req, 0);
                let arg0 = read_u32(&req, 4);
                let out_elem = read_u32(&req, 8) as usize;
                let payload_in = &req[12..];
                exec_mailbox(mem.as_mut(), cmd, arg0, out_elem, payload_in)
            }
            _ => Err(format!("invalid op={op} len={len}")),
        };

        match res {
            Ok(data) => {
                write_response(&mut stdout, 0, &data).map_err(|e| format!("write ok resp: {e}"))?
            }
            Err(msg) => write_response(&mut stdout, 1, msg.as_bytes())
                .map_err(|e| format!("write err resp: {e}"))?,
        }
    }

    Ok(())
}

fn exec_mailbox(
    mem: &mut dyn probe_rs::architecture::arm::memory::ArmMemoryInterface,
    cmd: u32,
    arg0: u32,
    out_elem: usize,
    payload_in: &[u8],
) -> Result<Vec<u8>, String> {
    if !payload_in.is_empty() {
        let words: Vec<u32> = payload_in
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_le_bytes(c))
            .collect();
        mem.write_32(u64::from(PAYLOAD), &words)
            .map_err(|e| format!("write payload: {e}"))?;
    }
    let mut before = [0u32; 12];
    mem.read_32(u64::from(MAILBOX), &mut before)
        .map_err(|e| format!("read mailbox before: {e}"))?;
    let before_seq = before[4];

    // Write arg0 (MAILBOX+8) and arg1=0 (MAILBOX+12), then trigger cmd (MAILBOX+4).
    mem.write_32(u64::from(MAILBOX + 8), &[arg0, 0])
        .map_err(|e| format!("write arg0/arg1: {e}"))?;
    mem.write_word_32(u64::from(MAILBOX + 4), cmd)
        .map_err(|e| format!("write cmd: {e}"))?;

    let start = Instant::now();
    let mut after = [0u32; 12];
    loop {
        mem.read_32(u64::from(MAILBOX), &mut after)
            .map_err(|e| format!("poll mailbox: {e}"))?;
        if after[1] == 0 && after[4] != before_seq {
            break;
        }
        if start.elapsed() > Duration::from_secs(30) {
            return Err(format!(
                "command {cmd} (arg0={arg0:#x}) timed out (seq={}, cmd={})",
                after[4], after[1]
            ));
        }
        thread::sleep(Duration::from_micros(500));
    }

    let status = after[5];
    if status != 0 {
        return Err(format!("command {cmd} returned status {status:#x}"));
    }
    let out_count = after[6] as usize;
    let out_crc = after[7];
    let out_len = out_count * out_elem;

    let mut resp = Vec::with_capacity(48 + out_len);
    for w in after {
        resp.extend_from_slice(&w.to_le_bytes());
    }
    if out_len > 0 {
        let mut words = vec![0u32; out_len / 4];
        mem.read_32(u64::from(PAYLOAD), &mut words)
            .map_err(|e| format!("read output payload ({out_len} B): {e}"))?;
        let start_off = resp.len();
        for w in words {
            resp.extend_from_slice(&w.to_le_bytes());
        }
        let got = crc32(&resp[start_off..]);
        if got != out_crc {
            return Err(format!(
                "CRC mismatch: header={out_crc:#010x}, computed={got:#010x}"
            ));
        }
    }
    Ok(resp)
}
