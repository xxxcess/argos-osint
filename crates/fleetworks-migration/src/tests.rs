use super::*;
use fleetworks_bbk_engine::GameState;
use fleetworks_contracts::bbk::{GameMode, RosterEntry, Ruleset, SimulationConfig, UnitKind};
use fleetworks_contracts::watch::{Kind, Observation};
use serde_json::json;

fn empty(product: Product) -> Snapshot {
    Snapshot {
        source: "deployment".into(),
        workspace: "workspace".into(),
        owner: "local".into(),
        product,
        tables: product
            .tables()
            .iter()
            .map(|&table| (table.to_owned(), vec![]))
            .collect(),
    }
}

fn game() -> Snapshot {
    recorded_game(4, GameMode::Classic)
}

fn recorded_game(version: u16, mode: GameMode) -> Snapshot {
    let mut snapshot = empty(Product::Bbk);
    let p1 = [RosterEntry::new(UnitKind::Knight, false)];
    let p2 = [RosterEntry::new(UnitKind::Bomber, true)];
    let (initial, mut events) = if version == 4 {
        GameState::new_with_simulation(
            &p1,
            &p2,
            3,
            SimulationConfig {
                mode,
                initial_hour: 0,
            },
        )
    } else {
        GameState::new(Ruleset::for_version(version).unwrap(), &p1, &p2, 3)
    };
    let (paused, pause_events) = initial.pause().unwrap();
    events.extend(pause_events);
    snapshot.tables.insert(
        "bbk_session".into(),
        vec![json!({
            "id":"S1", "owner":"local", "created_at":"2026-12-20",
            "revision":paused.revision, "ruleset":paused.ruleset,
            "engine":paused.engine, "state_schema":paused.schema,
            "state_json":serde_json::to_string(&paused).unwrap()
        })],
    );
    snapshot.tables.insert(
        "bbk_turn".into(),
        vec![json!({
            "id":"S1/0", "session":"S1", "turn":0, "ruleset":initial.ruleset,
            "engine":initial.engine, "state_schema":initial.schema,
            "revision":initial.revision, "state_json":serde_json::to_string(&initial).unwrap(),
            "state_hash":initial.canonical_hash()
        })],
    );
    snapshot.tables.insert(
        "bbk_event".into(),
        events
            .iter()
            .map(|event| {
                json!({
                    "id":format!("S1/{:012}",event.seq), "session":"S1", "seq":event.seq,
                    "revision":event.revision, "turn":event.turn,
                    "payload":serde_json::to_string(event).unwrap()
                })
            })
            .collect(),
    );
    snapshot
}

#[test]
fn interrupted_backup_retries_and_rollback_keeps_original() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("private");
    let snapshot = game();
    let receipt = Lease::acquire(&dir)?.backup(&snapshot)?;
    let lease = Lease::acquire(&dir)?;
    assert!(Lease::acquire(&dir).is_err());
    assert_eq!(lease.active(Product::Bbk)?, None);
    lease.publish(&snapshot, &receipt)?;
    fs::remove_file(dir.join(".bbk-migrated"))?;
    lease.publish(&snapshot, &receipt)?;
    assert!(dir.join(".bbk-migrated").is_file());
    assert_eq!(lease.active(Product::Bbk)?, Some(receipt.revision.clone()));
    let db = lease.store(Product::Bbk)?;
    let (hash, state): (String, String) = db.query_row(
        "SELECT hash,state FROM frames WHERE game='S1' ORDER BY revision LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(hash, snapshot.tables["bbk_turn"][0]["state_hash"]);
    assert_eq!(
        serde_json::from_str::<GameState>(&state)?.canonical_hash(),
        hash
    );
    lease.rollback_bbk(&snapshot)?;
    lease.finish_rollback()?;
    assert_eq!(lease.active(Product::Bbk)?, None);
    assert!(!dir.join(".bbk-migrated").exists());
    assert_eq!(
        fs::read(dir.join(format!("backup-v1-{}.json", receipt.revision)))?,
        serde_json::to_vec(&snapshot)?
    );
    lease.publish(&snapshot, &receipt)?;
    Ok(())
}

