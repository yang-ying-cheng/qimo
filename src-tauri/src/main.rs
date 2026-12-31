mod attachments;
mod backup;
mod batch;
mod book_overview;
mod discovery;
mod disk;
mod export;
mod folders;
mod images;
mod lakebook;
mod links;
mod markdown;
#[cfg(target_os = "macos")]
mod menu;
mod note;
mod references;
mod store;
#[cfg(test)]
mod test_support;
mod updates;

use store::Database;
use tauri::{webview::NewWindowResponse, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

fn setup_storage(app: &tauri::App, directory: &std::path::Path) -> store::DbResult<()> {
    std::fs::create_dir_all(directory)?;
    app.manage(folders::Folders::new(directory));
    app.manage(discovery::Discovery::new(directory));
    app.manage(Database::open(&directory.join("qimo.db"))?);
    app.manage(images::ImageCache::open(&directory.join("preview.db")));
    Ok(())
}

fn main() {
    if lakebook::run_if_requested() || export::run_if_requested() {
        return;
    }

    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(menu::build).on_menu_event(menu::handle);
    #[cfg(target_os = "macos")]
    let mut launch_urls = Vec::new();
    builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::Updates::default())
        .manage(attachments::upload::Upload::default())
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
        .register_asynchronous_uri_scheme_protocol("qimo-file", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(folders::serve(&app, request).await);
            });
        })
        .invoke_handler(tauri::generate_handler![
            #[cfg(target_os = "macos")]
            menu::sync_shortcut_menu,
            updates::current_version,
            updates::check_update,
            updates::download_update,
            updates::cancel_update,
            updates::install_update,
            attachments::export_attachment,
            attachments::upload::upload_attachment,
            attachments::upload::cancel_attachment_upload,
            export::export_book,
            export::cancel_export,
            export::reveal_export,
            lakebook::import_lakebook,
            lakebook::import_folder,
            folders::list_folders,
            folders::pick_folder,
            folders::take_opened_folder,
            folders::remove_folder,
            folders::list_folder,
            folders::watch_folder,
            folders::read_markdown,
            folders::save_markdown,
            folders::save_markdown_copy,
            folders::pictures::save_folder_image,
            markdown::render_markdown,
            markdown::editor::edit_markdown,
            markdown::editor::merge_markdown,
            links::open_url,
            #[cfg(target_os = "macos")]
            links::page::open_page,
            #[cfg(target_os = "macos")]
            links::page::close_page,
            store::load_workspace,
            discovery::search_notes,
            discovery::search_preferences,
            discovery::search_index_control,
            discovery::search_status,
            discovery::search_changed,
            discovery::search_preview,
            batch::batch_run,
            batch::batch_cancel,
            batch::batch_reveal,
            batch::batch_targets,
            references::get_references,
            references::reference_preview,
            references::repair_reference,
            references::reference_headings,
            references::reference_changed,
            store::create_book,
            store::book_icon::set_book_icon,
            book_overview::book_overview,
            store::book_icon::get_book_icon,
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
            store::tasks::set_document_tasks,
            store::publish_document,
            store::actions::document_info,
            store::actions::duplicate_document,
            store::actions::relocate_document,
            export::export_document,
            store::rename_document,
            store::move_document,
            store::trash_document,
            store::restore_document,
            store::purge_document,
            store::cleanup_unused_media,
            store::search_documents,
            images::save_image_info,
            images::get_image_info,
            #[cfg(target_os = "macos")]
            images::recognize_image_text,
            backup::backup_database,
            backup::restore_database,
        ])
        .build(tauri::generate_context!())
        .expect("无法启动栖墨")
        .run(move |app, event| {
            // Finder may deliver URLs before setup has created the main window.
            #[cfg(target_os = "macos")]
            match event {
                tauri::RunEvent::Opened { urls } => {
                    if app.try_state::<folders::Folders>().is_some() {
                        folders::opened(app, urls);
                    } else {
                        launch_urls.extend(urls);
                    }
                    return;
                }
                tauri::RunEvent::Ready
                    if !launch_urls.is_empty() && app.try_state::<folders::Folders>().is_some() =>
                {
                    folders::opened(app, std::mem::take(&mut launch_urls));
                }
                _ => {}
            }
            // A quit from the Dock can bypass the menu. A successful save
            // destroys the last window and lets the next exit proceed.
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                // The updater only requests restart after the editor has drained all writes.
                if code == Some(tauri::RESTART_EXIT_CODE) {
                    return;
                }
                if let Some(window) = app.get_webview_window("main") {
                    api.prevent_exit();
                    let _ = window.close();
                }
            }
        });
}
