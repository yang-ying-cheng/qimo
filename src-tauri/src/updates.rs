// Only these commands are exposed to the main window. URLs, package bytes, the
// trust anchor and the install destination never come from WebKit.
mod network;
#[cfg(test)]
mod tests;

use crate::{disk::available_bytes, store::Database};
use futures_util::future::{AbortHandle, Abortable};
use serde::Serialize;
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{ipc::Channel, AppHandle, State};
use tauri_plugin_updater::Update;

const TARGET: &str = "darwin-aarch64";
const REPO: &str = "https://github.com/yang-ying-cheng/qimo/releases";
const LATEST: &str = "https://github.com/yang-ying-cheng/qimo/releases/latest/download/latest.json";
const BUSY: &str = "已有更新任务正在进行";
const INVALID: &str = "更新清单无效，请稍后重新检查";
const NETWORK: &str = "无法从 GitHub 获取更新，请检查网络后重试";
const EXPIRED: &str = "更新已失效，请重新检查更新";

#[derive(Clone, Serialize)]
pub struct Release {
    version: String,
    notes: String,
    size: usize,
}

#[derive(Serialize)]
pub struct Progress {
    received: usize,
    total: usize,
}

struct Offer {
    update: Update,
    info: Release,
}

impl Offer {
    fn new(mut update: Update) -> Result<Self, String> {
        let size = update.raw_json["platforms"][TARGET]["size"]
            .as_u64()
            .and_then(|size| usize::try_from(size).ok())
            .ok_or(INVALID)?;
        network::validate(&update.version, &update.download_url, size)?;
        let notes = update.body.take().unwrap_or_default();
        if notes.len() > 8000 || update.signature.is_empty() {
            return Err(INVALID.into());
        }
        let info = Release {
            version: update.version.clone(),
            notes,
            size,
        };
        Ok(Self { update, info })
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Checking,
    Offered(Arc<Offer>),
    Downloading(AbortHandle),
    Verified(Arc<Offer>, Vec<u8>, Instant),
    Installing,
}

#[derive(Default)]
pub struct Updates(Arc<Mutex<Stage>>);

impl Updates {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Stage>, String> {
        self.0
            .lock()
            .map_err(|_| "更新服务不可用，请重启栖墨".into())
    }
}

#[tauri::command]
pub fn current_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
pub async fn check_update(
    app: AppHandle,
    updates: State<'_, Updates>,
) -> Result<Option<Release>, String> {
    {
        let mut stage = updates.lock()?;
        if matches!(
            *stage,
            Stage::Checking | Stage::Downloading(_) | Stage::Installing
        ) {
            return Err(BUSY.into());
        }
        *stage = Stage::Checking;
    }
    let result = network::check(&app).await;
    let mut stage = updates.lock()?;
    *stage = Stage::Idle;
    Ok(result?.map(|offer| {
        let info = offer.info.clone();
        *stage = Stage::Offered(Arc::new(offer));
        info
    }))
}

fn bundle(exe: &Path) -> Result<&Path, String> {
    let path = exe.ancestors().nth(3).ok_or("无法定位栖墨应用")?;
    if path.extension().is_none_or(|s| s != "app")
        || !exe.ends_with("Contents/MacOS/qimo")
        || path
            .components()
            .any(|s| s.as_os_str() == "AppTranslocation")
    {
        return Err("请将栖墨.app 放入「应用程序」并从那里启动后再更新".into());
    }
    Ok(path)
}

fn preflight(size: usize) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|_| "无法定位栖墨应用")?;
    let available = available_bytes(bundle(&exe)?).ok_or("无法检查安装磁盘空间")?;
    if available < (size as i64 * 4).max(128 * 1024 * 1024) {
        return Err("安装磁盘空间不足，请清理空间后重试".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn download_update(
    updates: State<'_, Updates>,
    version: String,
    on_progress: Channel<Progress>,
) -> Result<(), String> {
    let (abort, registration) = AbortHandle::new_pair();
    let offer = {
        let mut stage = updates.lock()?;
        let Stage::Offered(offer) = &*stage else {
            return Err(EXPIRED.into());
        };
        if offer.info.version != version {
            return Err(EXPIRED.into());
        }
        preflight(offer.info.size)?;
        let offer = offer.clone();
        *stage = Stage::Downloading(abort.clone());
        offer
    };
    let result = Abortable::new(network::download(&offer, on_progress), registration).await;
    let mut stage = updates.lock()?;
    *stage = Stage::Offered(offer.clone());
    // Cancellation may have arrived after verification but before acquiring the lock.
    if abort.is_aborted() {
        return Err("已取消更新".into());
    }
    let bytes = result.map_err(|_| "已取消更新")??;
    // A webview reload or a forgotten confirmation must not pin an installer in
    // RAM. The timestamp keeps an old timer from clearing a later retry.
    let verified = Instant::now();
    *stage = Stage::Verified(offer, bytes, verified);
    let state = Arc::downgrade(&updates.0);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(120)).await;
        let Some(state) = state.upgrade() else { return };
        let Ok(mut stage) = state.lock() else { return };
        if let Stage::Verified(offer, _, at) = &*stage {
            if *at == verified {
                *stage = Stage::Offered(offer.clone());
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub fn cancel_update(updates: State<'_, Updates>) -> Result<(), String> {
    let mut stage = updates.lock()?;
    match &*stage {
        Stage::Downloading(abort) => abort.abort(),
        Stage::Verified(offer, ..) => *stage = Stage::Offered(offer.clone()),
        Stage::Installing => return Err("安装已经开始".into()),
        _ => {}
    }
    Ok(())
}

fn install(offer: &Offer, bytes: Vec<u8>, db: &Database) -> Result<(), String> {
    preflight(bytes.len())?;
    // The UI already waited for composition and draft/file saves. Also exclude
    // database writes at the native boundary throughout the bundle swap.
    db.while_writes_paused(|| {
        offer.update.install(bytes).map_err(|error| match error {
            tauri_plugin_updater::Error::PreviousAppNotRestored(kept) => format!(
                "无法恢复旧应用，已保留在 {}。请重新安装栖墨",
                kept.display()
            ),
            _ => "更新安装失败，请检查应用权限和磁盘空间后重试".into(),
        })
    })
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    db: State<'_, Database>,
    updates: State<'_, Updates>,
    version: String,
) -> Result<(), String> {
    let (offer, bytes) = {
        let mut stage = updates.lock()?;
        match std::mem::replace(&mut *stage, Stage::Installing) {
            Stage::Verified(offer, bytes, _) if offer.info.version == version => (offer, bytes),
            previous => {
                *stage = previous;
                return Err(EXPIRED.into());
            }
        }
    };

    let db = db.inner().clone();
    let retry = offer.clone();
    let result = tauri::async_runtime::spawn_blocking(move || install(&offer, bytes, &db))
        .await
        .unwrap_or_else(|_| Err("安装任务异常退出，请重新检查更新".into()));
    if let Err(error) = result {
        *updates.lock()? = Stage::Offered(retry);
        return Err(error);
    }
    app.request_restart();
    Ok(())
}