#[test]
fn newer_progress_blocks_rollback_even_after_retries() -> Result<()> {
    let root = tempfile::tempdir()?;
    let lease = Lease::acquire(&root.path().join("private"))?;
    let source = game();
    let receipt = lease.backup(&source)?;
    lease.publish(&source, &receipt)?;
    let db = lease.store(Product::Bbk)?;
    db.execute("UPDATE matches SET head=head+1 WHERE id='S1'", [])?;
    lease.publish(&source, &receipt)?;
    assert!(lease.rollback_bbk(&source).is_err());
    assert_eq!(lease.active(Product::Bbk)?, Some(receipt.revision));
    Ok(())
}

#[test]
fn duplicate_identity_aborts_the_whole_import() -> Result<()> {
    let root = tempfile::tempdir()?;
    let lease = Lease::acquire(&root.path().join("private"))?;
    let db = lease.store(Product::Bbk)?;
    db.execute_batch(include_str!("../../fleetworks-bbk-contracts/schema.sql"))?;
    db.execute(
        "INSERT INTO matches(id,head,resumable,perspectives) VALUES('S1',42,1,3)",
        [],
    )?;
    let source = game();
    let receipt = lease.backup(&source)?;
    assert!(lease.publish(&source, &receipt).is_err());
    assert_eq!(lease.active(Product::Bbk)?, None);
    assert_eq!(
        db.query_row("SELECT head FROM matches", [], |r| r.get::<_, i64>(0))?,
        42
    );
    Ok(())
}

#[test]
fn empty_store_corrupt_backup_and_foreign_owner_fail_safely() -> Result<()> {
    let root = tempfile::tempdir()?;
    let lease = Lease::acquire(&root.path().join("private"))?;
    let source = empty(Product::Bbk);
    let receipt = lease.backup(&source)?;
    lease.publish(&source, &receipt)?;
    lease.rollback_bbk(&source)?;
    lease.finish_rollback()?;
    fs::write(
        lease
            .dir
            .join(format!("backup-v1-{}.json", receipt.revision)),
        b"damaged",
    )?;
    assert!(lease.publish(&source, &receipt).is_err());
    assert!(lease.backup(&source).is_err());
    let mut source = game();
    source.owner = "other".into();
    assert!(lease.backup(&source).is_err());
    source.owner = "local".into();
    source.tables.get_mut("bbk_turn").unwrap()[0]["state_hash"] = json!("wrong");
    assert!(lease.backup(&source).is_err());
    Ok(())
}

#[test]
fn independent_warning_ring_preserves_gaps_and_review() -> Result<()> {
    let root = tempfile::tempdir()?;
    let lease = Lease::acquire(&root.path().join("private"))?;
    let mut source = empty(Product::Vigil);
    source.tables.insert(
        "watch_head".into(),
        vec![json!({"id":"local","last_id":77,"next_slot":1,"next_warning":1})],
    );
    let event = Observation {
        id: 77,
        kind: Kind::Gap,
        warning: Some("Partial coverage".into()),
        ..Default::default()
    };
    source.tables.insert("watch_entry".into(),[false,true].into_iter().map(|warning_ring|json!({"owner":"local","id":format!("local/{warning_ring}"),"warning_ring":warning_ring,"is_warning":true,"reviewed":true,"observation_id":77,"payload":serde_json::to_string(&event).unwrap()})).collect());
    let receipt = lease.backup(&source)?;
    lease.publish(&source, &receipt)?;
    assert_eq!(lease.active(Product::Vigil)?, None);
    lease.publish(&source, &receipt)?;
    let db = lease.store(Product::Vigil)?;
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM retained WHERE id=77 AND reviewed",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        1
    );
    assert_eq!(receipt.counts["watch_entry"], 2);
    Ok(())
}

#[test]
fn recorded_versions_survive_and_control_is_read_only() -> Result<()> {
    let root = tempfile::tempdir()?;
    for version in 1..=4 {
        let mode = if version == 4 {
            GameMode::Control
        } else {
            GameMode::Classic
        };
        let source = recorded_game(version, mode);
        let lease = Lease::acquire(&root.path().join(version.to_string()))?;
        let receipt = lease.backup(&source)?;
        lease.publish(&source, &receipt)?;
        let db = lease.store(Product::Bbk)?;
        let (resumable,view,state):(bool,u8,String)=db.query_row(
            "SELECT resumable,perspectives,state FROM matches JOIN frames ON id=game AND head=revision",
            [],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))
        )?;
        assert_eq!(resumable, mode == GameMode::Classic);
        assert_eq!(view, 3);
        assert_eq!(serde_json::from_str::<GameState>(&state)?.ruleset, version);
    }
    Ok(())
}

