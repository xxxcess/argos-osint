//! Venture writes only validated switches. Neither preferences nor Inbox notices grant permission.

use std::path::PathBuf;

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
    pub(crate) install_root: Option<PathBuf>,
    pub(crate) channel: Option<String>,
    pub(crate) package_note: Option<&'static str>,
    pub(super) package_change: bool,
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

#[derive(Clone)]
pub(crate) enum PackageChange {
    Folder(PathBuf),
    Preview(bool),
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
            let install_root = launch::install_root().ok();
            let channel = fleetworks_updater::channel().ok();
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
                prefs.install_root = install_root;
                prefs.channel = channel;
                prefs.package_note = None;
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

    /// A folder choice changes software placement only. A channel switch always
    /// invalidates old candidates before any new operation can be offered.
    pub(crate) fn change_package_settings(&mut self, change: PackageChange) {
        if self.fixture || self.venture.preferences.busy {
            return;
        }
        if self.venture.packs.busy()
            || self.venture.review_packs
            || self
                .venture
                .products
                .iter()
                .any(|app| app.busy.is_some() || app.opening || app.paused)
        {
            self.venture.preferences.package_note =
                Some("Finish or cancel current downloads and launches first.");
            return;
        }
        let Some(services) = &self.services else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let workspace = self.suite_workspace();
        let prefs = &mut self.venture.preferences;
        prefs.busy = true;
        prefs.package_change = true;
        prefs.package_note = None;
        services.runtime.spawn_blocking(move || {
            let (saved, message) = match change {
                PackageChange::Folder(path) => (
                    launch::set_install_root(&path).is_ok(),
                    "Choose a folder you own that others cannot write to. Close and remove installed optional apps before changing folders.",
                ),
                PackageChange::Preview(enabled) => (
                    fleetworks_updater::set_channel(if enabled { "dev" } else { "stable" }).is_ok(),
                    "Cannot change channels. Check that this build trusts the selected channel and that settings are writable.",
                ),
            };
            let root = launch::install_root().ok();
            let channel = fleetworks_updater::channel().ok();
            ui.update(move |state, _| {
                if state.venture.workspace != workspace { return; }
                let prefs = &mut state.venture.preferences;
                prefs.busy = false;
                prefs.package_change = false;
                prefs.install_root = root;
                prefs.channel = channel;
                prefs.package_note = Some(if saved { "Settings saved." } else { message });
                if saved {
                    for app in &mut state.venture.products {
                        app.status = Default::default();
                        app.failed = None;
                        app.remedy = None;
                    }
                    if state.venture.open { state.refresh_venture_catalog(); }
                }
                state.publish_settings_window();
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
