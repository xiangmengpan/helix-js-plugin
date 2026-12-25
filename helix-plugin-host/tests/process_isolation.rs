use std::path::Path;
use std::time::{Duration, Instant};

use helix_plugin_host::IsolatedPluginHost;
use helix_protocol::{ActivationReason, ErrorCode, HostCall, PluginDescriptor, RuntimeKind};
use serde_json::json;

fn descriptor() -> PluginDescriptor {
    PluginDescriptor {
        name: "process-isolation-test".into(),
        version: Some("0.1".into()),
        main: None,
        runtime: Some(RuntimeKind::Process),
        permissions: Default::default(),
    }
}

fn spawn_host() -> (IsolatedPluginHost, u32) {
    let host = IsolatedPluginHost::spawn_process_with_binary(
        "process-isolation-test",
        env!("CARGO_BIN_EXE_helix-plugin-host"),
    )
    .expect("spawn helix-plugin-host subprocess");
    let pid = host.pid().expect("real worker subprocess must have a pid");
    (host, pid)
}

fn proc_exists(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[test]
fn subprocess_roundtrip_and_deactivate_reaps_child() {
    let (mut host, pid) = spawn_host();
    assert!(host.is_alive());
    assert!(proc_exists(pid));

    let resp = host.init(
        descriptor(),
        json!({
            "script": r#"helix.register_command("ping", () => helix.echo("pong"));"#
        }),
        Duration::from_secs(5),
    );
    assert!(resp.error.is_none(), "{resp:?}");
    let resp = host.activate(ActivationReason::Startup, Duration::from_secs(5));
    assert!(resp.error.is_none(), "{resp:?}");
    let resp = host.command("ping", Vec::new(), json!({}), Duration::from_secs(5));
    assert!(resp.error.is_none(), "{resp:?}");
    assert_eq!(resp.result.expect("result")["messages"], json!(["pong"]));

    let resp = host.deactivate(Duration::from_secs(5));
    assert!(resp.error.is_none(), "{resp:?}");
    assert!(!host.is_alive());
    assert!(host.pid().is_none());
    #[cfg(target_os = "linux")]
    assert!(!proc_exists(pid), "worker {pid} was not killed and reaped");
}

#[test]
fn hung_worker_times_out_and_is_killed_and_reaped() {
    let (mut host, pid) = spawn_host();
    let resp = host.init(
        descriptor(),
        json!({
            "script": r#"helix.register_command("spin", () => { while (true) {} });"#
        }),
        Duration::from_secs(5),
    );
    assert!(resp.error.is_none(), "{resp:?}");

    let started = Instant::now();
    let resp = host.command("spin", Vec::new(), json!({}), Duration::from_millis(150));
    assert_eq!(resp.error.expect("timeout").code, ErrorCode::Timeout);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "timeout path blocked for {:?}",
        started.elapsed()
    );
    assert!(!host.is_alive());
    assert!(host.pid().is_none());
    #[cfg(target_os = "linux")]
    assert!(
        !proc_exists(pid),
        "hung worker {pid} was not killed and reaped"
    );

    let after = host.command("ping", Vec::new(), json!({}), Duration::from_secs(1));
    assert_eq!(after.error.expect("dead host").code, ErrorCode::NotRunning);
}

#[test]
fn async_request_response_is_polled_from_subprocess() {
    let (mut host, _pid) = spawn_host();
    let resp = host.init(
        descriptor(),
        json!({
            "script": r#"helix.register_command("noop", () => {});"#
        }),
        Duration::from_secs(5),
    );
    assert!(resp.error.is_none(), "{resp:?}");
    let id = host
        .request_async(HostCall::Command {
            name: "noop".into(),
            args: Vec::new(),
            context: json!({}),
        })
        .expect("async send");

    let deadline = Instant::now() + Duration::from_secs(5);
    let response = loop {
        if let Some(response) = host
            .poll_responses()
            .into_iter()
            .find(|response| response.id == id)
        {
            break response;
        }
        assert!(
            Instant::now() < deadline,
            "async response did not arrive before deadline"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(response.error.is_none(), "{response:?}");
    assert_eq!(response.result.expect("result")["handled"], true);
    let resp = host.deactivate(Duration::from_secs(5));
    assert!(resp.error.is_none(), "{resp:?}");
}
