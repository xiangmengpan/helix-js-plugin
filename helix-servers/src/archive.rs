//! 归档解包（zip/tar/gzip/xz/zstd/裸二进制），带 strip 前缀处理。

use std::path::Path;

use anyhow::{anyhow, Context as _, Result};

/// 安装用载荷落盘：zip/tar 走目录解压；单文件 gzip 解码为 `bin_rel`。
pub fn install_payload(archive: &Path, out_dir: &Path, strip: usize, bin_rel: &str) -> Result<()> {
    let raw = std::fs::read(archive)?;
    extract_bytes(&raw, out_dir, strip, Some(bin_rel))
}

pub fn extract_bytes(
    raw: &[u8],
    out_dir: &Path,
    strip: usize,
    single_name: Option<&str>,
) -> Result<()> {
    use std::io::Read as _;
    std::fs::create_dir_all(out_dir)?;
    if raw.starts_with(&[0x1f, 0x8b]) {
        let mut dec = Vec::new();
        flate2::read::GzDecoder::new(std::io::Cursor::new(raw))
            .read_to_end(&mut dec)
            .with_context(|| "gzip 解压失败")?;
        if is_tar_bytes(&dec) {
            extract_tar_bytes(&dec, out_dir, strip)
        } else {
            let Some(name) = single_name else {
                return Err(anyhow!("gzip 内容不是 tar，且未给单文件目标名"));
            };
            write_single(&dec, out_dir, name)
        }
    } else if raw.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0x00]) {
        let mut dec = Vec::new();
        lzma_rs::xz_decompress(&mut std::io::Cursor::new(raw), &mut dec)
            .map_err(|e| anyhow!("xz 解压失败: {e:?}"))?;
        if is_tar_bytes(&dec) {
            extract_tar_bytes(&dec, out_dir, strip)
        } else {
            let Some(name) = single_name else {
                return Err(anyhow!("xz 内容不是 tar，且未给单文件目标名"));
            };
            write_single(&dec, out_dir, name)
        }
    } else if raw.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        let dec =
            zstd::stream::decode_all(std::io::Cursor::new(raw)).with_context(|| "zstd 解压失败")?;
        if is_tar_bytes(&dec) {
            extract_tar_bytes(&dec, out_dir, strip)
        } else {
            let Some(name) = single_name else {
                return Err(anyhow!("zstd 内容不是 tar，且未给单文件目标名"));
            };
            write_single(&dec, out_dir, name)
        }
    } else if raw.starts_with(b"PK") {
        extract_zip_bytes(raw, out_dir, strip)
    } else if is_tar_bytes(raw) {
        extract_tar_bytes(raw, out_dir, strip)
    } else if let Some(name) = single_name {
        write_single(raw, out_dir, name)
    } else {
        Err(anyhow!("不支持的归档格式（不是 zip/tar/gzip/xz/zstd）"))
    }
}

fn write_single(raw: &[u8], out_dir: &Path, name: &str) -> Result<()> {
    let rel = safe_relative(name)?;
    let dest = out_dir.join(rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&dest, raw)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// 拒绝绝对路径与 `..` 组件，归档解包不能写出目标目录。
pub fn safe_relative(name: &str) -> Result<String> {
    let normalized = name.replace('\\', "/");
    let mut parts = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(anyhow!("归档路径包含 '..': {name}"));
        }
        parts.push(part);
    }
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err(anyhow!("归档路径不是相对路径: {name}"));
    }
    Ok(parts.join("/"))
}

pub fn is_tar_bytes(b: &[u8]) -> bool {
    b.len() > 265 && &b[257..262] == b"ustar"
}

pub fn extract_zip_bytes(raw: &[u8], out_dir: &Path, strip: usize) -> Result<()> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(raw))?;
    let names: Vec<(String, bool)> = (0..z.len())
        .map(|i| {
            let f = z.by_index(i)?;
            Ok((f.name().to_string(), f.is_dir()))
        })
        .collect::<Result<Vec<_>>>()?;
    for (name, is_dir) in names {
        let rel = strip_path(&safe_relative(&name)?, strip);
        if rel.is_empty() {
            continue;
        }
        let dest = out_dir.join(&rel);
        if is_dir {
            std::fs::create_dir_all(&dest)?;
        } else {
            std::fs::create_dir_all(dest.parent().unwrap())?;
            let mut src = z.by_name(&name)?;
            let mut out = std::fs::File::create(&dest)?;
            std::io::copy(&mut src, &mut out)?;
        }
    }
    Ok(())
}

