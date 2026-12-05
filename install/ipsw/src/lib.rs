// SPDX-License-Identifier: GPL-3.0-or-later
//! An IPSW member's content from its stored bytes, and an OS image's APFS container, each checked against the
//! member's catalog pins.

mod container;
mod error;
mod extract;
mod pipe;
mod remote;
mod remote_util;

pub use container::{member_container, os_container, sniff, udif_disk};
pub use error::{Error, Result};
pub use extract::{extract, extract_with_progress};
pub use pipe::Written;
pub use remote::{
    extract_member_with_options, extract_member_with_progress, extract_members_parallel,
    extract_members_parallel_with_options,
};
pub use switch_catalog::{Container, Member};
pub use switch_fetch::{ParallelOptions, Url};
