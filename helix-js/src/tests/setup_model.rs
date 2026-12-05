//! `helix.setup({...})`（init.js 声明式配置入口）的提取与合并语义。

use crate::setup::{deep_merge, load_init_setup};
use serde_json::json;

/// 把脚本写进临时 init.js 再提取（不碰线程局部/全局宿主状态）。
fn load(src: &str) -> Result<Option<serde_json::Value>, String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("init.js");
    std::fs::write(&path, src).unwrap();
    load_init_setup(&path)
}

#[test]
fn setup_is_extracted_from_init_js() {
    let v = load(
        r#"
        helix.setup({
          editor: { scrolloff: 7 },
          theme: "demo",
          logging: { "max-size": 4096 },
        });
        "#,
    )
    .unwrap()
    .expect("有 helix.setup 调用 ⇒ Some");
    assert_eq!(v["editor"]["scrolloff"], 7);
    assert_eq!(v["theme"], "demo");
    assert_eq!(v["logging"]["max-size"], 4096);
}

#[test]
fn multiple_setup_calls_deep_merge() {
    let v = load(
        r#"
        helix.setup({
          editor: { scrolloff: 7, mouse: false },
          keys: { normal: { x: "wclose" } },
          list: [1, 2],
        });
        helix.setup({
          editor: { scrolloff: 9 },
          keys: { normal: { y: "wclose" } },
          list: [3],
        });
        "#,
    )
    .unwrap()
    .expect("两次 setup ⇒ 合并结果");
    // 对象递归合并：后一次只改 scrolloff，mouse=false 保留
    assert_eq!(v["editor"]["scrolloff"], 9);
    assert_eq!(v["editor"]["mouse"], false);
    // 嵌套对象逐键合并：x / y 都在
    assert_eq!(v["keys"]["normal"]["x"], "wclose");
    assert_eq!(v["keys"]["normal"]["y"], "wclose");
    // 数组整体替换（不是拼接）
    assert_eq!(v["list"], json!([3]));
}

#[test]
fn missing_file_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("init.js");
    assert_eq!(load_init_setup(&path).unwrap(), None);
}

#[test]
fn file_without_setup_is_none() {
    // 没有 `helix.setup` 时不进 bootstrap 求值：任意运行期 API 都不该制造假错误。
    assert_eq!(
        load("helix.load('some-plugin'); helix.echo('x'); helix.map('normal', 'x', 'wclose');")
            .unwrap(),
        None
    );
}

#[test]
fn non_object_setup_is_an_error_with_js_detail() {
    let err = load("helix.setup(42);").unwrap_err();
    assert!(
        err.contains("helix.setup") && err.contains("object"),
        "错误里要能看出是 setup 参数问题: {err}"
    );

    let err = load("helix.setup([1, 2]);").unwrap_err();
    assert!(
        err.contains("helix.setup") && err.contains("object"),
        "数组也不是 setup 对象: {err}"
    );
}

#[test]
fn start_and_load_are_tolerated_during_bootstrap() {
    let v = load(
        r#"
        helix.start(function () {});
        helix.load("whatever");
        helix.setup({ editor: { scrolloff: 11 } });
        "#,
    )
    .unwrap()
    .expect("start/load 占位不应抛错");
    assert_eq!(v["editor"]["scrolloff"], 11);
}

#[test]
fn eval_errors_include_the_js_error() {
    let err = load("if (false) helix.setup({}); throw new Error('boom-from-init');").unwrap_err();
    assert!(
        err.contains("init.js setup") && err.contains("boom-from-init"),
        "要带出 JS 侧错误: {err}"
    );
}

/// 真实宿主（不是 bootstrap 的最小上下文）再求值一次 init.js 时，
/// `helix.setup(...)` 必须存在且是 no-op，不能把第二次求值打断。
#[test]
fn runtime_engine_accepts_setup_as_noop() {
    let mut ctx = boa_engine::Context::default();
    crate::build_engine(&mut ctx);
    ctx.eval(boa_engine::Source::from_bytes(
        b"helix.setup({ editor: { scrolloff: 4 } });",
    ))
    .expect("运行时 helix.setup 应是 no-op，不抛错");
}

#[test]
fn deep_merge_replaces_arrays_and_scalars() {
    let mut base = json!({
        "a": { "x": 1, "list": [1, 2] },
        "b": "old",
    });
    deep_merge(
        &mut base,
        json!({
            "a": { "y": 2, "list": [3] },
            "b": "new",
        }),
    );
    assert_eq!(base["a"]["x"], 1, "对象键保留");
    assert_eq!(base["a"]["y"], 2, "对象键追加");
    assert_eq!(base["a"]["list"], json!([3]), "数组替换");
    assert_eq!(base["b"], "new", "标量后者胜");
}
