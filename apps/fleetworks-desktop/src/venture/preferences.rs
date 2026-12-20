//! Venture writes only validated switches. Neither preferences nor Inbox notices grant permission.

use fleetworks_launch::{self as launch, Product};
use fleetworks_updater::Operation;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{index, name, PRODUCTS};
use crate::State;

pub(crate) const OPTIONS: [(Product, &str, &str, bool); 9] = [
    (
        Product::Vigil,
        "files",
        "Include file changes in proposed scope",
        true,
    ),
    (
        Product::Vigil,
        "network",
        "Include network activity in proposed scope",
        true,
    ),
    (
        Product::Vigil,
        "providers",
        "Offer provider checks after confirmation",
        false,
    ),
    (
        Product::Vigil,
        "retain_history",
        "Allow retained observations (required to start Vigil)",
        true,
    ),
    (
        Product::Vigil,
        "private_notifications",
        "Hide details in notices",
        true,
    ),
    (Product::Bbk, "audio", "Game audio", true),
    (
        Product::Bbk,
        "planner",
        "Use the local planner by default",
        false,
    ),
    (Product::Bbk, "labels", "Show unit labels", true),
    (Product::Bbk, "confirm", "Confirm moves", true),
];

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Preferences {
    values: [Option<Value>; 2],
    pub(crate) busy: bool,
    pub(crate) error: bool,
    pub(super) notices: Vec<Notice>,
    pub(super) notice_error: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub(super) struct Notice {
    id: String,
    product: Product,
    operation: Change,
    failed: bool,
    pub(super) read: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
enum Change {
    Install,
    Update,
    Repair,
    Removal,
    Cancellation,
    Rollback,
}

impl Notice {
    pub(super) fn description(&self) -> String {
        format!(
            "{} · {:?} {}",
            name(self.product),
            self.operation,
            if self.failed { "failed" } else { "completed" }
        )
    }
}

impl Preferences {
    pub(crate) fn setting(&self, product: Product, key: &str, default: bool) -> Option<bool> {
        let values = self.values[index(product)].as_ref()?;
        Some(values.get(key).and_then(Value::as_bool).unwrap_or(default))
    }

    fn add(&mut self, notice: Notice) {
        if !self.notices.iter().any(|old| old.id == notice.id) {
            self.notices.insert(0, notice);
            self.notices.truncate(64);
        }
    }
}

impl State {
    pub(crate) fn load_suite_preferences(&mut self) {
        if self.fixture || self.venture.preferences.busy {
            return;
        }
        let Some(services) = &self.services else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let workspace = self.suite_workspace();
        self.venture.preferences.busy = true;
        services.runtime.spawn_blocking(move || {
            let values = PRODUCTS.map(|product| launch::preferences(product, &workspace).ok());
            let notices = launch::preferences(Product::Venture, &workspace).and_then(|v| {
                Ok(serde_json::from_value::<Vec<Notice>>(
                    v.get("notices").cloned().unwrap_or_else(|| json!([])),
                )?)
            });
            ui.update(move |state, _| {
                if state.venture.workspace != workspace {
                    return;
                }
                let prefs = &mut state.venture.preferences;
                prefs.busy = false;
                prefs.error = values.iter().any(Option::is_none);
                prefs.values = values;
                if let Ok(mut saved) = notices {
                    saved.truncate(64);
                    for notice in saved {
                        if !prefs.notices.iter().any(|current| current.id == notice.id) {
                            prefs.notices.push(notice);
                        }
                    }
                    prefs.notices.truncate(64);
                } else {
                    prefs.notice_error = true;
                }
            });
        });
    }

    pub(crate) fn save_suite_settings(&mut self, change: Option<(Product, &'static str, bool)>) {
        let prefs = &mut self.venture.preferences;
        if self.fixture || prefs.busy {
            return;
        }
        let Some(services) = &self.services else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        if let Some((product, key, _)) = change {
            if !OPTIONS
                .iter()
                .any(|(p, k, _, _)| *p == product && *k == key)
            {
                return;
            }
        }
        let mut values = prefs.values.clone();
        let appearance = self.accessibility.appearance;
        prefs.busy = true;
        let workspace = self.suite_workspace();
        services.runtime.spawn_blocking(move || {
            let mut failed = false;
            for product in PRODUCTS {
                if change.is_some_and(|(p, _, _)| p != product) {
                    continue;
                }
                let Some(value) = values[index(product)].as_mut() else {
                    failed = true;
                    continue;
                };
                if let Some((_, key, enabled)) = change {
                    value[key] = json!(enabled);
                }
                value["reduced_motion"] = json!(appearance.reduced_motion);
                value["opaque"] =
                    json!(appearance.opaque_material || appearance.reduced_transparency);
                if launch::save_preferences(product, &workspace, value).is_err() {
                    failed = true;
                }
            }
            ui.update(move |state, _| {
                if state.venture.workspace != workspace {
                    return;
                }
                let prefs = &mut state.venture.preferences;
                prefs.busy = false;
                prefs.error = failed;
                if !failed {
                    prefs.values = values;
                }
            });
        });
    }

    pub(super) fn record_app_notice(&mut self, product: Product, op: Operation, failed: bool) {
        let operation = match op {
            Operation::Install | Operation::Resume => Change::Install,
            Operation::Update => Change::Update,
            Operation::Repair => Change::Repair,
            Operation::Uninstall => Change::Removal,
            Operation::Cancel => Change::Cancellation,
            Operation::Rollback => Change::Rollback,
            _ => return,
        };
        let Ok(id) = getrandom::u64() else {
            self.venture.preferences.notice_error = true;
            return;
        };
        self.venture.preferences.add(Notice {
            id: format!("{id:016x}"),
            product,
            operation,
            failed,
            read: false,
        });
        self.persist_notices();
    }

    pub(super) fn read_app_notices(&mut self) {
        for notice in &mut self.venture.preferences.notices {
            notice.read = true;
        }
        self.persist_notices();
    }

    fn persist_notices(&mut self) {
        if self.fixture || self.venture.preferences.notice_error {
            return;
        }
        let workspace = self.suite_workspace();
        // A bounded journal. Serialize local writes on the owning event loop to avoid
        // racing two completions and losing an event or resurrecting a read notice.
        let result = launch::preferences(Product::Venture, &workspace).and_then(|mut document| {
            document["notices"] = json!(self.venture.preferences.notices);
            launch::save_preferences(Product::Venture, &workspace, &document)
        });
        self.venture.preferences.notice_error = result.is_err();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retransmission_does_not_resurrect_a_read_notice() {
        let mut prefs = Preferences::default();
        let notice = Notice {
            product: Product::Vigil,
            operation: Change::Update,
            id: "notice".into(),
            failed: false,
            read: false,
        };
        prefs.add(notice.clone());
        prefs.notices[0].read = true;
        prefs.add(notice);
        assert_eq!(prefs.notices.len(), 1);
        assert!(prefs.notices[0].read);
    }
}
