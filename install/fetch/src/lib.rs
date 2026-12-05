// SPDX-License-Identifier: GPL-3.0-or-later
mod client;
mod error;
mod http_file;
mod parallel;
mod progress;
mod range;
mod release;
mod span;
mod state;
mod stream;
mod sums;

pub use client::{DEFAULT_CONNECT_TIMEOUT, DEFAULT_READ_TIMEOUT, http_client, http_client_builder};
pub use error::{Error, Result};
pub use http_file::HttpFile;
pub use parallel::{
    DEFAULT_CHUNK_SIZE, DEFAULT_CONCURRENCY, DEFAULT_MAX_RETRIES, DEFAULT_MIN_PARALLEL_LEN, DEFAULT_RETRY_BASE_DELAY,
    ParallelOptions, fetch_span_parallel, fetch_span_parallel_with,
};
pub use release::{content_length, fetch_release, fetch_release_with_progress};
pub use reqwest::Url;
pub use span::{CHECKPOINT, Span, checkpointed, fetch_span, fetch_span_with};
pub use stream::{fetch_bytes, fetch_file_with_progress};
pub use sums::{parse_sums, verify_file};
pub use switch_catalog::Asset;
