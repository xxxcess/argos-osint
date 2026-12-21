//! The workstation catalog and folder picker for the Embedded companion.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use fleetworks_workstation::native::BackendKind;
use fleetworks_workstation::native::ConnectionProfilesSnapshot;
use fleetworks_workstation::native::GatewayProfile;
use fleetworks_workstation::native::NativeContainer;
use fleetworks_workstation::native::DEFAULT_LOCAL_ORIGIN;
use fleetworks_workstation::native::LOCAL_BACKEND_DIR;
use rune::FileDialogOptions;
use rune::TextEdit;
use rune::Tx;

use crate::app::Load;
use crate::app::State;
use crate::connection::ConnectionStatus;
use crate::connection::GatewayEffects;
use crate::connection::RequestTask;

const DEFAULT_FOLDER_NAME: &str = "Default folder";
const ADD_FOLDER_KEY: &str = "startup-add-folder";
const FOLDER_PATH_KEY: &str = "startup-folder-path/value/input";

pub(crate) struct EmbeddedTarget {
    /// The default folder has no saved profile ID.
    pub(crate) id: Option<String>,
    pub(crate) name: String,
    pub(crate) path: String,
}

#[derive(Default)]
pub(crate) struct EmbeddedFolderForm {
    pub(crate) open: bool,
    pub(crate) path: TextEdit,
    pub(crate) saving: bool,
    pub(crate) error: Option<String>,
    revision: u64,
    picker_revision: Option<u64>,
}

impl State {
    pub(crate) fn embedded_targets(&self) -> Vec<EmbeddedTarget> {
        let default = self.embedded_folder_path("embedded");
        let mut targets = vec![EmbeddedTarget {
            id: None,
            name: DEFAULT_FOLDER_NAME.into(),
            path: default.display().to_string(),
        }];
        if let Load::Ready(catalog) = &self.connection_profiles.catalog {
            for profile in &catalog.profiles {
                if profile.kind != BackendKind::Local {
                    continue;
                }
                let path = self.embedded_profile_path(profile);
                if path != default {
                    targets.push(EmbeddedTarget {
                        id: Some(profile.id.clone()),
                        name: profile.name.clone(),
                        path: path.display().to_string(),
                    });
                }
            }
        }
        targets
    }

    fn embedded_profile(&self, id: &str) -> Option<&GatewayProfile> {
        let Load::Ready(catalog) = &self.connection_profiles.catalog else {
            return None;
        };
        catalog
            .profiles
            .iter()
            .find(|profile| profile.kind == BackendKind::Local && profile.id == id)
    }

    fn embedded_profile_path(&self, profile: &GatewayProfile) -> PathBuf {
        profile.local_state_dir.clone().unwrap_or_else(|| {
            let slug = profile
                .origin
                .strip_prefix("local://")
                .unwrap_or("embedded");
            self.embedded_folder_path(slug)
        })
    }

    pub(crate) fn can_choose_embedded_target(&self, id: Option<&str>) -> bool {
        !self.nightly_without_embedded()
            && (self.fixture || self.workspaces.container.is_some())
            && !self.resource_save_pending()
            && id.is_none_or(|id| self.embedded_profile(id).is_some())
    }

    pub(crate) fn embedded_target_is_active(&self, id: Option<&str>) -> bool {
        if !self.is_local_backend() || !self.connected() {
            return false;
        }
        let target_path = match id {
            Some(id) => {
                let Some(profile) = self.embedded_profile(id) else {
                    return false;
                };
                self.embedded_profile_path(profile)
            }
            None => self.embedded_folder_path("embedded"),
        };
        self.local_backend.state_dir.as_deref().map_or_else(
            || self.embedded_folder_path(&self.local_profile_slug()) == target_path,
            |path| path == target_path,
        )
    }

