//! Machine-checked audit of Plimsoll's specification claims in `docs/spec-claims.toml`.
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Debug, Default)]
struct Claim {
    line: usize,
    id: String,
    spec: String,
    module: String,
    status: String,
    summary: String,
    evidence: Vec<String>,
}

const VALID_STATUSES: [&str; 5] = [
    "silicon-verified",
    "proved",
    "svd-audited",
    "sim-only",
    "assumption",
];

fn main() -> ExitCode {
    let root = repo_root();
    let claims_path = root.join("docs/spec-claims.toml");
    let content = match fs::read_to_string(&claims_path) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("error: failed to read {}: {err}", claims_path.display());
            return ExitCode::FAILURE;
        }
    };

    let claims = match parse_claims(&content) {
        Ok(claims) => claims,
        Err(err) => {
            eprintln!("error: {}: {err}", claims_path.display());
            return ExitCode::FAILURE;
        }
    };

    let proof_harnesses = match scan_proof_harnesses(&root.join("proofs")) {
        Ok(map) => map,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let hw_diff_obs = match scan_hw_diff(&root.join("probes/hw-diff/guest/src/suites.rs")) {
        Ok(map) => map,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let all_modules = match scan_source_modules(&root.join("crates/plimsoll/src/stm32h723")) {
        Ok(set) => set,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut errors = Vec::new();
    let mut seen_ids = BTreeSet::new();
    let mut referenced_proof_files = BTreeSet::new();
    let mut referenced_harnesses = BTreeSet::new();
    let mut referenced_modules = BTreeSet::new();
    let mut verified_hw_diff_ids = 0usize;
    let mut status_counts: BTreeMap<&str, usize> =
        VALID_STATUSES.into_iter().map(|s| (s, 0)).collect();

    for claim in &claims {
        if claim.id.is_empty() {
            errors.push(format!("line {}: claim missing `id`", claim.line));
        } else if !seen_ids.insert(claim.id.clone()) {
            errors.push(format!(
                "line {}: duplicate claim id `{}`",
                claim.line, claim.id
            ));
        }
        if claim.spec.is_empty() {
            errors.push(format!("claim `{}`: missing `spec`", claim.id));
        }
        if claim.summary.is_empty() {
            errors.push(format!("claim `{}`: missing `summary`", claim.id));
        }
        if !VALID_STATUSES.contains(&claim.status.as_str()) {
            errors.push(format!(
                "claim `{}`: invalid status `{}` (expected one of {})",
                claim.id,
                claim.status,
                VALID_STATUSES.join(", ")
            ));
        } else if let Some(count) = status_counts.get_mut(claim.status.as_str()) {
            *count += 1;
        }

        if claim.module.is_empty() {
            errors.push(format!("claim `{}`: missing `module`", claim.id));
        } else {
            let mod_path = root.join(&claim.module);
            if !mod_path.is_file() {
                errors.push(format!(
                    "claim `{}`: module `{}` does not exist",
                    claim.id, claim.module
                ));
            } else {
                referenced_modules.insert(claim.module.clone());
            }
        }

        if claim.evidence.is_empty() {
            errors.push(format!(
                "claim `{}`: `evidence` must not be empty",
                claim.id
            ));
        }

        let mut has_proof = false;
        let mut has_silicon = false;
        let mut has_svd = false;

        for ev in &claim.evidence {
            if let Some((file, harness)) = ev.split_once("::") {
                if file.starts_with("proofs/") {
                    has_proof = true;
                    let rel = file.strip_prefix("proofs/").unwrap_or(file);
                    match proof_harnesses.get(rel) {
                        None => errors.push(format!(
                            "claim `{}`: proof file `{file}` does not exist",
                            claim.id
                        )),
                        Some(set) => {
                            referenced_proof_files.insert(rel.to_string());
                            if !set.contains(harness) {
                                errors.push(format!(
                                    "claim `{}`: harness `#[kani::proof] fn {harness}` not found in `{file}`",
                                    claim.id
                                ));
                            } else {
                                referenced_harnesses.insert(format!("{rel}::{harness}"));
                            }
                        }
                    }
                } else if file == "probes/hw-diff" {
                    has_silicon = true;
                    match harness.split_once(':') {
                        Some((suite, raw_id)) => {
                            let Some(norm_id) = normalize_hex_id(raw_id) else {
                                errors.push(format!(
                                    "claim `{}`: malformed hw-diff obs id `{raw_id}` in `{ev}`",
                                    claim.id
                                ));
                                continue;
                            };
                            let suite_fn = canonical_suite_name(suite);
                            match hw_diff_obs.get(&norm_id) {
                                None => errors.push(format!(
                                    "claim `{}`: hw-diff observation `{raw_id}` not found in probes/hw-diff/guest/src/suites.rs",
                                    claim.id
                                )),
                                Some(suites) if !suites.contains(suite_fn) => errors.push(format!(
                                    "claim `{}`: hw-diff observation `{raw_id}` exists in {:?}, not suite `{suite}` (`{suite_fn}`)",
                                    claim.id, suites
                                )),
                                Some(_) => verified_hw_diff_ids += 1,
                            }
                        }
                        None => errors.push(format!(
                            "claim `{}`: expected `probes/hw-diff::<suite>:0x....`, got `{ev}`",
                            claim.id
                        )),
                    }
                } else {
                    errors.push(format!(
                        "claim `{}`: unsupported `::` evidence target `{ev}`",
                        claim.id
                    ));
                }
            } else {
                if ev == "probes/svd-audit" {
                    has_svd = true;
                }
                if ev == "probes/hw-conformance" || ev == "docs/silicon-findings.md" {
                    has_silicon = true;
                }
                let path = root.join(ev);
                if !path.exists() {
                    errors.push(format!(
                        "claim `{}`: evidence path `{ev}` does not exist",
                        claim.id
                    ));
                }
            }
        }

        if claim.status == "proved" && !has_proof {
            errors.push(format!(
                "claim `{}`: status is `proved` without any `proofs/*.rs::<harness>` evidence",
                claim.id
            ));
        }
        if claim.status == "silicon-verified" && !has_silicon {
            errors.push(format!(
                "claim `{}`: status is `silicon-verified` without hw-diff, hw-conformance or silicon-findings evidence",
                claim.id
            ));
        }
        if claim.status == "svd-audited" && !has_svd {
            errors.push(format!(
                "claim `{}`: status is `svd-audited` without `probes/svd-audit` evidence",
                claim.id
            ));
        }
    }

    for proof_file in proof_harnesses.keys() {
        if !referenced_proof_files.contains(proof_file) {
            errors.push(format!(
                "unaccounted proof file: `proofs/{proof_file}` is not cited in docs/spec-claims.toml"
            ));
        }
    }

    for module in &all_modules {
        if !referenced_modules.contains(module) {
            errors.push(format!(
                "unaccounted source module: `{module}` has no claim in docs/spec-claims.toml"
            ));
        }
    }

    let total_harnesses: usize = proof_harnesses.values().map(BTreeSet::len).sum();
    println!("Plimsoll Spec-Claim Audit (docs/spec-claims.toml)");
    println!("=================================================");
    println!("Total claims:        {}", claims.len());
    for status in VALID_STATUSES {
        println!("  {status:<18} {}", status_counts[status]);
    }
    println!(
        "Kani proof files:    {}/{} accounted for ({}/{} #[kani::proof] harnesses cited)",
        referenced_proof_files.len(),
        proof_harnesses.len(),
        referenced_harnesses.len(),
        total_harnesses
    );
    println!(
        "Peripheral modules:  {}/{} covered",
        referenced_modules.len(),
        all_modules.len()
    );
    println!(
        "hw-diff obs refs:    {} verified against suites.rs ({} unique obs IDs scanned)",
        verified_hw_diff_ids,
        hw_diff_obs.len()
    );

    let gaps: Vec<&Claim> = claims
        .iter()
        .filter(|c| c.status == "sim-only" || c.status == "assumption")
        .collect();
    if !gaps.is_empty() {
        println!(
            "\nOpen gaps and explicit model assumptions ({}):",
            gaps.len()
        );
        for claim in gaps {
            println!(
                "  [{}] {} ({}) -- {}",
                claim.status, claim.id, claim.spec, claim.summary
            );
        }
    }

    if !errors.is_empty() {
        eprintln!("\nFAILED with {} audit error(s):", errors.len());
        for err in &errors {
            eprintln!("  - {err}");
        }
        return ExitCode::FAILURE;
    }

    println!("\nPASS: 0 broken references, all proof files and modules accounted for.");
    ExitCode::SUCCESS
}

fn repo_root() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(Path::parent)
        .expect("probes/spec-audit resides two levels below repo root")
        .to_path_buf()
}

fn canonical_suite_name(name: &str) -> &str {
    match name {
        "reset" => "suite0_reset_sweep",
        "dcache" => "suite1_dcache_mpu_dma",
        "dma" => "suite2_dma_general",
        "nvic" => "suite3_nvic_preemption",
        "fdcan" => "suite4_fdcan_loopback",
        "deep" => "suite5_deep_peripherals",
        "dma-adv" => "suite6_dma_advanced",
        "dcache-adv" => "suite7_dcache_advanced",
        "fdcan-tim" => "suite8_fdcan_tim_crc_fp",
        "extra" => "suite9_extra_peripherals",
        "can-wire" => "suite10_can_wire",
        "errata" => "suite11_errata_and_system",
        other => other,
    }
}

fn normalize_hex_id(raw: &str) -> Option<String> {
    let hex = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X"))?;
    let clean: String = hex.chars().filter(|&c| c != '_').collect();
    if clean.is_empty() || !clean.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(&clean, 16).ok()?;
    Some(format!("0x{value:04x}"))
}

fn scan_source_modules(dir: &Path) -> Result<BTreeSet<String>, String> {
    let mut out = BTreeSet::new();
    let root = repo_root();
    walk_rs(dir, &root, &mut out)?;
    Ok(out)
}

fn walk_rs(dir: &Path, root: &Path, out: &mut BTreeSet<String>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            walk_rs(&path, root, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            if rel.ends_with("/extra/mod.rs") {
                continue;
            }
            out.insert(rel);
        }
    }
    Ok(())
}

