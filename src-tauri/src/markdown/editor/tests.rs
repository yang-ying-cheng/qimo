use super::*;

fn edit(text: &str, change: impl FnOnce(&str) -> String) -> String {
    let mut resources = Resources::new("id", "/notes", "子目录/note.md");
    let mut baseline = String::new();
    let ranges = project(text, &mut resources, Some(&mut baseline));
    let lake = change(&baseline);
    let mut resources = Resources::new("id", "/notes", "子目录/note.md");
    assert_eq!(ranges, project(text, &mut resources, None));
    merge::apply(text, &ranges, &resources, &baseline, &lake).unwrap()
}

#[test]
fn editing_one_block_preserves_original_source_and_references() {
    let text = "---\ntitle: 标题\n---\n\n# 章节\n\n保留 __粗体__、_斜体_、[参考][id] 以及 ![图](../图%20片.png \"原图\")。\n\n[id]: ../文件.md \"备注\"\n\n* [ ] task\n* 子项\n\n~~~js\nlet a = 1;\n~~~\n\n最后一段\n";
    let result = edit(text, |html| {
        assert!(!html.contains("title:"));
        assert!(html.contains("qimo-file"));
        html.replace("最后一段", "最后一段修改后")
            .replace("粗体", "粗体字")
            .replace("let%20a%20%3D%201", "let%20a%20%3D%202")
    });
    assert_eq!(
        result,
        text.replace("最后一段", "最后一段修改后")
            .replace("粗体", "粗体字")
            .replace("let a = 1", "let a = 2")
    );
}

#[test]
fn no_file_rewrite_on_image_metadata_change() {
    let text =
        "![照片](<../相册/1 2.png> '图片标题')\n\n图文 ![图片][photo]\n\n[photo]: ./images/a.png\n";
    assert_eq!(
        edit(text, |html| html
            .replace("%7B", "%7B%22originWidth%22%3A200%2C")),
        text
    );
}

#[test]
fn same_paragraph_with_links_images_and_escaped_html() {
    let text = "原文 ![小图](../相册/a%20b.png \"照片\") [说明](../文档.md) ![外部](https://example.org/x.png) <img alt='标题' src='./assets/2.png'>\n";
    let edited = edit(text, |html| {
        assert!(!html.contains("example.org"));
        html.replace("原文", "<strong>改后</strong>")
            .replace("说明", "链接")
    });
    assert_eq!(
        edited,
        text.replace("原文", "**改后**").replace("说明", "链接")
    );
}

#[test]
fn keeps_reference_definitions_across_deleted_and_new_paragraphs() {
    let text = "# 标题\n\n[参考][key]\n\n[key]: ../资料.md\n\n删除\n";
    let after = edit(text, |html| {
        html.replace("<p id=\"qm-2\">删除</p>", "<p><strong>新增</strong></p>")
    });
    assert_eq!(
        after,
        "# 标题\n\n[参考][key]\n\n**新增**\n\n[key]: ../资料.md\n"
    );
}

#[test]
fn empty_and_metadata_only_notes_can_be_edited() {
    for text in ["", "---\ntitle: 测试\n---\n\n"] {
        assert_eq!(
            edit(text, |_| "<h2>开始</h2>".into()),
            format!("{text}## 开始")
        );
    }
}

#[test]
fn arbitrary_html_is_inert() {
    let text = "<script>bad()</script>\n\n原文\n";
    assert_eq!(
        edit(text, |html| {
            assert!(!html.contains("<script>"));
            html.replace("原文", "修改")
        }),
        text.replace("原文", "修改")
    );
}

#[test]
fn linked_images_are_one_source_token_even_after_format_changes() {
    let text = r#"原文 [![相册](../img/a%20b.jpg '标题')](../相册.md "说明") 结尾"#;
    let after = edit(text, |html| {
        assert!(!html.contains("<a "), "{html}");
        html.replace("原文", "<strong>新</strong>")
            .replace("结尾", "尾")
    });
    assert_eq!(after, text.replace("原文", "**新**").replace("结尾", "尾"));
}

#[test]
fn preserves_list_indent_and_nested_source_without_reordering() {
    let text = "1. 父项\n   * 子项\n2. 末项\n\n> a\n> > nested\n\n尾部\n";
    let after = edit(text, |html| {
        assert!(html.contains("data-lake-indent=\"1\""));
        assert!(!html.contains('\n'));
        assert!(html.contains("qm-source-1"));
        html.replace("nested", "modified").replace("尾部", "修改")
    });
    assert_eq!(
        after,
        text.replace("nested", "modified").replace("尾部", "修改")
    );
}

#[test]
fn generated_markdown_uses_relative_paths_after_paste() {
    let text = "## 热启动";
    let after = edit(text, |html| {
        format!("{html}<p><img src=\"qimo-file://localhost/id/%E5%AD%90%E7%9B%AE%E5%BD%95/assets/new.png\" alt=\"截图\"/></p>")
    });
    assert_eq!(after, "## 热启动\n\n![截图](assets/new.png)");
}

#[test]
fn lake_table_void_columns_do_not_block_other_edits() {
    let text = "| a | b |\n|:-:|--:|\n| 1 | 2 |\n\n尾部\n";
    let mut resources = Resources::new("id", "/notes", "note.md");
    let ranges = project(text, &mut resources, None);
    let baseline = r#"<table id="qm-0"><colgroup><col width="375"><col width="375"></colgroup><tbody><tr><td>a</td><td>b</td></tr></tbody></table><p id="qm-1">尾部</p>"#;
    let edited = baseline.replace("尾部", "改后");
    assert_eq!(
        merge::apply(text, &ranges, &resources, baseline, &edited).unwrap(),
        text.replace("尾部", "改后")
    );
    assert!(merge::apply(text, &ranges, &resources, baseline, "<table>").is_err());
}

#[test]
fn repeated_text_is_changed_only_on_the_edited_line() {
    let text = "任务清单\n待处理\n已完成\n待处理 （张三）\n";
    for replacement in ["办结", "待处理 A", "处理中"] {
        assert_eq!(
            edit(text, |html| html.replacen("待处理", replacement, 1)),
            text.replacen("待处理", replacement, 1)
        );
    }
    let text = "前言\n__待处理__ 后续 __待处理__\n待处理  \n尾部\n";
    assert_eq!(
        edit(text, |html| html.replacen("待处理", "办结", 1)),
        text.replacen("待处理", "办结", 1)
    );
    assert_eq!(
        edit(text, |html| html.replace("后续", "完成")),
        text.replace("后续", "完成")
    );
}

#[test]
fn line_edits_preserve_heading_style_and_unchanged_fences() {
    let text = "原题\n====\n\n~~~js\nfoo();\nbar();\n~~~\n";
    let updated = edit(text, |html| {
        html.replace("原题", "新题")
            .replace("bar", "next%28%29%3B%5Cnbar")
    });
    assert_eq!(
        updated,
        text.replace("原题", "新题")
            .replace("bar();", "next();\nbar();")
    );
}