    pub(crate) fn validate_embedded_target(
        &self,
        id: Option<&str>,
        attempt: Arc<()>,
    ) -> Option<RequestTask> {
        let container = self.workspaces.container.as_ref()?.clone();
        let services = self.services.as_ref()?;
        let (explicit_path, slug) = match id {
            Some(id) => {
                let profile = self.embedded_profile(id)?;
                let slug = profile.origin.strip_prefix("local://")?;
                (profile.local_state_dir.clone(), slug.to_owned())
            }
            None => (None, "embedded".into()),
        };
        services.validate_embedded_target(
            container,
            explicit_path,
            slug,
            id.map(str::to_owned),
            attempt,
        )
    }

    fn embedded_folder_path(&self, slug: &str) -> PathBuf {
        let snapshot_root = match &self.workspaces.snapshot {
            Load::Ready(snapshot) => Some(snapshot.root.as_path()),
            _ => None,
        };
        self.workspaces
            .container
            .as_ref()
            .map(|container| container.root())
            .or(snapshot_root)
            .unwrap_or_else(|| Path::new("<workstation>"))
            .join(LOCAL_BACKEND_DIR)
            .join(slug)
    }

    pub(crate) fn reload_embedded_targets(&mut self) {
        if self.workspaces.container.is_some() {
            self.initialize_connection_profiles();
        } else {
            self.initialize_workspaces(None);
        }
    }

    pub(crate) fn open_embedded_folder(&mut self, tx: &mut Tx) {
        let folder = &mut self.connection_profiles.embedded_folder;
        if folder.open {
            return;
        }
        folder.open = true;
        tx.focus(FOLDER_PATH_KEY, tx.focus_visible());
    }

    pub(crate) fn close_embedded_folder(&mut self, tx: &mut Tx) {
        let folder = &mut self.connection_profiles.embedded_folder;
        if !folder.open || folder.saving {
            return;
        }
        *folder = EmbeddedFolderForm {
            revision: folder.revision.wrapping_add(1),
            ..EmbeddedFolderForm::default()
        };
        tx.focus(ADD_FOLDER_KEY, tx.focus_visible());
    }

    pub(crate) fn embedded_folder_path_changed(&mut self) {
        let folder = &mut self.connection_profiles.embedded_folder;
        folder.error = None;
        folder.revision = folder.revision.wrapping_add(1);
    }

    pub(crate) fn choose_embedded_folder(&mut self, tx: &mut Tx) {
        let folder = &mut self.connection_profiles.embedded_folder;
        if !folder.open || folder.saving || folder.picker_revision.is_some() {
            return;
        }
        let revision = folder.revision;
        folder.picker_revision = Some(revision);
        tx.open_folder(
            FileDialogOptions {
                title: "Choose an Embedded folder".into(),
                ..FileDialogOptions::default()
            },
            move |state: &mut State, result, tx| {
                let folder = &mut state.connection_profiles.embedded_folder;
                if folder.picker_revision != Some(revision) {
                    return;
                }
                folder.picker_revision = None;
                if !folder.open || folder.revision != revision || folder.saving {
                    return;
                }
                match result {
                    Ok(Some(path)) => match path.into_os_string().into_string() {
                        Ok(path) => {
                            folder.path.replace_text(&path);
                            state.embedded_folder_path_changed();
                        }
                        Err(_) => folder.error = Some("Choose a folder with a UTF-8 path.".into()),
                    },
                    Ok(None) => {}
                    Err(_) => {
                        folder.error = Some("Enter the folder path to add it manually.".into());
                    }
                }
                tx.focus(FOLDER_PATH_KEY, tx.focus_visible());
            },
        );
    }

    pub(crate) fn save_embedded_folder(&mut self, tx: &mut Tx) {
        let profiles = &mut self.connection_profiles;
        let folder = &mut profiles.embedded_folder;
        if !folder.open || profiles.busy {
            return;
        }
        let path = Path::new(&folder.path.text);
        if !path.is_absolute() || folder.path.text.len() > 4096 {
            folder.error = Some("Enter the full path to an Embedded folder.".into());
            tx.focus(FOLDER_PATH_KEY, tx.focus_visible());
            return;
        }
        let (Load::Ready(catalog), Some(services), Some(container)) = (
            &profiles.catalog,
            &self.services,
            &self.workspaces.container,
        ) else {
            folder.error = Some("Reload saved folders and try again.".into());
            return;
        };
        let revision = profiles.revision.wrapping_add(1);
        let Some(request) = services.save_embedded_folder(
            container.clone(),
            catalog.revision,
            path.to_path_buf(),
            revision,
        ) else {
            folder.error = Some("Saved folders are unavailable. Try again.".into());
            return;
        };
        folder.error = None;
        folder.saving = true;
        profiles.busy = true;
        profiles.revision = revision;
        profiles.request = Some(request);
    }

