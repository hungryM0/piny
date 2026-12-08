use ra_ap_rustc_lexer::{FrontmatterAllowed, TokenKind, strip_shebang, tokenize};
use serde::Deserialize;
use std::{
    error::Error,
    path::{Path, PathBuf},
    process::Command,
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn cargo(root: &Path, args: &[&str]) -> Result<()> {
    let status = Command::new(env!("CARGO"))
        .current_dir(root)
        .args(args)
        .status()?;
    if !status.success() {
        return Err(format!("cargo {} failed ({status})", args.join(" ")).into());
    }
    Ok(())
}

pub fn run(root: &Path, args: &[String]) -> Result<()> {
    match args {
        [] => {
            tools(root)?;
            native(root)?;
            super::audit::run(root, false)
        }
        [scope] if scope == "tools" => tools(root),
        [scope] if scope == "native" => native(root),
        _ => Err("Usage: cargo xtask check [tools|native]".into()),
    }
}

fn tools(root: &Path) -> Result<()> {
    check_source_files(root)?;
    exporter_dependencies(root)?;
    cargo(root, &["test", "--locked", "-p", "xtask"])?;
    cargo(
        root,
        &[
            "clippy",
            "--locked",
            "-p",
            "xtask",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    )
}

fn native(root: &Path) -> Result<()> {
    cargo(root, &["fmt", "--all", "--", "--check"])?;
    cargo(root, &["test", "--locked", "--workspace"])?;
    cargo(
        root,
        &[
            "clippy",
            "--locked",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ],
    )
}

fn check_source_files(root: &Path) -> Result<()> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                let name = entry.file_name();
                if name != ".git" && name != "target" {
                    stack.push(path);
                }
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let ext = path.extension().and_then(|s| s.to_str());
            if matches!(
                ext,
                Some("rs" | "rc" | "toml" | "md" | "yml" | "yaml" | "json")
            ) {
                let bytes = std::fs::read(&path)?;
                if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
                    return Err(format!("{} contains a UTF-8 BOM", path.display()).into());
                }
                let source = std::str::from_utf8(&bytes)
                    .map_err(|err| format!("{} is not valid UTF-8: {err}", path.display()))?;
                let comment = match ext {
                    Some("rs") => rust_comment_offset(source),
                    Some("rc") => resource_comment_offset(source),
                    _ => None,
                };
                if let Some(offset) = comment {
                    let prefix = &source[..offset];
                    let line = prefix.bytes().filter(|&byte| byte == b'\n').count() + 1;
                    let column = prefix.rsplit('\n').next().unwrap().chars().count() + 1;
                    let relative = path.strip_prefix(root)?;
                    return Err(
                        format!("{}:{line}:{column}: 禁止代码注释", relative.display()).into(),
                    );
                }
            }
        }
    }
    Ok(())
}

fn rust_comment_offset(source: &str) -> Option<usize> {
    let mut offset = strip_shebang(source).unwrap_or(0);
    for token in tokenize(&source[offset..], FrontmatterAllowed::Yes) {
        if matches!(
            token.kind,
            TokenKind::LineComment { .. } | TokenKind::BlockComment { .. }
        ) {
            return Some(offset);
        }
        offset += token.len as usize;
    }
    None
}

fn resource_comment_offset(source: &str) -> Option<usize> {
    let mut bytes = source.bytes().enumerate().peekable();
    let mut quote = None;
    while let Some((offset, byte)) = bytes.next() {
        match (quote, byte) {
            (Some(_), b'\\') => {
                bytes.next();
            }
            (Some(delimiter), byte) if byte == delimiter => quote = None,
            (None, b'"' | b'\'') => quote = Some(byte),
            (None, b'/') if matches!(bytes.peek(), Some((_, b'/' | b'*'))) => {
                return Some(offset);
            }
            _ => {}
        }
    }
    None
}

fn exporter_dependencies(root: &Path) -> Result<()> {
    let metadata = Command::new(env!("CARGO"))
        .current_dir(root)
        .args(["metadata", "--locked", "--no-deps", "--format-version", "1"])
        .output()?;
    if !metadata.status.success() {
        return Err(String::from_utf8_lossy(&metadata.stderr)
            .into_owned()
            .into());
    }
    check_app_binaries(&metadata.stdout)?;
    for target in ["x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"] {
        for package in [
            "patina",
            "patina-activity",
            "patina-activity-model",
            "patina-windows-integration",
        ] {
            let output = Command::new(env!("CARGO"))
                .current_dir(root)
                .args([
                    "tree",
                    "--locked",
                    "-p",
                    package,
                    "--target",
                    target,
                    "-e",
                    "normal,build",
                    "--prefix",
                    "none",
                    "--format",
                    "{p}",
                ])
                .output()?;
            if !output.status.success() {
                return Err(format!(
                    "cargo tree {package} {target}: {}",
                    String::from_utf8_lossy(&output.stderr)
                )
                .into());
            }
            let tree = std::str::from_utf8(&output.stdout)?;
            for name in tree
                .lines()
                .filter_map(|line| line.split_whitespace().next())
            {
                if forbidden_dependency(package, name) {
                    return Err(format!("{target}: {package} pulls in {name}").into());
                }
            }
        }
    }
    for lock in super::audit::LOCKS {
        let manifest: toml::Value = toml::from_str(&std::fs::read_to_string(root.join(lock))?)?;
        for package in manifest["package"].as_array().ok_or("invalid Cargo.lock")? {
            let name = package["name"].as_str().ok_or("missing package name")?;
            if name.contains("tauri")
                || name.starts_with("sqlx")
                || matches!(name, "patina-storage" | "libsqlite3-sys" | "rusqlite")
            {
                return Err(format!("{lock} resolves forbidden package {name}").into());
            }
        }
    }
    Ok(())
}

