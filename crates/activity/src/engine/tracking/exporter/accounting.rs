use super::{ActivityState, MetricsSnapshot};
use std::collections::BTreeMap;

const MAX_APP_SERIES: usize = 256;
pub(super) const MAX_SAMPLE_GAP_MS: u64 = 8_000;

#[derive(Default)]
pub(super) struct Accounting {
    app_ms: BTreeMap<String, u64>,
    anonymous_ms: u64,
    other_ms: u64,
    pending: Option<Pending>,
    last_seen_ms: Option<u64>,
    last_successful_unix_ms: Option<i64>,
    state: ActivityState,
}

struct Pending {
    identity: Option<String>,
    target: Target,
    accounted_until_ms: u64,
    sustained: bool,
}

enum Target {
    Named,
    Anonymous,
    Other,
}

pub(super) struct Observation {
    pub now_ms: u64,
    pub unix_ms: i64,
    pub last_input_ms: u64,
    pub identity: Option<String>,
    pub anonymous: bool,
    pub active: bool,
    pub afk: bool,
    pub sustained: bool,
    pub media_deadline_ms: Option<u64>,
}

impl Accounting {
    pub fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            app_seconds: self
                .app_ms
                .iter()
                .map(|(app, ms)| (app.clone(), seconds(*ms)))
                .collect(),
            anonymous_seconds: seconds(self.anonymous_ms),
            other_seconds: seconds(self.other_ms),
            state: self.state,
            last_successful_sample_unix_seconds: self
                .last_successful_unix_ms
                .map(|ms| ms as f64 / 1000.0),
        }
    }

    pub fn is_discontinuous(&self, now_ms: u64) -> bool {
        self.last_seen_ms
            .is_some_and(|last| now_ms < last || now_ms - last > MAX_SAMPLE_GAP_MS)
    }

    pub fn interrupt(&mut self, state: ActivityState) {
        self.pending = None;
        self.last_seen_ms = None;
        self.state = state;
    }

    pub fn observe(&mut self, observation: Observation) {
        if self.is_discontinuous(observation.now_ms) {
            self.pending = None;
        }
        self.last_seen_ms = Some(observation.now_ms);
        self.last_successful_unix_ms = Some(observation.unix_ms);

        if let Some(mut previous) = self.pending.take() {
            let same_identity = previous.identity == observation.identity;
            let continues = same_identity && observation.active;
            let media_continues = continues && previous.sustained && observation.sustained;
            let cutoff = if media_continues || (!observation.afk && !continues) {
                observation.now_ms
            } else if same_identity && previous.sustained {
                observation
                    .media_deadline_ms
                    .unwrap_or(observation.last_input_ms)
            } else {
                observation.last_input_ms
            };
            let confirmed_ms = cutoff.saturating_sub(previous.accounted_until_ms);
            self.add(&previous, confirmed_ms);

            if continues {
                if observation.sustained && !previous.sustained {
                    previous.accounted_until_ms = observation.now_ms;
                } else {
                    previous.accounted_until_ms += confirmed_ms;
                }
                previous.sustained = observation.sustained;
                self.pending = Some(previous);
            }
        }

        self.state = if !observation.active {
            ActivityState::Inactive
        } else if observation.anonymous {
            ActivityState::Anonymous
        } else {
            ActivityState::Active
        };
        if observation.active && self.pending.is_none() {
            let target = self.target(observation.identity.as_deref(), observation.anonymous);
            self.pending = Some(Pending {
                identity: observation.identity,
                target,
                accounted_until_ms: observation.now_ms,
                sustained: observation.sustained,
            });
        }
    }

    fn target(&mut self, identity: Option<&str>, anonymous: bool) -> Target {
        if anonymous {
            return Target::Anonymous;
        }
        let Some(app) = identity else {
            return Target::Other;
        };
        if self.app_ms.contains_key(app) {
            return Target::Named;
        }
        if self.app_ms.len() == MAX_APP_SERIES {
            return Target::Other;
        }
        self.app_ms.insert(app.to_owned(), 0);
        Target::Named
    }

    fn add(&mut self, previous: &Pending, milliseconds: u64) {
        let total = match previous.target {
            Target::Named => self
                .app_ms
                .get_mut(previous.identity.as_deref().unwrap())
                .unwrap(),
            Target::Anonymous => &mut self.anonymous_ms,
            Target::Other => &mut self.other_ms,
        };
        *total = total.saturating_add(milliseconds);
    }
}

