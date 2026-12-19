use std::io::{BufRead, Write};

use helix_plugin_host::PluginWorker;
use helix_protocol::{decode_frame, encode_frame, HostRequest};

fn main() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut worker = PluginWorker::new();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let request: HostRequest = match decode_frame(line.as_bytes()) {
            Ok(request) => request,
            Err(error) => {
                eprintln!("helix-plugin-host: {error}");
                continue;
            }
        };
        let (response, shutdown) = worker.handle(request);
        match encode_frame(&response) {
            Ok(bytes) => {
                if out.write_all(&bytes).is_err() || out.write_all(b"\n").is_err() {
                    break;
                }
                let _ = out.flush();
            }
            Err(error) => eprintln!("helix-plugin-host: {error}"),
        }
        if shutdown {
            break;
        }
    }
}
