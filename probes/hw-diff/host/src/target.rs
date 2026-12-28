//! Physical STM32H723 SWD transport over a persistent Verlet `probe-rs` MEM-AP bridge
//! (with automatic fallback to CLI `probe-rs` for flashing and when the bridge isn't built).

use std::env;
use std::fs;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use crate::protocol::{BUILD_ID, MAGIC, MAILBOX, MailboxHeader, PAYLOAD, bytes_to_words, crc32};

const OP_READ: u8 = 1;
const OP_WRITE: u8 = 2;
const OP_EXEC: u8 = 3;

struct BridgeClient {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl BridgeClient {
    fn spawn(
        ssh: Option<&str>,
        ssh_ctl: Option<&Path>,
        local_bin: &Path,
        probe: &str,
        chip: &str,
        speed_khz: u32,
    ) -> Result<Self, String> {
        let mut child = if let Some(host) = ssh {
            let remote_bin = "/tmp/hw-diff/hw-diff-bridge";
            let mut mk = Command::new("ssh");
            if let Some(ctl) = ssh_ctl {
                mk.args(["-o", &format!("ControlPath={}", ctl.display())]);
            }
            let st = mk
                .arg(host)
                .arg("mkdir -p /tmp/hw-diff")
                .status()
                .map_err(|e| format!("ssh mkdir failed: {e}"))?;
            if !st.success() {
                return Err("remote mkdir /tmp/hw-diff failed".into());
            }
            let mut rsync = Command::new("rsync");
            rsync.arg("-az");
            if let Some(ctl) = ssh_ctl {
                rsync.args(["-e", &format!("ssh -o ControlPath={}", ctl.display())]);
            }
            let st = rsync
                .arg(local_bin)
                .arg(format!("{host}:{remote_bin}"))
                .status()
                .map_err(|e| format!("rsync hw-diff-bridge failed: {e}"))?;
            if !st.success() {
                return Err("rsync hw-diff-bridge failed".into());
            }

            let mut cmd_str = format!(
                "{remote_bin} --chip {} --speed {speed_khz}",
                shell_escape(chip)
            );
            if !probe.is_empty() {
                cmd_str.push_str(&format!(" --probe {}", shell_escape(probe)));
            }
            let mut cmd = Command::new("ssh");
            if let Some(ctl) = ssh_ctl {
                cmd.args(["-o", &format!("ControlPath={}", ctl.display())]);
            }
            cmd.arg(host)
                .arg(cmd_str)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .map_err(|e| format!("spawn remote hw-diff-bridge: {e}"))?
        } else {
            let mut cmd = Command::new(local_bin);
            cmd.args(["--chip", chip, "--speed", &speed_khz.to_string()]);
            if !probe.is_empty() {
                cmd.args(["--probe", probe]);
            }
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .map_err(|e| format!("spawn local hw-diff-bridge: {e}"))?
        };
        let stdin = BufWriter::new(child.stdin.take().ok_or("missing bridge stdin")?);
        let stdout = BufReader::new(child.stdout.take().ok_or("missing bridge stdout")?);
        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    fn rpc(&mut self, op: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
        self.stdin
            .write_all(&[op])
            .and_then(|()| self.stdin.write_all(&(payload.len() as u32).to_le_bytes()))
            .and_then(|()| self.stdin.write_all(payload))
            .and_then(|()| self.stdin.flush())
            .map_err(|e| format!("bridge write: {e}"))?;

        let mut hdr = [0u8; 5];
        self.stdout
            .read_exact(&mut hdr)
            .map_err(|e| format!("bridge read header: {e}"))?;
        let status = hdr[0];
        let len = u32::from_le_bytes(hdr[1..5].try_into().unwrap()) as usize;
        let mut resp = vec![0u8; len];
        if len > 0 {
            self.stdout
                .read_exact(&mut resp)
                .map_err(|e| format!("bridge read body ({len} B): {e}"))?;
        }
        if status != 0 {
            return Err(format!(
                "bridge error: {}",
                String::from_utf8_lossy(&resp).trim()
            ));
        }
        Ok(resp)
    }
}

impl Drop for BridgeClient {
    fn drop(&mut self) {
        let _ = self.stdin.flush();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct HardwareTarget {
    ssh: Option<String>,
    ssh_ctl: Option<PathBuf>,
    probe: String,
    chip: String,
    speed_khz: u32,
    bridge_bin: Option<PathBuf>,
    bridge: Mutex<Option<BridgeClient>>,
}

fn find_bridge_bin() -> Option<PathBuf> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()?
        .join("bridge/target/release/hw-diff-bridge");
    p.is_file().then_some(p)
}

impl HardwareTarget {
    pub fn new(
        ssh: Option<String>,
        probe: String,
        chip: String,
        speed_khz: u32,
    ) -> Result<Self, String> {
        let ssh_ctl = if let Some(ref host) = ssh {
            let tmp = env::var("RAMTMP").unwrap_or_else(|_| "/tmp".into());
            let ctl = PathBuf::from(tmp).join(format!("hw-diff-ssh-{}.sock", std::process::id()));
            let _ = fs::remove_file(&ctl);
            let status = Command::new("ssh")
                .args([
                    "-fN",
                    "-o",
                    "ControlMaster=yes",
                    "-o",
                    &format!("ControlPath={}", ctl.display()),
                    "-o",
                    "ControlPersist=120",
                    host,
                ])
                .status()
                .map_err(|e| format!("failed to start SSH ControlMaster to {host}: {e}"))?;
            if !status.success() {
                return Err(format!("SSH ControlMaster to {host} exited with {status}"));
            }
            Some(ctl)
        } else {
            None
        };
        let bridge_bin = find_bridge_bin();
        let target = Self {
            ssh,
            ssh_ctl,
            probe,
            chip,
            speed_khz,
            bridge_bin,
            bridge: Mutex::new(None),
        };
        if target.bridge_bin.is_some() {
            target.open_bridge()?;
        }
        Ok(target)
    }