fn scan_proof_harnesses(dir: &Path) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let mut map = BTreeMap::new();
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("non-UTF8 filename: {}", path.display()))?
            .to_string();
        let src = fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        map.insert(name, extract_kani_harnesses(&src));
    }
    Ok(map)
}

fn strip_rust_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut in_str = false;
    while i < bytes.len() {
        if in_str {
            let b = bytes[i];
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                out.push(bytes[i] as char);
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i + 1 < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push(' ');
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

fn extract_kani_harnesses(src: &str) -> BTreeSet<String> {
    let clean = strip_rust_comments(src);
    let mut harnesses = BTreeSet::new();
    let mut rest = clean.as_str();

    while let Some(pos) = rest.find("#[kani::proof]") {
        rest = &rest[pos + "#[kani::proof]".len()..];
        let mut cursor = rest.trim_start();
        // Skip any additional outer attributes before `fn <name>(`.
        while cursor.starts_with("#[") {
            let mut depth = 0usize;
            let mut end = None;
            for (idx, ch) in cursor.char_indices() {
                match ch {
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(idx + 1);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            match end {
                Some(e) => cursor = cursor[e..].trim_start(),
                None => break,
            }
        }
        if let Some(after_pub) = cursor.strip_prefix("pub")
            && after_pub.starts_with(|c: char| c.is_whitespace() || c == '(')
        {
            cursor = after_pub.trim_start();
            if cursor.starts_with('(')
                && let Some(close) = cursor.find(')')
            {
                cursor = cursor[close + 1..].trim_start();
            }
        }
        if let Some(after_fn) = cursor.strip_prefix("fn")
            && after_fn.starts_with(char::is_whitespace)
        {
            let ident: String = after_fn
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !ident.is_empty() {
                harnesses.insert(ident);
            }
        }
    }
    harnesses
}

fn scan_hw_diff(path: &Path) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let src = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut current_fn = String::new();

    for line in src.lines() {
        let trimmed = line.trim();
        let maybe_fn = trimmed
            .strip_prefix("pub fn ")
            .or_else(|| trimmed.strip_prefix("fn "));
        if let Some(rest) = maybe_fn {
            let ident: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !ident.is_empty() {
                current_fn = ident;
            }
        }
        if let Some(pos) = trimmed.find("log.push(") {
            let arg = trimmed[pos + "log.push(".len()..].trim_start();
            let token: String = arg
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if let Some(norm) = normalize_hex_id(&token) {
                map.entry(norm).or_default().insert(current_fn.clone());
            }
        }
    }
    Ok(map)
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quote = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quote = false;
            }
        } else if ch == '"' {
            in_quote = true;
        } else if ch == '#' {
            return &line[..idx];
        }
    }
    line
}

