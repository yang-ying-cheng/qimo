//! Only one upload is in flight. Keep at most one IPC chunk in memory,
//! spooling library uploads anonymously and folder uploads beside the note.
use super::{named_url, store_stream, Database, DbResult, CHUNK_SIZE};
use crate::folders::{attachments::Attachment, Folders};
use percent_encoding::percent_decode_str;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Seek, Write},
    sync::Mutex,
};
use tauri::{
    ipc::{InvokeBody, Request},
    State,
};

#[derive(Default)]
pub struct Upload(Mutex<Option<Pending>>);

#[derive(Clone, Copy)]
enum Target<'a> {
    Database(&'a Database),
    Folder(&'a Folders, &'a str, &'a str),
}

enum Sink {
    Database(File, Sha256),
    Folder(Attachment),
}

struct Pending {
    token: String,
    name: String,
    size: u64,
    written: u64,
    sink: Sink,
}

impl Upload {
    fn append(
        &self,
        target: Target<'_>,
        token: &str,
        name: &str,
        size: u64,
        offset: u64,
        bytes: &[u8],
    ) -> DbResult<Option<String>> {
        let mut slot = self.0.lock().map_err(|_| "附件写入失败")?;
        if offset != 0 && slot.as_ref().is_none_or(|p| p.token != token) {
            return Err("附件上传已中断".into());
        }
        let pending = slot.take().filter(|_| offset != 0);
        if bytes.len() > CHUNK_SIZE
            || (bytes.is_empty() && size != 0)
            || offset > size
            || bytes.len() as u64 > size - offset
        {
            return Err("附件分块大小无效".into());
        }
        let written = offset + bytes.len() as u64;
        if pending
            .as_ref()
            .is_some_and(|p| p.written != offset || p.size != size || p.name != name)
        {
            return Err("附件分块信息不一致".into());
        }
        let url = |id: String| named_url(&format!("https://qimo.invalid/attachments/{id}"), name);
        let sink = match (target, pending.map(|p| p.sink)) {
            (Target::Database(db), None) if written == size => {
                let digest = Sha256::digest(bytes).into();
                let id = db.write_blocking(|conn| {
                    store_stream(conn, name, digest, || Ok((bytes, size)))
                })?;
                return Ok(Some(url(id)));
            }
            (Target::Database(db), sink) => {
                let (mut file, mut hash) = match sink {
                    Some(Sink::Database(file, hash)) => (file, hash),
                    None => (tempfile::tempfile()?, Sha256::new()),
                    _ => return Err("附件保存位置已更改".into()),
                };
                file.write_all(bytes)?;
                hash.update(bytes);
                if written == size {
                    let digest = hash.finalize().into();
                    let id = db.write_blocking(|conn| {
                        store_stream(conn, name, digest, || {
                            file.rewind()?;
                            Ok((file, size))
                        })
                    })?;
                    return Ok(Some(url(id)));
                }
                Sink::Database(file, hash)
            }
            (Target::Folder(state, id, note), sink) => {
                let mut file = match sink {
                    Some(Sink::Folder(file)) => file,
                    None => Attachment::new(state, id, note, name, token)?,
                    _ => return Err("附件保存位置已更改".into()),
                };
                file.append(id, note, bytes)?;
                if written == size {
                    return file.finish(state, name).map(Some);
                }
                Sink::Folder(file)
            }
        };
        *slot = Some(Pending {
            token: token.to_owned(),
            name: name.to_owned(),
            size,
            written,
            sink,
        });
        Ok(None)
    }
}

#[tauri::command]
pub async fn upload_attachment(
    db: State<'_, Database>,
    folders: State<'_, Folders>,
    upload: State<'_, Upload>,
    request: Request<'_>,
) -> Result<Option<String>, String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("请传入附件二进制数据".into());
    };
    let header = |key: &str| {
        request
            .headers()
            .get(key)
            .and_then(|v| v.to_str().ok())
            .ok_or("缺少附件分块信息")
    };
    let name = percent_decode_str(header("x-qimo-name")?)
        .decode_utf8()
        .map_err(|_| "附件名无效")?;
    let token = header("x-qimo-upload")?;
    let size = header("x-qimo-size")?.parse().map_err(|_| "附件大小无效")?;
    let offset = header("x-qimo-offset")?
        .parse()
        .map_err(|_| "附件偏移无效")?;
    // A partial or malformed folder destination must never fall back to SQLite.
    let note;
    let target = if request.headers().contains_key("x-qimo-folder")
        || request.headers().contains_key("x-qimo-note")
    {
        note = percent_decode_str(header("x-qimo-note")?)
            .decode_utf8()
            .map_err(|_| "笔记路径编码无效")?;
        Target::Folder(&folders, header("x-qimo-folder")?, &note)
    } else {
        Target::Database(&db)
    };
    tokio::task::block_in_place(|| {
        upload
            .append(target, token, &name, size, offset, bytes)
            .map_err(|e| e.to_string())
    })
}

