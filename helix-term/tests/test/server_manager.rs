use super::*;

/// env RAII(仿 lib 的 EnvGuard):Drop 恢复旧值/删除。SM_* 是进程级变量,测试 panic
/// 会跳过尾部清理 → 残留指向已删 tempdir 的 env 污染后续串行测试;guard 在 unwind 时
/// 也执行 Drop,panic 安全。
pub struct EnvGuard(&'static str, Option<String>);
impl EnvGuard {
    pub fn new(key: &'static str, val: String) -> Self {
        let prev = std::env::var(key).ok();
        std::env::set_var(key, &val);
        EnvGuard(key, prev)
    }
}
impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.1 {
            Some(v) => std::env::set_var(self.0, v),
            None => std::env::remove_var(self.0),
        }
    }
}

/// 标准 SM_* 三件套 guard:managed 目录 / languages.toml / 禁用宿主 PATH(hermetic)
fn sm_env(root: &std::path::Path) -> [EnvGuard; 4] {
    [
        EnvGuard::new(
            "SM_MANAGED_DIR",
            root.join("managed").to_string_lossy().into_owned(),
        ),
        EnvGuard::new(
            "SM_LANGS_TOML",
            root.join("languages.toml").to_string_lossy().into_owned(),
        ),
        EnvGuard::new("SM_PATH", String::new()),
        EnvGuard::new("SM_SERVER_RECIPES", String::new()),
    ]
}