fn forbidden_dependency(package: &str, name: &str) -> bool {
    let gui = matches!(name, "patina-ui" | "quietpro") || name.starts_with("gpui");
    let storage = name.starts_with("sqlx")
        || matches!(name, "patina-storage" | "libsqlite3-sys" | "rusqlite");
    let engine = matches!(name, "wasmi" | "wasmtime" | "wasmer");
    name.contains("tauri")
        || gui
        || storage
        || package == "patina-windows-integration" && (engine || name == "patina-activity")
}

fn check_app_binaries(metadata: &[u8]) -> Result<()> {
    #[derive(Deserialize)]
    struct Workspace {
        workspace_root: PathBuf,
        packages: Vec<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        manifest_path: PathBuf,
        targets: Vec<Target>,
    }
    #[derive(Deserialize)]
    struct Target {
        name: String,
        kind: Vec<String>,
    }
    let workspace: Workspace = serde_json::from_slice(metadata)?;
    let apps = workspace.workspace_root.join("apps");
    let mut binaries = Vec::new();
    for package in &workspace.packages {
        if package.manifest_path.starts_with(&apps) {
            for target in &package.targets {
                if target.kind.iter().any(|kind| kind == "bin") {
                    binaries.push((package.name.as_str(), target.name.as_str()));
                }
            }
        }
    }
    if binaries != [("patina", "patina")] {
        return Err(format!("Expected the patina exporter binary, found {binaries:?}").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_comments_are_detected_outside_literals() {
        let code = r###"fn f<'a>() {
    let _ = ("https://example.test", b"/*", r#"//"#, cr#"/*"#, '/', b'/');
}"###;
        assert_eq!(rust_comment_offset(code), None);
        for comment in [
            "// line",
            "/// docs",
            "//! module docs",
            "/* outer /* nested */ */",
        ] {
            let source = format!("{code} {comment}");
            assert_eq!(rust_comment_offset(&source), Some(code.len() + 1));
        }
    }

    #[test]
    fn resource_comments_are_detected_outside_literals() {
        let code = r#"VALUE "文字", "https://example.test/\"/*""#;
        assert_eq!(resource_comment_offset(code), None);
        for comment in ["// line", "/* block */"] {
            let source = format!("{code} {comment}");
            assert_eq!(resource_comment_offset(&source), Some(code.len() + 1));
        }
    }

    #[test]
    fn app_inventory_counts_binary_targets_and_excludes_tools() {
        let mut workspace = serde_json::json!({"workspace_root": "/repo", "packages": [
            {"name":"patina","manifest_path":"/repo/apps/patina/Cargo.toml","targets":[
                {"name":"patina","kind":["lib"]}, {"name":"patina","kind":["bin"]},
                {"name":"windows-resource-sample","kind":["example"]}]},
            {"name":"helper","manifest_path":"/repo/apps/helper/Cargo.toml","targets":[
                {"name":"helper","kind":["lib"]}]},
            {"name":"xtask","manifest_path":"/repo/xtask/Cargo.toml","targets":[
                {"name":"xtask","kind":["bin"]}]}
        ]});
        assert!(check_app_binaries(&serde_json::to_vec(&workspace).unwrap()).is_ok());
        workspace["packages"][1]["targets"][0]["kind"] = serde_json::json!(["bin"]);
        assert!(check_app_binaries(&serde_json::to_vec(&workspace).unwrap()).is_err());
    }

    #[test]
    fn role_libraries_keep_their_dependency_boundaries() {
        assert!(forbidden_dependency("patina", "gpui-kit"));
        assert!(!forbidden_dependency("patina", "patina-activity"));
        for pkg in ["patina", "patina-activity", "patina-windows-integration"] {
            for name in ["sqlx-core", "patina-storage", "libsqlite3-sys", "rusqlite"] {
                assert!(forbidden_dependency(pkg, name));
            }
        }
        for name in ["patina-activity", "wasmtime"] {
            assert!(forbidden_dependency("patina-windows-integration", name));
        }
        for name in ["patina-ui", "gpui-kit"] {
            assert!(forbidden_dependency("patina-windows-integration", name));
            assert!(forbidden_dependency("patina-activity", name));
        }
        assert!(forbidden_dependency("patina", "tauri-runtime"));
    }
}
