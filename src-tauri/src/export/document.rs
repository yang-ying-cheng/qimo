use super::{catalog, output, pdf, worker, Database, DbResult, Format, Job, Layout, Progress};
use serde::Deserialize;
use std::{io, path::Path};
use tauri::{ipc::Channel, AppHandle};
use tauri_plugin_dialog::DialogExt;

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum DocumentFormat {
    Md,
    Pdf,
    Print,
}

pub(super) async fn export(
    app: &AppHandle,
    db: &Database,
    id: i64,
    format: DocumentFormat,
    task_id: u32,
    on_progress: Channel<Progress>,
) -> Result<bool, String> {
    let title = db.read(move |db| catalog::published_title(db, id)).await?;
    let title = catalog::clean(&title, "未命名文档");
    let (kind, extension, label) = match format {
        DocumentFormat::Md => (Format::Folder, "md", "Markdown"),
        DocumentFormat::Pdf | DocumentFormat::Print => (Format::Pdf, "pdf", "PDF"),
    };
    let destination = if format == DocumentFormat::Print {
        None
    } else {
        let Some(file) = app
            .dialog()
            .file()
            .set_title(format!("导出 {label}"))
            .set_file_name(format!("{title}.{extension}"))
            .add_filter(label, &[extension])
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let mut path = file.into_path().map_err(|e| e.to_string())?;
        if path.extension().is_none() {
            path.set_extension(extension);
        } else if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        {
            return Err(format!("请选择 .{extension} 文件"));
        }
        Some(path)
    };

    // Stage next to the destination for same-volume exclusive renames. For
    // printing, keep only the finished PDF alive while the native panel is open.
    let database = db.path().to_owned();
    let staged = db
        .read(move |_| {
            let mut builder = tempfile::Builder::new();
            builder.prefix(".qimo-document-");
            let (stage, name) = match destination.as_ref() {
                Some(path) => {
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .ok_or("文件名无效")?;
                    let parent = path.parent().ok_or("导出路径无效")?;
                    (
                        builder.tempdir_in(parent)?,
                        catalog::clean(stem, "未命名文档"),
                    )
                }
                None => (builder.tempdir()?, "print".into()),
            };
            let job = Job {
                id,
                single: true,
                selection: None,
                format: kind,
                layout: Layout::Document,
                database,
                stage: stage.path().to_owned(),
                name,
            };
            if worker::run(&job, task_id, on_progress)?.is_none() {
                return Ok(None);
            }
            let source = job.target().join(format!("{}.{extension}", job.name));
            if let Some(path) = destination {
                publish(&source, &path)?;
            }
            Ok(Some((stage, source)))
        })
        .await?;
    let Some((stage, source)) = staged else {
        return Ok(false);
    };
    if format == DocumentFormat::Print {
        return pdf::present(app, stage, source, title).await;
    }
    Ok(true)
}

pub(super) fn publish(source: &Path, destination: &Path) -> DbResult<()> {
    let assets = source.with_extension("assets");
    let publish_assets = assets.try_exists()?;
    let target = destination.with_file_name(assets.file_name().ok_or("资源目录无效")?);
    let rename = |from: &Path, to: &Path| -> DbResult<()> {
        match output::publish_new(from, to) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                Err("文件或资源目录已存在，请更换导出名称".into())
            }
            Err(e) => Err(e.into()),
        }
    };
    if publish_assets {
        rename(&assets, &target)?;
    }
    if let Err(e) = rename(source, destination) {
        if publish_assets {
            // Only roll back our rename. Never remove a user directory in place.
            output::publish_new(&target, &assets)?;
        }
        return Err(e);
    }
    Ok(())
}
