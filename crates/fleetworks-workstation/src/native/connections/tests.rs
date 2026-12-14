use std::io::Read;
use std::os::unix::fs::PermissionsExt;

use super::*;

fn token(home: &Path, name: &str) -> PathBuf {
    let path = home.join(name);
    std::fs::write(&path, b"synthetic-token-never-in-profile-json").expect("synthetic token bytes");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .expect("private synthetic token");
    path
}
fn input(home: &Path, name: &str) -> GatewayProfileInput {
    let reference =
        CredentialReference::capture(&home.join("token"), "https://gateway.example.test")
            .expect("explicit protected reference");
    GatewayProfileInput::new(
        name.into(),
        "https://gateway.example.test".into(),
        reference,
    )
    .expect("validated profile input")
}

#[test]
fn catalog_read_is_nonmutating_and_save_restart_revision_preserves_workspace_journals() {
    let temporary = tempfile::tempdir().expect("isolated fixture home");
    let home = temporary
        .path()
        .canonicalize()
        .expect("real fixture directory");
    token(&home, "token");
    let container = NativeContainer::open(&home).expect("owned container");
    let before = std::fs::read(container.root().join(super::super::state::CATALOG_FILE))
        .expect("workspace identity snapshot");
    assert_eq!(
        container.connection_profiles().expect("empty read"),
        ConnectionProfilesSnapshot::empty()
    );
    assert!(
        !container.root().join(CONNECTIONS_FILE).exists(),
        "a read never creates a saved profile store"
    );
    let saved = container
        .save_connection_profile(0, None, input(&home, "Review gateway"))
        .expect("explicit save");
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.profiles[0].revision, 1);
    assert!(container
        .save_connection_profile(0, None, input(&home, "Stale writer"))
        .is_err());
    let body = std::fs::read_to_string(container.root().join(CONNECTIONS_FILE))
        .expect("private current catalog");
    assert!(!body.contains("synthetic-token-never-in-profile-json"));
    assert!(body.contains("credential") && body.contains("gateway.example.test"));
    assert_eq!(
        std::fs::read(container.root().join(super::super::state::CATALOG_FILE))
            .expect("unchanged identities"),
        before
    );
    drop(container);
    let reopened = NativeContainer::open(&home).expect("restart owned container");
    assert_eq!(
        reopened
            .connection_profiles()
            .expect("reopened saved catalog"),
        saved
    );
}

#[test]
fn origin_binding_and_replaced_or_linked_credentials_fail_closed() {
    let temporary = tempfile::tempdir().expect("isolated fixture home");
    let home = temporary
        .path()
        .canonicalize()
        .expect("real fixture directory");
    let path = token(&home, "token");
    let reference = CredentialReference::capture(&path, "https://one.example.test")
        .expect("exact origin reference");
    assert!(reference.open_verified("https://two.example.test").is_err());
    assert!(GatewayProfileInput::new(
        "Another gateway".into(),
        "https://two.example.test".into(),
        reference.clone()
    )
    .is_err());
    let replacement = token(&home, "replacement");
    std::fs::rename(&replacement, &path).expect("explicit synthetic rotation");
    assert!(
        reference.open_verified("https://one.example.test").is_err(),
        "atomic rotation requires explicit reselection"
    );
    let reference = CredentialReference::capture(&path, "https://one.example.test")
        .expect("explicit renewed reference");
    let mut body = String::new();
    reference
        .open_verified("https://one.example.test")
        .expect("owned exact file")
        .read_to_string(&mut body)
        .expect("bounded fixture read");
    assert_eq!(body, "synthetic-token-never-in-profile-json");
    std::fs::hard_link(&path, home.join("token-hardlink")).expect("synthetic hardlink");
    assert!(CredentialReference::capture(&path, "https://one.example.test").is_err());
    std::os::unix::fs::symlink(&path, home.join("token-symlink")).expect("synthetic symlink");
    assert!(
        CredentialReference::capture(&home.join("token-symlink"), "https://one.example.test")
            .is_err()
    );
}

#[test]
fn unknown_store_is_never_adopted_or_overwritten() {
    let temporary = tempfile::tempdir().expect("isolated fixture home");
    let home = temporary
        .path()
        .canonicalize()
        .expect("real fixture directory");
    token(&home, "token");
    let container = NativeContainer::open(&home).expect("owned container");
    let path = container.root().join(CONNECTIONS_FILE);
    let original = b"{\"old_token\":\"synthetic-legacy\"}";
    std::fs::write(&path, original).expect("unrecognized synthetic document");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .expect("private fixture file");
    assert!(container.connection_profiles().is_err());
    assert!(container
        .save_connection_profile(0, None, input(&home, "New profile"))
        .is_err());
    assert_eq!(std::fs::read(&path).expect("preserved original"), original);
}