#[test]
fn damaged_journal_cannot_redirect_rollback_to_an_unrelated_match() -> Result<()> {
    let root = tempfile::tempdir()?;
    let lease = Lease::acquire(&root.path().join("private"))?;
    let db = lease.store(Product::Bbk)?;
    db.execute_batch(include_str!("../../fleetworks-bbk-contracts/schema.sql"))?;
    db.execute(
        "INSERT INTO matches(id,head,resumable,perspectives) VALUES('other',8,1,3)",
        [],
    )?;
    let source = game();
    let receipt = lease.backup(&source)?;
    lease.publish(&source, &receipt)?;
    db.execute(
        "UPDATE legacy_record SET id='other' WHERE kind='bbk_session'",
        [],
    )?;
    assert!(lease.rollback_bbk(&source).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM matches", [], |r| r.get::<_, i64>(0))?,
        2
    );
    assert_eq!(lease.active(Product::Bbk)?, Some(receipt.revision));
    Ok(())
}

#[test]
fn interruption_after_projection_removal_can_resume_without_deleting_new_games() -> Result<()> {
    let root = tempfile::tempdir()?;
    let lease = Lease::acquire(&root.path().join("private"))?;
    let source = game();
    let receipt = lease.backup(&source)?;
    lease.publish(&source, &receipt)?;
    lease.rollback_bbk(&source)?;
    assert!(lease.dir.join(".bbk-migrated").exists());
    let db = lease.store(Product::Bbk)?;
    db.execute(
        "INSERT INTO matches(id,head,resumable,perspectives) VALUES('S1',29,1,3)",
        [],
    )?;
    lease.rollback_bbk(&source)?;
    lease.finish_rollback()?;
    assert_eq!(
        db.query_row("SELECT head FROM matches WHERE id='S1'", [], |row| row
            .get::<_, i64>(0))?,
        29
    );
    Ok(())
}

#[test]
fn rollback_rechecks_backup_and_player_even_when_changed_flag_is_lost() -> Result<()> {
    let root = tempfile::tempdir()?;
    let lease = Lease::acquire(&root.path().join("private"))?;
    let source = game();
    let receipt = lease.backup(&source)?;
    lease.publish(&source, &receipt)?;
    let backup = lease.backup_path(&receipt.revision);
    let bytes = fs::read(&backup)?;
    fs::write(&backup, b"truncated")?;
    assert!(lease.rollback_bbk(&source).is_err());
    assert_eq!(fs::read(&backup)?, b"truncated");
    fs::write(&backup, bytes)?;
    let db = lease.store(Product::Bbk)?;
    db.execute_batch("UPDATE matches SET perspectives=0; UPDATE migration SET changed=0;")?;
    assert!(lease.rollback_bbk(&source).is_err());
    assert_eq!(lease.active(Product::Bbk)?, Some(receipt.revision));
    Ok(())
}

#[cfg(unix)]
#[test]
fn trusted_parent_alias_works_but_managed_links_are_rejected() -> Result<()> {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir()?;
    let physical = root.path().join("physical");
    fs::create_dir(&physical)?;
    let alias = root.path().join("alias");
    symlink(&physical, &alias)?;
    let dir = alias.join("workspace");
    let source = game();
    let lease = Lease::acquire(&dir)?;
    let receipt = lease.backup(&source)?;
    lease.publish(&source, &receipt)?;
    assert_eq!(lease.active(Product::Bbk)?, Some(receipt.revision));
    let linked = alias.join("linked-workspace");
    symlink(&dir, &linked)?;
    drop(lease);
    assert!(Lease::acquire(&linked).is_err());

    let db = dir.join("classic.sqlite3");
    let saved = dir.join("original.sqlite3");
    fs::rename(&db, &saved)?;
    symlink(&saved, &db)?;
    let lease = Lease::acquire(&dir)?;
    assert!(lease.active(Product::Bbk).is_err());
    Ok(())
}
