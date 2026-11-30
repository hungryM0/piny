use std::env;
#[path = "../../packaging/windows/executable.rs"]
mod executable;

fn main() {
    executable::main();
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=patina=delayimp.lib");
        for dll in [
            "d3d11.dll",
            "d3dcompiler_47.dll",
            "dcomp.dll",
            "dwrite.dll",
            "dwmapi.dll",
            "dxgi.dll",
            "icuuc.dll",
            "uiautomationcore.dll",
        ] {
            println!("cargo:rustc-link-arg-bin=patina=/DELAYLOAD:{dll}");
        }
    }
}