#[test]
fn edit_selection_and_duplicate_names_obey_catalog_revision() {
    let temporary = tempfile::tempdir().expect("isolated fixture home");
    let home = temporary
        .path()
        .canonicalize()
        .expect("real fixture directory");
    token(&home, "token");
    let container = NativeContainer::open(&home).expect("owned container");
    let first = container
        .save_connection_profile(0, None, input(&home, "Local review"))
        .expect("first profile");
    let id = first.profiles[0].id.clone();
    assert!(container
        .save_connection_profile(1, None, input(&home, "LOCAL REVIEW"))
        .is_err());
    let second = container
        .save_connection_profile(1, None, input(&home, "Remote review"))
        .expect("second profile");
    assert!(container.select_connection_profile(1, &id).is_err());
    let selected = container
        .select_connection_profile(second.revision, &id)
        .expect("explicit selection");
    assert_eq!(selected.selected_profile_id.as_deref(), Some(id.as_str()));
    let edited = container
        .save_connection_profile(selected.revision, Some(&id), input(&home, "Renamed review"))
        .expect("revision-pinned edit");
    assert_eq!(edited.profiles[0].id, id);
    assert_eq!(edited.profiles[0].revision, edited.revision);
    assert_eq!(edited.profiles.len(), 2);
    assert!(container
        .clear_connection_profile_selection(selected.revision)
        .is_err());
    let defaults = container
        .clear_connection_profile_selection(edited.revision)
        .expect("remember the default folder");
    assert!(defaults.selected_profile_id.is_none());
    assert_eq!(defaults.profiles, edited.profiles);
    assert_eq!(container.connection_profiles().unwrap(), defaults);
}

#[test]
fn startup_folders_survive_reopen_and_keep_the_existing_editor_selection() {
    let temporary = tempfile::tempdir().expect("isolated fixture home");
    let home = temporary
        .path()
        .canonicalize()
        .expect("real fixture directory");
    token(&home, "token");
    let container = NativeContainer::open_settings(&home).expect("owned settings");
    let remote = container
        .save_connection_profile(0, None, input(&home, "Review gateway"))
        .expect("saved gateway");
    let first_path = home.join("Desk");
    let first = container
        .add_local_backend_folder(remote.revision, first_path.clone())
        .expect("create private startup folder");
    let nested_parent = home.join("other");
    std::fs::create_dir(&nested_parent).expect("existing picker parent");
    let second_path = nested_parent.join("Desk");
    let second = container
        .add_local_backend_folder(first.revision, second_path.clone())
        .expect("different folder with the same basename");
    assert_eq!(second.selected_profile_id, remote.selected_profile_id);
    assert_eq!(second.profiles[1].name, "Desk");
    assert_eq!(second.profiles[2].name, "Desk (2)");
    assert_ne!(second.profiles[1].origin, second.profiles[2].origin);
    for (profile, path) in second.profiles[1..].iter().zip([&first_path, &second_path]) {
        assert_eq!(profile.local_state_dir.as_ref(), Some(path));
        assert!(profile.credential.is_none());
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    assert!(container
        .add_local_backend_folder(second.revision, first_path.join("."))
        .is_err());
    let default = container.root().join(LOCAL_BACKEND_DIR).join("embedded");
    assert!(container
        .add_local_backend_folder(second.revision, default.clone())
        .is_err());
    assert!(
        !default.exists(),
        "listing the default never provisions its state"
    );
    assert!(container
        .add_local_backend_folder(first.revision, home.join("Stale writer"))
        .is_err());
    assert!(!home.join("Stale writer").exists());
    drop(container);
    assert_eq!(
        NativeContainer::open_settings(&home)
            .expect("reopen same installation")
            .connection_profiles()
            .expect("saved folders persist"),
        second
    );
}

#[test]
fn startup_folder_add_preserves_permissions_and_refuses_linked_paths() {
    let temporary = tempfile::tempdir().expect("isolated fixture home");
    let home = temporary
        .path()
        .canonicalize()
        .expect("real fixture directory");
    let container = NativeContainer::open_settings(&home).expect("owned settings");
    let shared = home.join("shared");
    let linked = home.join("linked");
    std::fs::create_dir(&shared).expect("existing directory");
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755))
        .expect("public fixture permissions");
    std::os::unix::fs::symlink(&shared, &linked).expect("synthetic symlink");
    assert!(container
        .add_local_backend_folder(0, shared.clone())
        .is_err());
    assert!(container.add_local_backend_folder(0, linked).is_err());
    assert_eq!(
        std::fs::metadata(&shared).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert!(!container.root().join(CONNECTIONS_FILE).exists());
}