    pub fn using_mem_ap_bridge(&self) -> bool {
        self.bridge_bin.is_some()
    }

    fn open_bridge(&self) -> Result<(), String> {
        let Some(ref bin) = self.bridge_bin else {
            return Ok(());
        };
        let client = BridgeClient::spawn(
            self.ssh.as_deref(),
            self.ssh_ctl.as_deref(),
            bin,
            &self.probe,
            &self.chip,
            self.speed_khz,
        )?;
        *self.bridge.lock().unwrap() = Some(client);
        Ok(())
    }

    fn close_bridge(&self) {
        let _ = self.bridge.lock().unwrap().take();
    }

    fn run_probe_rs(&self, args: &[String]) -> Result<Vec<u8>, String> {
        let output = if let Some(ref host) = self.ssh {
            let mut cmd_str = String::from("probe-rs");
            for a in args {
                cmd_str.push(' ');
                cmd_str.push_str(&shell_escape(a));
            }
            let mut cmd = Command::new("ssh");
            if let Some(ref ctl) = self.ssh_ctl {
                cmd.args(["-o", &format!("ControlPath={}", ctl.display())]);
            }
            cmd.arg(host).arg(cmd_str).output()
        } else {
            Command::new("probe-rs").args(args).output()
        }
        .map_err(|e| format!("failed to invoke probe-rs: {e}"))?;

        if !output.status.success() {
            return Err(format!(
                "probe-rs {:?} failed ({}): {}",
                args.first().map(String::as_str).unwrap_or(""),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(output.stdout)
    }

    fn common_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if !self.probe.is_empty() {
            args.push("--probe".into());
            args.push(self.probe.clone());
        }
        args.push("--chip".into());
        args.push(self.chip.clone());
        if self.speed_khz > 0 {
            args.push("--speed".into());
            args.push(self.speed_khz.to_string());
        }
        args
    }

    pub fn flash(&self, elf_path: &Path) -> Result<MailboxHeader, String> {
        // Release the persistent MEM-AP probe handle before invoking `probe-rs download`.
        self.close_bridge();

        let remote_elf = if let Some(ref host) = self.ssh {
            let remote_dir = "/tmp/hw-diff";
            let remote_file = format!("{remote_dir}/guest.elf");
            let mut mk = Command::new("ssh");
            if let Some(ref ctl) = self.ssh_ctl {
                mk.args(["-o", &format!("ControlPath={}", ctl.display())]);
            }
            let st = mk
                .arg(host)
                .arg(format!("mkdir -p {remote_dir}"))
                .status()
                .map_err(|e| format!("ssh mkdir failed: {e}"))?;
            if !st.success() {
                return Err("remote mkdir failed".into());
            }
            let mut rsync = Command::new("rsync");
            rsync.arg("-az");
            if let Some(ref ctl) = self.ssh_ctl {
                rsync.args(["-e", &format!("ssh -o ControlPath={}", ctl.display())]);
            }
            let st = rsync
                .arg(elf_path)
                .arg(format!("{host}:{remote_file}"))
                .status()
                .map_err(|e| format!("rsync failed: {e}"))?;
            if !st.success() {
                return Err("rsync guest.elf failed".into());
            }
            remote_file
        } else {
            elf_path.to_string_lossy().into_owned()
        };

        let mut dl = vec!["download".into()];
        dl.extend(self.common_args());
        dl.push("--verify".into());
        dl.push(remote_elf);
        self.run_probe_rs(&dl)?;

        // Clear magic before reset so we are certain the newly flashed guest booted cleanly.
        self.write_words_cli(MAILBOX, &[0])?;
        let mut rst = vec!["reset".into()];
        rst.extend(self.common_args());
        self.run_probe_rs(&rst)?;

        if self.bridge_bin.is_some() {
            self.open_bridge()?;
        }

        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(50));
            let hdr = self.read_header()?;
            if hdr.magic == MAGIC && hdr.build_id == BUILD_ID {
                return Ok(hdr);
            }
        }
        Err("timed out waiting for HWD1 magic after reset".into())
    }

