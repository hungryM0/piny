mod audit;
mod check;
mod ci;
mod docs;
mod release;

use std::{env, error::Error, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("check") => check::run(root, &args.collect::<Vec<_>>())?,
        Some("ci") => ci::run(root, &args.collect::<Vec<_>>())?,
        Some("release") => release::run(root, &args.collect::<Vec<_>>())?,
        Some("docs") => {
            let args = args.collect::<Vec<_>>();
            match args
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice()
            {
                ["check"] => docs::run(root, false)?,
                ["check", "--archives"] => docs::run(root, true)?,
                _ => return Err("Usage: cargo xtask docs check [--archives]".into()),
            }
        }
        Some("audit") => {
            let offline = match args.collect::<Vec<_>>().as_slice() {
                [] => false,
                [flag] if flag == "--offline" => true,
                _ => return Err("Usage: cargo xtask audit [--offline]".into()),
            };
            audit::run(root, offline)?;
        }
        None | Some("--help" | "-h" | "help") => println!(
            "cargo xtask check [tools|native]\ncargo xtask docs check [--archives]\ncargo xtask ci intake|candidate\ncargo xtask audit [--offline]\ncargo xtask release --help"
        ),
        _ => return Err("Unknown task. Run cargo xtask --help.".into()),
    }
    Ok(())
}
