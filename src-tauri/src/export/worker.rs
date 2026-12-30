use super::{DbResult, Job, Progress};
use crate::store::open_reader;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::Mutex,
};
use tauri::ipc::Channel;

const FLAG: &str = "--qimo-export-worker";

#[derive(Serialize, Deserialize)]
enum Event {
    Progress(Progress),
    Finished(Result<Progress, String>),
}

fn send(event: &Event) -> DbResult<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, event)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

fn execute() -> DbResult<Progress> {
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let job: Job = serde_json::from_str(&line)?;
    // The parent keeps this pipe open throughout. Don't leave WebKit or a
    // long-lived read transaction behind if the application exits unexpectedly.
    std::thread::spawn(|| {
        let _ = io::stdin().read_exact(&mut [0]);
        std::process::exit(1);
    });
    let mut progress = Progress::default();
    if job.single {
        progress.set_stage(0, "正在准备文档");
    }
    send(&Event::Progress(progress))?;
    let conn = open_reader(&job.database)?;
    job.write(&conn, |p| send(&Event::Progress(p.clone())))
}

pub(crate) fn run_if_requested() -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(FLAG.as_ref()) {
        return false;
    }
    let _ = send(&Event::Finished(execute().map_err(|e| e.to_string())));
    true
}

struct Running {
    task_id: u32,
    process: Child,
    cancelled: bool,
}

static ACTIVE: Mutex<Option<Running>> = Mutex::new(None);

pub(super) fn cancel(task_id: u32) -> Result<(), String> {
    if let Some(job) = ACTIVE.lock().unwrap().as_mut() {
        // A delayed confirmation may arrive after another export has started.
        if job.task_id != task_id || job.cancelled {
            return Ok(());
        }
        job.process.kill().map_err(|e| e.to_string())?;
        job.cancelled = true;
    }
    Ok(())
}

pub(super) fn run(
    job: &Job,
    task_id: u32,
    on_progress: Channel<Progress>,
) -> DbResult<Option<Progress>> {
    let mut process = Command::new(std::env::current_exe()?)
        .arg(FLAG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut reader = BufReader::new(process.stdout.take().unwrap());
    let mut input = process.stdin.take().unwrap();
    *ACTIVE.lock().unwrap() = Some(Running {
        task_id,
        process,
        cancelled: false,
    });
    let result = (|| -> DbResult<Progress> {
        serde_json::to_writer(&mut input, job)?;
        input.write_all(b"\n")?;
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                return Err("导出进程意外结束，请检查可用空间".into());
            }
            match serde_json::from_str(&line)? {
                Event::Progress(p) => on_progress.send(p)?,
                Event::Finished(result) => return result.map_err(Into::into),
            }
        }
    })();
    // Wait before releasing the parent's private staging directory, even on
    // cancellation, WebKit failure or a disconnected progress channel.
    let mut job = ACTIVE.lock().unwrap().take().unwrap();
    if result.is_err() {
        let _ = job.process.kill();
    }
    let status = job.process.wait()?;
    if job.cancelled {
        return Ok(None);
    }
    let progress = result?;
    if !status.success() {
        return Err("导出进程未正常退出".into());
    }
    Ok(Some(progress))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_only_stops_the_requested_worker_and_is_idempotent() -> DbResult<()> {
        // Keep the child blocked on our pipe, as the exporter is while awaiting a job.
        let process = Command::new("/bin/cat").stdin(Stdio::piped()).spawn()?;
        *ACTIVE.lock().unwrap() = Some(Running {
            task_id: 42,
            process,
            cancelled: false,
        });
        cancel(41)?;
        assert!(!ACTIVE.lock().unwrap().as_ref().unwrap().cancelled);
        cancel(42)?;
        cancel(42)?;
        let mut running = ACTIVE.lock().unwrap().take().unwrap();
        let status = running.process.wait()?;
        assert!(running.cancelled && !status.success());
        cancel(42)?;
        Ok(())
    }
}
