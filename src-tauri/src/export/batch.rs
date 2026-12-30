//! Same worker, resource resolver and publication rules as a book export.
//! A folder selection keeps paths relative to the opened root; no import or
//! database-backed image is created when working on disk.
use super::*;
use crate::{folders, markdown, note::NoteRef, references};
use pulldown_cmark::{html, Event, Tag, TagEnd};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Read, Seek},
    path::Path,
};
use tauri::Url;
use tauri_plugin_dialog::DialogExt;

#[derive(Serialize, Deserialize)]
pub(super) enum Selection {
    Documents(Vec<i64>),
    Files { root: PathBuf, paths: Vec<String> },
}

pub(crate) async fn export(
    app: &AppHandle,
    db: &Database,
    notes: Vec<NoteRef>,
    root: Option<PathBuf>,
    format: Format,
    task_id: u32,
    on_progress: Channel<Progress>,
) -> Result<Option<PathBuf>, String> {
    let _permit = EXPORT.try_lock().map_err(|_| "已有导出任务正在进行")?;
    let Some(folder) = app
        .dialog()
        .file()
        .set_title("选择批量导出位置")
        .blocking_pick_folder()
    else {
        return Ok(None);
    };
    let parent = folder.into_path().map_err(|e| e.to_string())?;
    let selection = match root {
        Some(root) => Selection::Files {
            root,
            paths: notes
                .into_iter()
                .filter_map(|n| match n {
                    NoteRef::File { path, .. } => Some(path),
                    _ => None,
                })
                .collect(),
        },
        None => Selection::Documents(
            notes
                .into_iter()
                .filter_map(|n| match n {
                    NoteRef::Document { id } => Some(id),
                    _ => None,
                })
                .collect(),
        ),
    };
    let database = db.path().to_owned();
    db.read(move |_| {
        let parent = fs::canonicalize(parent)?;
        let stage = tempfile::Builder::new()
            .prefix(".qimo-export-")
            .tempdir_in(&parent)?;
        let job = Job {
            id: 0,
            single: false,
            selection: Some(selection),
            format,
            layout: Layout::Shared,
            database,
            stage: stage.path().into(),
            name: "栖墨导出".into(),
        };
        if worker::run(&job, task_id, on_progress)?.is_none() {
            return Ok(None);
        }
        let path = output::publish(&job.target(), &parent, &job.name, format)?;
        *LAST.lock().unwrap() = Some(path.clone());
        Ok(Some(path))
    })
    .await
}

fn local_resource(root: &Path, note: &NoteRef, url: &str, image: bool) -> Option<(String, File)> {
    let NoteRef::File { folder_id, path } = references::target(note, url, true)? else {
        return None;
    };
    if !folder_id.is_empty() || path.split('/').any(|s| s.starts_with('.')) {
        return None;
    }
    let mut file = folders::open_file(&root.join(&path)).ok()?;
    if !image {
        // Only explicit local attachments are exported, not arbitrary linked files.
        return (!folders::is_markdown(Path::new(&path))
            && path.rsplit('/').nth(1) == Some("assets"))
        .then_some((path, file));
    }
    let mut header = [0; 512];
    let count = file.read(&mut header).ok()?;
    file.rewind().ok()?;
    infer::is_image(&header[..count]).then_some((path, file))
}

fn render_pdf(text: &str, images: &HashMap<String, String>) -> String {
    let mut html = String::new();
    let mut image = false;
    let events = markdown::events(text).filter_map(|mut event| {
        match &mut event {
            Event::Start(Tag::Link { .. }) | Event::End(TagEnd::Link) => return None,
            Event::Start(Tag::Image { dest_url, .. }) => {
                image = images.contains_key(dest_url.as_ref());
                *dest_url = images.get(dest_url.as_ref())?.as_str().into();
            }
            Event::End(TagEnd::Image) if !image => return None,
            Event::InlineHtml(raw) if raw.as_ref() != "<br>" => {
                let (url, alt) = markdown::html_image(raw)?;
                let dest = images.get(&url)?;
                let tag = format!(
                    r#"<img src="{}" alt="{}">"#,
                    quick_xml::escape::escape(dest),
                    quick_xml::escape::escape(alt)
                );
                *raw = tag.into();
            }
            _ => {}
        }
        Some(event)
    });
    html::push_html(&mut html, events);
    html
}

