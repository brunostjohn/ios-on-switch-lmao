// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::{Component, Path};

use switch_session::{GIB, KIB, MIB, TIB};

pub fn validate_safe_path(path: &Path, flag_name: &str) -> Result<(), String> {
    let lossy = path.as_os_str().to_string_lossy();
    if lossy.is_empty() {
        return Err(format!("{flag_name} must not be empty"));
    }
    if lossy.contains('\0') {
        return Err(format!("{flag_name} contains a NUL byte"));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!(
            "{flag_name} ({}) must not contain parent-directory traversal ('..')",
            path.display()
        ));
    }
    Ok(())
}

pub fn validate_opt_path(path: Option<&Path>, flag_name: &str) -> Result<(), String> {
    if let Some(p) = path {
        validate_safe_path(p, flag_name)?;
    }
    Ok(())
}

pub fn parse_size_bytes(raw: &str) -> Result<u64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty size".into());
    }
    let lower = trimmed.to_ascii_lowercase();

    if let Some(num) = lower.strip_suffix("gib").or_else(|| lower.strip_suffix('g')) {
        return parse_decimal_unit(num.trim(), GIB).ok_or_else(|| format!("invalid GiB size: {raw:?}"));
    }
    if let Some(num) = lower.strip_suffix("tib").or_else(|| lower.strip_suffix('t')) {
        return parse_decimal_unit(num.trim(), TIB).ok_or_else(|| format!("invalid TiB size: {raw:?}"));
    }
    if let Some(num) = lower.strip_suffix("mib").or_else(|| lower.strip_suffix('m')) {
        let val: u64 = num.trim().parse().map_err(|_| format!("invalid MiB size: {raw:?}"))?;
        return val.checked_mul(MIB).ok_or_else(|| format!("size overflow: {raw:?}"));
    }
    if let Some(num) = lower.strip_suffix("kib").or_else(|| lower.strip_suffix('k')) {
        let val: u64 = num.trim().parse().map_err(|_| format!("invalid KiB size: {raw:?}"))?;
        return val.checked_mul(KIB).ok_or_else(|| format!("size overflow: {raw:?}"));
    }
    lower
        .strip_suffix('b')
        .unwrap_or(&lower)
        .trim()
        .parse::<u64>()
        .map_err(|_| format!("invalid byte size: {raw:?}"))
}

fn parse_decimal_unit(raw: &str, unit_bytes: u64) -> Option<u64> {
    if raw.is_empty() || raw.starts_with('-') || raw.starts_with('+') {
        return None;
    }
    let val: f64 = raw.parse().ok()?;
    if !val.is_finite() || val <= 0.0 {
        return None;
    }
    let scaled = (val * unit_bytes as f64).round();
    if !scaled.is_finite() || scaled < 1.0 || scaled > u64::MAX as f64 {
        return None;
    }
    Some(scaled as u64)
}

pub fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.is_empty() {
        return b_chars.len();
    }
    if b_chars.is_empty() {
        return a_chars.len();
    }
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

pub fn closest_match<'a>(needle: &str, candidates: &'a [String]) -> Option<&'a str> {
    if needle.is_empty() || candidates.is_empty() {
        return None;
    }
    let needle_lower = needle.to_ascii_lowercase();
    let max_dist = (needle_lower.chars().count() / 2).clamp(1, 3);
    let mut best: Option<(&str, usize)> = None;
    for cand in candidates {
        let dist = levenshtein(&needle_lower, &cand.to_ascii_lowercase());
        if dist <= max_dist && best.is_none_or(|(_, d)| dist < d) {
            best = Some((cand.as_str(), dist));
        }
    }
    best.map(|(s, _)| s)
}

pub fn shell_quote(arg: &str) -> String {
    if arg.is_empty() {
        return "''".to_owned();
    }
    let safe = arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | ':' | '=' | '+' | '\\'));
    if safe {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

pub fn format_command(bin: &str, args: &[&str]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(shell_quote(bin));
    for &arg in args {
        parts.push(shell_quote(arg));
    }
    parts.join(" ")
}
