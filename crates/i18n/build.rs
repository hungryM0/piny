use patina_i18n_codegen::{
    catalog::{Catalog, Result},
    generate,
};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    println!("cargo:rerun-if-changed={}", root.join("locales").display());
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo OUT_DIR")?);
    let catalog = Catalog::load(&root)?;
    for (tag, language) in &catalog.langs {
        catalog.validate_messages(tag, &language.messages)?;
    }
    for (name, contents) in generate::render(&root, &catalog)? {
        fs::write(out.join(name), contents)?;
    }
    Ok(())
}
