use std::collections::BTreeMap;

use helix_servers::download::{sha256_hex, UreqHttp};
use helix_servers::executor::apply;
use helix_servers::manifest::{parse_project_manifest, Manifest};
use helix_servers::paths::{collect_env, load_state};
use helix_servers::plan::{plan_remove, plan_sync, ApplyOptions};
use helix_servers::project::{trust_store_path, TrustDecision, TrustStore};
use helix_servers::provider::SystemProcess;
use helix_servers::resolve::{resolve, Availability};
use helix_servers::version::Platform;

fn tar_gz(entry: &str, content: &[u8]) -> Vec<u8> {
    use flate2::write::GzEncoder;
    use flate2::Compression;
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(content.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    builder.append_data(&mut header, entry, content).unwrap();
    let tar = builder.into_inner().unwrap();
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    std::io::Write::write_all(&mut enc, &tar).unwrap();
    enc.finish().unwrap()
}

#[test]
fn untrusted_project_blocks_then_trust_plan_apply_resolve_remove() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let managed = root.join("managed");
    let project = root.join("project");
    std::fs::create_dir_all(project.join(".helix")).unwrap();
    let manifest_text = "server = [\"demo\"]\n[version]\ndemo = \"1.0.0\"\n";
    std::fs::write(project.join(".helix/servers.toml"), manifest_text).unwrap();

    let rel = root.join("rel/1.0.0");
    std::fs::create_dir_all(&rel).unwrap();
    let archive = rel.join("demo.tar.gz");
    std::fs::write(&archive, tar_gz("rel/demo", b"#!/bin/sh\necho v1\n")).unwrap();
    let sha = sha256_hex(&archive).unwrap();

    let recipes_text = format!(
        "[server-manager.registry.demo]\nurl = \"file://{}/rel/{{version}}/demo.tar.gz\"\nversion = \"1.0.0\"\nsha256 = \"{sha}\"\nstrip = 1\nbin = \"demo\"\nbin-name = \"demo\"\nlanguages = [\"rust\"]\n",
        root.display()
    );
    let manifest = Manifest::load(&recipes_text, None, None).unwrap();
    let desired = parse_project_manifest(manifest_text, &manifest).unwrap();
    assert_eq!(desired.servers.get("demo"), Some(&Some("1.0.0".into())));

    // 1. 未信任：只得到 Untrusted，不生成/执行任何计划。
    let store_path = trust_store_path(&root.join("data"));
    let mut store = TrustStore::load(&store_path).unwrap();
    assert_eq!(
        store.decide(&project, manifest_text),
        TrustDecision::Untrusted
    );
    assert!(!managed.exists());

    // 2. 信任后同样清单变 Trusted。
    store.trust(&project, manifest_text);
    store.save(&store_path).unwrap();
    let store = TrustStore::load(&store_path).unwrap();
    assert_eq!(
        store.decide(&project, manifest_text),
        TrustDecision::Trusted
    );

    // 3. plan_sync → apply → 磁盘结果与计划一致。
    let state = load_state(manifest, &managed);
    let mut env = collect_env(&managed, None, Platform::current());
    let wanted: BTreeMap<String, Option<String>> = desired.servers.clone();
    let opts = ApplyOptions::default();
    let plans = plan_sync(&state, &env, &wanted, &opts).unwrap();
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].name, "demo");
    let applied = apply(
        &plans[0],
        &opts,
        &managed,
        &UreqHttp::new(None),
        &SystemProcess,
        &mut |_, _| {},
    )
    .unwrap();
    assert!(applied.message.contains("installed"));
    assert!(managed.join("demo/demo").is_file());
    assert!(managed.join(".meta/demo.json").is_file());

    // 4. 重新采集环境并 resolve：受管 + 语言挂接 + 版本探测路径。
    env = collect_env(&managed, None, Platform::current());
    let snapshot = load_state(Manifest::load(&recipes_text, None, None).unwrap(), &managed);
    let effective = resolve(&snapshot, &env);
    assert!(matches!(
        effective.tool("demo").unwrap().availability,
        Availability::Managed { .. }
    ));
    assert!(effective
        .languages
        .get("rust")
        .map(|l| l.lsp.iter().any(|a| a.name == "demo"))
        .unwrap_or(false));

    // 5. remove 只删归属文件与链接。
    let plan = plan_remove(&snapshot, &env, "demo").unwrap();
    apply(
        &plan,
        &opts,
        &managed,
        &UreqHttp::new(None),
        &SystemProcess,
        &mut |_, _| {},
    )
    .unwrap();
    assert!(!managed.join("demo/demo").exists());
    assert!(!managed.join("bin/demo").exists());
    assert!(!managed.join(".meta/demo.json").exists());
}