pub(super) fn write_files(
    job: &Job,
    root: &Path,
    paths: &[String],
    report: impl Fn(&Progress) -> DbResult<()>,
) -> DbResult<Progress> {
    let pdf = job.format == Format::Pdf;
    let mut output = Output::new(&job.target(), &job.name, job.format)?;
    let mut printer = pdf.then(pdf::Printer::new).transpose()?;
    let mut written = HashSet::new();
    let mut progress = Progress::batch(0, paths.len(), "");
    let mut last = Instant::now();
    for path in paths {
        progress.title.clone_from(path);
        if progress.done == 0 || last.elapsed() >= Duration::from_millis(80) {
            report(&progress)?;
            last = Instant::now();
        }
        let relative = Path::new(path);
        if !folders::is_markdown(relative)
            || relative.is_absolute()
            || path.split('/').any(|s| s.starts_with('.'))
        {
            return Err("导出路径无效".into());
        }
        let mut text = String::new();
        folders::open_file(&root.join(relative))?.read_to_string(&mut text)?;
        let assets = pdf.then(|| tempfile::tempdir_in(&job.stage)).transpose()?;
        let source = NoteRef::File {
            folder_id: String::new(),
            path: path.clone(),
        };
        let mut images = HashMap::new();
        for link in references::parse(&text, true).0 {
            if (!link.image && (pdf || !link.href.contains("assets/")))
                || images.contains_key(&link.href)
            {
                continue;
            }
            let Some((name, mut file)) = local_resource(root, &source, &link.href, link.image)
            else {
                continue;
            };
            if let Some(assets) = &assets {
                let target = assets.path().join(format!("image-{}", images.len()));
                io::copy(&mut file, &mut File::create_new(&target)?)?;
                let url = Url::from_file_path(target).map_err(|_| "无法暂存图片")?;
                images.insert(link.href, url.to_string());
            } else if written.insert(name.clone()) {
                output.file(&name, output::stored(), |to| {
                    io::copy(&mut file, to)?;
                    Ok(())
                })?;
            } else {
                continue;
            }
            if link.image {
                progress.images += 1;
            } else {
                progress.attachments += 1;
            }
        }
        if let (Some(printer), Some(dir)) = (printer.as_mut(), assets) {
            let title = relative
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("文档名无效")?;
            printer.print(
                title,
                &render_pdf(&text, &images),
                dir.path(),
                &job.target().join(relative.with_extension("pdf")),
            )?;
        } else {
            output.markdown(path, None, &text)?;
        }
        progress.done += 1;
    }
    output.finish()?;
    report(&progress)?;
    Ok(progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::ZipArchive;
    const IMAGE: &[u8] = include_bytes!("../../../tests/fixtures/note-512.png");

    #[test]
    fn batch_zip_preserves_selected_relative_markdown_and_resources() -> DbResult<()> {
        let input = tempfile::tempdir()?;
        let stage = tempfile::tempdir()?;
        let root = input.path().canonicalize()?;
        fs::create_dir(root.join("assets"))?;
        fs::create_dir(root.join("nested"))?;
        fs::write(root.join("assets/image.png"), IMAGE)?;
        fs::write(root.join("assets/file.bin"), b"attachment")?;
        fs::write(root.join("other.md"), "unselected")?;
        let content="![图](../assets/image.png) [附件](../assets/file.bin) [另篇](../other.md) ![网络](https://qimo.test/remote.png)";
        fs::write(root.join("nested/test.md"), content)?;
        let job = Job {
            id: 0,
            single: false,
            selection: None,
            format: Format::Zip,
            layout: Layout::Shared,
            database: PathBuf::new(),
            stage: stage.path().into(),
            name: "selected".into(),
        };
        let stats = write_files(&job, &root, &["nested/test.md".into()], |_| Ok(()))?;
        assert_eq!((stats.done, stats.images, stats.attachments), (1, 1, 1));
        let mut zip = ZipArchive::new(File::open(job.target())?)?;
        assert!(zip.by_name("selected/other.md").is_err());
        let mut text = String::new();
        zip.by_name("selected/nested/test.md")?
            .read_to_string(&mut text)?;
        assert_eq!(text, content);
        assert_eq!(
            zip.by_name("selected/assets/image.png")?.size(),
            IMAGE.len() as u64
        );
        Ok(())
    }

    #[test]
    fn batch_export_reparents_partial_selection_and_excludes_unselected_nodes() -> DbResult<()> {
        let mut db = Connection::open_in_memory()?;
        crate::store::initialize(&mut db)?;
        db.execute_batch("INSERT INTO knowledge_base(name) VALUES ('group');
            INSERT INTO document(id,base_id,parent_id,title) VALUES(1,1,NULL,'omit'),(2,1,1,'include'),(3,1,NULL,'exclude');
            INSERT INTO document_body(document_id,content_lake,plain_text) VALUES(2,'<p>hello</p>','hello');")?;
        let stage = tempfile::tempdir()?;
        let job = Job {
            id: 0,
            single: false,
            selection: Some(Selection::Documents(vec![2])),
            format: Format::Folder,
            layout: Layout::Shared,
            database: PathBuf::new(),
            stage: stage.path().into(),
            name: "selected".into(),
        };
        assert_eq!(job.write(&db, |_| Ok(()))?.done, 1);
        assert_eq!(
            fs::read_to_string(job.target().join("include.md"))?.trim(),
            "hello"
        );
        assert!(!job.target().join("omit").exists());
        Ok(())
    }

    #[test]
    fn batch_pdf_only_embeds_images_resolved_in_private_stage() {
        let html = render_pdf(
            "![ok](safe.png) ![bad](file:///etc/passwd) [x](javascript:alert) <script>hi</script>",
            &HashMap::from([("safe.png".into(), "file:///tmp/stage.png".into())]),
        );
        assert!(html.contains("file:///tmp/stage.png"));
        assert!(
            !html.contains("file:///etc")
                && !html.contains("javascript:")
                && !html.contains("<script>")
        );
    }
}
