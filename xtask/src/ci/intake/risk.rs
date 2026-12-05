use super::Change;
use regex::Regex;
use std::collections::BTreeSet;

const AREAS: &[(&str, &str, &str)] = &[
    (
        "background recorder lifecycle",
        r"^apps/patina/src/(?:main\.rs|lifecycle\.rs)",
        r"^apps/patina/tests/lifecycle",
    ),
    (
        "tracking lifecycle",
        r"^crates/(?:activity/src/(?:engine/tracking|data/tracking_runtime)|activity-model/src/tracking)",
        r"^crates/(?:activity|activity-model)/(?:src/.*tracking|tests/.*(?:tracking|services))",
    ),
    (
        "SQLite storage",
        r"^crates/(?:storage/src/|activity/src/data/(?:repositories/|sqlite|schema|tracking_runtime|activity_read_model))",
        r"^crates/(?:storage/|activity/tests/contracts(?:\.rs|/)|activity/src/data/)",
    ),
    (
        "backup and restore",
        r"^crates/(?:activity|storage)/src/.*(?:backup|restore)",
        r"^(?:crates/(?:activity|storage)/(?:src/.*(?:backup|restore)|tests/contracts/storage))",
    ),
    (
        "export",
        r"^(?:crates/(?:activity|storage)/src/.*export)",
        r"^(?:crates/(?:activity|storage)/(?:src/.*export|tests/contracts/storage))",
    ),
    (
        "data read model",
        r"^(?:crates/activity/src/data/activity_read_model|crates/storage/src/.*activity_read_model)",
        r"^(?:crates/(?:activity|storage)/(?:src/.*activity_read_model|tests/contracts\.rs))",
    ),
    (
        "native probe",
        r"^crates/windows-integration/src/.*native_probe",
        r"^(?:apps/patina/tests/(?:native_probe|lifecycle)|crates/windows-integration/src/.*native_probe)",
    ),
    (
        "settings persistence",
        r"^crates/(?:activity|storage)/src/(?:recording/preferences|data/repositories/[^/]*settings)",
        r"^crates/(?:activity|storage)/(?:.*settings|tests/contracts)",
    ),
    (
        "installation",
        r"^packaging/windows/",
        r"^apps/patina/tests/lifecycle",
    ),
];

pub(super) fn check(files: &[Change], registered: &BTreeSet<String>, errors: &mut Vec<String>) {
    let inline = Regex::new(r"^\s*#\[\s*(?:(?:tokio)::)?test(?:\s*\(.*\))?\s*\]").unwrap();
    for (name, production, evidence) in AREAS {
        let production = Regex::new(production).unwrap();
        let focused = Regex::new(evidence).unwrap();
        let changed = files
            .iter()
            .filter(|f| production.is_match(&f.path) && !test_path(&f.path))
            .collect::<Vec<_>>();
        if changed.is_empty() {
            continue;
        }
        if !files.iter().any(|f| {
            f.add > 0
                && !f.binary
                && f.status != b'D'
                && registered.contains(&f.path)
                && ((focused.is_match(&f.path) && test_path(&f.path))
                    || (production.is_match(&f.path) && f.lines.iter().any(|l| inline.is_match(l))))
        }) {
            errors.push(format!(
                "risk-path-without-tests: {name} requires a focused registered test for {}",
                changed[0].path
            ))
        }
    }
}
pub(super) fn test_path(p: &str) -> bool {
    p.split('/').any(|s| {
        s == "tests"
            || s == "test"
            || s == "tests.rs"
            || s.ends_with("_tests.rs")
            || s.starts_with("test_")
    })
}
