//! Each worker owns a short-lived system libcurl handle. Resetting a request
//! retains its DNS/TLS connections, dropping the worker closes them all.
use crate::{images::MAX_SOURCE, store::DbResult};
use curl::easy::{Easy, List};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufWriter, Read, Write},
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use tauri::Url;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Content {
    pub digest: [u8; 32],
    pub size: u64,
}

struct Sink {
    file: BufWriter<File>,
    hash: Sha256,
    bytes: u64,
    image: bool,
}

impl Sink {
    fn new(path: &Path, image: bool) -> io::Result<Self> {
        Ok(Self {
            file: BufWriter::with_capacity(64 * 1024, File::create(path)?),
            hash: Sha256::new(),
            bytes: 0,
            image,
        })
    }

    fn finish(mut self) -> DbResult<Content> {
        self.file.flush()?;
        Ok(Content {
            digest: self.hash.finalize().into(),
            size: self.bytes,
        })
    }
}

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.image && self.bytes + bytes.len() as u64 > MAX_SOURCE as u64 {
            return Err(io::Error::other("图片大于 256 MiB"));
        }
        self.file.write_all(bytes)?;
        self.hash.update(bytes);
        self.bytes += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

pub(super) fn stage(mut reader: impl Read, path: &Path, image: bool) -> DbResult<Content> {
    let mut sink = Sink::new(path, image)?;
    io::copy(&mut reader, &mut sink)?;
    sink.finish()
}

// Images in either import format may come from a public web host. Attachments
// have no image size limit, so only fetch them from known Yuque storage.
pub(super) fn remote(src: &str, attachment: bool) -> Result<String, &'static str> {
    let url = if src.starts_with("//") {
        Url::parse(&format!("https:{src}"))
    } else {
        Url::parse(src)
    };
    let mut url = url.map_err(|_| "资源地址格式无效")?;
    if !web_resource(&url, attachment) {
        return Err(if attachment {
            "不支持的附件地址"
        } else {
            "不支持的图片地址"
        });
    }
    url.set_fragment(None);
    Ok(url.into())
}

// Resolve each hop ourselves, then pin curl to a public address.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(addr) => {
            !addr.is_private()
                && !addr.is_loopback()
                && !addr.is_link_local()
                && !addr.is_documentation()
                && !matches!(
                    addr.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, _]
                        | [192, 88, 99, _]
                        | [198, 18..=19, ..]
                )
        }
        IpAddr::V6(addr) => {
            let [first, second, ..] = addr.segments();
            (0x2000..=0x3fff).contains(&first)
                && !matches!(
                    (first, second),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, _)
                )
        }
    }
}

fn web_resource(url: &Url, attachment: bool) -> bool {
    if attachment
        && !(url.scheme() == "https"
            && matches!(url.host_str(), Some("cdn.nlark.com" | "cdn.yuque.com"))
            && url.path().starts_with("/yuque/"))
    {
        return false;
    }
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

#[cfg(test)]
pub(super) static MOCK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(test)]
pub(super) static MOCK_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

fn resolve(url: &Url, attachment: bool) -> DbResult<SocketAddr> {
    if !web_resource(url, attachment) {
        return Err("不支持该资源地址".into());
    }
    let host = url.host_str().unwrap().trim_matches(['[', ']']);
    let port = url.port_or_known_default().unwrap();
    #[cfg(test)]
    if host == "image.qimo.invalid" {
        return Ok(SocketAddr::from((
            [127, 0, 0, 1],
            MOCK_PORT.load(Ordering::Relaxed),
        )));
    }
    let mut addresses = (host, port)
        .to_socket_addrs()
        .map_err(|_| "无法解析资源域名")?;
    addresses
        .find(|addr| public(addr.ip()))
        .ok_or_else(|| "不允许访问本机或内网资源".into())
}

pub(super) fn download(
    client: &mut Easy,
    url: &str,
    path: &Path,
    image: bool,
    stopped: &AtomicBool,
) -> DbResult<Content> {
    let mut url = Url::parse(url)?;
    for _ in 0..=5 {
        client.reset();
        client.url(url.as_str())?;
        let mut targets = List::new();
        targets.append(&format!("::{}", resolve(&url, !image)?))?;
        client.proxy("")?;
        client.connect_to(targets)?;
        client.timeout(Duration::from_secs(if image { 30 } else { 180 }))?;
        if let Some(content) = request(client, path, image, stopped)? {
            return Ok(content);
        }
        let to = client.redirect_url()?.ok_or("资源重定向缺少地址")?;
        let next = url.join(to).map_err(|_| "资源重定向地址无效")?;
        if url.scheme() == "https" && next.scheme() != "https" {
            return Err("不安全的资源重定向".into());
        }
        url = next;
    }
    Err("资源重定向次数过多".into())
}

fn request(
    client: &mut Easy,
    path: &Path,
    image: bool,
    stopped: &AtomicBool,
) -> DbResult<Option<Content>> {
    // Use the same libcurl user agent as the macOS command line client.
    client.useragent(&format!("curl/{}", curl::Version::get().version()))?;
    client.connect_timeout(Duration::from_secs(10))?;
    client.fail_on_error(true)?;
    client.follow_location(false)?;
    client.progress(true)?;
    if image {
        client.max_filesize(MAX_SOURCE as u64)?;
    }
    for attempt in 0..=2 {
        if attempt != 0 {
            thread::sleep(Duration::from_secs(1));
        }
        if stopped.load(Ordering::Relaxed) {
            return Err("已取消资源下载".into());
        }

        let mut sink = Sink::new(path, image)?;
        let mut write_error = None;
        let result = {
            let mut request = client.transfer();
            request.progress_function(|_, _, _, _| !stopped.load(Ordering::Relaxed))?;
            request.write_function(|data| match sink.write_all(data) {
                Ok(()) => Ok(data.len()),
                Err(error) => {
                    write_error = Some(error);
                    Ok(0)
                }
            })?;
            request.perform()
        };
        if let Some(error) = write_error {
            return Err(error.into());
        }
        let status = client.response_code()?;
        if result.is_ok() && status == 200 {
            return sink.finish().map(Some);
        }
        if result.is_ok() && matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Ok(None);
        }
        if let Err(err) = &result {
            if err.is_filesize_exceeded() {
                return Err("图片大于 256 MiB".into());
            }
        }
        let retry = matches!(status, 408 | 429 | 500 | 502 | 503 | 504)
            || result.is_err_and(|e| {
                e.is_operation_timedout()
                    || e.is_recv_error()
                    || e.is_send_error()
                    || e.is_got_nothing()
                    || e.is_http2_stream_error()
                    || e.is_partial_file()
            });
        if !retry || attempt == 2 {
            // Signed URLs and response bodies must never reach the UI or logs.
            if status == 0 || status == 200 {
                return Err("连接资源服务失败或传输中断，请检查网络".into());
            }
            return Err(format!("无法取回资源（HTTP {status}），请检查访问权限").into());
        }
    }
    unreachable!()
}
