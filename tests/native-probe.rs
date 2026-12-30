// Appended only to the throwaway test project in native.mjs.
static READ_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

#[tauri::command]
async fn qa_page(window: tauri::WebviewWindow) -> Option<String> {
    use objc2_web_kit::WKWebView;
    let (send, receive) = tokio::sync::oneshot::channel();
    window
        .with_webview(move |view| {
            // SAFETY: the callback runs on the main thread with a live editor.
            let editor: &WKWebView = unsafe { &*view.inner().cast() };
            let parent = unsafe { editor.superview() }.unwrap();
            let page = parent
                .subviews()
                .into_iter()
                .filter_map(|view| view.downcast::<WKWebView>().ok())
                .find(|view| !std::ptr::eq(&**view, editor));
            let _ = send.send(page.map(|view| {
                assert_eq!(view.frame().size.height, editor.frame().size.height - 52.);
                unsafe { view.title() }
                    .map(|title| title.to_string())
                    .unwrap_or_default()
            }));
        })
        .unwrap();
    receive.await.unwrap()
}

fn footprint(pid: i32) -> Option<f64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::uninit();
    // SAFETY: V2 identifies the output layout, read only after a successful syscall.
    unsafe {
        if pid <= 0
            || libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, usage.as_mut_ptr().cast()) != 0
        {
            return None;
        }
        Some(usage.assume_init().ri_phys_footprint as f64 / 1048576.)
    }
}

// Test build only. Ask this specific WKWebView for its own content process,
// avoiding unrelated windows and aggregate system-wide WebKit measurements.
fn report_memory(window: &tauri::WebviewWindow, stage: String) {
    window
        .with_webview(move |view| {
            use objc2::{msg_send, runtime::AnyObject, sel};
            // SAFETY: Tauri passes a live WKWebView to the main-thread callback.
            let web: &AnyObject = unsafe { &*view.inner().cast() };
            let available: bool =
                unsafe { msg_send![web, respondsToSelector: sel!(_webProcessIdentifier)] };
            let web_pid: i32 = if available {
                unsafe { msg_send![web, _webProcessIdentifier] }
            } else {
                0
            };
            let app = footprint(std::process::id() as i32);
            let content = footprint(web_pid);
            if let (Some(main), Some(page)) = (app, content) {
                println!(
                    "QIMO-MEM main={main:.1} web={page:.1} sum={:.1} MiB {stage}",
                    main + page
                );
            } else {
                println!("QIMO-MEM main={app:?} web={content:?} MiB {stage}");
            }
        })
        .unwrap();
}

#[tauri::command]
fn qa_report(window: tauri::WebviewWindow, message: String, done: bool) {
    let bytes = READ_BYTES.swap(0, std::sync::atomic::Ordering::Relaxed);
    let elapsed = STARTED.get().unwrap().elapsed().as_millis();
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: getrusage fills the struct before returning success.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } == 0 {
        let peak = unsafe { usage.assume_init() }.ru_maxrss / (1024 * 1024);
        println!("QIMO-QA {elapsed} ms since main, main process peak {peak} MiB");
    }
    println!("QIMO-QA original read bytes {bytes}");
    println!("QIMO-QA {message}");
    if !done {
        report_memory(&window, message.clone());
    }
    if done {
        if message == "created" {
            window.app_handle().exit(0);
        } else {
            window.close().unwrap();
        }
    }
}

#[tauri::command]
async fn qa_fill(db: tauri::State<'_, Database>, base_id: i64) -> Result<(), String> {
    db.run(move |conn| {
        let path = std::path::Path::new(conn.path().unwrap()).parent().unwrap();
        let temporary = std::path::PathBuf::from(std::env::var("QIMO_QA_DIR")?);
        if path.canonicalize()? != temporary.canonicalize()?
            || !temporary.ends_with("qa-data")
            || !temporary
                .canonicalize()?
                .starts_with(std::env::temp_dir().canonicalize()?)
        {
            return Err("Not an isolated test directory".into());
        }
        conn.execute(
            "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<99997)
             INSERT INTO document (base_id,title,parent_id,sort_order)
             SELECT ?1,'备忘录 '||n,CASE WHEN n<=10000 THEN
               (SELECT min(id) FROM document WHERE base_id=?1) END, (n+10)*1024 FROM ids",
            [base_id],
        )?;
        Ok(())
    })
    .await
}
