// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::Path;
use std::sync::atomic::AtomicBool;

use reqwest::header::RANGE;
use reqwest::{Client, Url};

use switch_catalog::Asset;

use crate::error::{Error, Result, http, io_at};
use crate::parallel::fetch_span_parallel;
use crate::progress::check_cancelled;
use crate::range;
use crate::span::{Span, fetch_span};
use crate::stream::fetch_bytes;
use crate::sums::parse_sums;

/// The length of `url`, from the Content-Range of a one-byte range.
pub async fn content_length(client: &Client, url: &Url) -> Result<u64> {
    let response = client
        .get(url.clone())
        .header(RANGE, range::header(0, 0))
        .send()
        .await
        .map_err(http(url))?;
    range::check_total(url, response.status(), response.headers())
}

/// Each asset at `base` (ending in `/`) into `dir/<name>`. The catalog's sizes and hashes are what the files are checked
/// against; the release's SHA256SUMS must list the same hashes, which catches a release that was replaced.
pub async fn fetch_release(
    client: &Client,
    base: &Url,
    assets: &[Asset],
    dir: &Path,
    mut progress: impl FnMut(&str, u64),
) -> Result<()> {
    let sums_url = join(base, "SHA256SUMS")?;
    let response = client
        .get(sums_url.clone())
        .send()
        .await
        .and_then(|r| r.error_for_status());
    let sums = parse_sums(
        &response
            .map_err(http(&sums_url))?
            .text()
            .await
            .map_err(http(&sums_url))?,
    )?;
    for asset in assets {
        let listed = sums.get(&asset.name);
        if listed != Some(&asset.sha256.0) {
            return Err(Error::Release {
                name: asset.name.clone(),
                listed: listed.map(hex::encode),
                pinned: asset.sha256.to_string(),
            });
        }
        let url = join(base, &asset.name)?;
        let dest = dir.join(&asset.name);
        if tokio::fs::try_exists(&dest).await.map_err(io_at(&dest))? {
            continue;
        }
        let span = Span {
            url,
            offset: 0,
            len: asset.size,
            sha256: asset.sha256.0,
        };
        fetch_span(client, &span, &dest, |done| progress(&asset.name, done)).await?;
    }
    Ok(())
}

/// Like [`fetch_release`], sharing `client` with cancellation, live `(done, total)` progress, and parallel range
/// downloads for large assets.
pub async fn fetch_release_with_progress(
    client: &Client,
    base: &Url,
    assets: &[Asset],
    dir: &Path,
    cancel: &AtomicBool,
    on_bytes: impl Fn(&str, u64, u64) + Send + Sync,
) -> Result<()> {
    check_cancelled(cancel)?;
    let sums_url = join(base, "SHA256SUMS")?;
    let raw = fetch_bytes(client, &sums_url, cancel, |_, _| {}).await?;
    let text = std::str::from_utf8(&raw).map_err(|_| Error::Sums {
        line: 1,
        text: "<non-utf8 SHA256SUMS>".into(),
    })?;
    let sums = parse_sums(text)?;
    for asset in assets {
        check_cancelled(cancel)?;
        let listed = sums.get(&asset.name);
        if listed != Some(&asset.sha256.0) {
            return Err(Error::Release {
                name: asset.name.clone(),
                listed: listed.map(hex::encode),
                pinned: asset.sha256.to_string(),
            });
        }
        let url = join(base, &asset.name)?;
        let dest = dir.join(&asset.name);
        if tokio::fs::try_exists(&dest).await.map_err(io_at(&dest))? {
            on_bytes(&asset.name, asset.size, asset.size);
            continue;
        }
        fetch_span_parallel(
            client,
            &url,
            (0, asset.size),
            &dest,
            Some(asset.sha256.0),
            cancel,
            |done, total| on_bytes(&asset.name, done, total),
        )
        .await?;
    }
    Ok(())
}

fn join(base: &Url, name: &str) -> Result<Url> {
    let url = base
        .join(name)
        .ok()
        .filter(|url| url.as_str().starts_with(base.as_str()));
    url.ok_or_else(|| Error::Url {
        base: base.to_string(),
        name: name.to_owned(),
    })
}
