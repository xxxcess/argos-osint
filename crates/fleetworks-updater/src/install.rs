use anyhow::{ensure, Context, Result};
use fleetworks_launch::{self as launch, Product, Registry, Release};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{self as unix, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn extract(archive: &Path, root: &Path, budget: u64, entry: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(File::open(archive)?)?;
    ensure!(zip.len() <= 4096, "Too many files");
    let mut left = budget;
    for i in 0..zip.len() {
        let mut item = zip.by_index(i)?;
        ensure!(
            item.name().len() <= 1024
                && !item.name().contains(['\\', '\0'])
                && Path::new(item.name())
                    .components()
                    .all(|p| matches!(p, Component::Normal(_))),
            "Unsafe member path"
        );
        let name = item
            .enclosed_name()
            .context("Archive path outside staging directory")?;
        let path = root.join(&name);
        let kind = item.unix_mode().unwrap_or_default() & 0o170000;
        ensure!(
            matches!(kind, 0 | 0o040000 | 0o100000),
            "Unsupported link or special file"
        );
        if item.is_dir() {
            fs::create_dir_all(path)?;
            continue;
        }
        ensure!(
            item.size() <= left,
            "Expanded size exceeds signed inventory"
        );
        fs::create_dir_all(path.parent().context("Invalid file")?)?;
        let mut file = File::create_new(&path)?;
        let size = item.size();
        let count = io::copy(&mut (&mut item).take(size + 1), &mut file)?;
        ensure!(count == size, "Corrupt ZIP entry");
        left -= count;
        file.set_permissions(fs::Permissions::from_mode(if name == entry {
            0o700
        } else {
            0o600
        }))?;
        file.sync_all()?;
    }
    ensure!(
        left == 0 && root.join(entry).is_file(),
        "Incomplete application package"
    );
    Ok(())
}
pub fn health(entry: &Path) -> Result<()> {
    let mut child = Command::new(entry)
        .arg("--health-check")
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Application health check failed");
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Application health check timed out")
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
pub fn exclusive(base: &Path) -> Result<File> {
    let lock = File::create(base.join("running.lock"))?;
    lock.try_lock()
        .context("Close the application before changing its installation")?;
    Ok(lock)
}
fn links(product: Product, base: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    let current = base.join("current");
    #[cfg(target_os = "linux")]
    let exe = product.executable();
    #[cfg(target_os = "macos")]
    {
        let app = product
            .entry()
            .components()
            .next()
            .context("Missing bundle")?
            .as_os_str()
            .to_owned();
        Ok(vec![(
            base.parent()
                .context("Missing Applications directory")?
                .join(&app),
            current.join(app),
        )])
    }
    #[cfg(target_os = "linux")]
    {
        let data = dirs::data_dir().context("Missing data directory")?;
        let mut paths = vec![(
            dirs::home_dir()
                .context("Missing home")?
                .join(".local/bin")
                .join(exe),
            current.join(product.entry()),
        )];
        for rel in [
            format!("applications/{exe}.desktop"),
            format!("icons/hicolor/scalable/apps/{exe}.svg"),
        ] {
            paths.push((data.join(&rel), current.join("share").join(rel)));
        }
        Ok(paths)
    }
}
fn switch(product: Product, base: &Path, active: Option<&Release>) -> Result<()> {
    let current = base.join("current");
    let links = links(product, base)?;
    for (path, target) in &links {
        if path.symlink_metadata().is_ok() {
            ensure!(
                path.read_link().ok().as_ref() == Some(target),
                "Another installation owns {}",
                path.display()
            )
        }
    }
    if let Some(release) = active {
        let temp = tempfile::tempdir_in(base)?;
        let link = temp.path().join("candidate");
        unix::symlink(base.join(&release.directory), &link)?;
        for (path, target) in links {
            fs::create_dir_all(path.parent().context("Missing shortcut directory")?)?;
            if path.symlink_metadata().is_err() {
                unix::symlink(target, path)?;
            }
        }
        fs::rename(link, current)?;
    } else {
        for (path, _) in links {
            if path.is_symlink() {
                fs::remove_file(path)?;
            }
        }
        if current.is_symlink() {
            fs::remove_file(current)?;
        }
    }
    Ok(())
}
pub fn commit(product: Product, base: &Path, old: &Registry, next: &Registry) -> Result<()> {
    // Stage the receipt in the inactive directory. A single rename then
    // publishes both the shortcut target and the corresponding launch state.
    // With no selector the root receipt retains the schema high-water mark.
    let receipt = if let Some(release) = &next.active {
        ensure!(
            release.directory.starts_with("release-")
                && release
                    .directory
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
            "Invalid staging name"
        );
        base.join(&release.directory).join("registry.json")
    } else {
        base.join("registry.json")
    };
    launch::atomic_json(&receipt, next)?;
    switch(product, base, next.active.as_ref())?;
    File::open(base)?.sync_all()?;
    for release in old.active.iter().chain(&old.previous) {
        if !next
            .active
            .iter()
            .chain(&next.previous)
            .any(|r| r.directory == release.directory)
            && release.directory.starts_with("release-")
            && release
                .directory
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            let dir = base.join(&release.directory);
            if dir.try_exists()? {
                fs::remove_dir_all(dir)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{exclusive, extract, health};
    use std::fs::{self, File};
    use std::io::Write;
    use std::path::Path;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    #[test]
    fn staged_extraction_is_bounded_and_link_free() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let archive = temp.path().join("package");
        for (name, size, link, ok) in [
            ("../escape", 4, false, false),
            ("/absolute", 4, false, false),
            ("bin/app", 3, false, false),
            ("bin/app", 4, true, false),
            ("bin/app", 4, false, true),
        ] {
            let stage = tempfile::tempdir_in(temp.path())?;
            let mut writer = ZipWriter::new(File::create(&archive)?);
            if link {
                writer.add_symlink(name, "../escape", SimpleFileOptions::default())?;
            } else {
                writer.start_file(name, SimpleFileOptions::default())?;
                writer.write_all(b"test")?;
            }
            writer.finish()?;
            assert_eq!(
                extract(&archive, stage.path(), size, Path::new("bin/app")).is_ok(),
                ok
            );
            assert!(!temp.path().join("escape").exists());
        }
        fs::write(&archive, "damaged")?;
        assert!(extract(&archive, temp.path(), 4, Path::new("bin/app")).is_err());
        Ok(())
    }

    #[test]
    fn running_and_failed_candidates_block_replacement() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let lock = File::create(temp.path().join("running.lock"))?;
        lock.lock_shared()?;
        assert!(exclusive(temp.path()).is_err());
        drop(lock);
        let _guard = exclusive(temp.path())?;
        assert!(health(Path::new("/usr/bin/false")).is_err());
        Ok(())
    }
}
