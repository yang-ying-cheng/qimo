mod backup;
mod images;
mod links;
#[cfg(target_os = "macos")]
mod menu;
mod store;
#[cfg(test)]
mod test_support;

use store::Database;
use tauri::{webview::NewWindowResponse, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

fn setup_storage(app: &tauri::App, directory: &std::path::Path) -> store::DbResult<()> {
    std::fs::create_dir_all(directory)?;
    app.manage(Database::open(&directory.join("qimo.db"))?);
    app.manage(images::ImageCache::open(&directory.join("preview.db")));
    Ok(())
}

fn main() {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(menu::build).on_menu_event(menu::handle);
    builder
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let directory = app.path().app_data_dir()?;
            if let Err(reason) = setup_storage(app, &directory) {
                let handle = app.handle().clone();
                let path = directory.display();
                let message = format!(
                    "{reason}\n\n资料库目录为 {path}。请保留原文件，检查存储空间、访问权限和应用版本后重试。"
                );
                app.dialog()
                    .message(message)
                    .title("栖墨无法打开本地资料库")
                    .kind(MessageDialogKind::Error)
                    .show(move |_| handle.exit(1));
                return Ok(());
            }

            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("栖墨")
                .inner_size(1220.0, 810.0)
                .min_inner_size(780.0, 540.0)
                .disable_drag_drop_handler()
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_navigation(|url| {
                    (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
                        || (cfg!(debug_assertions)
                            && url.scheme() == "http"
                            && url.host_str() == Some("127.0.0.1")
                            && url.port() == Some(1420))
                })
                .build()?;
            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("qimo", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(
                    images::serve(
                        app.state::<Database>(),
                        app.state::<images::ImageCache>(),
                        request,
                    )
                    .await,
                );
            });
        })
        .invoke_handler(tauri::generate_handler![
            #[cfg(target_os = "macos")]
            menu::sync_shortcut_menu,
            links::open_url,
            store::load_workspace,
            store::create_book,
            store::rename_book,
            store::delete_book,
            store::move_book,
            store::list_children,
            store::branch_size,
            store::recent_documents,
            store::trash_documents,
            store::create_document,
            store::load_document,
            store::mark_opened,
            store::save_document,
            store::rename_document,
            store::move_document,
            store::trash_document,
            store::restore_document,
            store::purge_document,
            store::search_documents,
            images::save_image_info,
            images::get_image_info,
            backup::backup_database,
            backup::restore_database,
        ])
        .build(tauri::generate_context!())
        .expect("无法启动栖墨")
        .run(|app, event| {
            // A quit from the Dock can bypass the menu. A successful save
            // destroys the last window and lets the next exit proceed.
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                if let Some(window) = app.get_webview_window("main") {
                    api.prevent_exit();
                    let _ = window.close();
                }
            }
        });
}
