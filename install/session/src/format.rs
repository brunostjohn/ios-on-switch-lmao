// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

pub const KIB: u64 = 1024;
pub const MIB: u64 = 1024 * KIB;
pub const GIB: u64 = 1024 * MIB;
pub const TIB: u64 = 1024 * GIB;

/// 16 MiB partition alignment boundary matching hekate's AU alignment.
pub const ALIGN_BYTES: u64 = 16 * MIB;
pub const DEFAULT_IOS_BYTES: u64 = 64 * GIB;
pub const COARSE_STEP_BYTES: u64 = GIB;
pub const FINE_STEP_BYTES: u64 = ALIGN_BYTES;

pub fn align_down(value: u64, alignment: u64) -> u64 {
    if alignment == 0 {
        return value;
    }
    value - (value % alignment)
}

pub fn align_up(value: u64, alignment: u64) -> u64 {
    if alignment == 0 {
        return value;
    }
    let rem = value % alignment;
    if rem == 0 {
        value
    } else {
        value.saturating_add(alignment - rem)
    }
}

pub fn snap_nearest(value: u64, alignment: u64) -> u64 {
    if alignment == 0 {
        return value;
    }
    let rem = value % alignment;
    let down = value - rem;
    if rem.saturating_mul(2) >= alignment {
        down.saturating_add(alignment)
    } else {
        down
    }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes >= TIB {
        format!("{:.2} TiB", bytes as f64 / TIB as f64)
    } else if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_gib(bytes: u64) -> String {
    if bytes.is_multiple_of(GIB) {
        format!("{} GiB", bytes / GIB)
    } else if bytes.is_multiple_of(MIB) {
        format!("{:.2} GiB ({} MiB)", bytes as f64 / GIB as f64, bytes / MIB)
    } else {
        format!("{:.2} GiB", bytes as f64 / GIB as f64)
    }
}

pub fn format_duration(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins:02}:{secs:02}")
}

pub fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub fn interpolate_samples(points: &[(u64, u64)], target: u64) -> u64 {
    if points.is_empty() {
        return 0;
    }
    if target <= points[0].0 {
        return points[0].1;
    }
    let last = points[points.len() - 1];
    if target >= last.0 {
        return last.1;
    }
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if target >= x0 && target <= x1 {
            if x1 == x0 {
                return y1;
            }
            let num = (target - x0) as u128;
            let den = (x1 - x0) as u128;
            return if y1 >= y0 {
                y0 + (((y1 - y0) as u128 * num) / den) as u64
            } else {
                y0 - (((y0 - y1) as u128 * num) / den) as u64
            };
        }
    }
    last.1
}

pub fn disk_confirm_token(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\.\").or_else(|| raw.strip_prefix(r"\\?\")) {
        return rest.to_owned();
    }
    path.file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| raw.into_owned())
}