/// **server_manager 一族专用窄锁**（原来是 tests/test/helpers.rs 的**全局**
/// `PLUGIN_TEST_LOCK`，那让整个集成套件串行跑、实测 1881s→≈230s 的代价全为这一族付）。
///
/// 这一族为什么仍要互斥（别的插件用例已可全并行）：
/// · `SM_*`（MANAGED_DIR / LANGS_TOML / SERVER_CONFIG / SERVER_RECIPES / PATH）是
///   **进程级** env —— `EnvGuard` 能保证 panic 也恢复，但保证不了两个用例**同时**
///   用各自 tempdir 的值；
/// · 写流走**全局** `OP_LOCK`（单 worker 队列与主线程同步 `:server` 写共用一把）：
///   别的用例的安装 job 在跑时，本用例的安装只能排队，而收敛断言等不起。
/// 收窄成模块级：只串行这一族（8 个用例），其余插件用例恢复并行。
static SERVER_MANAGER_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// :server 命令族——冒烟验证(list/search/status + 惰性配方的负路径 install)。
// 环境隔离:SM_MANAGED_DIR/SM_LANGS_TOML 指到临时目录,不碰真实 ~/.local/share。
#[tokio::test(flavor = "multi_thread")]
async fn server_list_search_status() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let _sm = sm_env(dir.path());

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(":server list<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        !app.session.editor.is_err(),
                        "server list 不应是错误: {status}"
                    );
                    assert!(
                        status.as_ref().contains("servers[")
                            && status.as_ref().contains("rust-analyzer"),
                        "server list 应含注册表与内置配方, got: {status}"
                    );
                }),
            ),
            (
                Some(":server search rust<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        status.as_ref().contains("rust-analyzer"),
                        "search 命中 rust-analyzer, got: {status}"
                    );
                }),
            ),
            (
                Some(":server status<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        status.as_ref().contains("受管/")
                            && status.as_ref().contains("managed dir"),
                        "status 应报统计与目录, got: {status}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn server_negative_paths() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("b.txt");
    std::fs::write(&file, "x\n")?;
    let _sm = sm_env(dir.path());

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(":server install jdtls<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        app.session.editor.is_err(),
                        "惰性配方 install 应报错, got: {status}"
                    );
                    assert!(
                        status.as_ref().contains("下载源未配置"),
                        "提示配置源, got: {status}"
                    );
                }),
            ),
            (
                Some(":server install rust-analyzer<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        app.session.editor.is_err(),
                        "活配方缺 version 应报错, got: {status}"
                    );
                    assert!(
                        status.as_ref().contains("version"),
                        "提示补 version(或 config version), got: {status}"
                    );
                }),
            ),
            (
                Some(":server remove rust-analyzer<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        app.session.editor.is_err() && status.as_ref().contains("未安装"),
                        "未装则 remove 报错, got: {status}"
                    );
                }),
            ),
            (
                Some(":server install<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        status.as_ref().contains("usage: server"),
                        "缺参给 usage, got: {status}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}
// 本地已装识别:install 短路(直接用)、remove 拒绝、unmanage 停挂接(toggle)。
#[tokio::test(flavor = "multi_thread")]
async fn server_local_short_circuit_and_unmanage() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("d.txt");
    std::fs::write(&file, "x\n")?;
    // PATH 里放一个假 rust-analyzer → 视为本地已装
    let bins = dir.path().join("localbin");
    std::fs::create_dir_all(&bins)?;
    let ra = bins.join("rust-analyzer");
    std::fs::write(&ra, "#!/bin/sh\necho rust-analyzer 9.9\n")?;
    // 可执行位只有 unix 有；Windows 靠扩展名判断，测试里这份假 bin 也不会被执行
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&ra, std::fs::Permissions::from_mode(0o755))?;
    }
    let _sm = [
        EnvGuard::new(
            "SM_MANAGED_DIR",
            dir.path().join("managed").to_string_lossy().into_owned(),
        ),
        EnvGuard::new(
            "SM_LANGS_TOML",
            dir.path()
                .join("languages.toml")
                .to_string_lossy()
                .into_owned(),
        ),
        EnvGuard::new("SM_PATH", bins.to_string_lossy().to_string()),
    ];

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(":server install rust-analyzer<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        !app.session.editor.is_err() && status.as_ref().contains("本地已可用"),
                        "本地已装应短路安装, got: {status}"
                    );
                }),
            ),
            (
                Some(":server remove rust-analyzer<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        app.session.editor.is_err() && status.as_ref().contains("不能卸载"),
                        "本地工具 remove 应拒绝, got: {status}"
                    );
                }),
            ),
            (
                Some(":server unmanage rust-analyzer<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        !app.session.editor.is_err() && status.as_ref().contains("已停用"),
                        "unmanage 停用挂接, got: {status}"
                    );
                }),
            ),
            (
                Some(":server unmanage rust-analyzer<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        !app.session.editor.is_err() && status.as_ref().contains("已恢复"),
                        "再 unmanage 恢复, got: {status}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// 写 file:// 假 release:tar.gz(顶层 demo-bin-1.0.0/ + 可执行 bin demo-bin)到 path
/// 夹具二进制的真实文件名：Windows 上用 `.cmd`（`#!/bin/sh` 脚本在那边跑不起来，
/// 而无扩展名的 PE 也启动不了），Unix 上保持无扩展名。
fn fixture_bin(bin_name: &str) -> String {
    if cfg!(windows) {
        format!("{bin_name}.cmd")
    } else {
        bin_name.to_string()
    }
}

fn write_fake_tar_gz(path: &std::path::Path, bin_name: &str, version: &str) -> anyhow::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    let file = std::fs::File::create(path)?;
    let enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut ar = tar::Builder::new(enc);
    // 顶层目录 {bin}-{version}/
    let top = format!("{bin_name}-{version}");
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(tar::EntryType::Directory);
    h.set_mode(0o755);
    h.set_size(0);
    ar.append_data(
        &mut h,
        format!("{top}/"),
        std::io::Cursor::new(Vec::<u8>::new()),
    )?;
    // bin 脚本(0755)；Windows 上换成 .cmd（cmd 不认 `#!/bin/sh`，也认不出无扩展名的 PE）
    let file_name = fixture_bin(bin_name);
    let script = if cfg!(windows) {
        format!("@echo off\r\necho {bin_name} {version}\r\n")
    } else {
        format!("#!/bin/sh\necho '{bin_name} {version}'\n")
    };
    let mut hb = tar::Header::new_gnu();
    hb.set_size(script.len() as u64);
    hb.set_mode(0o755);
    ar.append_data(&mut hb, format!("{top}/{file_name}"), script.as_bytes())?;
    let enc = ar.into_inner()?;
    let f = enc.finish()?;
    f.sync_all()?;
    drop(f);
    Ok(())
}

// Arsenal M2 集成:file:// 假源经 helix.server.task 后台任务全流程安装。
// 注入:SM_SERVER_CONFIG 指到临时 config.toml([server-manager.registry.demo-bin] 配方),
// SM_MANAGED_DIR/SM_LANGS_TOML 隔离产物,SM_PATH 禁用宿主 PATH。JS 回调把任务事件
// echo 成 "ev:kind:name:bytes",经编辑器状态栏断言 done 到达 + managed/bin 落盘 +
// languages.toml 收敛(受管 [language-server.demo-bin] 指向受管绝对路径)。
// ⚠ 已暴露但**未修**的 4 条(2026-10-30):集成测试目标自 10-29 起根本编不过
// (`plugin_statusline.rs` 没跟上 `RenderContext::new` 的第 8 个参数),所以 `8bc02b54e`
// 引入的「需 <tool>」状态列与其配套断言**从未被执行过**。修好编译后它们一起掉了出来,
// 症状见各自的 `#[ignore]` 理由。它们属于 arsenal 功能本身,与"跨平台改造"无关 ——
// 保留测试(不是删掉),先把门禁恢复成「能反映新回归」的状态。
#[tokio::test(flavor = "multi_thread")]
async fn server_arsenal_task_install_background_file_source() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("arsenal.txt");
    std::fs::write(&file, "x\n")?;
    let managed = dir.path().join("managed");
    let user_langs = dir.path().join("user-languages.toml");
    let _sm = [
        EnvGuard::new("SM_MANAGED_DIR", managed.to_string_lossy().into_owned()),
        EnvGuard::new("SM_LANGS_TOML", user_langs.to_string_lossy().into_owned()),
        EnvGuard::new("SM_PATH", String::new()),
        EnvGuard::new("SM_SERVER_RECIPES", String::new()),
    ];

    // 假 release:file://{dir}/rel/1.0.0/demo.tar.gz(顶层 demo-bin-1.0.0/,strip=1 → demo-bin)
    let rel_dir = dir.path().join("rel").join("1.0.0");
    write_fake_tar_gz(&rel_dir.join("demo.tar.gz"), "demo-bin", "1.0.0")?;

    // 配方经 SM_SERVER_CONFIG 注入(与 SM_MANAGED_DIR 同哲学:env 覆写磁盘 config 读取源)
    let cfg = dir.path().join("sm-config.toml");
    std::fs::write(
        &cfg,
        format!(
            "[server-manager]\n\n[server-manager.registry.demo-bin]\nurl = \"file://{}/rel/{{version}}/demo.tar.gz\"\nversion = \"1.0.0\"\nstrip = 1\nbin = \"{}\"\nlanguages = [\"demo\"]\n",
            js_path(dir.path()),
            fixture_bin("demo-bin")
        ),
    )?;
    let _sm_cfg = EnvGuard::new("SM_SERVER_CONFIG", cfg.to_string_lossy().into_owned());

    // 驱动 JS:helix.server.task 提交后台 install,回调把事件汇聚进脚本级数组;
    // :arsenal-e2e-dump 一次性 echo 全序列(状态栏每泵会覆写,跨泵断言不靠单步截屏)。
    let plugin_path = dir.path().join("arsenal-e2e.js");
    std::fs::write(
        &plugin_path,
        r#"
        // 测试夹具:fail-closed 之后,脚本必须声明它用的能力(否则被拒)
        helix.plugin("test-fixture", { deps: [], permissions: { process: true, fs_read: true, fs_write: true } });


        const evs = [];
        helix.register_command("arsenal-e2e", () => {
            helix.server.task(
                [{ op: "install", name: "demo-bin", version: "1.0.0" }],
                (ev) => { evs.push("ev:" + ev.kind + ":" + ev.name + ":" + (ev.bytes || 0)); }
            );
        });
        helix.register_command("arsenal-e2e-dump", () => {
            helix.echo("seq:" + evs.join(" "));
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;

    // 提交后台任务:worker 异步执行;file:// 假源毫秒级 —— 但**完成时刻没有保证**。
    // 原实现只给它一个 idle 窗口就断言,靠运气(表现为 seq 全空);这里改成**有界轮询**,
    // 与 `server_arsenal_batch_two_installs` 的 `wait_until_rows` 同一思路。
    pump(&mut app, ":arsenal-e2e<ret>").await?;
    assert!(
        !app.session.editor.is_err(),
        "任务提交不应报错, got: {:?}",
        app.session.editor.get_status()
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut seq;
    loop {
        pump(&mut app, ":arsenal-e2e-dump<ret>").await?;
        let (status, _) = app.session.editor.get_status().unwrap();
        seq = status.as_ref().to_string();
        assert!(!app.session.editor.is_err(), "后台安装不应报错, got: {seq}");
        if seq.contains("ev:done:demo-bin") || std::time::Instant::now() > deadline {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        seq.contains("seq:ev:phase:demo-bin")
            && seq.contains("ev:progress:demo-bin:")
            && seq.contains("ev:done:demo-bin"),
        "事件序列应含 phase/progress/done(60s 内未收敛), got: {seq}"
    );
    assert!(
        seq.find("ev:phase:demo-bin").unwrap_or(0)
            < seq.find("ev:done:demo-bin").unwrap_or(usize::MAX),
        "phase 应先于 done, got: {seq}"
    );

    // 状态收敛:受管 bin 落盘(软链)→ 目标存在。
    // 方案 B：语言挂接不再写 languages.toml，由运行时 reconcile 从注册表叠加。
    let bin = managed.join("bin").join(fixture_bin("demo-bin"));
    assert!(
        bin.exists(),
        "managed/bin/demo-bin 应已安装: {}",
        bin.display()
    );
    Ok(())
}

// Arsenal 契约运行时冒烟：同一插件经 manifest `contract: true` 在协议 worker
// 中打开原生 dialog.panel/select（渲染/按键/搜索/动作菜单），并通过
// `helix.server.rows` / `helix.server.task` 桥拿到真实行并完成一次假源安装。
#[tokio::test(flavor = "multi_thread")]
async fn server_arsenal_contract_runtime_smoke() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x\n")?;
    let _sm = sm_env(dir.path());

    let rel_dir = dir.path().join("rel").join("1.0.0");
    write_fake_tar_gz(&rel_dir.join("demo.tar.gz"), "demo-bin", "1.0.0")?;
    let cfg = dir.path().join("sm-config.toml");
    std::fs::write(
        &cfg,
        format!(
            "[server-manager]\n\n[server-manager.registry.demo-bin]\nurl = \"file://{}/rel/{{version}}/demo.tar.gz\"\nversion = \"1.0.0\"\nstrip = 1\nbin = \"{}\"\nlanguages = [\"demo\"]\ndescription = \"Fake demo tool\"\nhomepage = \"https://example.invalid/demo\"\n",
            js_path(dir.path()),
            fixture_bin("demo-bin")
        ),
    )?;
    let _sm_cfg = EnvGuard::new("SM_SERVER_CONFIG", cfg.to_string_lossy().into_owned());

    let plugin_dir = dir.path().join("arsenal-contract");
    std::fs::create_dir_all(&plugin_dir)?;
    std::fs::copy(
        repo_plugin("arsenal/plugin.js"),
        plugin_dir.join("plugin.js"),
    )?;
    copy_repo_plugin_lib(&plugin_dir, "arsenal")?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"arsenal","version":"3.0","schema_version":2,"runtime":"inprocess","deps":[],"permissions":{"process":true}}"#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let popup_type = std::any::type_name::<helix_term::ui::Popup<helix_term::ui::PluginPopup>>();
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    pump(&mut app, ":arsenal<ret>").await?;
    let text = wait_until_rows(&mut app, "<down>", "rust-analyzer", 1, "合同行").await?;
    assert!(
        text.contains("arsenal") && text.contains("Enter actions") && text.contains("i install"),
        "契约主窗应渲染标题/行/footer: {text:?}"
    );
    assert!(
        app.compositor.has_component(popup_type),
        "契约主窗应仍是 popup 代理层"
    );

    // `/` 搜索（原生 panel 搜索态）→ demo-bin 可见
    pump(&mut app, "/demo").await?;
    let filtered = arsenal_text(&mut app);
    assert!(
        filtered.contains("demo-bin"),
        "契约路径 / 搜索应过滤出 demo-bin: {filtered:?}"
    );

    // Enter 开原生 select 动作菜单 → install → 后台任务经协议桥执行 → 行 ✓
    pump(&mut app, "<ret>").await?;
    pump(&mut app, "<ret>").await?;
    let text = wait_until_rows(&mut app, "<down>", "✓ 1.0.0", 1, "合同安装").await?;
    assert!(
        text.contains("✓ 1.0.0"),
        "契约任务桥安装后行应显示 ✓ 1.0.0: {text:?}"
    );
    let managed_bin = dir.path().join("managed").join("bin");
    assert!(
        managed_bin.join(fixture_bin("demo-bin")).exists(),
        "后台安装应落盘受管 bin"
    );

    pump(&mut app, "<esc>").await?;
    pump(&mut app, "<esc>").await?;
    assert!(
        !app.compositor.has_component(popup_type),
        "Esc+Esc 应关闭契约主窗"
    );
    pump(&mut app, ":server status<ret>").await?;
    let (status, _) = app.session.editor.get_status().unwrap();
    assert!(
        status.as_ref().contains("受管/"),
        "关闭后 :server status 正常, got: {status}"
    );
    Ok(())
}

// ────────────────────────── arsenal M3 冒烟本地辅助（渲染到 buffer 读面板文本） ──────────────────────────

use helix_term::application::Application;

// Windows 上这些辅助的 `Event`/`KeyEvent` 用法已随 pty 路径 gate 掉 ⇒ 允许未使用
#[cfg(windows)]
#[allow(unused_imports)]
use crossterm::event::{Event, KeyEvent};

// ────────────────────────── arsenal M4 冒烟本地辅助（渲染到 buffer 读浮层文本） ──────────────────────────

/// 全宽拼接当前 compositor 渲染文本(浮层居中,64 列切片不再适用;contains 断言跨全行)
fn arsenal_text(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 120, 150))
        .iter()
        .map(|r| r.trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// **有界收敛**等待:反复泵 `key` 直到渲染文本里 `want` 出现 `min_hits` 次。
///
/// 为什么不是"敲完就断言":后台 install 走 worker 线程(`helix.server.task`),事件回投
/// 主线程后才调 JS 回调、插件再 fetch_rows 重取行 —— 收敛要几帧由**调度**决定,不
/// 由本测试的按键数决定。安静机器上 1 帧就够,满载/慢机上可能几十帧。产品的契约
/// 本来就是最终收敛;上界 90s 只用于把"真的不收敛"变成一条带最后一帧的失败,绿路径
/// 仍是毫秒级(命中即返回)。`what` 只进超时消息。
///
/// 门 = 「渲染命中」**且**「队列已空」(`pending_jobs()==0`,B2):只等渲染的话,
/// 旧帧可能恰好含 `want`(上一轮 ✓ 还没被重取覆盖)⇒ 假绿。先等后台批次全部收尾,
/// 再要求同一帧真的渲染出结果。
async fn wait_until_rows(
    app: &mut Application,
    key: &str,
    want: &str,
    min_hits: usize,
    what: &str,
) -> anyhow::Result<String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        let text = arsenal_text(app);
        if text.matches(want).count() >= min_hits && helix_term::commands::pending_jobs() == 0 {
            return Ok(text);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{what}有界收敛超时(90s,期望 `{want}` ×{min_hits} 且 pending_jobs()==0);\
             最后一帧: {text:?}(pending_jobs={})",
            helix_term::commands::pending_jobs()
        );
        // 空转键步只为撑开事件窗口(用不进查询串的键:调用方各自选 <down>/j)
        pump(app, key).await?;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

// Arsenal M4 浮层冒烟:主窗 popup v2 居中浮层(78%×75%,layer "arsenal")→
// 搜索 → Enter 动作链路 → 版本输入(needs_version,内置 rust-analyzer)Esc 取消 →
// Enter 菜单 info(命令路径/下载源占位替换为真实行字段)→ 假源安装收敛(行 ✓)→
// 改 bin 检测版本重开 → ▲ 可升级标记(upgradable 字段)→ 动作菜单(update/remove)开/关 →
// Esc 关闭 → 编辑器仍响应。
#[tokio::test(flavor = "multi_thread")]
async fn server_arsenal_ui_smoke() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x\n")?;
    let _sm = sm_env(dir.path());

    // 假 release:file://{dir}/rel/{version}/demo.tar.gz(顶层 demo-bin-1.0.0/,strip=1)
    let rel_dir = dir.path().join("rel").join("1.0.0");
    write_fake_tar_gz(&rel_dir.join("demo.tar.gz"), "demo-bin", "1.0.0")?;
    // 配方注入(SM_SERVER_CONFIG):demo-bin url 含 {version} 但 version 固定 → needs_version false
    let cfg = dir.path().join("sm-config.toml");
    std::fs::write(
        &cfg,
        format!(
            "[server-manager]\n\n[server-manager.registry.demo-bin]\nurl = \"file://{}/rel/{{version}}/demo.tar.gz\"\nversion = \"1.0.0\"\nstrip = 1\nbin = \"{}\"\nlanguages = [\"demo\"]\ndescription = \"Fake demo tool\"\nhomepage = \"https://example.invalid/demo\"\n",
            js_path(dir.path()),
            fixture_bin("demo-bin")
        ),
    )?;
    let _sm_cfg = EnvGuard::new("SM_SERVER_CONFIG", cfg.to_string_lossy().into_owned());

    let plugin = repo_plugin("arsenal/plugin.js").display().to_string();

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let popup_type = std::any::type_name::<helix_term::ui::Popup<helix_term::ui::PluginPopup>>();

    // 1. 加载插件 + 打开市场窗(浮层主窗)
    pump(&mut app, &format!(":plugin-load {plugin}<ret>")).await?;
    assert!(
        !app.session.editor.is_err(),
        "arsenal 插件加载不应报错, got: {:?}",
        app.session.editor.get_status()
    );
    pump(&mut app, ":arsenal<ret>").await?;
    assert!(!app.session.editor.is_err(), ":arsenal 打开不应报错");
    assert!(
        app.compositor.has_component(popup_type),
        "市场窗应以 popup 浮层打开"
    );
    let text = arsenal_text(&mut app);
    assert!(text.contains("arsenal"), "浮层标题应渲染: {text:?}");
    // 行序是「内置按文件 order，扩展配方**追加在末尾**」(registry.rs 的 `all()`)，而一帧只放得下
    // ~24 行、内置有 49 条 ⇒ 注入行**必然在可视区之外**，不能要求同帧同时出现。
    // 两段断言：① 首帧有内置行；② `/`-搜索过滤到注入行（顺带覆盖搜索模态本身）。
    assert!(text.contains("rust-analyzer"), "内置配方行可见: {text:?}");
    // 动态 footer：未安装行应给 install 提示（高度 70% 由 helix-js 单测钉住）。
    assert!(
        text.contains("Enter actions") && text.contains("i install"),
        "未安装行 footer 应给 install 提示: {text:?}"
    );
    pump(&mut app, "/demo-bin").await?;
    let filtered = arsenal_text(&mut app);
    assert!(
        filtered.contains("demo-bin"),
        "注入配方行经 `/` 搜索可见: {filtered:?}"
    );
    pump(&mut app, "<esc>").await?; // Esc:清过滤 + sel 归 0（下面 Enter 瞄的是 rust-analyzer）

    // 2. Enter 开动作菜单 → 第一项 install → needs_version 弹版本输入；Esc 取消回主窗
    pump(&mut app, "<ret>").await?; // 主窗 Enter：动作菜单
    pump(&mut app, "<ret>").await?; // 菜单 install：needs_version → 版本输入
    assert!(!app.session.editor.is_err(), "Enter 版本输入不应报错");
    let text = arsenal_text(&mut app);
    assert!(
        text.contains("explicit version"),
        "needs_version → 版本输入弹窗应开: {text:?}"
    );
    pump(&mut app, "<esc>").await?; // 取消
    assert!(!app.session.editor.is_err(), "版本输入 Esc 不应报错");
    let text = arsenal_text(&mut app);
    assert!(
        text.contains("arsenal") && !text.contains("explicit version"),
        "Esc 取消版本输入后回主窗: {text:?}"
    );

    // 3. Enter 菜单 → info：行字段 bin/source 落地(M3 占位文本替换)
    pump(&mut app, "<ret>").await?; // 动作菜单
    pump(&mut app, "j").await?; // install → info
    pump(&mut app, "<ret>").await?; // 打开 info
    let text = arsenal_text(&mut app);
    assert!(
        text.contains("command: (not installed)")
            && text.contains("source: https://github.com/rust-lang"),
        "信息弹窗应显示命令/下载源(行字段): {text:?}"
    );
    pump(&mut app, "<esc>").await?;
    assert!(
        arsenal_text(&mut app).contains("arsenal"),
        "信息弹窗关闭后主窗仍在"
    );

    // 3b. ? 打开完整键位帮助；Esc 关闭回主窗
    pump(&mut app, "?").await?;
    let help = arsenal_text(&mut app);
    assert!(
        help.contains("action menu") && help.contains("install selected"),
        "? 应打开帮助: {help:?}"
    );
    pump(&mut app, "<esc>").await?;

    // 4. / 模态搜索过滤 "demo";SEARCH 内可打印字符进查询 → 仅 demo-bin 行
    pump(&mut app, "/demo").await?;
    let text = arsenal_text(&mut app);
    assert!(
        text.contains("demo-bin") && !text.contains("rust-analyzer"),
        "过滤 'demo' 后仅 demo-bin: {text:?}"
    );

    // 5. Enter 开菜单 → 菜单 install 第一项 → 直发 task → 安装收敛 ✓
    pump(&mut app, "<ret>").await?; // 动作菜单
    pump(&mut app, "<ret>").await?; // install
    assert!(!app.session.editor.is_err(), "install 提交不应报错");
    // 无害键步撑窗:SEARCH 态字母(j/f 等)是查询字符 → 用 <down> 撑窗
    // (v2 模态;worker(file:// 假源)事件 + done 后 fetch_rows 渲染收敛)
    // 有界收敛:帧数由调度决定(原写法固定 4 帧 + 立即断言 ⇒ 并行/慢机必脆)
    wait_until_rows(&mut app, "<down>", "✓ 1.0.0", 1, "安装").await?;
    assert!(!app.session.editor.is_err(), "后台安装不应报错");

    // 6. 改 bin 检测版本 → 重开市场 → ▲ 可升级标记(upgradable 字段驱动)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let bin = dir
            .path()
            .join("managed")
            .join("bin")
            .join(fixture_bin("demo-bin"));
        std::fs::write(&bin, "#!/bin/sh\necho 'demo-bin 9.9'\n")?;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
    }
    pump(&mut app, "<esc><esc>").await?; // SEARCH Esc 清查询，再 Esc 关窗(模态)
    assert!(
        !app.compositor.has_component(popup_type),
        "Esc+Esc 应关闭浮层主窗"
    );
    pump(&mut app, ":arsenal<ret>").await?;
    // 重开后过滤为空、sel=0(rust-analyzer)。demo-bin 追加在 49 条内置之后 ⇒ 在可视区外,
    // 先 `/`-搜索把它调出来再断言(搜索前的全表断言见第 1 步)。
    pump(&mut app, "/demo").await?;
    let text = arsenal_text(&mut app);
    assert!(
        text.contains("▲ 9.9"),
        "检测版本 9.9 ≠ 配方 1.0.0 → ▲ 9.9(剥前缀): {text:?}"
    );
    // 退出搜索(清过滤)—— 否则下面的 `/demo` 会因为"已在 SEARCH 态、`/` 被吞"而拼成 `demodemo`
    pump(&mut app, "<esc>").await?;

    // 7. / 过滤 'demo' 选中 demo-bin → Enter → 动作菜单(update/remove);Esc 关菜单后
    //    Esc 清搜索 → Tab 切页签 lsp 仍响应(主窗按键在无过滤下正常)
    pump(&mut app, "/demo").await?;
    pump(&mut app, "<ret>").await?;
    let text = arsenal_text(&mut app);
    // 菜单提示必须贴着底框上一行，不能悬在中间。
    let lines: Vec<&str> = text.lines().collect();
    let hint_idx = lines
        .iter()
        .position(|l| l.contains("Enter run"))
        .expect("动作菜单应显示英文提示");
    assert!(
        lines.get(hint_idx + 1).is_some_and(|l| l.contains('╰')),
        "菜单快捷键提示应贴底框: {text:?}"
    );
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("▸update") && compact.contains("removedemo-bin"),
        "动作菜单应列 update/remove: {text:?}"
    );
    pump(&mut app, "<esc>").await?; // 子层 Esc 关菜单回主窗(filter 仍 demo)
    assert!(
        arsenal_text(&mut app).contains("arsenal"),
        "菜单 Esc 后主窗仍在"
    );
    pump(&mut app, "<esc>").await?; // 清搜索(I2→v2:SEARCH Esc 退 NORMAL)
    pump(&mut app, "<tab>").await?; // NORMAL Tab:页签 all → lsp
    let text = arsenal_text(&mut app);
    assert!(
        text.contains("rust-analyzer") && !text.contains("prettier") && !text.contains("debugpy"),
        "Tab→lsp 页签过滤生效(非 lsp 行不可见): {text:?}"
    );

    // 8. Esc 关闭市场窗;编辑器仍响应
    pump(&mut app, "<esc>").await?;
    assert!(
        !app.compositor.has_component(popup_type),
        "Esc 应关闭浮层主窗"
    );
    pump(&mut app, ":server status<ret>").await?;
    {
        let (status, _) = app.session.editor.get_status().unwrap();
        assert!(
            !app.session.editor.is_err() && status.as_ref().contains("受管/"),
            "关闭后 :server status 正常, got: {status}"
        );
    }
    Ok(())
}

