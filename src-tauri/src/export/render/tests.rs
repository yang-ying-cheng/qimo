use super::{render, DbResult};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::json;

#[test]
fn lake_tasks_flat_indent_real_nested_lists_and_cells() -> DbResult<()> {
    let lake = r#"<!doctype lake><meta name="doc-version" content="1">
        <h2><strong><span>测试</span></strong></h2>
        <ol><li><span>A</span></li></ol>
        <ol data-lake-indent="1"><li><span>B</span></li></ol>
        <ol start="2"><li>C<ul><li>D</li></ul></li></ol>
        <ul class="lake-list"><li><card type="inline" name="checkbox" value="false"></card><span>待办</span></li><li><card name="checkbox" value="true"/>完成</li></ul>
        <table><colgroup><col><col></colgroup><thead><tr><th>城市</th><th>时间</th></tr></thead>
        <tbody><tr><td><p>郑州|武汉</p></td><td><p>今天<br>明天</p></td></tr></tbody></table>
        <blockquote><p>引用</p><p>正文</p></blockquote>"#;
    let md = render(lake, false, |_, _| Ok(None))?;
    assert!(
        md.contains("## **测试**\n\n1. A\n    1. B\n2. C\n    - D"),
        "{md}"
    );
    assert!(md.contains("- [ ] 待办\n- [x] 完成"), "{md}");
    assert!(
        md.contains("| 城市 | 时间 |\n| --- | --- |\n| 郑州\\|武汉 | 今天<br>明天 |"),
        "{md}"
    );
    assert!(md.ends_with("> 引用\n> \n> 正文\n"));
    let html = render(lake, true, |_, _| Ok(None))?;
    assert!(html.contains("<ol start=\"2\">"));
    assert!(html.contains("margin-left:2em;"));
    assert!(html.contains("☑ 完成"));
    assert!(html.contains("<td><p>今天<br>明天</p></td>"));
    Ok(())
}

#[test]
fn resources_links_and_code_are_resolved_by_context() -> DbResult<()> {
    let image = json!({"src":"qimo://localhost/images/1","title":"[示例]","width":300});
    let code = json!({"code":"```\n<img src='qimo://localhost/images/999'>", "mode":"html"});
    let lake = format!(
        r#"<p><card name="image" value="data:{}"></card></p>
           <p><a href="https://qimo.invalid/documents/2"><span>另篇</span></a></p>
           <p><a href="https://qimo.invalid/attachments/a"><span>数据表</span></a></p>
           <card name="file" value='data:{{"name":"手册","url":"file-id"}}'/>
           <card name="codeblock" type="inline" value="data:{}"></card>"#,
        utf8_percent_encode(&image.to_string(), NON_ALPHANUMERIC),
        utf8_percent_encode(&code.to_string(), NON_ALPHANUMERIC),
    );
    for pdf in [false, true] {
        let mut visits = 0;
        let out = render(&lake, pdf, |src, label| {
            visits += 1;
            let dest = match src {
                "qimo://localhost/images/1" => {
                    assert_eq!(label, Some("[示例]"));
                    if pdf {
                        "file:///tmp/1.png"
                    } else {
                        "../images/1.png"
                    }
                }
                "https://qimo.invalid/documents/2" => "另篇.md",
                "https://qimo.invalid/attachments/a" => "attachments/数据%20表.xlsx",
                "file-id" => {
                    assert_eq!(label, Some("手册"));
                    "attachments/手册.pdf"
                }
                _ => panic!("unexpected lookup {src}"),
            };
            Ok(Some(dest.to_string()))
        })?;
        assert_eq!(visits, 4);
        if pdf {
            assert!(out.contains("<img src=\"file:///tmp/1.png\" alt=\"[示例]\" width=\"300\">"));
            assert!(out.contains("<pre><code>"));
            assert!(out.contains("&lt;img src="));
            assert!(out.contains("（attachments/数据 表.xlsx）"));
            assert!(!out.contains("href=\"attachments/"));
        } else {
            assert!(out.contains("![\\[示例\\]](../images/1.png)"));
            assert!(out.contains("[另篇](另篇.md)"));
            assert!(out.contains("[数据表](attachments/数据%20表.xlsx)"));
            assert!(out.contains("[手册](attachments/手册.pdf)"));
            assert!(out.contains("````html\n```\n<img src="));
        }
    }
    Ok(())
}