    pub fn ensure_ready(&self, elf_path: &Path) -> Result<MailboxHeader, String> {
        if let Ok(hdr) = self.read_header()
            && hdr.magic == MAGIC
            && hdr.build_id == BUILD_ID
            && hdr.cmd == 0
        {
            return Ok(hdr);
        }
        self.flash(elf_path)
    }

    pub fn read_header(&self) -> Result<MailboxHeader, String> {
        let bytes = self.read_bytes(MAILBOX, 48)?;
        let words = bytes_to_words(&bytes);
        Ok(MailboxHeader::from_words(&words))
    }

    pub fn read_bytes(&self, addr: u32, len: usize) -> Result<Vec<u8>, String> {
        assert!(len.is_multiple_of(4));
        if let Some(ref mut client) = *self.bridge.lock().unwrap() {
            let mut req = [0u8; 8];
            req[0..4].copy_from_slice(&addr.to_le_bytes());
            req[4..8].copy_from_slice(&(len as u32).to_le_bytes());
            return client.rpc(OP_READ, &req);
        }

        let count = len / 4;
        if let Some(ref host) = self.ssh {
            let remote_tmp = format!("/tmp/hw-diff-read-{}.bin", std::process::id());
            let mut args = vec!["read".into()];
            args.extend(self.common_args());
            args.extend([
                "--format".into(),
                "binary".into(),
                "--output".into(),
                remote_tmp.clone(),
                "b32".into(),
                format!("{addr:#x}"),
                count.to_string(),
            ]);
            let mut cmd_str = String::from("probe-rs");
            for a in &args {
                cmd_str.push(' ');
                cmd_str.push_str(&shell_escape(a));
            }
            cmd_str.push_str(&format!(" && cat {remote_tmp} && rm -f {remote_tmp}"));
            let mut cmd = Command::new("ssh");
            if let Some(ref ctl) = self.ssh_ctl {
                cmd.args(["-o", &format!("ControlPath={}", ctl.display())]);
            }
            let out = cmd
                .arg(host)
                .arg(cmd_str)
                .output()
                .map_err(|e| format!("ssh read failed: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "remote probe-rs read failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            if out.stdout.len() != len {
                return Err(format!(
                    "remote read returned {} bytes, expected {len}",
                    out.stdout.len()
                ));
            }
            Ok(out.stdout)
        } else {
            let tmp = env::var("RAMTMP").unwrap_or_else(|_| "/tmp".into());
            let path = PathBuf::from(tmp).join(format!("hw-diff-read-{}.bin", std::process::id()));
            let mut args = vec!["read".into()];
            args.extend(self.common_args());
            args.extend([
                "--format".into(),
                "binary".into(),
                "--output".into(),
                path.to_string_lossy().into_owned(),
                "b32".into(),
                format!("{addr:#x}"),
                count.to_string(),
            ]);
            self.run_probe_rs(&args)?;
            let data = fs::read(&path).map_err(|e| format!("read temp dump: {e}"))?;
            let _ = fs::remove_file(&path);
            Ok(data)
        }
    }

    fn write_words_cli(&self, addr: u32, words: &[u32]) -> Result<(), String> {
        const CHUNK: usize = 2048;
        for (idx, chunk) in words.chunks(CHUNK).enumerate() {
            let chunk_addr = addr + (idx * CHUNK * 4) as u32;
            let mut args = vec!["write".into()];
            args.extend(self.common_args());
            args.push("b32".into());
            args.push(format!("{chunk_addr:#x}"));
            for &w in chunk {
                args.push(format!("{w:#x}"));
            }
            self.run_probe_rs(&args)?;
        }
        Ok(())
    }

    pub fn write_words(&self, addr: u32, words: &[u32]) -> Result<(), String> {
        if let Some(ref mut client) = *self.bridge.lock().unwrap() {
            let mut req = Vec::with_capacity(4 + words.len() * 4);
            req.extend_from_slice(&addr.to_le_bytes());
            for &w in words {
                req.extend_from_slice(&w.to_le_bytes());
            }
            let _ = client.rpc(OP_WRITE, &req)?;
            return Ok(());
        }
        self.write_words_cli(addr, words)
    }

    pub fn exec_command(
        &self,
        cmd: u32,
        arg0: u32,
        payload_in: &[u8],
        out_elem_bytes: usize,
    ) -> Result<(MailboxHeader, Vec<u8>), String> {
        if let Some(ref mut client) = *self.bridge.lock().unwrap() {
            let mut req = Vec::with_capacity(12 + payload_in.len());
            req.extend_from_slice(&cmd.to_le_bytes());
            req.extend_from_slice(&arg0.to_le_bytes());
            req.extend_from_slice(&(out_elem_bytes as u32).to_le_bytes());
            req.extend_from_slice(payload_in);
            let resp = client.rpc(OP_EXEC, &req)?;
            if resp.len() < 48 {
                return Err(format!("short bridge EXEC response: {} bytes", resp.len()));
            }
            let words = bytes_to_words(&resp[0..48]);
            let hdr = MailboxHeader::from_words(&words);
            return Ok((hdr, resp[48..].to_vec()));
        }

        if !payload_in.is_empty() {
            let words = bytes_to_words(payload_in);
            self.write_words(PAYLOAD, &words)?;
        }
        let before = self.read_header()?;
        self.write_words(MAILBOX + 8, &[arg0])?;
        self.write_words(MAILBOX + 4, &[cmd])?;

        let start = Instant::now();
        let hdr = loop {
            let hdr = self.read_header()?;
            if hdr.cmd == 0 && hdr.seq != before.seq {
                break hdr;
            }
            if start.elapsed() > Duration::from_secs(30) {
                return Err(format!(
                    "hardware command {cmd} (arg0={arg0:#x}) timed out (seq={}, cmd={})",
                    hdr.seq, hdr.cmd
                ));
            }
            thread::sleep(Duration::from_millis(20));
        };
        if hdr.status != 0 {
            return Err(format!(
                "hardware command {cmd} returned error status {:#x}",
                hdr.status
            ));
        }
        let out_len = hdr.out_count as usize * out_elem_bytes;
        let out = if out_len == 0 {
            Vec::new()
        } else {
            let data = self.read_bytes(PAYLOAD, out_len)?;
            let got = crc32(&data);
            if got != hdr.out_crc32 {
                return Err(format!(
                    "hardware CRC mismatch: header={:#010x}, computed={got:#010x}",
                    hdr.out_crc32
                ));
            }
            data
        };
        Ok((hdr, out))
    }
}

impl Drop for HardwareTarget {
    fn drop(&mut self) {
        self.close_bridge();
        if let (Some(host), Some(ctl)) = (&self.ssh, &self.ssh_ctl) {
            let _ = Command::new("ssh")
                .args([
                    "-O",
                    "exit",
                    "-o",
                    &format!("ControlPath={}", ctl.display()),
                    host,
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = fs::remove_file(ctl);
        }
    }
}

fn shell_escape(s: &str) -> String {
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b'='))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}