// 宽字符回归:注入 CJK 描述(64 显示列,超 desc 列宽)配方 → 行内描述按显示列宽截断
// 并以 … 收尾,描述尾部哨兵不得溢出到渲染(状态列右锚不被推出,无 render error)。
// v2 行模型按列宽截断(旧 slice() 字符截断会让 CJK 把行撑出可视区)。
#[tokio::test(flavor = "multi_thread")]
async fn server_arsenal_wide_desc_truncated_inside_frame() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("w.txt");
    std::fs::write(&file, "x\n")?;
    let _sm = sm_env(dir.path());

    // 160 显示列，明显超过当前 desc 列宽（随窗口宽度变化）→ 必截断。
    let desc = format!("{}越界哨兵", "甲".repeat(80));
    let cfg = dir.path().join("sm-config.toml");
    std::fs::write(
        &cfg,
        format!(
            "[server-manager]\n\n[server-manager.registry.wide-desc-tool]\nurl = \"file://{}/rel/{{version}}/wide.tar.gz\"\nversion = \"9.9\"\nstrip = 1\nbin = \"{}\"\nlanguages = [\"cjk\"]\ndescription = \"{desc}\"\n",
            js_path(dir.path()),
            fixture_bin("wide-tool")
        ),
    )?;
    let _sm_cfg = EnvGuard::new("SM_SERVER_CONFIG", cfg.to_string_lossy().into_owned());

    let plugin = repo_plugin("arsenal/plugin.js").display().to_string();
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, &format!(":plugin-load {plugin}<ret>")).await?;
    pump(&mut app, ":arsenal<ret>").await?;
    assert!(!app.session.editor.is_err(), "市场窗打开不应报错");
    // 注入配方追加在 49 条内置之后 ⇒ 先 `/`-搜索到它，再看这一行的截断行为
    pump(&mut app, "/wide-desc-tool").await?;
    let text = arsenal_text(&mut app);
    assert!(
        text.contains("wide-desc-tool"),
        "CJK 描述行应经搜索可见: {text:?}"
    );
    assert!(text.contains("…"), "超长描述应以 … 收尾: {text:?}");
    assert!(
        !text.contains("哨兵"),
        "描述尾部不得溢出到渲染(按列截断): {text:?}"
    );
    assert!(!text.contains("render error"), "渲染不应报错: {text:?}");

    // / 模态搜索命中单行(CJK 行亦可被过滤)
    pump(&mut app, "/wide").await?;
    let text = arsenal_text(&mut app);
    assert!(
        text.contains("wide-desc-tool") && !text.contains("rust-analyzer"),
        "/wide 过滤后仅 CJK 行: {text:?}"
    );
    pump(&mut app, "<esc>").await?;
    pump(&mut app, "<esc>").await?;
    assert!(
        !app.compositor.has_component(std::any::type_name::<
            helix_term::ui::Popup<helix_term::ui::PluginPopup>,
        >()),
        "Esc 应关闭市场窗"
    );
    Ok(())
}

