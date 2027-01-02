use anyhow::{ensure, Context, Result};
use fleetworks_launch::{self as launch, Product, Registry, Release};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{self as unix, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn extract(archive: File, root: &Path, budget: u64, entry: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(archive)?;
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
#[cfg(target_os = "linux")]
fn desktop_command(entry: &Path) -> Result<String> {
    let path = entry.to_str().context("Invalid application path")?;
    ensure!(
        entry.is_absolute() && !path.chars().any(char::is_control),
        "Invalid application path"
    );
    // Desktop Entry strings are unescaped once before parsing Exec's quoted
    // arguments. Literal percent signs must also survive field expansion.
    let mut command = String::from("Exec=\"");
    for ch in path.chars() {
        match ch {
            '\\' => command.push_str(r"\\\\"),
            '"' | '$' | '`' => {
                command.push_str(r"\\");
                command.push(ch);
            }
            '%' => command.push_str("%%"),
            _ => command.push(ch),
        }
    }
    command.push('"');
    Ok(command)
}

#[cfg(target_os = "linux")]
fn stage_desktop(product: Product, release: &Path, current: &Path) -> Result<()> {
    use std::io::Write;
    let exe = product.executable();
    let file = format!("{exe}.desktop");
    let template = release.join("share/applications").join(&file);
    let icon = release.join(format!("share/icons/hicolor/scalable/apps/{exe}.svg"));
    ensure!(
        icon.symlink_metadata()?.is_file() && template.symlink_metadata()?.is_file(),
        "Missing desktop assets"
    );
    let text = fs::read_to_string(template)?;
    let mut commands = text.lines().filter(|line| line.starts_with("Exec="));
    let expected = format!("Exec={exe}");
    ensure!(
        commands.next() == Some(expected.as_str()) && commands.next().is_none(),
        "Invalid desktop command"
    );
    let command = desktop_command(&current.join(product.entry()))?;
    let mut generated = String::new();
    for line in text.lines() {
        generated.push_str(if line == expected { &command } else { line });
        generated.push('\n');
    }
    // Keep the signed template intact. Rollback reuses the generated entry,
    // which lives beside the local receipt under the same atomic selector.
    let target = release.join(file);
    if let Ok(meta) = target.symlink_metadata() {
        ensure!(
            meta.is_file() && fs::read_to_string(&target)? == generated,
            "Conflicting desktop entry"
        );
        return Ok(());
    }
    let mut staged = tempfile::NamedTempFile::new_in(release)?;
    staged.write_all(generated.as_bytes())?;
    staged.as_file().sync_all()?;
    staged.persist_noclobber(target)?;
    Ok(())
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
        let desktop = format!("{exe}.desktop");
        paths.push((
            data.join("applications").join(&desktop),
            current.join(desktop),
        ));
        let icon = format!("icons/hicolor/scalable/apps/{exe}.svg");
        paths.push((data.join(&icon), current.join("share").join(icon)));
        Ok(paths)
    }
}
// Only replace an older shortcut when it points at this installation's
// original packaged desktop entry. A regular file or foreign link is never ours.
fn owned_link(path: &Path, target: &Path) -> Result<Option<PathBuf>> {
    let existing = match path.read_link() {
        Ok(link) => link,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => anyhow::bail!("Another installation owns {}", path.display()),
    };
    if existing != target {
        ensure!(
            target.extension().is_some_and(|ext| ext == "desktop")
                && existing
                    == target
                        .with_file_name("share")
                        .join("applications")
                        .join(target.file_name().context("Missing shortcut name")?),
            "Another installation owns {}",
            path.display()
        );
    }
    Ok(Some(existing))
}

fn switch(product: Product, base: &Path, active: Option<&Release>) -> Result<()> {
    let current = base.join("current");
    let links = links(product, base)?;
    for (path, target) in &links {
        owned_link(path, target)?;
    }
    if let Some(release) = active {
        #[cfg(target_os = "linux")]
        stage_desktop(product, &base.join(&release.directory), &current)?;
        let temp = tempfile::tempdir_in(base)?;
        let link = temp.path().join("candidate");
        unix::symlink(base.join(&release.directory), &link)?;
        for (path, target) in links {
            fs::create_dir_all(path.parent().context("Missing shortcut directory")?)?;
            match owned_link(&path, &target)? {
                Some(existing) if existing == target => continue,
                Some(_) => fs::remove_file(&path)?,
                None => {}
            }
            unix::symlink(target, path)?;
        }
        fs::rename(link, current)?;
    } else {
        for (path, target) in links {
            if owned_link(&path, &target)?.is_some() {
                fs::remove_file(path)?;
            }
        }
        if current.is_symlink() {
            fs::remove_file(current)?;
        }
    }
    Ok(())
}

pub(super) fn next_registry(old: &Registry, candidate: Release) -> Registry {
    let previous = if old
        .active
        .as_ref()
        .is_some_and(|active| active.version == candidate.version)
    {
        old.previous.clone()
    } else {
        old.active.clone()
    };
    Registry {
        highest_schema: candidate.schema,
        active: Some(candidate),
        previous,
    }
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

    #[cfg(target_os = "linux")]
    #[test]
    fn shortcut_quotes_exec_and_preserves_packaged_assets() -> anyhow::Result<()> {
        use super::{desktop_command, stage_desktop, Product};
        let root = tempfile::tempdir()?;
        let release = root.path();
        let file = "fleetworks-bbk.desktop";
        let template = release.join("share/applications").join(file);
        let icon = release.join("share/icons/hicolor/scalable/apps/fleetworks-bbk.svg");
        fs::create_dir_all(release.join("share/applications"))?;
        fs::create_dir_all(release.join("share/icons/hicolor/scalable/apps"))?;
        let original = "[Desktop Entry]\nExec=fleetworks-bbk\nTerminal=false\n";
        fs::write(&template, original)?;
        let current = Path::new(r#"/Apps "odd" 50% $HOME `test` \\current"#);
        let stage = || stage_desktop(Product::Bbk, release, current);
        assert!(stage().is_err());
        fs::write(&icon, "<svg/>")?;
        stage()?;
        stage()?;
        let expected =
            r#"Exec="/Apps \\"odd\\" 50%% \\$HOME \\`test\\` \\\\\\\\current/bin/fleetworks-bbk""#;
        assert_eq!(
            fs::read_to_string(release.join(file))?,
            original.replace("Exec=fleetworks-bbk", expected)
        );
        assert_eq!(fs::read_to_string(&template)?, original);
        assert!(desktop_command(Path::new("/Apps\nExec=other")).is_err());
        assert!(desktop_command(Path::new("relative")).is_err());
        fs::write(release.join(file), "another installation")?;
        assert!(stage().is_err());
        assert_eq!(
            fs::read_to_string(release.join(file))?,
            "another installation"
        );
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn shortcuts_recognize_only_this_installations_links() -> anyhow::Result<()> {
        use super::{owned_link, unix};
        let root = tempfile::tempdir()?;
        let shortcut = root.path().join("app.desktop");
        let target = root.path().join("current/app.desktop");
        assert!(owned_link(&shortcut, &target)?.is_none());
        for path in [
            target.clone(),
            root.path().join("current/share/applications/app.desktop"),
        ] {
            unix::symlink(&path, &shortcut)?;
            assert_eq!(owned_link(&shortcut, &target)?, Some(path));
            fs::remove_file(&shortcut)?;
        }
        unix::symlink("/elsewhere/app.desktop", &shortcut)?;
        assert!(owned_link(&shortcut, &target).is_err());
        fs::remove_file(&shortcut)?;
        fs::write(&shortcut, "another installation")?;
        assert!(owned_link(&shortcut, &target).is_err());
        assert_eq!(fs::read_to_string(shortcut)?, "another installation");
        Ok(())
    }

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
                extract(
                    File::open(&archive)?,
                    stage.path(),
                    size,
                    Path::new("bin/app")
                )
                .is_ok(),
                ok
            );
            assert!(!temp.path().join("escape").exists());
        }
        fs::write(&archive, "damaged")?;
        assert!(extract(File::open(&archive)?, temp.path(), 4, Path::new("bin/app")).is_err());
        Ok(())
    }

    #[test]
    fn running_and_failed_candidates_block_replacement() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let lock = File::create(temp.path().join("running.lock"))?;
        lock.lock_shared()?;
        assert!(exclusive(temp.path()).is_err());
        // A concurrent subprocess may briefly inherit the descriptor until exec.
        lock.unlock()?;
        drop(lock);
        let _guard = exclusive(temp.path())?;
        assert!(health(Path::new("/usr/bin/false")).is_err());
        Ok(())
    }
}