pub fn extract_tar_bytes(raw: &[u8], out_dir: &Path, strip: usize) -> Result<()> {
    let mut ar = tar::Archive::new(std::io::Cursor::new(raw));
    for entry in ar.entries()? {
        let mut e = entry?;
        let entry_type = e.header().entry_type();
        if !(entry_type.is_file() || entry_type.is_dir()) {
            return Err(anyhow!(
                "归档包含不支持的条目类型（符号链接/硬链接/设备等）: {entry_type:?}"
            ));
        }
        let path_in = e.path()?.into_owned();
        let name = path_in.to_string_lossy();
        let rel = strip_path(&safe_relative(&name)?, strip);
        if rel.is_empty() {
            continue;
        }
        let dest = out_dir.join(&rel);
        if entry_type.is_dir() {
            std::fs::create_dir_all(&dest)?;
        } else {
            let parent = dest
                .parent()
                .ok_or_else(|| anyhow!("归档条目没有父目录: {name}"))?;
            std::fs::create_dir_all(parent)?;
            // Belt-and-suspenders: the parent must resolve inside out_dir.
            let real_root = out_dir.canonicalize()?;
            let real_parent = parent.canonicalize()?;
            if !real_parent.starts_with(&real_root) {
                return Err(anyhow!("归档条目目标越出输出目录: {name}"));
            }
            e.unpack(&dest)?;
        }
    }
    Ok(())
}

pub fn strip_path(name: &str, strip: usize) -> String {
    let mut parts: Vec<&str> = name.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() <= strip {
        return String::new();
    }
    parts.drain(..strip);
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn tar_with(name: &str, content: &[u8]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder.append_data(&mut header, name, content).unwrap();
        builder.into_inner().unwrap()
    }

    fn extract(name: &str, payload: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join(name);
        std::fs::write(&archive, payload).unwrap();
        let out = dir.path().join("out");
        install_payload(&archive, &out, 0, "tool").unwrap();
        (dir, out.join("tool"))
    }

    #[test]
    fn installs_raw_binary() {
        let (_dir, bin) = extract("tool", b"#!/bin/sh\necho raw\n");
        assert_eq!(
            std::fs::read_to_string(&bin).unwrap(),
            "#!/bin/sh\necho raw\n"
        );
    }

    #[test]
    fn installs_xz_tar() {
        let tar = tar_with("tool", b"#!/bin/sh\necho xz\n");
        let mut xz = Vec::new();
        lzma_rs::xz_compress(&mut Cursor::new(&tar), &mut xz).unwrap();
        let (_dir, bin) = extract("tool.tar.xz", &xz);
        assert!(std::fs::read_to_string(&bin).unwrap().contains("echo xz"));
    }

    #[test]
    fn installs_zstd_tar() {
        let tar = tar_with("tool", b"#!/bin/sh\necho zstd\n");
        let zstd = zstd::stream::encode_all(Cursor::new(&tar), 3).unwrap();
        let (_dir, bin) = extract("tool.tar.zst", &zstd);
        assert!(std::fs::read_to_string(&bin).unwrap().contains("echo zstd"));
    }

    #[test]
    fn rejects_tar_symlink_entries() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        builder
            .append_link(&mut header, "link", "/tmp/escape")
            .unwrap();
        let raw = builder.into_inner().unwrap();
        let err = extract_tar_bytes(&raw, &out, 0).unwrap_err();
        assert!(err.to_string().contains("不支持的条目类型"), "{err}");
    }

    #[test]
    fn rejects_parent_traversal() {
        assert!(safe_relative("../evil").is_err());
        assert!(safe_relative("/abs").is_err());
        assert!(safe_relative("a/../../b").is_err());
        assert_eq!(safe_relative("a/./b").unwrap(), "a/b");
    }
}
