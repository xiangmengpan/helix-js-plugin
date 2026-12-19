//! `cargo xtask protocol-schema`: generate the plugin protocol JSON Schema and
//! TypeScript declarations from `helix-protocol` (schemars).

use std::fs;

use crate::DynError;

pub fn run(args: Vec<String>) -> Result<(), DynError> {
    let check = args.iter().any(|arg| arg == "--check");
    let schema_path = crate::path::protocol_schema_file();
    let ts_path = crate::path::protocol_types_file();
    let ts_mirror_path = crate::path::protocol_types_mirror_file();
    let schema = serde_json::to_string_pretty(&helix_protocol::schema_document())? + "\n";
    let ts = helix_protocol::typescript_declarations();

    if check {
        for (path, expected) in [
            (&schema_path, &schema),
            (&ts_path, &ts),
            (&ts_mirror_path, &ts),
        ] {
            let existing = fs::read_to_string(path).unwrap_or_default();
            if &existing != expected {
                return Err(format!(
                    "{} 已过期；运行 `cargo xtask protocol-schema` 重新生成",
                    path.display()
                )
                .into());
            }
            println!("up-to-date: {}", path.display());
        }
        return Ok(());
    }
    if let Some(parent) = schema_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&schema_path, schema)?;
    println!("wrote {}", schema_path.display());
    for path in [&ts_path, &ts_mirror_path] {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, &ts)?;
        println!("wrote {}", path.display());
    }
    Ok(())
}