#[test]
fn corrupt_binding_permissions_and_record_limits_are_rejected_without_secrets() {
    let temporary = tempfile::tempdir().expect("isolated fixture home");
    let home = temporary
        .path()
        .canonicalize()
        .expect("real fixture directory");
    let path = token(&home, "token");
    let container = NativeContainer::open(&home).expect("owned container");
    assert!(CredentialReference::capture(&path, "http://remote.example.test").is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
        .expect("unsafe synthetic mode");
    assert!(CredentialReference::capture(&path, "http://127.0.0.1:8080").is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .expect("restore private fixture mode");
    let mut snapshot = ConnectionProfilesSnapshot::empty();
    for index in 0..MAX_PROFILES {
        snapshot = container
            .save_connection_profile(
                snapshot.revision,
                None,
                input(&home, &format!("Review {index}")),
            )
            .expect("bounded named records");
    }
    assert!(container
        .save_connection_profile(snapshot.revision, None, input(&home, "One too many"))
        .is_err());
    let mut body: serde_json::Value = serde_json::from_slice(
        &std::fs::read(container.root().join(CONNECTIONS_FILE)).expect("catalog bytes"),
    )
    .expect("current metadata");
    body["installation_marker"] = "different-installation".into();
    std::fs::write(
        container.root().join(CONNECTIONS_FILE),
        serde_json::to_vec(&body).expect("synthetic corrupt ownership"),
    )
    .expect("replace test metadata");
    assert!(container.connection_profiles().is_err());
}

#[test]
fn provisioning_is_exact_origin_and_accepts_rotation_only_explicitly() {
    use std::os::unix::fs::PermissionsExt;
    let temporary = tempfile::tempdir().expect("temporary home");
    let home_path = temporary
        .path()
        .canonicalize()
        .expect("physical temporary home");
    let container = NativeContainer::open_settings(&home_path).expect("settings installation");
    let token = home_path.join("native-token");
    std::fs::write(&token, "synthetic-native-token").expect("write token");
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600))
        .expect("private token");
    container
        .provision_credential_binding("http://127.0.0.1:8080", &token)
        .expect("provision binding");
    assert!(container
        .credential_binding("http://127.0.0.1:8081")
        .is_err());
    let previous = container
        .credential_binding("http://127.0.0.1:8080")
        .expect("exact binding");
    let replacement = home_path.join("replacement-token");
    std::fs::write(&replacement, "rotated-synthetic-token").expect("replacement");
    std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o600))
        .expect("private replacement");
    std::fs::rename(replacement, &token).expect("replace object");
    assert!(previous.open_verified("http://127.0.0.1:8080").is_err());
    assert!(container
        .credential_binding("http://127.0.0.1:8080")
        .is_err());
    container
        .provision_credential_binding("http://127.0.0.1:8080", &token)
        .expect("explicit rotation");
    assert!(container
        .credential_binding("http://127.0.0.1:8080")
        .is_ok());
    assert!(!container.root().join("default").exists());
}

#[test]
fn legacy_remote_profiles_deserialize_without_kind_and_roundtrip_local_profile() {
    let temporary = tempfile::tempdir().expect("isolated fixture home");
    let home = temporary
        .path()
        .canonicalize()
        .expect("real fixture directory");
    let token_path = token(&home, "remote-token");
    let reference = CredentialReference::capture(&token_path, "http://127.0.0.1:8080")
        .expect("remote reference");
    let id = "a".repeat(64);
    let legacy_json = serde_json::json!({
        "id": id,
        "revision": 1,
        "name": "Legacy Remote",
        "origin": "http://127.0.0.1:8080",
        "credential": reference,
    });
    let legacy_profile: GatewayProfile =
        serde_json::from_value(legacy_json).expect("legacy profile deserializes without kind");
    assert_eq!(legacy_profile.kind, BackendKind::Remote);
    assert!(legacy_profile.credential.is_some());
    assert!(legacy_profile.local_state_dir.is_none());

    let container = NativeContainer::open_settings(&home).expect("settings container");
    let saved = container
        .save_connection_profile(
            0,
            None,
            GatewayProfileInput::new_local("Embedded Mac".into(), None, None)
                .expect("valid local input"),
        )
        .expect("save local profile");
    assert_eq!(saved.profiles.len(), 1);
    let local = &saved.profiles[0];
    assert_eq!(local.kind, BackendKind::Local);
    assert!(local.credential.is_none());
    assert_eq!(
        local.origin,
        local_origin_for_profile(&local.id).expect("deterministic local origin")
    );
    let state_dir = local
        .local_state_dir
        .as_ref()
        .expect("provisioned state dir");
    assert_eq!(
        state_dir,
        &container.root().join(LOCAL_BACKEND_DIR).join(&local.id)
    );
    let metadata = std::fs::symlink_metadata(state_dir).expect("state dir metadata");
    assert!(metadata.is_dir());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
    let reloaded = container
        .connection_profiles()
        .expect("reload local profile");
    assert_eq!(reloaded, saved);
}

