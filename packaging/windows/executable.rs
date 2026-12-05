use std::env;

pub fn main() {
    let rc = "../../packaging/windows/executable.rc";
    let icons = "assets/icons";
    println!("cargo:rerun-if-changed=../../packaging/windows/executable.rs");
    println!("cargo:rerun-if-changed={rc}");
    println!("cargo:rerun-if-changed={icons}/icon.ico");
    let definitions = [
        format!("MAJOR={}", env!("CARGO_PKG_VERSION_MAJOR")),
        format!("MINOR={}", env!("CARGO_PKG_VERSION_MINOR")),
        format!("PATCH={}", env!("CARGO_PKG_VERSION_PATCH")),
        format!("VERSION_TEXT={}", env!("CARGO_PKG_VERSION")),
    ];
    embed_resource::compile_for(
        rc,
        ["patina"],
        embed_resource::ParamsMacrosAndIncludeDirs(definitions, [icons]),
    )
    .manifest_required()
    .expect("写入 Windows 程序图标和版本信息");
}
