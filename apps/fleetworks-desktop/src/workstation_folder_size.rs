//! Local size measurement for the selected Embedded datastore folder.

use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use fleetworks_contracts::context::Permission;
use fleetworks_workstation::native::NativeContainer;
use rune::Tx;

use crate::State;

const REFRESH_SECONDS: f64 = 60.0;

#[derive(Default)]
pub(crate) struct FolderSize {
    folder: Option<PathBuf>,
    bytes: Option<u64>,
    read_failed: bool,
    next_read_at: f64,
    measuring: Option<Arc<AtomicBool>>,
}

impl FolderSize {
    fn cancel(&self) {
        if let Some(measuring) = &self.measuring {
            measuring.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for FolderSize {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl State {
    fn selected_workstation_folder(&self) -> Option<&Path> {
        if self.is_local_backend()
            && self.connection_profiles.embedded_target_selected
            && self.permission(Permission::ReadBackend)
        {
            self.local_backend.state_dir.as_deref()
        } else {
            None
        }
    }

    pub(crate) fn workstation_folder_size(&self) -> Option<String> {
        let size = &self.workstation_status.folder_size;
        if !self.fixture && size.folder.as_deref() != Some(self.selected_workstation_folder()?) {
            return None;
        }
        let mut text = format_bytes(size.bytes?);
        if size.read_failed {
            text.push_str(" · Last measured");
        }
        Some(text)
    }

    /// Update the simulated folder reading in effects-disabled native fixtures.
    #[doc(hidden)]
    pub fn fixture_workstation_folder_bytes(&mut self, bytes: u64) {
        if self.fixture {
            self.workstation_status.folder_size.bytes = Some(bytes);
        }
    }

    fn workstation_folder_size_visible(&self) -> bool {
        !self.startup.active()
            && crate::views::shows_workstation_status(self)
            && self.workstation_status_checks_open
            && self.scoped_logs.window_focused
    }

    pub(crate) fn poll_workstation_folder_size(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.fixture {
            return false;
        }
        let selected = self.selected_workstation_folder();
        let new_folder = (self.workstation_status.folder_size.folder.as_deref() != selected)
            .then(|| selected.map(Path::to_path_buf));
        let visible = self.workstation_folder_size_visible();
        let size = &mut self.workstation_status.folder_size;
        let changed = new_folder.is_some();
        if let Some(folder) = new_folder {
            size.cancel();
            size.folder = folder;
            size.bytes = None;
            size.read_failed = false;
            size.next_read_at = 0.0;
        }
        if !visible {
            size.cancel();
            return changed;
        }
        if size.measuring.is_some() || size.folder.is_none() {
            return changed;
        }
        if now < size.next_read_at {
            tx.wake_after(Duration::from_secs_f64(size.next_read_at - now));
            return changed;
        }
        let (Some(folder), Some(services)) = (size.folder.clone(), &self.services) else {
            return changed;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return changed;
        };
        let canceled = Arc::new(AtomicBool::new(false));
        size.measuring = Some(Arc::clone(&canceled));
        services.runtime.spawn(async move {
            let selected = folder.clone();
            let stop = Arc::clone(&canceled);
            let bytes = tokio::task::spawn_blocking(move || {
                NativeContainer::measure_local_backend_folder(&selected, || {
                    stop.load(Ordering::Relaxed)
                })
                .ok()
            })
            .await
            .ok()
            .flatten();
            ui.update(move |state, tx| {
                state.complete_workstation_folder_size(&folder, &canceled, bytes, tx);
            });
        });
        changed
    }

    fn complete_workstation_folder_size(
        &mut self,
        folder: &Path,
        canceled: &Arc<AtomicBool>,
        bytes: Option<u64>,
        tx: &mut Tx,
    ) {
        let still_selected = self.selected_workstation_folder() == Some(folder);
        let visible = self.workstation_folder_size_visible();
        let size = &mut self.workstation_status.folder_size;
        if !size
            .measuring
            .as_ref()
            .is_some_and(|task| Arc::ptr_eq(task, canceled))
        {
            return;
        }
        size.measuring = None;
        if !still_selected || canceled.load(Ordering::Relaxed) {
            size.next_read_at = 0.0;
            if visible {
                tx.wake_after(Duration::ZERO);
            }
            return;
        }
        if let Some(bytes) = bytes {
            size.bytes = Some(bytes);
        }
        size.read_failed = bytes.is_none();
        size.next_read_at = self.clock + REFRESH_SECONDS;
        if visible {
            tx.wake_after(Duration::from_secs_f64(REFRESH_SECONDS));
        }
    }
}

fn format_bytes(bytes: u64) -> String {
    for (shift, unit) in [
        (60, "EiB"),
        (50, "PiB"),
        (40, "TiB"),
        (30, "GiB"),
        (20, "MiB"),
        (10, "KiB"),
    ] {
        let scale = 1_u64 << shift;
        if bytes >= scale {
            return format!("{:.1} {unit}", bytes as f64 / scale as f64);
        }
    }
    format!("{bytes} B")
}

#[cfg(test)]
mod tests {
    use fleetworks_workstation::native::BackendKind;

    use super::*;

    #[test]
    fn folder_size_follows_the_selected_local_datastore() {
        let mut state = crate::tests::registered_fixture();
        state.fixture = false;
        state.backend_kind = BackendKind::Local;
        let path = PathBuf::from("/fixture/selected-datastore");
        state.local_backend.state_dir = Some(path.clone());
        state.workstation_status.folder_size.folder = Some(path);
        state.workstation_status.folder_size.bytes = Some(3 * 1024 * 1024 * 1024);
        assert_eq!(state.workstation_folder_size().as_deref(), Some("3.0 GiB"));

        state.workstation_status.folder_size.read_failed = true;
        assert_eq!(
            state.workstation_folder_size().as_deref(),
            Some("3.0 GiB · Last measured"),
        );

        state.local_backend.state_dir = Some("/fixture/different-datastore".into());
        assert!(state.workstation_folder_size().is_none());
        state.local_backend.state_dir = Some("/fixture/selected-datastore".into());
        state.backend_kind = BackendKind::Remote;
        assert!(state.workstation_folder_size().is_none());
    }

    #[test]
    fn canceled_scan_gates_wake_on_visibility_and_reselection() {
        let complete = |window_focused: bool,
                        checks_open: bool,
                        page: crate::Page,
                        selected_dir: &Path,
                        scanned_dir: &Path,
                        canceled_flag: bool,
                        bytes: Option<u64>| {
            let mut state = crate::tests::registered_fixture();
            state.fixture = false;
            state.backend_kind = BackendKind::Local;
            state.page = page;
            state.workstation_status_checks_open = checks_open;
            state.scoped_logs.window_focused = window_focused;
            state.local_backend.state_dir = Some(selected_dir.to_path_buf());
            let mut runtime = rune::Runtime::new(
                state,
                crate::app::view,
                (1180.0, 780.0),
                rune::Env::new(true, 1.0),
            );
            runtime.set_system_reduced_motion(true);
            runtime.frame(0.0);

            let canceled = Arc::new(AtomicBool::new(canceled_flag));
            let scanned = scanned_dir.to_path_buf();
            runtime.update({
                let canceled = Arc::clone(&canceled);
                move |state, tx| {
                    state.workstation_status.folder_size.measuring = Some(Arc::clone(&canceled));
                    state.workstation_status.folder_size.next_read_at = 42.0;
                    state.complete_workstation_folder_size(&scanned, &canceled, bytes, tx);
                }
            });
            runtime.frame(0.0);
            (
                runtime
                    .state
                    .workstation_status
                    .folder_size
                    .measuring
                    .is_none(),
                runtime.state.workstation_status.folder_size.bytes,
                runtime.state.workstation_status.folder_size.next_read_at,
                runtime.wake_deadline(),
            )
        };

        let old_dir = PathBuf::from("/fixture/old-datastore");
        let new_dir = PathBuf::from("/fixture/new-datastore");

        // Unfocused or hidden canceled scan suppresses Duration::ZERO wake.
        assert_eq!(
            complete(
                false,
                true,
                crate::Page::Workstation,
                &old_dir,
                &old_dir,
                true,
                None
            ),
            (true, None, 0.0, None)
        );
        assert_eq!(
            complete(
                false,
                true,
                crate::Page::Workstation,
                &new_dir,
                &old_dir,
                true,
                None
            ),
            (true, None, 0.0, None)
        );
        assert_eq!(
            complete(
                true,
                false,
                crate::Page::Workstation,
                &new_dir,
                &old_dir,
                true,
                None
            ),
            (true, None, 0.0, None)
        );
        assert_eq!(
            complete(
                true,
                true,
                crate::Page::Jobs,
                &new_dir,
                &old_dir,
                true,
                None
            ),
            (true, None, 0.0, None)
        );

        // Switched folder/backend while visible and focused preserves Duration::ZERO wake.
        assert_eq!(
            complete(
                true,
                true,
                crate::Page::Workstation,
                &new_dir,
                &old_dir,
                true,
                None
            ),
            (true, None, 0.0, Some(0.0))
        );

        // Uncanceled completion skips refresh wake when hidden/unfocused and keeps 60s wake when visible.
        assert_eq!(
            complete(
                false,
                true,
                crate::Page::Workstation,
                &old_dir,
                &old_dir,
                false,
                Some(1024)
            ),
            (true, Some(1024), REFRESH_SECONDS, None)
        );
        assert_eq!(
            complete(
                true,
                true,
                crate::Page::Workstation,
                &old_dir,
                &old_dir,
                false,
                Some(2048)
            ),
            (true, Some(2048), REFRESH_SECONDS, Some(REFRESH_SECONDS))
        );
    }
}