fn seconds(ms: u64) -> f64 {
    ms as f64 / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(app: &str, now_ms: u64, last_input_ms: u64) -> Observation {
        Observation {
            now_ms,
            unix_ms: 1_800_000_000_000 + now_ms as i64,
            last_input_ms,
            identity: Some(app.into()),
            anonymous: false,
            active: true,
            afk: false,
            sustained: false,
            media_deadline_ms: None,
        }
    }

    #[test]
    fn running_session_exports_only_the_confirmed_prefix_and_discards_afk_tail() {
        let mut activity = Accounting::default();
        activity.observe(active("editor.exe", 1000, 1000));
        activity.observe(active("editor.exe", 2000, 1500));
        assert_eq!(activity.snapshot().app_seconds["editor.exe"], 0.5);
        activity.observe(active("editor.exe", 3000, 1500));
        activity.observe(Observation {
            afk: true,
            active: false,
            ..active("editor.exe", 4000, 1500)
        });
        let snapshot = activity.snapshot();
        assert_eq!(
            snapshot.last_successful_sample_unix_seconds,
            Some(1_800_000_004.0)
        );
        assert_eq!(snapshot.app_seconds["editor.exe"], 0.5);
        assert_eq!(snapshot.state, ActivityState::Inactive);
    }

    #[test]
    fn app_switches_between_scrapes_keep_duration_for_each_application() {
        let mut activity = Accounting::default();
        activity.observe(active("editor.exe", 1000, 1000));
        activity.observe(active("browser.exe", 2000, 1950));
        activity.observe(active("editor.exe", 3000, 2950));
        activity.observe(active("editor.exe", 4000, 4000));
        let snapshot = activity.snapshot();
        assert_eq!(snapshot.app_seconds["editor.exe"], 2.0);
        assert_eq!(snapshot.app_seconds["browser.exe"], 1.0);
    }

    #[test]
    fn failure_lock_and_dropped_sample_gap_never_bridge_activity() {
        let mut activity = Accounting::default();
        activity.observe(active("editor.exe", 1000, 1000));
        activity.observe(active("editor.exe", 2000, 2000));
        activity.interrupt(ActivityState::Unavailable);
        assert_eq!(
            activity.snapshot().last_successful_sample_unix_seconds,
            Some(1_800_000_002.0)
        );
        activity.observe(active("editor.exe", 3000, 3000));
        activity.interrupt(ActivityState::Inactive);
        activity.observe(active("editor.exe", 9000, 9000));
        activity.observe(active("editor.exe", 18000, 18000));
        activity.observe(active("editor.exe", 19000, 19000));
        assert_eq!(activity.snapshot().app_seconds["editor.exe"], 2.0);
    }

    #[test]
    fn sustained_media_confirms_elapsed_time_until_its_deadline() {
        let mut activity = Accounting::default();
        for now_ms in [1000, 2000] {
            activity.observe(Observation {
                afk: true,
                sustained: true,
                ..active("player.exe", now_ms, 0)
            });
        }
        activity.observe(Observation {
            afk: true,
            active: false,
            media_deadline_ms: Some(2500),
            ..active("player.exe", 3000, 0)
        });
        assert_eq!(activity.snapshot().app_seconds["player.exe"], 1.5);
    }

    #[test]
    fn anonymous_and_overflow_totals_never_create_named_samples_or_evict_series() {
        let mut activity = Accounting::default();
        activity.observe(Observation {
            anonymous: true,
            ..active("secret.exe", 0, 0)
        });
        assert_eq!(activity.snapshot().state, ActivityState::Anonymous);
        for app_number in 0..=MAX_APP_SERIES {
            let now_ms = (app_number as u64 + 1) * 1000;
            activity.observe(active(&format!("app_{app_number}.exe"), now_ms, now_ms));
        }
        let now_ms = (MAX_APP_SERIES as u64 + 2) * 1000;
        activity.observe(active("app_0.exe", now_ms, now_ms));
        activity.observe(active("app_0.exe", now_ms + 1000, now_ms + 1000));
        let snapshot = activity.snapshot();
        assert_eq!(snapshot.anonymous_seconds, 1.0);
        assert_eq!(snapshot.other_seconds, 1.0);
        assert_eq!(snapshot.app_seconds.len(), MAX_APP_SERIES);
        assert_eq!(snapshot.app_seconds["app_0.exe"], 2.0);
        assert!(!snapshot.app_seconds.contains_key("secret.exe"));
        assert!(!snapshot
            .app_seconds
            .contains_key(&format!("app_{MAX_APP_SERIES}.exe")));
    }
}
