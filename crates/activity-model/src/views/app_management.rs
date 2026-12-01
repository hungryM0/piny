use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppRule {
    pub exe: String,
    pub name: String,
    pub color: String,
    pub track: bool,
    pub titles: bool,
    pub original: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct AppLinkEdit {
    pub member: String,
    pub parent: Option<String>,
    pub original: Option<String>,
}
#[derive(Serialize, Deserialize)]
pub struct AppRules {
    pub titles_enabled: bool,
    pub apps: Vec<AppRule>,
    pub app_links: BTreeMap<String, String>,
}