#[test]
fn pdf_only_loads_resolved_images_and_preserves_safe_styles() -> DbResult<()> {
    let lake = r##"<details><summary>摘要</summary><script>secret</script>
        <span style="color:#ffaa00; font-size:15px;background:url(http://x);width:9999px;" onclick="secret">A&amp;B</span>
        <img src="file:///tmp/secret.png" alt="不可载入" onerror="secret">
        <img src="https://example.org/image.png" alt="外链">
        <a href="javascript:alert(1)">保留内容</a>
        <a href="https://example.org/a(b)?x=1&amp;y=2">网站</a>
        <p>&lt;script&gt;</p></details>"##;
    let html = render(lake, true, |_, _| Ok(None))?;
    for forbidden in [
        "secret",
        "onclick",
        "<img",
        "javascript:",
        "url(",
        "9999",
        "<script",
    ] {
        assert!(!html.contains(forbidden), "{html}");
    }
    assert!(html.contains("<details open><summary>摘要</summary>"));
    assert!(html.contains("color:#ffaa00;font-size:15px;"));
    assert!(html.contains("A&amp;B"));
    assert!(html.contains("&lt;script&gt;"));
    let md = render(lake, false, |_, _| Ok(None))?;
    assert!(md.contains("[网站](https://example.org/a%28b%29?x=1&y=2)"));
    assert!(!md.contains("!["));
    assert!(md.contains("保留内容"));
    Ok(())
}

#[test]
fn one_local_original_per_image_even_with_remote_placeholders() -> DbResult<()> {
    let lake = r#"<img src="https://example.org/preview" data-src="qimo://localhost/images/4" alt="甲">
        <img src="qimo://localhost/preview/1" data-original-src="qimo://localhost/images/5" alt="乙">
        <img srcset="https://example.org/preview 1x, qimo://localhost/images/6 2x" alt="丙">
        <card name="image" value='data:{"src":"https://example.org/img","url":"qimo://localhost/images/7","title":"丁"}'></card>
        <meta name="cover" content='data:{"image":{"src":"qimo://localhost/images/8"}}'>"#;
    let mut n = 4;
    let md = render(lake, false, |src, _| {
        assert_eq!(src, format!("qimo://localhost/images/{n}"));
        let dest = format!("images/{n}.png");
        n += 1;
        Ok(Some(dest))
    })?;
    assert_eq!(n, 9);
    assert_eq!(md.matches("![").count(), 5);
    assert!(!md.contains("https:"));
    Ok(())
}

#[test]
fn pdf_respects_caption_visibility_and_never_falls_back_to_an_uncropped_image() -> DbResult<()> {
    let image = |crop: &str, visible: bool| {
        format!(
            r#"<card name="image" value='data:{{"src":"qimo://localhost/images/1","title":"caption &amp; note","showTitle":{visible},"crop":{crop}}}'/>"#
        )
    };
    let path = |_: &str, _: Option<&str>| Ok(Some("file:///unused.png".to_string()));
    let visible = render(&image("[0,0,1,1]", true), true, path)?;
    assert!(visible.contains("<span>caption &amp; note</span>"));
    let hidden = render(&image("[0,0,1,1]", false), true, path)?;
    assert!(!hidden.contains("captioned"));
    for crop in ["[1,0,0,1]", "[0,0,1,2]", "[0,0,1]"] {
        assert!(render(&image(crop, false), true, path).is_err());
    }
    let cover = r#"<meta name="cover" content='data:{"image":{"src":"qimo://localhost/images/1","crop":[0,0,0,1]}}'>"#;
    assert!(render(cover, true, path).is_err());
    let md = render(&image("[0.25,0,0.5,1]", true), false, |_, _| {
        Ok(Some("images/1.png".to_string()))
    })?;
    assert!(md.contains("](images/1.png)"));
    Ok(())
}

#[test]
fn long_body_and_empty_cells_keep_their_positions() -> DbResult<()> {
    let lake = format!(
        "{}<table><tr><th/><th>B</th></tr><tr><td>A</td><td/></tr></table>",
        "<p><span>长正文</span></p>".repeat(10_000)
    );
    let md = render(&lake, false, |_, _| Ok(None))?;
    assert_eq!(md.matches("长正文").count(), 10_000);
    assert!(md.ends_with("|  | B |\n| --- | --- |\n| A |  |\n"));
    Ok(())
}

#[test]
fn malformed_or_missing_local_media_aborts_export() {
    assert!(render(
        r#"<card name="image" value="data:%7B"/>"#,
        false,
        |_, _| Ok(None)
    )
    .is_err());
    let err = render(r#"<img src="qimo://localhost/images/2">"#, true, |_, _| {
        Err("原图缺失".into())
    })
    .unwrap_err();
    assert_eq!(err.to_string(), "原图缺失");
}

#[test]
fn failed_legacy_attachment_does_not_block_other_content() -> DbResult<()> {
    let lake = r#"<p>保留前文<card type="inline" name="file" value="data:%7B%22src%22%3A%22%22%2C%22name%22%3A%22hello.txt%22%2C%22status%22%3A%22error%22%7D"></card>后文</p>"#;
    for pdf in [false, true] {
        let output = render(lake, pdf, |_, _| panic!("invalid card resolved"))?;
        assert!(
            output.contains("保留前文")
                && output.contains("附件未上传")
                && output.contains("hello.txt")
                && output.contains("后文")
        );
    }
    Ok(())
}