fn parse_toml_string(s: &str, line_no: usize) -> Result<(String, &str), String> {
    let s = s.trim_start();
    let Some(rest) = s.strip_prefix('"') else {
        return Err(format!("line {line_no}: expected opening `\"`"));
    };
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '"' => return Ok((out, &rest[idx + 1..])),
            '\\' => match chars.next() {
                Some((_, '"')) => out.push('"'),
                Some((_, '\\')) => out.push('\\'),
                Some((_, 'n')) => out.push('\n'),
                Some((_, 't')) => out.push('\t'),
                Some((_, other)) => {
                    return Err(format!("line {line_no}: unsupported escape `\\{other}`"));
                }
                None => return Err(format!("line {line_no}: unterminated escape")),
            },
            other => out.push(other),
        }
    }
    Err(format!("line {line_no}: unterminated string literal"))
}

fn parse_claims(content: &str) -> Result<Vec<Claim>, String> {
    let mut claims = Vec::new();
    let mut current: Option<Claim> = None;
    let mut in_array = false;
    let mut array_items = Vec::new();

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }

        if in_array {
            let mut cursor = line;
            loop {
                cursor = cursor.trim_start();
                if cursor.is_empty() {
                    break;
                }
                if let Some(after) = cursor.strip_prefix(']') {
                    if !after.trim().is_empty() {
                        return Err(format!("line {line_no}: trailing tokens after `]`"));
                    }
                    let claim = current
                        .as_mut()
                        .ok_or_else(|| format!("line {line_no}: array outside [[claim]]"))?;
                    claim.evidence = std::mem::take(&mut array_items);
                    in_array = false;
                    break;
                }
                let (item, rest) = parse_toml_string(cursor, line_no)?;
                array_items.push(item);
                cursor = rest.trim_start();
                if let Some(after_comma) = cursor.strip_prefix(',') {
                    cursor = after_comma;
                } else if !cursor.is_empty() && !cursor.starts_with(']') {
                    return Err(format!("line {line_no}: expected `,` or `]` in array"));
                }
            }
            continue;
        }

        if line == "[[claim]]" {
            if let Some(done) = current.take() {
                claims.push(done);
            }
            current = Some(Claim {
                line: line_no,
                ..Claim::default()
            });
            continue;
        }

        let Some((key, val)) = line.split_once('=') else {
            return Err(format!(
                "line {line_no}: expected `key = value`, got `{line}`"
            ));
        };
        let key = key.trim();
        let val = val.trim();
        let claim = current
            .as_mut()
            .ok_or_else(|| format!("line {line_no}: key `{key}` before first `[[claim]]`"))?;

        if key == "evidence" {
            let Some(mut cursor) = val.strip_prefix('[') else {
                return Err(format!("line {line_no}: `evidence` must start with `[`"));
            };
            array_items.clear();
            in_array = true;
            loop {
                cursor = cursor.trim_start();
                if cursor.is_empty() {
                    break;
                }
                if let Some(after) = cursor.strip_prefix(']') {
                    if !after.trim().is_empty() {
                        return Err(format!("line {line_no}: trailing tokens after `]`"));
                    }
                    claim.evidence = std::mem::take(&mut array_items);
                    in_array = false;
                    break;
                }
                let (item, rest) = parse_toml_string(cursor, line_no)?;
                array_items.push(item);
                cursor = rest.trim_start();
                if let Some(after_comma) = cursor.strip_prefix(',') {
                    cursor = after_comma;
                } else if !cursor.is_empty() && !cursor.starts_with(']') {
                    return Err(format!("line {line_no}: expected `,` or `]` in array"));
                }
            }
            continue;
        }

        let (text, rest) = parse_toml_string(val, line_no)?;
        if !rest.trim().is_empty() {
            return Err(format!("line {line_no}: trailing tokens after string"));
        }
        match key {
            "id" => claim.id = text,
            "spec" => claim.spec = text,
            "module" => claim.module = text,
            "status" => claim.status = text,
            "summary" => claim.summary = text,
            other => return Err(format!("line {line_no}: unknown claim key `{other}`")),
        }
    }

    if in_array {
        return Err("unterminated `evidence` array at EOF".to_string());
    }
    if let Some(done) = current.take() {
        claims.push(done);
    }
    Ok(claims)
}
