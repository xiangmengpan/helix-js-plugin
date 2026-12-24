use super::*;

/// 统一入口：init.js 里 helix.load 导入 + helix.lazy 懒加载。
/// js_load 相对名解析用 PLUGINS_DIR（Application::new 设的是真实 config plugins 目录，
/// 集成测试无法改目录）→ init.js 内容用绝对路径写 mod.js/heavy.js（js_load 支持绝对路径）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_entry_import_and_lazy() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("e.txt");
    std::fs::write(&file, "x\n")?;
    let mod_path = dir.path().join("mod.js");
    let heavy_path = dir.path().join("heavy.js");
    std::fs::write(
        &mod_path,
        r#"helix.register_command("mod-cmd", () => { helix.echo("mod-ok"); });"#,
    )?;
    std::fs::write(
        &heavy_path,
        r#"helix.register_command("heavy-cmd", () => { helix.echo("heavy-ok"); });"#,
    )?;
    let init = dir.path().join("init.js");
    std::fs::write(
        &init,
        format!(
            r#"helix.load("{}"); helix.lazy("{}", "heavy-cmd");"#,
            js_path(&mod_path),
            js_path(&heavy_path)
        ),
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (Some(&format!(":plugin-load {}<ret>", init.display())), None),
            (
                Some(":mod-cmd<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "mod-ok");
                }),
            ),
            // 懒加载：首次 heavy-cmd 生效
            (
                Some(":heavy-cmd<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "heavy-ok");
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// `plugins/init.js`(模板)里每个 `helix.load("...")` 的相对路径都必须**解析得到**。
///
/// 为什么需要(实测发生过的坑):我把 `features/picker.js` 移到 `examples/picker.js` 时,
/// 只检查了**仓库模板**(那里 picker 那行是注释掉的)和测试引用(没有),据此判断"可自由移动"。
/// 但**用户 live 的 `~/.config/helix/init.js` 引用了它** —— 结果那条 load 在启动时失败。
/// 移动/删除插件文件时最容易漏的就是 `init.js` 里的引用。
///
/// 覆盖边界:这个测试只能守**仓库模板**(用户 live 配置不在仓库里,CI 也读不到)。
/// 但模板漂移正是同类事故的一半,而且这一半是可以自动挡住的。
#[test]
fn plugins_init_template_loads_resolve() {
    let dir = repo_plugins_dir();
    let src = std::fs::read_to_string(dir.join("init.js"))
        .unwrap_or_else(|e| panic!("读不到 {}: {e}", dir.join("init.js").display()));
    let mut checked = 0;
    for line in src.lines() {
        let t = line.trim();
        if t.starts_with("//") {
            continue; // 注释行不算(模板里有大量被注释掉的可选项)
        }
        // 入口既可能用 helix.load(,也可能用 init.js 里的 safe_load( 包装
        // (safe_load = 失败只报错并继续,不让一个插件拖垮整个 init.js)
        let Some(rest) = t
            .strip_prefix("helix.load(\"")
            .or_else(|| t.strip_prefix("safe_load(\""))
        else {
            continue;
        };
        let Some(rel) = rest.split('"').next() else {
            continue;
        };
        // **按新布局约定解析**(与加载器的 `state::entry_keys` 同一规则):
        // 裸名 → `<name>/plugin.js`;带 `.js` 或含 `/` → 文件路径(后门)。
        // 这条曾经按"目录直接拼文件名"解析,于是在 init.js 改用裸名点名后**立刻挂了**
        // —— 护栏测试的价值就在这里:它逼着解析规则与加载器保持一致。
        let target = if rel.ends_with(".js") || rel.contains('/') {
            dir.join(rel)
        } else {
            dir.join(rel).join("plugin.js")
        };
        assert!(
            target.is_file(),
            "plugins/init.js 引用了不存在的{}:{}(移动/删除插件时漏改 init.js?)",
            if rel.ends_with(".js") || rel.contains('/') {
                "文件"
            } else {
                "插件入口"
            },
            target.display()
        );
        checked += 1;
    }
    // 防空过:解析逻辑若失效(比如 heli.load 写法变了),checked 会是 0,测试就失去意义
    assert!(
        checked >= 3,
        "只检查到 {checked} 个引用 —— 解析逻辑可能失效,这个测试已失去意义"
    );
}

/// **布局约定的端到端验收**:`helix.load("<name>")` 真的加载 `<name>/plugin.js`。
///
/// 为什么放在集成测试而不是 helix-js 单测:它必须设置**进程级**插件根
/// (`set_plugin_roots`,OnceLock 不可重置)。放在共享的单测进程里会污染其他测试
/// —— 实测连带弄挂 5 个无关测试。集成测试各自独立进程,全局互不干扰。
#[test]
fn bare_plugin_name_loads_plugin_entry_file() {
    // 两个临时根,一次 `set_plugin_roots` 覆盖本测试的全部子场景
    // (进程级 OnceLock 只能设一次 → 多场景必须共用一个根集合)
    let bundled = tempfile::tempdir().unwrap();
    let user = tempfile::tempdir().unwrap();
    let mk = |d: &std::path::Path, rel: &str, body: &str| {
        let p = d.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
    };

    // ── 1. 裸名 → <name>/plugin.js(约定 §3.3)──────────────────────────
    mk(
        user.path(),
        "myplug/plugin.js",
        r#"helix.plugin("myplug", { deps: [] });
           helix.register_command("myplug-cmd", () => helix.echo("from-plugin-entry"));
           helix.export({ ok: true });"#,
    );
    let host = helix_js::host::JsHost::new();
    let st = host.state();
    helix_js::set_plugin_roots(
        st,
        vec![bundled.path().to_path_buf(), user.path().to_path_buf()],
    );
    let load = |src: &str| helix_js::load_script_named(st, "<plugin-entry-test>", src);
    load(r#"helix.load("myplug");"#).expect("裸名应解析到 myplug/plugin.js");

    // 反证:不存在的名字必须报错(否则上面的成功可能只是"什么都没做")
    assert!(
        load(r#"helix.load("no-such-plugin");"#).is_err(),
        "不存在的插件名应报错"
    );

    // ── 2. 旧式 `<name>.js` 仍可加载(向后兼容)─────────────────────────
    mk(user.path(), "legacy.js", r#"helix.echo("legacy-ok");"#);
    load(r#"helix.load("legacy");"#).expect("旧式 <name>.js 必须仍可加载");

    // ── 3. §4-3:deps 可写**插件名**───────────────────────────────────
    // 注意:这里不断言「依赖先于主脚本执行」—— 现场核对代码是
    //   eval_wrapped(脚本) -> take(deps) -> 再递归加载依赖(commands.rs),
    // 与那句旧注释「加载目标前先递归加载依赖」**矛盾**。顺序语义未定之前,
    // 不该把断言建在它上面。本场景只钉 §4-3 真正的主张:**依赖名能被解析并加载**。
    mk(
        user.path(),
        "mydep/plugin.js",
        r#"helix.plugin("mydep", { deps: [] }); helix.export({ ok: true });"#,
    );
    mk(
        user.path(),
        "myplug2/plugin.js",
        r#"helix.plugin("myplug2", { deps: ["mydep"] }); helix.export({ main: true });"#,
    );
    load(
        r#"
        helix.load("myplug2");
        // 依赖若真的被拉过,这里按名再加载会命中缓存并返回它的 export
        const d = helix.load("mydep");
        if (!d || d.ok !== true) {
            throw new Error("deps by name not resolved: " + JSON.stringify(d));
        }
        "#,
    )
    .expect("deps 用插件名应能解析并加载(其 export 可被后续加载读到)");

    // ── 4. §4-2 目录级覆盖:入口来自**内置层**,而用户层有同名 sibling ──
    // 没有 §4-2 时:入口取内置(用户没有 plugin.js),helper 却按"后加的根优先"
    // 取到**用户层** → 造出"内置的 main + 用户的 helper"这种混合体。
    // 有 §4-2(prefer 提供根)时:helper 与入口同层 → 恒为内置。
    mk(
        bundled.path(),
        "plug/plugin.js",
        r#"helix.plugin("plug", { deps: [] });
           helix.load("plug/helper.js");
           if (globalThis.__from !== "bundled") {
               throw new Error("混合体:helper 来自 " + globalThis.__from);
           }"#,
    );
    mk(
        bundled.path(),
        "plug/helper.js",
        r#"globalThis.__from = "bundled";"#,
    );
    mk(
        user.path(),
        "plug/helper.js",
        r#"globalThis.__from = "user";"#,
    );
    // §4-2(prerefer 父插件的根):入口取内置(用户层没有 plugin.js),helper 也必须是内置的 ——
    // 不能因为"后加的根优先"而取到用户层那份(那会造出"内置 main + 用户 helper"的混合体)。
    //
    // 这条断言曾经**故意**写成 expect_err(钉住未修好的行为),修好后如期翻转为 expect。
    // 修的关键不是"脚本体延迟执行"(那是误判:`eval_wrapped` 是立即执行的 IIFE),
    // 而是 **prefer 的对象取错了**:原先拿"正在加载的文件自己的根"去 prefer,
    // 只会查回同一个文件 —— 必须取**父插件的根**。
    load(r#"helix.load("plug");"#).expect("§4-2:插件自身的文件必须与入口同层(否则会抛'混合体')");

    // ── 5. 静态 manifest 的 `main` 决定入口(默认 plugin.js 只是缺省值)─────
    mk(
        user.path(),
        "manifestplug/plugin.json",
        r#"{"name":"manifestplug","schema_version":3,"main":"src/main.js","runtime":"inprocess"}"#,
    );
    mk(
        user.path(),
        "manifestplug/src/main.js",
        r#"helix.export({ from: "main" });"#,
    );
    // 诱饵:若解析器忽略 main,会加载它并返回 from=default
    mk(
        user.path(),
        "manifestplug/plugin.js",
        r#"helix.export({ from: "default" });"#,
    );
    load(
        r#"
        const m = helix.load("manifestplug");
        if (!m || m.from !== "main") {
            throw new Error("plugin.json main 未生效: " + JSON.stringify(m));
        }
        "#,
    )
    .expect("plugin.json 的 main 应决定入口,而不是回退 plugin.js");

    // ── 6. Phase 1：onCommand: 懒加载 ─────────────────────────────────
    mk(
        user.path(),
        "lazyplug/plugin.json",
        r#"{"name":"lazyplug","schema_version":3,"runtime":"inprocess","activationEvents":["onCommand:lazy-cmd"],
            "contributes":{"commands":["lazy-cmd"]}}"#,
    );
    mk(
        user.path(),
        "lazyplug/plugin.js",
        r#"helix.plugin("lazyplug", {});
           helix.echo("lazy-evaluated");
           helix.register_command("lazy-cmd", () => helix.echo("lazy-ran"));"#,
    );
    load(r#"helix.load("lazyplug");"#).expect("lazy 插件应只注册命令桩");
    assert!(
        !helix_js::loaded_scripts_in(st)
            .iter()
            .any(|n| n == "lazyplug/plugin.js"),
        "启动期不应 eval lazy 插件"
    );
    assert!(
        !helix_js::take_messages_in(st)
            .iter()
            .any(|m| m == "lazy-evaluated"),
        "lazy 插件顶层代码不应在注册时执行"
    );
    // 首次执行命令 → 加载 → 真实命令
    load(r#"helix.run_command("lazy-cmd");"#).expect("命令桩应能激活插件并转执行");
    let msgs = helix_js::take_messages_in(st);
    assert!(
        msgs.iter().any(|m| m == "lazy-evaluated") && msgs.iter().any(|m| m == "lazy-ran"),
        "首次执行应先加载再运行,实得 {msgs:?}"
    );
    assert!(
        helix_js::loaded_scripts_in(st)
            .iter()
            .any(|n| n == "lazyplug/plugin.js"),
        "首次执行后应真正加载"
    );
}

/// 内置插件对齐同一 manifest/协议描述：全部带 plugin.json、显式 runtime=inprocess，
/// 并能通过内置根加载（不触发第三方默认的隔离 process 路径）。
#[tokio::test(flavor = "multi_thread")]
async fn builtin_manifests_align_and_load_inprocess() -> anyhow::Result<()> {
    let user = tempfile::tempdir()?;
    set_plugin_roots_current(vec![repo_plugins_dir(), user.path().to_path_buf()]);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("manifests.txt");
    std::fs::write(&file, "x\n")?;
    let probe = dir.path().join("probe-builtin-manifests.js");
    std::fs::write(
        &probe,
        r#"helix.register_command("probe-builtin-manifests", () => {
  const widgets = helix.load("widgets");
  const expected = [
    "arsenal", "commandline", "dashboard", "filetree", "picker",
    "plugin-manager", "statusline", "tutor", "which-key", "widgets",
  ];
  const manifests = helix.plugin.manifests()
    .filter((m) => expected.includes(m.name))
    .map((m) => ({
      name: m.name,
      has_manifest: m.has_manifest,
      entry: m.entry,
      effective_runtime: m.effective_runtime,
      error: m.error,
      lazy: m.lazy,
      version: m.version,
    }));
  helix.echo(JSON.stringify({
    widgets_loaded: !!(widgets && typeof widgets.list === "function"),
    manifests,
  }));
});"#,
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", probe.display())),
                None,
            ),
            (
                Some(":probe-builtin-manifests<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    let probe: serde_json::Value = serde_json::from_str(status.as_ref())
                        .unwrap_or_else(|e| panic!("probe not JSON ({e}): {status}"));
                    assert_eq!(
                        probe["widgets_loaded"], true,
                        "widgets must load through its inprocess builtin manifest: {probe}"
                    );
                    let manifests = probe["manifests"].as_array().unwrap();
                    assert_eq!(manifests.len(), 10, "all builtin manifests listed: {probe}");
                    for entry in manifests {
                        let name = entry["name"].as_str().unwrap();
                        assert_eq!(entry["has_manifest"], true, "{name}: {entry}");
                        assert_eq!(entry["effective_runtime"], "inprocess", "{name}: {entry}");
                        assert!(entry["error"].is_null(), "{name}: {entry}");
                        assert_eq!(entry["entry"], format!("{name}/plugin.js"), "{name}");
                        let lazy = matches!(name, "arsenal" | "plugin-manager" | "tutor");
                        assert_eq!(entry["lazy"], lazy, "{name}: {entry}");
                    }
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// 内置命令驱动插件（`arsenal` / `plugin-manager`）按 manifest `onCommand:` 懒加载：
/// 激活前只是命令桩（顶层不执行、命令与文档仍可见），首次使用才真正加载并执行。
#[tokio::test(flavor = "multi_thread")]
async fn builtin_lazy_manifests_activate_on_first_command() -> anyhow::Result<()> {
    let user = tempfile::tempdir()?;
    set_plugin_roots_current(vec![repo_plugins_dir(), user.path().to_path_buf()]);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("lazy.txt");
    std::fs::write(&file, "x\n")?;
    let probe = dir.path().join("probe-lazy.js");
    std::fs::write(
        &probe,
        r#"
helix.load("plugin-manager");
helix.load("arsenal");
helix.register_command("lazy-status", () => {
  const names = ["plugin-manager", "arsenal"];
  const manifests = helix.plugin.manifests()
    .filter((m) => names.includes(m.name))
    .map((m) => ({ name: m.name, lazy: m.lazy, loaded: m.loaded }));
  const cmds = helix.command.list()
    .filter((c) => c.name === "plugin" || c.name === "arsenal")
    .map((c) => ({ name: c.name, owner: c.owner, doc: c.doc }));
  helix.echo(JSON.stringify({ manifests, cmds }));
});
"#,
    )?;

    let parse_probe = |app: &helix_term::application::Application| -> serde_json::Value {
        let status = status_text(app);
        serde_json::from_str(&status).unwrap_or_else(|e| panic!("probe not JSON ({e}): {status}"))
    };
    let entry = |probe: &serde_json::Value, name: &str| -> serde_json::Value {
        probe["manifests"]
            .as_array()
            .and_then(|list| list.iter().find(|m| m["name"] == name))
            .cloned()
            .unwrap_or_else(|| panic!("missing manifest {name}: {probe}"))
    };

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", probe.display())),
                None,
            ),
            (
                Some(":lazy-status<ret>"),
                Some(&|app| {
                    let probe = parse_probe(app);
                    for name in ["plugin-manager", "arsenal"] {
                        let m = entry(&probe, name);
                        assert_eq!(m["lazy"], true, "未触发前应保持 lazy: {probe}");
                        assert_eq!(m["loaded"], false, "未触发前不应加载: {probe}");
                    }
                    let cmds = probe["cmds"].as_array().expect("cmds array");
                    let plugin_cmd = cmds
                        .iter()
                        .find(|c| c["name"] == "plugin")
                        .expect(":plugin command visible before activation");
                    assert!(
                        plugin_cmd["doc"]
                            .as_str()
                            .is_some_and(|doc| doc.contains("插件管理")),
                        "命令文档来自 manifest: {probe}"
                    );
                    assert!(
                        cmds.iter().any(|c| c["name"] == "arsenal"),
                        "arsenal 命令也应可见: {probe}"
                    );
                }),
            ),
            (
                Some(":plugin list<ret>"),
                Some(&|app| {
                    let status = status_text(app);
                    assert!(
                        status.contains("installed(") && status.contains("manifests("),
                        "首次使用时懒加载并执行 plugin-manager: {status:?}"
                    );
                }),
            ),
            (
                Some(":lazy-status<ret>"),
                Some(&|app| {
                    let probe = parse_probe(app);
                    let pm = entry(&probe, "plugin-manager");
                    assert_eq!(pm["lazy"], false, "激活后不再 lazy: {probe}");
                    assert_eq!(pm["loaded"], true, "激活后应记为 loaded: {probe}");
                    let arsenal = entry(&probe, "arsenal");
                    assert_eq!(arsenal["lazy"], true, "未用过的插件仍 lazy: {probe}");
                    assert_eq!(arsenal["loaded"], false, "未用过的插件未加载: {probe}");
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn process_manifest_command_is_dispatched_to_isolated_runtime() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let manifest = dir.path().join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"isolated-demo","schema_version":3,"main":"main.js",
            "contributes":{"keymaps":[{"mode":"normal","key":"space z","command":"iso-cmd"}]}}"#,
    )?;
    std::fs::write(
        dir.path().join("main.js"),
        r#"helix.register_command("iso-cmd", () => helix.echo("iso-ok"));"#,
    )?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x\n")?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", manifest.display())),
                Some(&|app| {
                    assert_eq!(
                        app.protocol_plugin_count(),
                        1,
                        "omitted-runtime third-party manifest must start isolated runtime"
                    );
                }),
            ),
            (
                Some(":iso-cmd<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "iso-ok");
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn proxy_popup_renders_and_routes_keys_to_isolated_runtime() -> anyhow::Result<()> {
    use helix_protocol::{diff_frame, UiNode, UiNodeKind};
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x\n")?;
    let opener = dir.path().join("opener.js");
    std::fs::write(
        &opener,
        r#"
        helix.register_command("open-compat-popup", () => {
            const id = helix.open_popup({
                width: 30,
                height: 5,
                render: () => helix.el("text", "compat-render"),
                onKey: () => "handled",
            });
            helix.echo("POPUP_ID:" + id);
        });
        "#,
    )?;
    let proc_dir = dir.path().join("proxy-demo");
    std::fs::create_dir_all(&proc_dir)?;
    let manifest = proc_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"proxy-input-demo","schema_version":3,"main":"main.js"}"#,
    )?;
    std::fs::write(
        proc_dir.join("main.js"),
        r#"
        helix.register_command("noop", () => {});
        helix.on("component-event", (kind) => {
            const e = JSON.parse(kind);
            helix.echo("proxy:" + e.key + ":" + (e.target || "surface"));
            if (e.key === "x") return "close";
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", opener.display())).await?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    assert_eq!(app.protocol_plugin_count(), 1);
    pump(&mut app, ":open-compat-popup<ret>").await?;
    let status = status_text(&app);
    let popup_id: u64 = status
        .split_whitespace()
        .find_map(|token| token.strip_prefix("POPUP_ID:"))
        .ok_or_else(|| anyhow::anyhow!("popup id missing from status: {status:?}"))?
        .parse()?;
    assert!(app.claim_protocol_surface("proxy-input-demo", popup_id));

    let tree = UiNode::new("root", UiNodeKind::Col { gap: 0 }).with_children(vec![
        UiNode::new(
            "title",
            UiNodeKind::Text {
                text: "patched-proxy".into(),
                style: None,
            },
        ),
        UiNode::new(
            "inp",
            UiNodeKind::Input {
                value: "v".into(),
                cursor: 1,
                focused: false,
            },
        ),
    ]);
    assert!(app
        .apply_protocol_ui_patch_batch(diff_frame(popup_id, 1, None, Some(&tree)))
        .map_err(anyhow::Error::msg)?);

    pump(&mut app, "<ret>").await?;
    let status = status_text(&app);
    assert!(status.contains("proxy:Enter:inp"), "status: {status:?}");

    let rendered: String = app
        .compositor
        .with_layer::<helix_term::ui::Popup<helix_term::ui::PluginPopup>, _>(|popup| {
            popup
                .contents()
                .lines()
                .iter()
                .flat_map(|line| line.spans.iter().map(|span| span.text.as_str()))
                .collect()
        })
        .expect("popup layer");
    assert!(
        rendered.contains("patched-proxy") && !rendered.contains("compat-render"),
        "proxy popup must render patched tree without JS: {rendered:?}"
    );

    pump(&mut app, "x").await?;
    assert!(
        app.compositor
            .with_layer::<helix_term::ui::Popup<helix_term::ui::PluginPopup>, _>(|_| ())
            .is_none(),
        "worker outcome 'close' must close the proxy popup"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn isolated_popup_opens_renders_and_routes_keys() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("iso-ui.txt");
    std::fs::write(&file, "x\n")?;
    let proc_dir = dir.path().join("iso-ui");
    std::fs::create_dir_all(&proc_dir)?;
    let manifest = proc_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"iso-ui-demo","schema_version":3,"main":"main.js"}"#,
    )?;
    std::fs::write(
        proc_dir.join("main.js"),
        r#"
        helix.register_command("iso-popup", () => {
            helix.open_popup({
                width: 30,
                height: 5,
                render: () => helix.el("col", [
                    helix.el("text", "ISO-POPUP-TREE"),
                ]),
                onKey: (key) => {
                    helix.echo("ISO-KEY:" + key.name);
                    return key.name === "x" ? "close" : "handled";
                },
            });
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    assert_eq!(app.protocol_plugin_count(), 1);
    pump(&mut app, ":iso-popup<ret>").await?;
    // Give the deferred popup push + patch retry one idle frame.
    pump(&mut app, "").await?;
    let rendered: String = app
        .compositor
        .with_layer::<helix_term::ui::Popup<helix_term::ui::PluginPopup>, _>(|popup| {
            popup
                .contents()
                .lines()
                .iter()
                .flat_map(|line| line.spans.iter().map(|span| span.text.as_str()))
                .collect()
        })
        .ok_or_else(|| anyhow::anyhow!("isolated popup did not open"))?;
    assert!(
        rendered.contains("ISO-POPUP-TREE"),
        "isolated popup did not render worker tree: {rendered:?}"
    );

    pump(&mut app, "x").await?;
    let status = status_text(&app);
    assert!(status.contains("ISO-KEY:x"), "status: {status:?}");
    assert!(
        app.compositor
            .with_layer::<helix_term::ui::Popup<helix_term::ui::PluginPopup>, _>(|_| ())
            .is_none(),
        "popup onKey 'close' must close the isolated popup"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn isolated_panel_opens_and_renders() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("iso-panel.txt");
    std::fs::write(&file, "x\n")?;
    let proc_dir = dir.path().join("iso-panel");
    std::fs::create_dir_all(&proc_dir)?;
    let manifest = proc_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"iso-panel-demo","schema_version":3,"main":"main.js"}"#,
    )?;
    std::fs::write(
        proc_dir.join("main.js"),
        r#"
        helix.register_command("iso-panel", () => {
            helix.open_panel({
                side: "right",
                size: 24,
                render: () => helix.el("text", "ISO-PANEL-TREE"),
                onKey: (key) => {
                    helix.echo("ISO-PANEL-KEY:" + key.name);
                    return key.name === "z" ? "handled" : "ignore";
                },
            });
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    pump(&mut app, ":iso-panel<ret>").await?;
    pump(&mut app, "").await?;
    let rendered = {
        let panel = app
            .compositor
            .find::<helix_term::ui::PluginPanel>()
            .ok_or_else(|| anyhow::anyhow!("isolated panel did not open"))?;
        let rendered: String = panel
            .lines()
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.text.as_str()))
            .collect();
        assert!(
            rendered.contains("ISO-PANEL-TREE"),
            "isolated panel did not render worker tree: {rendered:?}"
        );
        rendered
    };
    assert!(rendered.contains("ISO-PANEL-TREE"));

    pump(&mut app, "z").await?;
    let status = status_text(&app);
    assert!(
        status.contains("ISO-PANEL-KEY:z"),
        "non-focused panel onKey should handle key: {status:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn isolated_popup_input_node_edits() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("iso-input.txt");
    std::fs::write(&file, "x\n")?;
    let proc_dir = dir.path().join("iso-input");
    std::fs::create_dir_all(&proc_dir)?;
    let manifest = proc_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"iso-input-demo","schema_version":3,"main":"main.js"}"#,
    )?;
    std::fs::write(
        proc_dir.join("main.js"),
        r#"
        helix.register_command("iso-input-popup", () => {
            helix.open_popup({
                width: 24,
                height: 4,
                render: () => helix.el("input", {
                    id: "inp",
                    value: "",
                    onChange: (v) => helix.echo("ISO-CHANGE:" + v),
                }),
                onKey: () => "handled",
            });
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    pump(&mut app, ":iso-input-popup<ret>").await?;
    pump(&mut app, "").await?;
    pump(&mut app, "a").await?;
    let status = status_text(&app);
    assert!(
        status.contains("ISO-CHANGE:a"),
        "input node key should edit and fire onChange: {status:?}"
    );
    pump(&mut app, "").await?;
    let rendered: String = app
        .compositor
        .with_layer::<helix_term::ui::Popup<helix_term::ui::PluginPopup>, _>(|popup| {
            popup
                .contents()
                .lines()
                .iter()
                .flat_map(|line| line.spans.iter().map(|span| span.text.as_str()))
                .collect()
        })
        .ok_or_else(|| anyhow::anyhow!("input popup closed unexpectedly"))?;
    assert!(
        rendered.contains('a'),
        "updated input state should be re-rendered in tree: {rendered:?} (status {status:?})"
    );
    Ok(())
}

/// 显式 Session 所有权：反复创建/丢弃 `Application` 不崩溃（宿主引擎按设计永不析构，
/// 由 `HostState↔engine` 的 `Rc` 环泄漏保留），新会话仍能正常加载并执行插件。
#[tokio::test(flavor = "multi_thread")]
async fn application_drop_and_recreate_is_safe() -> anyhow::Result<()> {
    for _ in 0..3 {
        let app = AppBuilder::new().build()?;
        drop(app);
    }

    // 新会话的引擎仍可用:端到端加载一个新插件并跑它的命令
    let dir = tempfile::tempdir()?;
    let plugin = dir.path().join("parked.js");
    std::fs::write(
        &plugin,
        r#"helix.register_command("parked-cmd", () => { helix.echo("parked-ok"); });"#,
    )?;
    test_key_sequences(
        &mut AppBuilder::new().build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin.display())),
                None,
            ),
            (
                Some(":parked-cmd<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "parked-ok");
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}
