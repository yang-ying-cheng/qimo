// Keep both responses bounded, including chunked responses without a Content-Length.
// The updater plugin owns version selection, signature verification and installation.
use super::{Offer, Progress, INVALID, LATEST, NETWORK, REPO, TARGET};
use reqwest::{redirect::Policy, Client, Response, StatusCode};
use semver::Version;
use std::time::{Duration, Instant};
use tauri::{ipc::Channel, AppHandle, Url};
use tauri_plugin_updater::UpdaterExt;

const MAX_MANIFEST: usize = 64 * 1024;
const MAX_DOWNLOAD: usize = 64 * 1024 * 1024;

fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}

fn client() -> Result<Client, String> {
    Client::builder()
        .user_agent("Qimo Updater")
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(20))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| NETWORK.into())
}

async fn read(
    mut response: Response,
    limit: usize,
    mut progress: impl FnMut(usize) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    if response.status() != StatusCode::OK {
        return Err(NETWORK.into());
    }
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err(INVALID.into());
    }
    let mut bytes = Vec::with_capacity(limit);
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if chunk.len() > limit - bytes.len() {
            return Err(INVALID.into());
        }
        bytes.extend_from_slice(&chunk);
        progress(bytes.len())?;
    }
    Ok(bytes)
}

pub(super) async fn check(app: &AppHandle) -> Result<Option<Offer>, String> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err("当前仅提供 Apple 芯片版更新".into());
    }
    let client = client()?;
    let get = |url| client.get(url).timeout(Duration::from_secs(15)).send();
    let response = get(LATEST).await.map_err(|_| NETWORK)?;
    // Releases before the updater shipped only a manual ZIP. A missing manifest
    // on a newer release must not be reported as "already up to date".
    if response.status() == StatusCode::NOT_FOUND {
        let page = get("https://github.com/yang-ying-cheng/qimo/releases/latest")
            .await
            .map_err(|_| NETWORK)?;
        if page.status().is_success()
            && page.url().as_str() == format!("{REPO}/tag/v{}", app.package_info().version)
        {
            return Ok(None);
        }
        return Err("暂时无法获取更新清单，请稍后重试或查看更新日志".into());
    }
    let data = read(response, MAX_MANIFEST, |_| Ok(())).await?;
    let json = serde_json::from_slice(&data).map_err(|_| INVALID)?;
    let updater = app
        .updater_builder()
        .target(TARGET)
        .build()
        .map_err(|_| INVALID)?;
    updater
        .restore_update(json)
        .map_err(|_| INVALID)?
        .map(Offer::new)
        .transpose()
}

pub(super) fn validate(version: &str, url: &Url, size: usize) -> Result<(), String> {
    let parsed = Version::parse(version).map_err(|_| INVALID)?;
    let expected = format!("{REPO}/download/v{version}/Qimo-{version}-macOS-arm64.app.tar.gz");
    if !parsed.pre.is_empty()
        || !parsed.build.is_empty()
        || url.as_str() != expected
        || !(1..=MAX_DOWNLOAD).contains(&size)
    {
        return Err(INVALID.into());
    }
    Ok(())
}

pub(super) async fn download(offer: &Offer, channel: Channel<Progress>) -> Result<Vec<u8>, String> {
    let total = offer.info.size;
    let response = client()?
        .get(offer.update.download_url.clone())
        .timeout(Duration::from_secs(300))
        .send()
        .await
        .map_err(|_| NETWORK)?;
    let mut last = Instant::now();
    let bytes = read(response, total, |received| {
        if received == total || last.elapsed() >= Duration::from_millis(150) {
            channel
                .send(Progress { received, total })
                .map_err(|_| "更新窗口已关闭")?;
            last = Instant::now();
        }
        Ok(())
    })
    .await?;
    if bytes.len() != total {
        return Err("更新包下载不完整，请重试".into());
    }
    offer
        .update
        .verify(&bytes)
        .map_err(|_| "更新包签名或版本校验失败，已停止安装")?;
    Ok(bytes)
}