    fn complete_embedded_folder_save(
        &mut self,
        revision: u64,
        result: Result<ConnectionProfilesSnapshot, String>,
        tx: &mut Tx,
    ) {
        let profiles = &mut self.connection_profiles;
        if profiles.revision != revision || !profiles.embedded_folder.saving {
            return;
        }
        profiles.request = None;
        profiles.busy = false;
        profiles.embedded_folder.saving = false;
        match result {
            Ok(catalog) => {
                profiles.catalog = Load::Ready(catalog);
                self.close_embedded_folder(tx);
            }
            Err(error) => {
                profiles.embedded_folder.error = Some(error);
                tx.focus(FOLDER_PATH_KEY, tx.focus_visible());
                self.initialize_connection_profiles();
            }
        }
    }

    /// Select only the Local destination. The startup handler owns the explicit Start action.
    pub(crate) fn select_embedded_target(&mut self, id: Option<&str>) -> bool {
        if !self.startup.active()
            || self.setup_gateway
            || self.connection.status == ConnectionStatus::Connecting
            || self.connected()
            || self.local_backend.stopping
            || !self.can_choose_embedded_target(id)
        {
            return false;
        }
        let profile = id.and_then(|id| self.embedded_profile(id)).cloned();
        self.connection_profiles.initial_selection_applied = true;
        self.connection_profiles.operator_token_override = false;
        self.set_backend_kind(BackendKind::Local);
        if let Some(profile) = profile {
            self.install_profile(&profile);
        } else {
            self.connection_profiles.selected_id = None;
            self.connection_profiles.name = TextEdit::new(DEFAULT_FOLDER_NAME);
            self.connection_profiles.credential = None;
            self.connection_profiles.editing = false;
            self.connection.origin = TextEdit::new(DEFAULT_LOCAL_ORIGIN);
            self.connection.token_file = TextEdit::new("");
            self.local_backend.state_dir = None;
        }
        self.connection_profiles.embedded_target_selected = true;
        true
    }

    /// Represent an explicitly selected folder in an effects-disabled preview.
    #[doc(hidden)]
    pub fn fixture_select_workstation_folder(&mut self) {
        if self.fixture {
            self.connection_profiles.embedded_target_selected = true;
        }
    }
}

impl GatewayEffects {
    fn validate_embedded_target(
        &self,
        container: Arc<NativeContainer>,
        explicit_path: Option<PathBuf>,
        slug: String,
        id: Option<String>,
        attempt: Arc<()>,
    ) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let result = tokio::task::spawn_blocking(move || match explicit_path {
                Some(path) => container.validate_local_backend_state_dir(&path),
                None => container.ensure_local_backend_state_dir(&slug),
            })
            .await
            .map_err(|_| "The workstation folder check stopped. Try again.".to_owned())
            .and_then(|result| result.map(|_| ()).map_err(|error| format!("{error:#}")));
            ui.update(move |state, tx| {
                state.complete_startup_folder_validation(id, &attempt, result, tx);
            });
        });
        Some(RequestTask(task.abort_handle()))
    }

    fn save_embedded_folder(
        &self,
        container: Arc<NativeContainer>,
        expected: u64,
        path: PathBuf,
        revision: u64,
    ) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                container.add_local_backend_folder(expected, path)
            })
            .await
            .map_err(|_| "Saved folder worker stopped".to_owned())
            .and_then(|result| result.map_err(|error| format!("{error:#}")));
            ui.update(move |state, tx| state.complete_embedded_folder_save(revision, result, tx));
        });
        Some(RequestTask(task.abort_handle()))
    }
}
