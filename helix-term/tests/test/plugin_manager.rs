use super::*;

// :plugin 命令族——list/status 集成验证（不碰真实 plugins 目录：install/remove 有单测覆盖路径校验）。
// config_dir 是真实 ~/.config，只测无副作用路径。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_manager_list_status() -> anyhow::Result<()> {
    // 集成进程**不执行** application.rs 的启动推入 ⇒ `plugin_roots()` 为空 ⇒
    // `helix.plugins_dir()` 返回 null;**Rust 的 :plugin 应答时无妨,迁到 JS 后必需** ✗
    // (`set_plugin_roots` 是 OnceLock:首设生效,重复调用是 no-op ✓)
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);
    // 静态 manifest 夹具：`plugin.json` 的 main 应出现在 `:plugin list` 的 manifests 行
    std::fs::create_dir_all(proot.path().join("demo/src"))?;
    std::fs::write(
        proot.path().join("demo/plugin.json"),
        r#"{"name":"demo","schema_version":2,"main":"src/main.js"}"#,
    )?;
    std::fs::write(proot.path().join("demo/src/main.js"), "")?;
    // 冲突夹具：两个 manifest 抢同一个命令 → :plugin doctor 应报告
    for name in ["conflict-a", "conflict-b"] {
        std::fs::create_dir_all(proot.path().join(name))?;
        std::fs::write(
            proot.path().join(name).join("plugin.json"),
            format!(
                r#"{{"name":"{name}","schema_version":2,"activationEvents":["onCommand:dup-cmd"],
                    "contributes":{{"commands":["dup-cmd"]}}}}"#
            ),
        )?;
        std::fs::write(proot.path().join(name).join("plugin.js"), "")?;
    }
    // keymap 指向一个从没注册的命令 → doctor 应报“未注册”（绑了也按不出东西）
    std::fs::create_dir_all(proot.path().join("keymap-a"))?;
    std::fs::write(
        proot.path().join("keymap-a/plugin.json"),
        r#"{"name":"keymap-a","schema_version":2,"activationEvents":["onStartup"],
            "contributes":{"commands":["ghost-cmd"],
            "keymaps":[{"mode":"normal","key":"space g","command":"ghost-cmd"}]}}"#,
    )?;
    std::fs::write(proot.path().join("keymap-a/plugin.js"), "")?;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("r.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("list-demo.js");
    std::fs::write(
        &plugin_path,
        r#"helix.register_command("list-demo", () => {});"#,
    )?;

    // 迁移期间:`plugin-js`(JS 侧管理器)需**显式加载** —— 它用临时命令名,
    // 不遮挡 Rust 的 `:plugin`(后者仍在本文件的断言下应答)。
    let mgr = repo_plugin("plugin-manager/plugin.js");
    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (Some(&format!(":plugin-load {}<ret>", mgr.display())), None),
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                None,
            ),
            (
                Some(":plugin list<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        status.as_ref().contains(plugin_path.to_str().unwrap()),
                        ":plugin list should show loaded plugin path, got: {status}"
                    );
                    // ★ §15 防假绿判据:这条**只有当 JS 在应答时**才成立
                    //   (JS 的 list 总会多输出一行 `installed(N): …`;Rust 的 list 只有一行)
                    //   ⇒ 若插件加载失败、回落 Rust,这里立刻变红 ✗
                    assert!(
                        status.as_ref().contains("installed("),
                        "§15 判据:应含 JS 独有的 `installed(`,实得 {status}"
                    );
                    assert!(
                        status.as_ref().contains("manifests(")
                            && status.as_ref().contains("demo→src/main.js"),
                        ":plugin list 应展示静态 manifest 的 main,实得 {status}"
                    );
                }),
            ),
            (
                Some(":plugin doctor<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        status.as_ref().contains("plugin doctor")
                            && status.as_ref().contains("dup-cmd"),
                        ":plugin doctor 应报告跨 manifest 的命令冲突,实得 {status}"
                    );
                    assert!(
                        status.as_ref().contains("ghost-cmd") && status.as_ref().contains("未注册"),
                        ":plugin doctor 应报告 keymap 指向未注册命令,实得 {status}"
                    );
                }),
            ),
            (
                Some(":plugin status<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        status.as_ref().contains("loaded"),
                        ":plugin status should report loaded count, got: {status}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

// status 的 manifest 计数后缀（"N installed in manifest"）：无 manifest 时也应显示 0 计数。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_list_and_status() -> anyhow::Result<()> {
    // 集成进程**不执行** application.rs 的启动推入 ⇒ `plugin_roots()` 为空 ⇒
    // `helix.plugins_dir()` 返回 null;**Rust 的 :plugin 应答时无妨,迁到 JS 后必需** ✗
    // (`set_plugin_roots` 是 OnceLock:首设生效,重复调用是 no-op ✓)
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    // 迁移期间:`plugin-js`(JS 侧管理器)需**显式加载** —— 它用临时命令名,
    // 不遮挡 Rust 的 `:plugin`(后者仍在本文件的断言下应答)。
    let mgr = repo_plugin("plugin-manager/plugin.js");
    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (Some(&format!(":plugin-load {}<ret>", mgr.display())), None),
            (Some(":plugin list<ret>"), None),
            (
                Some(":plugin status<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    // status 含 manifest 计数后缀("installed in manifest")
                    assert!(
                        status.as_ref().contains("installed"),
                        ":plugin status should carry manifest count, got: {status}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

// git-url 安装走真实 git clone(需要网络+git,手动验证);无副作用路径:
// 无法识别的参数(非路径非 url)→ 报错不崩。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_install_invalid_arg_reports() -> anyhow::Result<()> {
    // 集成进程**不执行** application.rs 的启动推入 ⇒ `plugin_roots()` 为空 ⇒
    // `helix.plugins_dir()` 返回 null;**Rust 的 :plugin 应答时无妨,迁到 JS 后必需** ✗
    // (`set_plugin_roots` 是 OnceLock:首设生效,重复调用是 no-op ✓)
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    // 迁移期间:`plugin-js`(JS 侧管理器)需**显式加载** —— 它用临时命令名,
    // 不遮挡 Rust 的 `:plugin`(后者仍在本文件的断言下应答)。
    let mgr = repo_plugin("plugin-manager/plugin.js");
    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (Some(&format!(":plugin-load {}<ret>", mgr.display())), None),
            (
                Some(":plugin install plain-name<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        status.as_ref().contains("invalid"),
                        "expected invalid arg error, got: {status}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

// pin/unpin 未安装 → 报错(无副作用路径)
#[tokio::test(flavor = "multi_thread")]
async fn plugin_pin_uninstalled_reports() -> anyhow::Result<()> {
    // 集成进程**不执行** application.rs 的启动推入 ⇒ `plugin_roots()` 为空 ⇒
    // `helix.plugins_dir()` 返回 null;**Rust 的 :plugin 应答时无妨,迁到 JS 后必需** ✗
    // (`set_plugin_roots` 是 OnceLock:首设生效,重复调用是 no-op ✓)
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    // 迁移期间:`plugin-js`(JS 侧管理器)需**显式加载** —— 它用临时命令名,
    // 不遮挡 Rust 的 `:plugin`(后者仍在本文件的断言下应答)。
    let mgr = repo_plugin("plugin-manager/plugin.js");
    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (Some(&format!(":plugin-load {}<ret>", mgr.display())), None),
            (
                Some(":plugin pin nope<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        status.as_ref().contains("not installed"),
                        "expected not installed, got: {status}"
                    );
                }),
            ),
            (
                Some(":plugin unpin nope<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        status.as_ref().contains("not installed"),
                        "expected not installed, got: {status}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

// JS API:helix.plugin.remove(未安装)→ 报错经 set_error(plugin-load 里调用,drain 执行)
#[tokio::test(flavor = "multi_thread")]
async fn plugin_js_api_remove_uninstalled() -> anyhow::Result<()> {
    // 集成进程**不执行** application.rs 的启动推入 ⇒ `plugin_roots()` 为空 ⇒
    // `helix.plugins_dir()` 返回 null;**Rust 的 :plugin 应答时无妨,迁到 JS 后必需** ✗
    // (`set_plugin_roots` 是 OnceLock:首设生效,重复调用是 no-op ✓)
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let plugin = dir.path().join("api.js");
    std::fs::write(
        &plugin,
        r#"
        // 测试夹具:fail-closed 之后,脚本必须声明它用的能力(否则被拒)
        helix.plugin("test-fixture", { deps: [], permissions: { process: true, fs_read: true, fs_write: true } });

helix.plugin.remove("nope-js-api");"#,
    )?;
    // 本用例不靠任何全局锁(原 `PLUGIN_TEST_LOCK` 已删,插件用例现在全并行)
    // ⇒ 单独设插件根:集成进程不执行 application.rs 的启动推入,`plugins_dir()` 会是 null,
    //    JS 侧便早退报"插件目录不可用",断言就看不到预期的 `failed to remove` ✗
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);
    // 迁移期间:`plugin-js`(JS 侧管理器)需**显式加载** —— 它用临时命令名,
    // 不遮挡 Rust 的 `:plugin`(后者仍在本文件的断言下应答)。
    let mgr = repo_plugin("plugin-manager/plugin.js");
    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (Some(&format!(":plugin-load {}<ret>", mgr.display())), None),
            (
                Some(&format!(":plugin-load {}<ret>", plugin.display())),
                Some(&|app| {
                    // PluginOp 请求在 load 的 drain 里 dispatch,事件循环 idle 前执行 → set_error
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert!(
                        status.as_ref().contains("failed to remove"),
                        "expected remove error, got: {status}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

// ── 本地安装（计划任务 3）：单文件 / 递归目录 / 失败不留孤儿 ──

/// 本机 loader 的 mgr 路径（三条用例共用）
fn mgr_path() -> std::path::PathBuf {
    repo_plugin("plugin-manager/plugin.js")
}

/// 自本机 `plugins/plugin-manager/plugin.js` 载入管理器，并执行一条 `:plugin …`。
async fn run_plugin_op(
    file: std::path::PathBuf,
    op: &str,
    assert: &dyn Fn(&helix_term::application::Application),
) -> anyhow::Result<()> {
    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", mgr_path().display())),
                None,
            ),
            (Some(&format!(":{op}<ret>")), Some(assert)),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// 单文件安装：`<src>/hello.js` → `<plugroot>/hello/plugin.js`，manifest kind=local。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_install_single_file_local() -> anyhow::Result<()> {
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let src = dir.path().join("hello.js");
    std::fs::write(&src, "helix.echo('hi');\n")?;

    let proot_path = proot.path().to_path_buf();
    run_plugin_op(file, &format!("plugin install {}", src.display()), &|app| {
        let (status, _) = app.session.editor.get_status().unwrap();
        assert!(
            status.as_ref().contains("installed"),
            "单文件安装应报 installed，got: {status:?}"
        );
        let dest = proot_path.join("hello/plugin.js");
        assert!(dest.exists(), "单文件未落到 {}: {status:?}", dest.display());
    })
    .await?;
    Ok(())
}

/// 递归目录安装：`<src>/sub/deep.js` 也要落盘（此前只拷一层）；二进制资源按字节保留。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_install_dir_recursive() -> anyhow::Result<()> {
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let src = dir.path().join("tree");
    std::fs::create_dir_all(src.join("sub"))?;
    std::fs::write(src.join("plugin.js"), "helix.echo('t');\n")?;
    std::fs::write(src.join("sub/deep.js"), "helix.echo('d');\n")?;
    let icon = [0xff, 0x00, 0x89, b'P', b'N', b'G'];
    std::fs::write(src.join("sub/icon.bin"), icon)?;

    let proot_path = proot.path().to_path_buf();
    run_plugin_op(file, &format!("plugin install {}", src.display()), &|app| {
        let (status, _) = app.session.editor.get_status().unwrap();
        assert!(status.as_ref().contains("installed"), "got: {status:?}");
        assert!(
            proot_path.join("tree/plugin.js").exists(),
            "顶层文件未落盘: {status:?}"
        );
        assert!(
            proot_path.join("tree/sub/deep.js").exists(),
            "嵌套目录未递归: {status:?}"
        );
        assert_eq!(
            std::fs::read(proot_path.join("tree/sub/icon.bin")).unwrap(),
            icon,
            "二进制文件被 UTF-8 破坏: {status:?}"
        );
    })
    .await?;
    Ok(())
}

/// 审查重点 #3：中途失败**不留孤儿**（已写入的文件要回滚，manifest 不记）。
///
/// 造法：目录里放 `plugin.js`（会先被拷）与 `zz-bad.bin`，并在目标位置预建一个**同名目录**
/// ⇒ 字节复制到目录会失败；排序后 plugin.js 先写成功，随后失败 ⇒ 若没有回滚，
/// `<plugroot>/<name>/plugin.js` 会残留。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_install_failure_leaves_no_orphan() -> anyhow::Result<()> {
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let src = dir.path().join("bad");
    std::fs::create_dir_all(&src)?;
    std::fs::write(src.join("plugin.js"), "helix.echo('ok');\n")?;
    std::fs::write(src.join("zz-bad.bin"), "not a dir\n")?;
    // 目标路径是目录 ⇒ fs::copy 必失败（比依赖非法 UTF-8 更稳定：现在二进制也能拷）
    std::fs::create_dir_all(proot.path().join("bad/zz-bad.bin"))?;

    let proot_path = proot.path().to_path_buf();
    run_plugin_op(file, &format!("plugin install {}", src.display()), &|app| {
        let (status, _) = app.session.editor.get_status().unwrap();
        assert!(
            status.as_ref().contains("install"),
            "失败应有 install 相关报错，got: {status:?}"
        );
        assert!(
            !proot_path.join("bad/plugin.js").exists(),
            "失败后残留了孤儿文件: {status:?}"
        );
        let manifest = std::fs::read_to_string(proot_path.join("manifest.json"))
            .unwrap_or_else(|_| String::from("{}"));
        assert!(
            !manifest.contains("\"bad\""),
            "失败后 manifest 不该记录: {manifest}"
        );
    })
    .await?;
    Ok(())
}

/// git 更新：异步 `pull --ff-only` 后插件文件更新，manifest 记录新 HEAD。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_update_git_fast_forward() -> anyhow::Result<()> {
    let work = tempfile::tempdir()?;
    std::fs::write(work.path().join("plugin.js"), "helix.echo('v1');\n")?;
    let git = |args: &[&str]| -> anyhow::Result<std::process::Output> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(work.path())
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {:?}: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(out)
    };
    git(&["init", "--quiet"])?;
    git(&["config", "user.email", "test@example.com"])?;
    git(&["config", "user.name", "test"])?;
    git(&["add", "."])?;
    git(&["commit", "--quiet", "-m", "v1"])?;
    let branch = String::from_utf8(git(&["rev-parse", "--abbrev-ref", "HEAD"])?.stdout)?
        .trim()
        .to_string();

    let remote_dir = tempfile::tempdir()?;
    let remote = remote_dir.path().join("remote.git");
    let clone = std::process::Command::new("git")
        .args(["clone", "--bare", "--quiet"])
        .arg(work.path())
        .arg(&remote)
        .output()?;
    anyhow::ensure!(
        clone.status.success(),
        "git clone --bare: {}",
        String::from_utf8_lossy(&clone.stderr)
    );

    std::fs::write(work.path().join("plugin.js"), "helix.echo('v2');\n")?;
    git(&["add", "."])?;
    git(&["commit", "--quiet", "-m", "v2"])?;
    let head = String::from_utf8(git(&["rev-parse", "HEAD"])?.stdout)?
        .trim()
        .to_string();
    git(&["push", remote.to_str().unwrap(), &format!("HEAD:{branch}")])?;

    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let url = format!("file://{}", remote.display());
    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", mgr_path().display())),
                None,
            ),
            (Some(&format!(":plugin install {url}<ret>")), None),
            (Some(":plugin update remote<ret>"), None),
        ],
        false,
    )
    .await?;

    // 更新是异步的：等 git pull + manifest 落盘（最多 10s）。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let installed =
            std::fs::read_to_string(proot.path().join("remote/plugin.js")).unwrap_or_default();
        let manifest =
            std::fs::read_to_string(proot.path().join("manifest.json")).unwrap_or_default();
        if installed.contains("v2") && manifest.contains(&head) {
            break;
        }
        anyhow::ensure!(
            std::time::Instant::now() < deadline,
            "等待 git 更新超时: installed={installed:?} manifest={manifest:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Ok(())
}

/// `:plugin install .` 必须被拒（派生名 `.` 会写到插件根/自删除）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_install_dot_is_rejected() -> anyhow::Result<()> {
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;

    let proot_path = proot.path().to_path_buf();
    run_plugin_op(file, "plugin install .", &|app| {
        let (status, _) = app.session.editor.get_status().unwrap();
        assert!(
            status.as_ref().contains("不合法") || status.as_ref().contains("invalid"),
            "`.` 安装应被拒，got: {status:?}"
        );
        let manifest = std::fs::read_to_string(proot_path.join("manifest.json"))
            .unwrap_or_else(|_| String::from("{}"));
        assert!(
            !manifest.contains("\".\""),
            "manifest 不应记录 `.`: {manifest}"
        );
    })
    .await?;
    Ok(())
}

/// manifest 被改坏时，`remove` 不能删到别的插件目录。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_remove_rejects_files_outside_plugin_dir() -> anyhow::Result<()> {
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);
    std::fs::create_dir_all(proot.path().join("victim"))?;
    std::fs::write(proot.path().join("victim/plugin.js"), "helix.echo('v');\n")?;
    std::fs::create_dir_all(proot.path().join("evil"))?;
    std::fs::write(proot.path().join("evil/plugin.js"), "helix.echo('e');\n")?;
    std::fs::write(
        proot.path().join("manifest.json"),
        r#"{"evil":{"kind":"local","files":["victim/plugin.js","evil/plugin.js"]}}"#,
    )?;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let proot_path = proot.path().to_path_buf();
    run_plugin_op(file, "plugin remove evil", &|app| {
        let (status, _) = app.session.editor.get_status().unwrap();
        assert!(
            status.as_ref().contains("越界") || status.as_ref().contains("已移除"),
            "remove 应有越界提示/完成，got: {status:?}"
        );
        assert!(
            proot_path.join("victim/plugin.js").is_file(),
            "不能删别的插件: {status:?}"
        );
        assert!(
            !proot_path.join("evil/plugin.js").exists(),
            "本插件文件应被删"
        );
        let manifest = std::fs::read_to_string(proot_path.join("manifest.json")).unwrap();
        assert!(
            !manifest.contains("\"evil\""),
            "manifest 应删掉 evil: {manifest}"
        );
    })
    .await?;
    Ok(())
}

/// git 安装成功后必须写 manifest（否则 list/remove/update 都看不到）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_install_git_writes_manifest() -> anyhow::Result<()> {
    let repo = tempfile::tempdir()?;
    std::fs::write(repo.path().join("plugin.js"), "helix.echo('git');\n")?;
    let run_git = |args: &[&str]| -> anyhow::Result<()> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {:?}: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    };
    run_git(&["init", "--quiet"])?;
    run_git(&["config", "user.email", "test@example.com"])?;
    run_git(&["config", "user.name", "test"])?;
    run_git(&["add", "."])?;
    run_git(&["commit", "--quiet", "-m", "init"])?;

    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let url = format!("file://{}", repo.path().display());
    let proot_path = proot.path().to_path_buf();
    run_plugin_op(file, &format!("plugin install {url}"), &|app| {
        let (status, _) = app.session.editor.get_status().unwrap();
        assert!(
            status.as_ref().contains("installed"),
            "git 安装应成功: {status:?}"
        );
        let manifest =
            std::fs::read_to_string(proot_path.join("manifest.json")).unwrap_or_default();
        assert!(
            manifest.contains("\"kind\": \"git\""),
            "manifest 应记录 git: {manifest}"
        );
    })
    .await?;
    Ok(())
}

