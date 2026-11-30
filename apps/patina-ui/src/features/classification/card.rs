use patina_activity_model::AppRule;

#[derive(Clone)]
pub(super) struct Card {
    pub key: String,
    pub identity: String,
    pub name: String,
    pub category: String,
    pub color: String,
    pub track: bool,
    pub titles: bool,
    original: Option<String>,
}

impl From<AppRule> for Card {
    fn from(rule: AppRule) -> Self {
        Self {
            key: format!("app:{}", rule.exe),
            identity: rule.exe.clone(),
            name: rule.name.clone(),
            category: rule.category.clone(),
            color: rule.color.clone(),
            track: rule.track,
            titles: rule.titles,
            original: rule.original,
        }
    }
}
impl Card {
    pub fn matches_query(&self, query: &str) -> bool {
        self.name.to_lowercase().contains(query) || self.identity.to_lowercase().contains(query)
    }
    pub fn app_rule(&self) -> AppRule {
        AppRule {
            exe: self.identity.clone(),
            name: self.name.clone(),
            category: self.category.clone(),
            color: self.color.clone(),
            track: self.track,
            titles: self.titles,
            original: self.original.clone(),
        }
    }
}