#[test]
fn datastore_folder_size_counts_nested_files_without_following_symlinks() {
    let temporary = tempfile::tempdir().expect("isolated fixture home");
    let home = temporary
        .path()
        .canonicalize()
        .expect("real fixture directory");
    let container = NativeContainer::open_settings(&home).expect("settings container");
    let datastore = container
        .ensure_local_backend_state_dir("embedded")
        .expect("private datastore folder");
    let nested = datastore.join("nested");
    std::fs::create_dir(&nested).expect("nested datastore folder");
    std::fs::write(datastore.join("root.data"), [0; 19]).expect("root file");
    std::fs::write(nested.join("nested.data"), [0; 23]).expect("nested file");
    let outside = home.join("outside");
    std::fs::create_dir(&outside).expect("directory outside datastore");
    std::fs::write(outside.join("unrelated.data"), [0; 128]).expect("unrelated file");
    std::os::unix::fs::symlink(&outside, datastore.join("linked"))
        .expect("symlink outside datastore");

    assert_eq!(
        NativeContainer::measure_local_backend_folder(&datastore, || false)
            .expect("measure selected folder"),
        42,
    );
    assert!(NativeContainer::measure_local_backend_folder(&datastore, || true).is_err());
    assert!(
        NativeContainer::measure_local_backend_folder(&datastore.join("linked"), || false).is_err()
    );
}

#[test]
fn local_backend_state_dir_isolation_rejects_symlinks_and_remote_token_reuse() {
    let temporary = tempfile::tempdir().expect("isolated fixture home");
    let home = temporary
        .path()
        .canonicalize()
        .expect("real fixture directory");
    let token_path = token(&home, "remote-token");
    let _ = token(&home, "token");
    let container = NativeContainer::open_settings(&home).expect("settings container");
    container
        .provision_credential_binding("http://127.0.0.1:8080", &token_path)
        .expect("provision remote credential");
    assert!(container.credential_binding(DEFAULT_LOCAL_ORIGIN).is_err());

    let base_dir = container
        .ensure_local_backend_state_dir("embedded")
        .expect("default local backend state dir")
        .parent()
        .expect("local-backend dir")
        .to_path_buf();
    let real_target = home.join("symlink-target");
    std::fs::create_dir(&real_target).expect("target dir");
    std::os::unix::fs::symlink(&real_target, base_dir.join("symlinked"))
        .expect("create symlinked profile dir");
    assert!(container
        .ensure_local_backend_state_dir("symlinked")
        .is_err());

    let local_snapshot = container
        .save_connection_profile(
            1,
            None,
            GatewayProfileInput::new_local(
                "Local Workspace".into(),
                Some(DEFAULT_LOCAL_ORIGIN.into()),
                None,
            )
            .expect("valid local profile"),
        )
        .expect("save local profile");
    assert!(container
        .save_connection_profile(
            local_snapshot.revision,
            Some(&local_snapshot.profiles[1].id),
            input(&home, "Cross-kind switch"),
        )
        .is_err());

    let reference = CredentialReference::capture(&token_path, "http://127.0.0.1:8080")
        .expect("remote reference");
    let mut raw: serde_json::Value = serde_json::from_slice(
        &std::fs::read(container.root().join(CONNECTIONS_FILE)).expect("catalog bytes"),
    )
    .expect("json catalog");
    raw["snapshot"]["profiles"][1]["credential"] =
        serde_json::to_value(reference).expect("serialize credential");
    std::fs::write(
        container.root().join(CONNECTIONS_FILE),
        serde_json::to_vec(&raw).expect("corrupt local profile with remote credential"),
    )
    .expect("write corrupt catalog");
    assert!(container.connection_profiles().is_err());
}