/// Built-in plugin-manager runs through the contract runtime (manifest
/// `contract: true`): roots/fs/command args reach the worker and `:plugin`
/// list/install/remove stay on the JS implementation.
#[tokio::test(flavor = "multi_thread")]
async fn plugin_manager_contract_list_install_remove() -> anyhow::Result<()> {
    let proot = tempfile::tempdir()?;
    set_plugin_roots_current(vec![proot.path().to_path_buf()]);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let src = dir.path().join("hello.js");
    std::fs::write(&src, "helix.echo('hi');\n")?;

    let packaged = tempfile::tempdir()?;
    let plugin_dir = packaged.path().join("plugin-manager");
    std::fs::create_dir_all(&plugin_dir)?;
    std::fs::write(
        plugin_dir.join("plugin.js"),
        std::fs::read_to_string(repo_plugin("plugin-manager/plugin.js"))?,
    )?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"plugin-manager","schema_version":2,"runtime":"inprocess","contract":true,"deps":[],"permissions":{"process":true,"fs_read":true,"fs_write":true}}"#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    assert_eq!(app.protocol_plugin_count(), 1);

    pump(&mut app, ":plugin list<ret>").await?;
    let status = status_text(&app);
    assert!(
        status.contains("installed(") && status.contains("manifests("),
        "contract :plugin list should answer from JS: {status:?}"
    );

    let proot_path = proot.path().to_path_buf();
    pump(&mut app, &format!(":plugin install {}<ret>", src.display())).await?;
    let status = status_text(&app);
    assert!(
        status.contains("installed"),
        "contract install failed: {status:?}"
    );
    assert!(
        proot_path.join("hello/plugin.js").is_file(),
        "installed file missing under worker plugin root: {status:?}"
    );

    pump(&mut app, ":plugin remove hello<ret>").await?;
    let status = status_text(&app);
    assert!(
        status.contains("removed") || status.contains("已移除"),
        "contract remove failed: {status:?}"
    );
    assert!(
        !proot_path.join("hello/plugin.js").exists(),
        "removed plugin file should be gone: {status:?}"
    );
    Ok(())
}
