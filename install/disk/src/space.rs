// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// Returns the bytes available to the current user on the volume containing `path`
/// (walking up to the nearest existing ancestor when `path` has not been created yet).
pub fn available_space(path: &Path) -> Result<u64> {
    let target = existing_ancestor(path);
    fs4::available_space(&target).map_err(|e| Error::io(format!("query free space for {}", target.display()), e))
}

/// Returns the total capacity in bytes of the volume containing `path`
/// (walking up to the nearest existing ancestor when `path` has not been created yet).
pub fn total_space(path: &Path) -> Result<u64> {
    let target = existing_ancestor(path);
    fs4::total_space(&target).map_err(|e| Error::io(format!("query total space for {}", target.display()), e))
}

fn existing_ancestor(path: &Path) -> PathBuf {
    let mut cur = path;
    while !cur.exists() {
        match cur.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => cur = parent,
            _ => return PathBuf::from("."),
        }
    }
    cur.to_path_buf()
}
