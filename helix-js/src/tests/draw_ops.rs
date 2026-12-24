//! `helix.el` 组件树与 `helix.text.*` 宽度口径测试。

use super::*;

fn open(render_js: &str) -> u64 {
    load_script(render_js).unwrap();
    let reqs = take_ui_requests();
    match reqs.first() {
        Some(UiRequest::OpenPopup(OpenPopupReq { id, .. })) => *id,
        other => panic!("expected OpenPopup, got {other:?}"),
    }
}

/// `helix.text.*`:宽度口径与渲染器一致(CJK = 2 列),截断不切半个字
#[test]
fn text_helpers_width_truncate_pad() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    load_script(
        r#"
    helix.echo("w=" + helix.text.width("中文") + "," + helix.text.width("abc"));
    helix.echo("t=[" + helix.text.truncate("中文字", 3) + "]");
    helix.echo("p=[" + helix.text.pad("中文", 6) + "]");
    helix.echo("r=[" + helix.text.pad("ab", 4, { align: "right" }) + "]");
    "#,
    )
    .unwrap();
    assert_eq!(
        take_messages(),
        vec![
            "w=4,3",
            "t=[中]",     // 3 列装不下两个汉字(4 列)⇒ 只取一个
            "p=[中文  ]", // 4 列 + 2 空格
            "r=[  ab]",
        ]
    );
}

/// `helix.el("box", …)` ⇒ keyed `UiNodeKind::Box`(边框容器,子节点照旧可聚焦)
#[test]
fn el_box_parses_into_ui_node() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    let id = open(
        r#"
    __helix_open_surface("popup", {
        render: () =>
            helix.el("box", [
                helix.el("button", "ok", { id: "b1" }),
                helix.el("text", "second"),
            ], { border: "double", title: "T", width: 10, height: 4, style: "ui.popup" }),
    });
    "#,
    );
    let content =
        crate::host::with_state_or_init(|st| refresh_surface_frame_in(st, id, 20, 10, None))
            .unwrap();
    let helix_protocol::UiNodeKind::Box {
        border,
        title,
        width,
        height,
        style,
    } = &content.kind
    else {
        panic!("expected Box, got {content:?}")
    };
    assert_eq!(border.as_deref(), Some("double"));
    assert_eq!(title.len(), 1);
    assert_eq!(title[0].text, "T");
    assert_eq!((*width, *height), (Some(10), Some(4)));
    assert_eq!(style.as_deref(), Some("ui.popup"));
    assert_eq!(content.children.len(), 2, "button + text");
    // 边框名不认识 ⇒ 明确报错
    let id2 = open(
        r#"
    __helix_open_surface("popup", { render: () => helix.el("box", [], { border: "wavy" }) });
    "#,
    );
    let err = crate::host::with_state_or_init(|st| refresh_surface_frame_in(st, id2, 10, 3, None))
        .unwrap_err()
        .to_string();
    assert!(err.contains("plain|round|double|thick|none"), "{err}");
}

/// 按钮/输入节点保留容器 style（主题 scope），供声明式模板自定义外观。
#[test]
fn button_and_input_keep_container_style() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    let id = open(
        r#"
    __helix_open_surface("popup", {
        render: () => helix.el("col", [
            helix.el("button", "Go", { id: "b1", style: "my.button" }),
            helix.el("input", { id: "i1", value: "x", style: "my.input" }),
        ]),
    });
    "#,
    );
    let content =
        crate::host::with_state_or_init(|st| refresh_surface_frame_in(st, id, 20, 6, None))
            .unwrap();
    let helix_protocol::UiNodeKind::Col { .. } = &content.kind else {
        panic!("expected Col, got {content:?}")
    };
    assert!(matches!(
        &content.children[0].kind,
        helix_protocol::UiNodeKind::Button { style: Some(style), .. } if style == "my.button"
    ));
    assert!(matches!(
        &content.children[1].kind,
        helix_protocol::UiNodeKind::Input { style: Some(style), .. } if style == "my.input"
    ));
}
