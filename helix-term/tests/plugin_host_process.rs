#![cfg(feature = "integration")]

use std::time::Duration;

use helix_plugin_host::IsolatedPluginHost;
use helix_protocol::{ErrorCode, PluginDescriptor, RuntimeKind};
use serde_json::json;

#[test]
fn hx_re_executes_as_isolated_plugin_host_and_reaps_on_timeout() {
    let hx = env!("CARGO_BIN_EXE_hx");
    std::env::set_var("HELIX_PLUGIN_HOST_BIN", hx);
    let mut host = IsolatedPluginHost::spawn("hx-plugin-host");
    let pid = host
        .pid()
        .expect("HELIX_PLUGIN_HOST_BIN must select the subprocess transport");
    let descriptor = PluginDescriptor {
        name: "hx-plugin-host".into(),
        version: Some("0.1".into()),
        main: None,
        runtime: Some(RuntimeKind::Process),
        permissions: Default::default(),
    };
    let resp = host.init(
        descriptor,
        json!({
            "script": r#"helix.register_command("spin", () => { while (true) {} });"#
        }),
        Duration::from_secs(5),
    );
    assert!(resp.error.is_none(), "{resp:?}");

    let resp = host.command("spin", Vec::new(), json!({}), Duration::from_millis(150));
    assert_eq!(resp.error.expect("timeout").code, ErrorCode::Timeout);
    assert!(!host.is_alive());
    assert!(host.pid().is_none());
    #[cfg(target_os = "linux")]
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists(),
        "hung hx worker {pid} was not killed and reaped"
    );
    std::env::remove_var("HELIX_PLUGIN_HOST_BIN");
}
