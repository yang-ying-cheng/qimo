//! A temporary native sibling of the editor. The note stays mounted and the
//! remote page never receives the application's IPC bridge or URL handlers.
use super::web_address;
use block2::DynBlock;
use objc2::{
    define_class, msg_send, rc::Retained, runtime::ProtocolObject, DeclaredClass, MainThreadOnly,
};
use objc2_app_kit::NSAutoresizingMaskOptions as Resize;
use objc2_foundation::{
    NSError, NSObjectProtocol, NSString, NSURLErrorCancelled, NSURLRequest, NSURL,
};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationActionPolicy as Policy, WKNavigationDelegate,
    WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};
use tauri::{Emitter, Url, WebviewWindow};
use tokio::sync::oneshot;

const HEADER_HEIGHT: f64 = 52.0;

fn address(url: Option<Retained<NSURL>>) -> Option<Url> {
    let value = url?.absoluteString()?;
    web_address(&value.to_string()).ok()
}

define_class!(
    // The superview retains this view. WebKit's delegate reference is weak.
    #[unsafe(super(WKWebView))]
    #[ivars = WebviewWindow]
    struct QimoLinkPage;

    unsafe impl NSObjectProtocol for QimoLinkPage {}

    unsafe impl WKNavigationDelegate for QimoLinkPage {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            handler: &DynBlock<dyn Fn(Policy)>,
        ) {
            // SAFETY: WebKit provides the action and a single-use decision block.
            // A missing target frame denotes a popup. Validate later navigations too.
            let allow = unsafe {
                action.targetFrame().is_some() && address(action.request().URL()).is_some()
            };
            handler.call((if allow { Policy::Allow } else { Policy::Cancel },));
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn committed(&self, view: &WKWebView, _: Option<&WKNavigation>) {
            // SAFETY: the delegate executes on the view's main thread.
            if let Some(url) = address(unsafe { view.URL() }) {
                let _ = self.ivars().emit("qimo-page-url", url.as_str());
            }
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed_to_start(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            self.failed(error);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failed_to_load(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            self.failed(error);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn terminated(&self, _: &WKWebView) {
            self.dismiss("网页进程已退出，请重新打开链接");
        }
    }
);

impl QimoLinkPage {
    fn failed(&self, error: &NSError) {
        // Starting another navigation cancels the previous one.
        if error.code() != NSURLErrorCancelled {
            self.dismiss(&format!("网页打开失败，{}", error.localizedDescription()));
        }
    }

    fn dismiss(&self, message: &str) {
        let _ = self.ivars().emit("qimo-page-error", message);
        self.close();
    }

    fn close(&self) {
        // SAFETY: all calls run on the main thread. Disconnect before stopping
        // so the cancellation can't dismiss a newly opened page.
        unsafe {
            self.setNavigationDelegate(None);
            self.stopLoading();
        }
        self.removeFromSuperview();
    }
}

async fn show(window: WebviewWindow, url: Option<Url>) -> Result<(), String> {
    let (send, receive) = oneshot::channel();
    let owner = window.clone();
    window
        .with_webview(move |platform| {
            // SAFETY: Tauri supplies its live WKWebView on the AppKit thread.
            let editor: &WKWebView = unsafe { &*platform.inner().cast() };
            let _ = send.send(display(owner, editor, url));
        })
        .map_err(|error| error.to_string())?;
    receive.await.map_err(|_| "窗口已关闭")?
}

fn display(owner: WebviewWindow, editor: &WKWebView, url: Option<Url>) -> Result<(), String> {
    // SAFETY: called inside with_webview while the editor window owns its content view.
    let parent = unsafe { editor.superview() }.ok_or("编辑器窗口已关闭")?;
    for view in parent.subviews() {
        if let Ok(page) = view.downcast::<QimoLinkPage>() {
            page.close();
        }
    }
    let Some(url) = url else {
        if let Some(window) = editor.window() {
            window.makeFirstResponder(Some(editor));
        }
        return Ok(());
    };
    let url = NSURL::URLWithString(&NSString::from_str(url.as_str())).ok_or("链接地址无效")?;
    let mut frame = editor.frame();
    frame.size.height -= HEADER_HEIGHT;
    if parent.isFlipped() {
        frame.origin.y += HEADER_HEIGHT;
    }
    let mtm = editor.mtm();
    // SAFETY: construct a new WKWebView subclass with its designated initializer,
    // on the main thread. The fresh private configuration has no app capabilities.
    unsafe {
        let config = WKWebViewConfiguration::new(mtm);
        config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
        config
            .preferences()
            .setJavaScriptCanOpenWindowsAutomatically(false);
        let page = QimoLinkPage::alloc(mtm).set_ivars(owner);
        let page: Retained<QimoLinkPage> =
            msg_send![super(page), initWithFrame: frame, configuration: &*config];
        page.setNavigationDelegate(Some(ProtocolObject::from_ref(&*page)));
        page.setAllowsLinkPreview(false);
        page.setAutoresizingMask(Resize::ViewWidthSizable | Resize::ViewHeightSizable);
        page.loadRequest(&NSURLRequest::requestWithURL(&url))
            .ok_or("无法加载网页")?;
        parent.addSubview(&page);
    }
    Ok(())
}

#[tauri::command]
pub async fn open_page(window: WebviewWindow, url: String) -> Result<(), String> {
    show(window, Some(web_address(&url)?)).await
}

#[tauri::command]
pub async fn close_page(window: WebviewWindow) -> Result<(), String> {
    show(window, None).await
}
