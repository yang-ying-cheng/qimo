use std::collections::{HashMap, HashSet};
use tauri::menu::{Menu, MenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, Wry};

const DEFAULT_SHORTCUTS: [(&str, &str); 22] = [
    ("settings", "Cmd+Comma"),
    ("new-document", "Cmd+N"),
    ("new-book", "Cmd+Shift+N"),
    ("save", "Cmd+S"),
    ("publish", "Cmd+R"),
    ("search", "Cmd+K"),
    ("sidebar", "Cmd+Shift+L"),
    ("outline", "Cmd+Shift+O"),
    ("reading", "Cmd+Shift+E"),
    ("shortcuts", "Cmd+Alt+Slash"),
    ("backup", ""),
    ("restore", ""),
    ("new-tab", "Cmd+T"),
    ("close-tab", "Cmd+W"),
    ("restore-tab", "Cmd+Shift+T"),
    ("next-tab", "Ctrl+Tab"),
    ("previous-tab", "Ctrl+Shift+Tab"),
    ("focus", "Cmd+Shift+F11"),
    ("references", "Cmd+Ctrl+B"),
    ("insert-note", "Cmd+Shift+K"),
    ("recent", ""),
    ("trash", ""),
];

const RESERVED: &[&str] = &[
    "Cmd+Q",
    "Cmd+H",
    "Cmd+M",
    "Cmd+Alt+H",
    "Cmd+Ctrl+F",
    "Cmd+Z",
    "Cmd+Shift+Z",
    "Cmd+A",
    "Cmd+C",
    "Cmd+X",
    "Cmd+V",
    "Cmd+Shift+V",
    "Cmd+Alt+Shift+V",
    "Cmd+Shift+Slash",
    "Cmd+Backquote",
];

// Tauri silently drops invalid accelerators. Check the supported physical
// keys and normalize aliases before comparing with the native edit shortcuts.
fn canonical_shortcut(shortcut: &str) -> Option<String> {
    const MODIFIERS: [&str; 4] = ["Cmd", "Ctrl", "Alt", "Shift"];
    let mut parts = shortcut.split('+');
    let key = parts.next_back()?;
    let letter = key.strip_prefix("Key").unwrap_or(key);
    let key = if matches!(letter.as_bytes(), [b'A'..=b'Z']) {
        letter
    } else if key
        .strip_prefix("Digit")
        .is_some_and(|digit| matches!(digit.as_bytes(), [b'0'..=b'9']))
        || matches!(
            key,
            "Tab"
                | "F11"
                | "Enter"
                | "Comma"
                | "Period"
                | "Slash"
                | "Backslash"
                | "BracketLeft"
                | "BracketRight"
                | "Semicolon"
                | "Quote"
                | "Backquote"
                | "Minus"
                | "Equal"
        )
    {
        key
    } else {
        return None;
    };

    let mut modifiers = HashSet::new();
    for part in parts {
        if !MODIFIERS.contains(&part) || !modifiers.insert(part) {
            return None;
        }
    }
    if !modifiers.contains("Cmd") && !modifiers.contains("Ctrl") {
        return None;
    }

    let mut normalized = String::new();
    for modifier in MODIFIERS {
        if modifiers.contains(modifier) {
            normalized.push_str(modifier);
            normalized.push('+');
        }
    }
    normalized.push_str(key);
    Some(normalized)
}

fn validate_bindings(bindings: &HashMap<String, String>) -> Result<HashMap<&str, &str>, String> {
    let mut shortcuts = HashMap::new();
    let mut seen = HashSet::new();
    for (id, shortcut) in bindings {
        if !DEFAULT_SHORTCUTS
            .iter()
            .any(|(name, _)| *name == id.as_str())
        {
            return Err(format!("未知菜单命令 {id}"));
        }
        if shortcut.is_empty() {
            continue;
        }
        let normalized =
            canonical_shortcut(shortcut).ok_or_else(|| format!("不支持的菜单快捷键 {shortcut}"))?;
        if RESERVED.contains(&normalized.as_str()) || !seen.insert(normalized) {
            return Err(format!("快捷键 {shortcut} 已被占用"));
        }
        shortcuts.insert(id.as_str(), shortcut.as_str());
    }
    Ok(shortcuts)
}

pub fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    build_menu(app, &HashMap::from(DEFAULT_SHORTCUTS))
}

#[tauri::command]
pub fn sync_shortcut_menu(bindings: HashMap<String, String>, app: AppHandle) -> Result<(), String> {
    // On macOS, muda's set_accelerator(None) leaves the old key equivalent in
    // place. Build the full replacement first so clearing and swapping work.
    let menu = if bindings.is_empty() {
        recording_menu(&app)
    } else {
        build_menu(&app, &validate_bindings(&bindings)?)
    }
    .map_err(|err| err.to_string())?;

    let previous = app.menu();
    if let Err(err) = app.set_menu(menu) {
        if let Some(previous) = previous {
            app.set_menu(previous)
                .map_err(|restore| format!("更新菜单失败 {err}，恢复菜单失败 {restore}"))?;
        }
        return Err(format!("更新菜单失败 {err}"));
    }
    Ok(())
}

