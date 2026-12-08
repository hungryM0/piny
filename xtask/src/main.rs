mod audit;
mod check;

use std::{env, error::Error, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("check") => check::run(root, &args.collect::<Vec<_>>())?,
        Some("audit") => {
            let offline = match args.collect::<Vec<_>>().as_slice() {
                [] => false,
                [flag] if flag == "--offline" => true,
                _ => return Err("Usage: cargo xtask audit [--offline]".into()),
            };
            audit::run(root, offline)?;
        }
        None | Some("--help" | "-h" | "help") => {
            println!("cargo xtask check [tools|native]\ncargo xtask audit [--offline]")
        }
        _ => return Err("Unknown task. Run cargo xtask --help.".into()),
    }
    Ok(())
}
