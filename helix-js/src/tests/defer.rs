//! `helix.defer` 单线程定时器。

use super::*;

#[test]
fn defer_runs_after_delay_and_keeps_plugin_owner() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    crate::permissions::reset_for_test();
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("x.txt");
    std::fs::write(&f, "owned").unwrap();
    let path = f.to_string_lossy().replace('\\', "/");

    load_script(&format!(
        r#"helix.defer(() => {{
             try {{ helix.echo("got:" + helix.read_file("{}")); }}
             catch (e) {{ helix.echo("err:" + e); }}
           }}, 0);"#,
        path
    ))
    .unwrap();
    // 裸 `load_script` 的插件名是 `<anon>`；给它读权限，失败时就会落到 catch。
    decide_permission(&crate::tests::test_state(), "<anon>", "fs_read", true);

    let _ = take_messages();
    // 到期任务由 pump_jobs 执行；owner 必须在回调里恢复，否则 read_file 会被拒。
    crate::pump_jobs().unwrap();
    let msgs = take_messages();
    assert!(
        msgs.iter().any(|m| m == "got:owned"),
        "defer 回调应带插件 owner 执行,实得 {msgs:?}"
    );
}

#[test]
fn defer_can_be_cancelled() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    let _ = take_messages();
    load_script(
        r#"globalThis.hits = 0;
           globalThis.t = helix.defer(() => { globalThis.hits++; }, 0);
           helix.echo(String(helix.cancel_defer(globalThis.t)));"#,
    )
    .unwrap();
    assert_eq!(take_messages(), vec!["true"]);
    crate::pump_jobs().unwrap();
    load_script("helix.echo('hits=' + globalThis.hits);").unwrap();
    assert_eq!(take_messages(), vec!["hits=0"], "取消后不应执行");
}

#[test]
fn defer_waits_for_delay() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    let _ = take_messages();
    load_script(
        r#"globalThis.hits = 0;
           helix.defer(() => { globalThis.hits = 1; }, 40);"#,
    )
    .unwrap();
    crate::pump_jobs().unwrap();
    load_script("helix.echo('hits=' + globalThis.hits);").unwrap();
    assert_eq!(take_messages(), vec!["hits=0"], "未到期不能执行");

    std::thread::sleep(std::time::Duration::from_millis(60));
    crate::pump_jobs().unwrap();
    load_script("helix.echo('hits=' + globalThis.hits);").unwrap();
    assert_eq!(take_messages(), vec!["hits=1"], "到期后应执行");
}