// While recording, even Cmd+Q and Cmd+W must reach the WebView without
// quitting the app or closing the window. Keep the mouse exit path available.
fn recording_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let application = SubmenuBuilder::new(app, "栖墨")
        .text("quit", "退出栖墨")
        .build()?;
    Menu::with_items(app, &[&application])
}

fn build_menu(app: &AppHandle, shortcuts: &HashMap<&str, &str>) -> tauri::Result<Menu<Wry>> {
    let command = |id: &str, label: &str| {
        let shortcut = shortcuts.get(id).copied().filter(|key| !key.is_empty());
        MenuItem::with_id(app, id, label, true, shortcut)
    };
    let application = SubmenuBuilder::new(app, "栖墨")
        .about_with_text("关于栖墨", None)
        .separator()
        .item(&command("settings", "设置…")?)
        .separator()
        .services_with_text("服务")
        .separator()
        .hide_with_text("隐藏栖墨")
        .hide_others_with_text("隐藏其他")
        .show_all_with_text("全部显示")
        .separator()
        .item(&MenuItem::with_id(
            app,
            "quit",
            "退出栖墨",
            true,
            Some("Cmd+Q"),
        )?)
        .build()?;
    let file = SubmenuBuilder::new(app, "文件")
        .item(&command("new-document", "新建文档")?)
        .item(&command("new-book", "新建知识库…")?)
        .text("open-folder", "打开文件夹…")
        .text("import-folder", "导入文件夹…")
        .separator()
        .item(&command("save", "保存")?)
        .item(&command("publish", "发布或更新文档")?)
        .item(&command("backup", "备份数据…")?)
        .item(&command("restore", "从备份恢复…")?)
        .separator()
        .item(&command("new-tab", "新建标签页")?)
        .item(&command("close-tab", "关闭标签页")?)
        .item(&command("restore-tab", "重新打开关闭的标签页")?)
        .build()?;
    let edit = SubmenuBuilder::new(app, "编辑")
        .undo_with_text("撤销")
        .redo_with_text("重做")
        .separator()
        .cut_with_text("剪切")
        .copy_with_text("拷贝")
        .paste_with_text("粘贴")
        .select_all_with_text("全选")
        .separator()
        .item(&command("insert-note", "插入文档链接")?)
        .item(&command("search", "搜索知识库和文件夹…")?)
        .build()?;
    let view = SubmenuBuilder::new(app, "显示")
        .item(&command("next-tab", "下一个标签页")?)
        .item(&command("previous-tab", "上一个标签页")?)
        .item(&command("focus", "专注模式")?)
        .item(&command("references", "知识网络")?)
        .item(&command("sidebar", "切换侧栏")?)
        .item(&command("outline", "切换大纲")?)
        .item(&command("reading", "切换编辑与阅读")?)
        .separator()
        .item(&command("recent", "最近访问")?)
        .item(&command("trash", "回收站")?)
        .item(&command("shortcuts", "快捷键…")?)
        .separator()
        .fullscreen_with_text("切换全屏")
        .build()?;
    let window = SubmenuBuilder::new(app, "窗口")
        .minimize_with_text("最小化")
        .maximize_with_text("缩放")
        .build()?;
    Menu::with_items(app, &[&application, &file, &edit, &view, &window])
}

pub fn handle(app: &AppHandle, event: tauri::menu::MenuEvent) {
    let id = event.id().as_ref();
    if id == "quit" {
        // Use the same save-before-close path as the red window control.
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.close();
        }
    } else if let Err(error) = app.emit("qimo-menu", id) {
        eprintln!("菜单操作失败: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bindings<const N: usize>(entries: [(&str, &str); N]) -> HashMap<String, String> {
        entries
            .map(|(id, key)| (id.to_owned(), key.to_owned()))
            .into()
    }

    #[test]
    fn full_snapshot_clears_missing_or_empty_shortcuts() {
        let defaults = bindings(DEFAULT_SHORTCUTS);
        assert_eq!(validate_bindings(&defaults).unwrap().len(), 18);
        assert!(validate_bindings(&HashMap::new()).unwrap().is_empty());

        let custom = bindings([("search", ""), ("trash", "Ctrl+Alt+Digit1")]);
        assert_eq!(
            validate_bindings(&custom).unwrap(),
            HashMap::from([("trash", "Ctrl+Alt+Digit1")])
        );
    }

    #[test]
    fn invalid_or_conflicting_bindings_reject_the_whole_snapshot() {
        for key in [
            "Cmd+KeyQ",
            "Shift+Cmd+KeyZ",
            "Ctrl+Cmd+F",
            "Cmd+Cmd+B",
            "Cmd+Digit10",
            "Alt+L",
            "Ctrl+",
            "Cmd+Unknown",
            "Shift+Cmd+KeyL",
        ] {
            let custom = bindings([("sidebar", "Cmd+Shift+L"), ("save", key)]);
            assert!(validate_bindings(&custom).is_err(), "{key}");
        }
        assert!(validate_bindings(&bindings([("quit", "Ctrl+Q")])).is_err());
    }
}
