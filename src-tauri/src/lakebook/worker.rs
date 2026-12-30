//! One short-lived process per import. Only progress and the final counts
//! cross the pipes. The parent controls entry into the write transaction.
use super::{Database, DbResult, ImageCache, Imported, Plan, Progress, Report};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const FLAG: &str = "--qimo-lakebook-worker";

#[derive(Serialize, Deserialize)]
struct Request {
    source: PathBuf,
    folder: bool,
    database: PathBuf,
}

#[derive(Serialize, Deserialize)]
enum Event {
    Progress(Progress),
    Ready,
    Finished(Result<Imported, String>),
}

fn send(event: Event) -> DbResult<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &event)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

fn execute() -> DbResult<Imported> {
    let mut input = io::stdin().lock();
    let mut line = String::new();
    input.read_line(&mut line)?;
    let job: Request = serde_json::from_str(&line)?;
    let mut conn = Database::import_connection(&job.database)?;
    let cache = ImageCache::open(&job.database.with_file_name("preview.db"));
    let last = Cell::new(Instant::now());
    let report = |p: &Progress| {
        if p.done == 0 || p.done == p.total || last.get().elapsed() >= Duration::from_millis(80) {
            let _ = send(Event::Progress(p.clone()));
            last.set(Instant::now());
        }
    };
    let ready = || -> DbResult<()> {
        send(Event::Ready)?;
        let mut permission = [0];
        input.read_exact(&mut permission)?;
        if permission != [1] {
            return Err("已取消导入".into());
        }
        Ok(())
    };
    if job.folder {
        Plan::prepare_folder(&job.source, &report)?.run(&mut conn, &cache, &report, ready)
    } else {
        Plan::prepare(&job.source, &report)?.run(&mut conn, &cache, &report, ready)
    }
}

// Invoked before Tauri initializes a second Cocoa application or web view.
pub(crate) fn run_if_requested() -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(FLAG.as_ref()) {
        return false;
    }
    let _ = send(Event::Finished(execute().map_err(|e| e.to_string())));
    true
}

fn next_event(input: &mut impl BufRead, report: Report<'_>) -> DbResult<Event> {
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Err("导入进程提前结束，请检查磁盘空间并重试".into());
        }
        match serde_json::from_str(&line)? {
            Event::Progress(progress) => report(&progress),
            event => return Ok(event),
        }
    }
}

pub(super) fn import(
    executable: &Path,
    source: &Path,
    folder: bool,
    db: &Database,
    report: Report<'_>,
) -> DbResult<Imported> {
    // The parent owns the outer directory so even a crashed child cannot
    // leave its partially downloaded originals behind.
    let scratch = tempfile::Builder::new().prefix("qimo-job-").tempdir()?;
    let mut child = Command::new(executable)
        .arg(FLAG)
        .env("TMPDIR", scratch.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| -> DbResult<Imported> {
        let mut output = child.stdin.take().ok_or("无法连接导入进程")?;
        let mut input = BufReader::new(child.stdout.take().ok_or("无法读取导入进度")?);
        serde_json::to_writer(
            &mut output,
            &Request {
                source: source.into(),
                folder,
                database: db.path().into(),
            },
        )?;
        output.write_all(b"\n")?;
        match next_event(&mut input, report)? {
            Event::Finished(result) => result.map_err(Into::into),
            Event::Ready => db.import_blocking(|_| {
                output.write_all(&[1])?;
                match next_event(&mut input, report)? {
                    Event::Finished(result) => result.map_err(Into::into),
                    _ => Err("无法确认导入结果，请检查知识库".into()),
                }
            }),
            _ => unreachable!(),
        }
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    child.wait()?;
    result
}
