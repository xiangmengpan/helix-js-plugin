//! `cargo xtask mason-registry --input <registry.json|zip> --out <recipes.toml>`
//! 离线把 Mason registry 转成 server-manager 配方文件；网络抓取与导入由用户自行完成。

use crate::DynError;

pub fn run(args: Vec<String>) -> Result<(), DynError> {
    let mut input: Option<String> = None;
    let mut out: Option<String> = None;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--input" => input = Some(it.next().ok_or("--input 需要路径")?),
            "--out" => out = Some(it.next().ok_or("--out 需要路径")?),
            other => {
                return Err(format!("未知参数 `{other}`；用法: mason-registry --input <registry.json|zip> --out <recipes.toml>").into())
            }
        }
    }
    let input = input.ok_or("缺少 --input <registry.json|zip>")?;
    let out = out.ok_or("缺少 --out <recipes.toml>")?;
    let raw = std::fs::read(&input)?;
    let conversion = helix_servers::mason::convert(&raw, &input)?;
    if let Some(parent) = std::path::Path::new(&out).parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&out, &conversion.toml)?;
    println!(
        "mason-registry: {} -> {} ({})",
        input,
        out,
        conversion.report.summary()
    );
    Ok(())
}