#[tauri::command]
pub async fn cancel_attachment_upload(
    upload: State<'_, Upload>,
    token: String,
) -> Result<(), String> {
    let mut slot = upload.0.lock().map_err(|_| "附件上传已中断")?;
    if slot.as_ref().is_some_and(|p| p.token == token) {
        *slot = None;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::{copy, find, reference_name};
    use std::{fs, os::unix::fs::symlink, path::PathBuf};

    fn folder() -> DbResult<(tempfile::TempDir, Folders, String, PathBuf)> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?.join("notes");
        fs::create_dir(&root)?;
        fs::write(
            temp.path().join("folders.json"),
            serde_json::to_vec(&[&root])?,
        )?;
        let id = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
        let folders = Folders::new(temp.path());
        Ok((temp, folders, id, root))
    }

    #[test]
    fn folder_chunks_publish_beside_note_and_round_trip_as_a_relative_link() -> DbResult<()> {
        let (_temp, state, id, root) = folder()?;
        let note = "目录 #1/笔记.MD";
        fs::create_dir(root.join("目录 #1"))?;
        fs::write(root.join(note), "")?;
        let assets = root.join("目录 #1/assets");
        let target = Target::Folder(&state, &id, note);
        let upload = Upload::default();
        let name = "a #?&%.txt";
        assert!(upload.append(target, "one", name, 4, 0, b"ab")?.is_none());
        assert!(!assets.join(name).exists());
        let url = upload.append(target, "one", name, 4, 2, b"cd")?.unwrap();
        assert_eq!(fs::read(assets.join(name))?, b"abcd");
        let card = crate::lakebook::encode_card(&serde_json::json!({"url":url,"name":"附件"}));
        let markdown = tauri::async_runtime::block_on(crate::markdown::editor::merge_markdown(
            String::new(),
            id.clone(),
            root.to_str().unwrap().into(),
            note.into(),
            String::new(),
            format!(r#"<p><card name="file" value="{card}"/></p>"#),
        ))?;
        assert_eq!(markdown.trim(), "[附件](assets/a%20%23%3F%26%25.txt)");

        let next = upload.append(target, "two", name, 0, 0, b"")?.unwrap();
        assert!(next.ends_with("%20%282%29.txt"));
        assert_eq!(fs::read(assets.join(name))?, b"abcd");
        assert_eq!(fs::metadata(assets.join("a #?&% (2).txt"))?.len(), 0);
        assert_eq!(fs::read_dir(&assets)?.count(), 2);
        Ok(())
    }

    #[test]
    fn folder_upload_rejects_path_escape_and_interrupted_or_redirected_chunks() -> DbResult<()> {
        let (temp, state, id, root) = folder()?;
        fs::write(root.join("note.md"), "")?;
        let outside = temp.path().join("outside.md");
        fs::write(&outside, "original")?;
        symlink(&outside, root.join("link.md"))?;
        let upload = Upload::default();
        let target = Target::Folder(&state, &id, "note.md");
        for note in ["../outside.md", "link.md", "missing.md", "not.txt"] {
            let t = Target::Folder(&state, &id, note);
            assert!(upload.append(t, "t", "x.txt", 1, 0, b"x").is_err());
        }
        for name in ["", ".", "../other", "/tmp/other", ".hidden", "a\\b"] {
            assert!(upload.append(target, "t", name, 1, 0, b"x").is_err());
        }
        let assets = root.join("assets");
        assert!(!assets.exists());
        symlink(temp.path(), &assets)?;
        assert!(upload.append(target, "t", "x.txt", 1, 0, b"x").is_err());
        fs::remove_file(&assets)?;

        let db = Database::open(&temp.path().join("test.db"))?;
        let redirected = Target::Folder(&state, &id, "other.md");
        for other in [Target::Database(&db), redirected] {
            assert!(upload.append(target, "t", "x.txt", 2, 0, b"x")?.is_none());
            assert!(upload.append(other, "t", "x.txt", 2, 1, b"y").is_err());
            assert_eq!(fs::read_dir(&assets)?.count(), 0);
        }
        assert!(!db.read_blocking(|c| Ok(c.table_exists(None, "attachment")?))?);

        assert!(upload.append(target, "t", "x.txt", 2, 0, b"x")?.is_none());
        let replaced = fs::read_dir(&assets)?.next().unwrap()?.path();
        fs::remove_file(&replaced)?;
        fs::write(&replaced, b"unrelated")?;
        assert!(upload.append(target, "t", "x.txt", 2, 1, b"y").is_err());
        assert_eq!(fs::read(&replaced)?, b"unrelated");
        fs::remove_file(&replaced)?;

        symlink(&outside, assets.join("link"))?;
        assert!(upload.append(target, "t", "link", 1, 0, b"x").is_err());
        assert_eq!(fs::read(&outside)?, b"original");

        assert!(upload.append(target, "t", "x.txt", 2, 0, b"x")?.is_none());
        let moved = root.join("moved");
        fs::rename(&assets, &moved)?;
        symlink(temp.path(), &assets)?;
        assert!(upload.append(target, "t", "x.txt", 2, 1, b"y").is_err());
        assert!(!temp.path().join("x.txt").exists());
        assert_eq!(fs::read_dir(moved)?.count(), 1);
        Ok(())
    }

    #[test]
    fn partial_chunks_never_commit_and_names_belong_to_each_reference() -> DbResult<()> {
        let tmp = tempfile::tempdir()?;
        let db = Database::open(&tmp.path().join("test.db"))?;
        let upload = Upload::default();
        let push = |name: &str, pos, bytes: &[u8]| {
            upload.append(Target::Database(&db), "task", name, 4, pos, bytes)
        };
        assert!(push("a", 0, b"ab")?.is_none());
        assert!(push("a", 1, b"cd").is_err());
        assert!(push("a", 2, b"cd").is_err());
        assert!(!db.read_blocking(|c| Ok(c.table_exists(None, "attachment")?))?);
        let name = "私人 #?&%.txt";
        assert!(push(name, 0, b"ab")?.is_none());
        let first = push(name, 2, b"cd")?.unwrap();
        let other = push("公开.md", 0, b"abcd")?.unwrap();
        assert_eq!(first.split('?').next(), other.split('?').next());
        assert_eq!(reference_name(&first).unwrap(), name);
        assert_eq!(reference_name(&other).unwrap(), "公开.md");
        db.read_blocking(|conn| {
            let id = format!("{:x}", Sha256::digest(b"abcd"));
            let (row, _) = find(conn, &id)?;
            let mut data = Vec::new();
            copy(conn, row, &id, &mut data)?;
            assert_eq!(data, b"abcd");
            Ok(())
        })
    }
}