// Arsenal 批量:菜单 mark 两个注入配方(均为未装+可装)→ Enter 菜单批量项(集合快照)→
// 单 worker 串行安装两件 → 收敛后两行均 ✓;managed/bin 落盘断言。
#[tokio::test(flavor = "multi_thread")]
async fn server_arsenal_batch_two_installs() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("b.txt");
    std::fs::write(&file, "x\n")?;
    let _sm = sm_env(dir.path());

    let rel_dir = dir.path().join("rel").join("1.0.0");
    write_fake_tar_gz(&rel_dir.join("demo.tar.gz"), "demo-bin", "1.0.0")?;
    write_fake_tar_gz(&rel_dir.join("demob.tar.gz"), "demob", "1.0.0")?;
    let cfg = dir.path().join("sm-config.toml");
    std::fs::write(
        &cfg,
        format!(
            "[server-manager]\n\n[server-manager.registry.demo-bin]\nurl = \"file://{}/rel/{{version}}/demo.tar.gz\"\nversion = \"1.0.0\"\nstrip = 1\nbin = \"{}\"\nlanguages = [\"demo\"]\n\n[server-manager.registry.demob]\nurl = \"file://{}/rel/{{version}}/demob.tar.gz\"\nversion = \"1.0.0\"\nstrip = 1\nbin = \"{}\"\nlanguages = [\"demo\"]\n",
            js_path(dir.path()),
            fixture_bin("demo-bin"),
            js_path(dir.path()),
            fixture_bin("demob")
        ),
    )?;
    let _sm_cfg = EnvGuard::new("SM_SERVER_CONFIG", cfg.to_string_lossy().into_owned());

    let plugin = repo_plugin("arsenal/plugin.js").display().to_string();

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, &format!(":plugin-load {plugin}<ret>")).await?;
    pump(&mut app, ":arsenal<ret>").await?;
    assert!(!app.session.editor.is_err(), "市场窗打开不应报错");

    // / 过滤 'demo' 命中 demo-bin + demob(SEARCH 态 t/j 是查询字符,过滤仅用来看)
    pump(&mut app, "/demo").await?;
    let text = arsenal_text(&mut app);
    assert!(
        text.contains("demo-bin") && text.contains("demob"),
        "两注入配方应可见: {text:?}"
    );
    // 保持在 /demo 过滤里:Enter 开菜单 → 最后一项 mark,再 j 到 demob 同样标记。
    // 这样不依赖内置条数/排序位置,也覆盖「菜单标记」这条路径。
    pump(&mut app, "<ret>").await?; // demo-bin 动作菜单
    pump(&mut app, "G").await?; // 最后一项 mark
    pump(&mut app, "<ret>").await?; // 标记 demo-bin
    assert!(
        arsenal_text(&mut app).contains("▣"),
        "demo-bin 应已标记: {}",
        arsenal_text(&mut app)
    );
    pump(&mut app, "j").await?; // 过滤结果里移到 demob
    pump(&mut app, "<ret>").await?; // demob 动作菜单
    pump(&mut app, "G").await?; // mark
    pump(&mut app, "<ret>").await?; // 标记 demob
    assert!(
        arsenal_text(&mut app).matches('▣').count() >= 2,
        "demob 应已标记: {}",
        arsenal_text(&mut app)
    );
    pump(&mut app, "<ret>").await?; // Enter 开菜单（有标记 → 顶部批量项）
    let menu = arsenal_text(&mut app);
    assert!(
        menu.contains("batch install/update"),
        "有标记时菜单顶部应有批量项: {menu:?}"
    );
    pump(&mut app, "<ret>").await?; // 批量项：提交集合快照
    assert!(!app.session.editor.is_err(), "批量提交不应报错");
    let after_batch = arsenal_text(&mut app);
    assert!(
        !after_batch.contains("▣"),
        "批量应已提交并清标记: {after_batch:?}"
    );
    // 有界收敛,**两行**都要 ✓(原写法固定 4 帧 + contains 任一 ⇒ 并行/慢机必脆,
    // 且"两行均 ✓"的意图只靠 contains 没钉住)
    let text = wait_until_rows(&mut app, "j", "✓ 1.0.0", 2, "批量安装").await?;
    assert!(!app.session.editor.is_err(), "批量安装不应报错");
    assert!(
        text.contains("✓ 1.0.0"),
        "批量收敛后两行均 ✓ 1.0.0(版本剥 bin 名前缀): {text:?}"
    );
    let managed_bin = dir.path().join("managed").join("bin");
    assert!(
        managed_bin.join("demo-bin").exists() && managed_bin.join("demob").exists(),
        "批量安装应落盘两个受管 bin"
    );

    pump(&mut app, "<esc><esc>").await?; // 先清 /demo 查询，再关窗
    pump(&mut app, ":server status<ret>").await?;
    {
        let (status, _) = app.session.editor.get_status().unwrap();
        assert!(
            !app.session.editor.is_err() && status.as_ref().contains("受管/"),
            "批量后 :server status 正常, got: {status}"
        );
    }
    Ok(())
}
// 独立配方文件在编辑器会话内生效:SM_SERVER_RECIPES 指向 contrib 文件 → :server search 可见
#[tokio::test(flavor = "multi_thread")]
async fn server_recipes_file_visible_in_editor() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("f.txt");
    std::fs::write(&file, "x\n")?;
    // SM_* 是**进程级**变量:裸 set_var 既不恢复,又会把"指向已删 tempdir"的值
    // 残留给后续测试 ⇒ 一律走 guard(Drop 时恢复)✓
    let _env = sm_env(dir.path());
    let repo = repo_root().to_string_lossy().into_owned();
    let _rec = EnvGuard::new(
        "SM_SERVER_RECIPES",
        format!("{repo}/contrib/server-manager-recipes.toml"),
    );
    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(":server search taplo<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        !app.session.editor.is_err() && status.as_ref().contains("taplo"),
                        "配方文件条目可搜到, got: {status}"
                    );
                }),
            ),
            (
                Some(":server search marksman<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        !app.session.editor.is_err() && status.as_ref().contains("marksman"),
                        "占位条目可搜到, got: {status}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// 方案 B：受管工具在启动时**运行时挂接**进 Loader（不再生成 languages.toml）。
///
/// - `SM_TEST_ATTACH=1` 打开集成测试里的挂接（默认关闭，避免进程级 env 互相污染）；
/// - 伪造 `managed/bin/demo-bin` + 一条 `kind=lsp, languages=["meson"]` 的扩展配方；
/// - 打开一个 `meson.build`，断言 Loader 里有 `[language-server.demo-bin]`
///   且 meson 的 `language_servers` 已追加它。
///
/// 只挂到 meson，避免影响并行跑的其他语言用例；`lsp.enable=false`（测试默认）
/// 不会真的启动这个假二进制。
#[tokio::test(flavor = "multi_thread")]
async fn managed_attach_applies_at_startup() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir()?;
    let managed = dir.path().join("managed");
    std::fs::create_dir_all(&managed)?;

    // 本机 PATH 里的工具（不是受管安装）：只有 recipes 里的 attach-local = true 才会挂接。
    let local_bin_dir = dir.path().join("localbin");
    std::fs::create_dir_all(&local_bin_dir)?;
    let bin = local_bin_dir.join("demo-bin");
    std::fs::write(&bin, "#!/bin/sh\nexit 0\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
    }

    // 关键：**没有 config.toml**（SM_SERVER_CONFIG 指向一个空文件），
    // 设置与配方都只来自 server-manager-recipes.toml。
    let empty_cfg = dir.path().join("config.toml");
    std::fs::write(&empty_cfg, "")?;
    let recipes = dir.path().join("server-manager-recipes.toml");
    std::fs::write(
        &recipes,
        r#"
[server-manager]
attach-local = true

[server-manager.registry.demo-bin]
kind = "lsp"
languages = ["meson"]
bin = "demo-bin"
version = "1.0.0"
url = ""
description = "attach test fixture"
"#,
    )?;

    let _env = [
        EnvGuard::new("SM_MANAGED_DIR", managed.to_string_lossy().into_owned()),
        EnvGuard::new("SM_SERVER_CONFIG", empty_cfg.to_string_lossy().into_owned()),
        EnvGuard::new("SM_SERVER_RECIPES", recipes.to_string_lossy().into_owned()),
        EnvGuard::new("SM_PATH", local_bin_dir.to_string_lossy().into_owned()),
        EnvGuard::new("SM_TEST_ATTACH", "1".to_string()),
    ];

    let file = dir.path().join("meson.build");
    std::fs::write(&file, "project('attach-test')\n")?;

    let app = AppBuilder::new().with_file(file, None).build()?;
    let loader = app.session.editor.syn_loader.load();

    let meson = loader
        .language_configs()
        .find(|cfg| cfg.language_id == "meson")
        .expect("meson 语言应存在");
    assert!(
        meson
            .language_servers
            .iter()
            .any(|server| server.name == "demo-bin"),
        "meson 应挂上 demo-bin: {:?}",
        meson.language_servers
    );

    let server = loader
        .language_server_configs()
        .get("demo-bin")
        .expect("应生成 [language-server.demo-bin]");
    assert_eq!(server.command, bin.to_string_lossy());

    Ok(())
}

// Mason registry 显式更新：check 不写、update 写、status 读元数据、clear 删除。
#[tokio::test(flavor = "multi_thread")]
async fn server_registry_update_check_status_clear() -> anyhow::Result<()> {
    let _sm_guard = SERVER_MANAGER_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("meson.build");
    std::fs::write(&file, "project('registry-test')\n")?;
    let _sm = sm_env(dir.path());

    let out = dir.path().join("server-manager-mason.toml");
    let _mason = EnvGuard::new("SM_MASON_REGISTRY", out.to_string_lossy().into_owned());

    let fixture = dir.path().join("registry.json");
    std::fs::write(
        &fixture,
        r#"[{
          "name": "demo-mason",
          "description": "fixture",
          "homepage": "https://example.com",
          "languages": ["Meson"],
          "categories": ["LSP"],
          "source": {"id": "pkg:github/acme/demo@v1.0.0",
                     "asset": [{"target": "linux_x64", "file": "demo.zip", "bin": "demo"}]},
          "bin": {"demo": "{{source.asset.bin}}"}
        }]"#,
    )?;
    let fixture_arg = fixture.to_string_lossy().into_owned();

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":server registry check {fixture_arg}<ret>")),
                Some(&|app| {
                    assert!(!out.exists(), "check 不应写文件");
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(status.as_ref().contains("1 条"), "got: {status}");
                }),
            ),
            (
                Some(&format!(":server registry update {fixture_arg}<ret>")),
                Some(&|_app| {
                    assert!(out.is_file(), "update 应写生成文件");
                    let text = std::fs::read_to_string(&out).unwrap();
                    assert!(text.contains("[server-manager.registry.demo-mason]"));
                }),
            ),
            (
                Some(":server registry status<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(status.as_ref().contains("1 条"), "got: {status}");
                    assert!(status.as_ref().contains("registry.json"), "got: {status}");
                }),
            ),
            (
                Some(":server registry clear<ret>"),
                Some(&|_app| {
                    assert!(!out.exists(), "clear 应删除生成文件");
                }),
            ),
            (Some(":q!<ret>"), None),
        ],
        true,
    )
    .await?;

    Ok(())
}
