//! Only a finished PDF reaches the application's native print dialog.
//! The short-lived worker owns WebKit and decoded images.
use crate::store::DbResult;
use quick_xml::escape::escape;
use serde::Deserialize;
use serde_json::Value;
use std::{
    ffi::{c_char, c_void, CString},
    fs,
    io::{BufWriter, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::NonNull,
};
use tauri::Url;
use tempfile::{NamedTempFile, TempDir};

const STYLE: &str = include_str!("pdf/print.css");
const HEAD: &str = r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src file:; style-src 'unsafe-inline'; base-uri 'none'">
"#;

#[link(name = "CoreImage", kind = "framework")]
unsafe extern "C" {
    fn qimo_prepare_print_image(
        source: *const c_char,
        destination: *const c_char,
        crop: *const f64,
        turns: u32,
    ) -> i32;
    fn qimo_printer_new() -> *mut c_void;
    fn qimo_print_pdf(
        printer: *mut c_void,
        source: *const c_char,
        destination: *const c_char,
    ) -> i32;
    fn qimo_printer_release(printer: *mut c_void);
    fn qimo_present_print(path: *const c_char, title: *const c_char) -> i32;
}

// The resolver supplied a file in this note's private staging directory.
// Never clip the original with CSS: PDF readers could still extract all pixels.
pub(super) fn image_url(url: String, card: &Value) -> DbResult<String> {
    const FULL: [f64; 4] = [0., 0., 1., 1.];
    let crop = match &card["crop"] {
        Value::Null => FULL,
        value => <[f64; 4]>::deserialize(value).map_err(|_| "图片裁剪信息无效")?,
    };
    let [left, top, right, bottom] = crop;
    if !crop.iter().all(|n| (0.0..=1.0).contains(n)) || left >= right || top >= bottom {
        return Err("图片裁剪范围无效".into());
    }
    let turns = match &card["rotation"] {
        Value::Null => 0,
        value => {
            let angle = value
                .as_f64()
                .filter(|n| n % 90.0 == 0.0)
                .ok_or("图片旋转角度无效")?;
            (angle.rem_euclid(360.0) / 90.0) as u32
        }
    };
    if crop == FULL && turns == 0 {
        return Ok(url);
    }

    let original = Url::parse(&url)?
        .to_file_path()
        .map_err(|_| "无法定位 PDF 原图")?;
    let [l, t, r, b] = crop.map(f64::to_bits);
    let rendered = original.with_extension(format!("{turns}-{l:x}-{t:x}-{r:x}-{b:x}.png"));
    if !rendered.try_exists()? {
        let src = CString::new(original.as_os_str().as_bytes())?;
        let dest = CString::new(rendered.as_os_str().as_bytes())?;
        // SAFETY: all arguments live throughout this synchronous conversion.
        if unsafe { qimo_prepare_print_image(src.as_ptr(), dest.as_ptr(), crop.as_ptr(), turns) }
            == 0
        {
            return Err("无法按裁剪或旋转设置生成 PDF 图片".into());
        }
    }
    Ok(Url::from_file_path(rendered)
        .map_err(|_| "无法定位 PDF 图片")?
        .into())
}

pub(super) async fn present(
    app: &tauri::AppHandle,
    stage: TempDir,
    path: PathBuf,
    title: String,
) -> Result<bool, String> {
    let path = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let title = CString::new(title).map_err(|e| e.to_string())?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        // SAFETY: the call is synchronous on AppKit's main thread. Even if the
        // caller goes away, both strings and the temporary PDF stay alive.
        let result = unsafe { qimo_present_print(path.as_ptr(), title.as_ptr()) };
        drop(stage);
        let _ = tx.send(result);
    })
    .map_err(|e| e.to_string())?;
    match rx.await {
        Ok(1) => Ok(true),
        Ok(0) => Ok(false),
        _ => Err("无法打开打印窗口".into()),
    }
}

pub(super) struct Printer(NonNull<c_void>);

impl Printer {
    pub(super) fn new() -> DbResult<Self> {
        // SAFETY: the bridge checks the main thread before starting AppKit.
        let native = unsafe { qimo_printer_new() };
        Ok(Self(
            NonNull::new(native).ok_or("PDF 导出需要 macOS 11 或更高版本")?,
        ))
    }

    pub(super) fn print(
        &mut self,
        title: &str,
        html_body: &str,
        assets: &Path,
        output: &Path,
    ) -> DbResult<()> {
        let html = document(title, html_body, assets)?;
        let source = CString::new(html.path().as_os_str().as_bytes())?;
        let destination = CString::new(output.as_os_str().as_bytes())?;
        fs::create_dir_all(output.parent().ok_or("无效的 PDF 导出路径")?)?;
        if output.try_exists()? {
            return Err("导出目录中已存在同名 PDF".into());
        }

        // SAFETY: the worker owns the printer. Calls are serialized, strings
        // and the temporary source remain valid until the print job finishes.
        match unsafe { qimo_print_pdf(self.0.as_ptr(), source.as_ptr(), destination.as_ptr()) } {
            0 => Ok(()),
            1 => Err("PDF 页面加载失败".into()),
            2 => Err("PDF 中的图片无法读取，请检查原图".into()),
            3 => Err("PDF 生成超时，请检查文档内容".into()),
            _ => Err("无法生成 PDF，请检查目标目录和磁盘空间".into()),
        }
    }
}

impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: one release for the retained object returned from new().
        unsafe { qimo_printer_release(self.0.as_ptr()) }
    }
}

fn document(title: &str, body: &str, assets: &Path) -> DbResult<NamedTempFile> {
    let mut source = tempfile::Builder::new()
        .suffix(".html")
        .tempfile_in(assets)?;
    let title = escape(title);
    let mut out = BufWriter::new(source.as_file_mut());
    write!(
        out,
        r#"{HEAD}<title>{title}</title><style>{STYLE}</style></head>
<body><h1 class="title">{title}</h1>{body}</body></html>"#
    )?;
    out.flush()?;
    drop(out);
    Ok(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_html_is_private_restricts_sources_and_escapes_titles() -> DbResult<()> {
        let assets = tempfile::tempdir()?;
        let source = document(
            "</title><script>test</script>",
            "<p>正文</p>",
            assets.path(),
        )?;
        let html = fs::read_to_string(source.path())?;
        assert_eq!(source.path().parent(), Some(assets.path()));
        assert!(html.contains("default-src 'none'; img-src file:"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("<p>正文</p>"));
        drop(source);
        assert_eq!(assets.path().read_dir()?.count(), 0);
        Ok(())
    }
}
