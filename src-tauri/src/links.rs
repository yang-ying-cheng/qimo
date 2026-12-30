use tauri::Url;

#[cfg(target_os = "macos")]
pub mod page;

fn web_address(address: &str) -> Result<Url, String> {
    let url = Url::parse(address).map_err(|_| "链接地址无效")?;
    if matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
    {
        Ok(url)
    } else {
        Err("只支持在浏览器中打开普通网页链接".into())
    }
}

#[tauri::command]
pub async fn open_url(url: String) -> Result<(), String> {
    let url = web_address(&url)?;
    // Only an explicit visit in Lake reaches this command. Never pass text to a shell.
    let status = tauri::async_runtime::spawn_blocking(move || {
        std::process::Command::new("/usr/bin/open")
            .arg(url.as_str())
            .status()
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("无法打开网页链接".into())
    }
}

#[cfg(test)]
mod tests {
    use super::web_address;

    #[test]
    fn allows_only_browser_links() {
        for url in ["http://example.com", "https://example.org/a?b=1&c=2#toc"] {
            assert!(web_address(url).is_ok());
        }
        for url in [
            "javascript:alert(1)",
            "file:///tmp",
            "-a",
            "qimo://localhost/images/1",
            "data:text/html,<p>",
            "https://name:pass@example.org",
        ] {
            assert!(web_address(url).is_err());
        }
    }
}
