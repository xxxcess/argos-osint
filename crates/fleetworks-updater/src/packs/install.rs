//! Materialize two authenticated inventories in a fresh private release.
//! The caller owns the exclusive lock, archive authentication and selector.
use super::Pack;
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

const WORKER: &str = "bin/fleetworks-assistant-bert";
const LISTENER: &str = "bin/fleetworks-assistant-bert-listener";

struct Layout {
    host: &'static str,
    manifest: &'static str,
    resources: &'static str,
    linux: bool,
}

impl Layout {
    fn new(target: &str) -> Result<Self> {
        match target {
            "x86_64-unknown-linux-gnu" => Ok(Self {
                linux: true,
                host: "bin/argos-api-host",
                manifest: "share/fleetworks/fleetworks-manifest.json",
                resources: "share/fleetworks/resources/",
            }),
            "x86_64-apple-darwin" | "aarch64-apple-darwin" => Ok(Self {
                linux: false,
                host: "Contents/MacOS/argos-api-host",
                manifest: "Contents/Resources/fleetworks-manifest.json",
                resources: "Contents/Resources/",
            }),
            _ => anyhow::bail!("Unsupported pack target"),
        }
    }

    // Mirror scripts/fleetworks_qa_pack.py::allowed_file, including versioned
    // ELF sonames. Components have already passed the ASCII path allowlist.
    fn library(&self, path: &str) -> bool {
        let Some(name) = path.strip_prefix("lib/lib") else {
            return false;
        };
        if name.contains('/') {
            return false;
        }
        if self.linux {
            name.rsplit_once(".so").is_some_and(|(stem, suffix)| {
                !stem.is_empty()
                    && (suffix.is_empty()
                        || suffix.strip_prefix('.').is_some_and(|version| {
                            version
                                .split('.')
                                .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                        }))
            })
        } else {
            name.strip_suffix(".dylib")
                .is_some_and(|stem| !stem.is_empty())
        }
    }

    fn owner(&self, name: &str) -> Option<(&'static str, bool)> {
        if name == self.host {
            return Some(("embedded", true));
        }
        if name == self.manifest {
            return Some(("assistant", false));
        }
        match name.strip_prefix(self.resources)? {
            "datasets/argos_actors.csv"
            | "datasets/native-defaults.json"
            | "datasets/argos_atlas_strategic_domains_v2.csv"
            | "models/dense/analysis-deep-sets.json"
            | "models/vigil/v1.json" => Some(("embedded", false)),
            path => match path.strip_prefix("inbox-qa-pack/")? {
                WORKER | LISTENER => Some(("assistant", true)),
                "manifest.json"
                | "model/generator/config.json"
                | "model/generator/merges.txt"
                | "model/generator/vocab.json"
                | "model/generator/model.safetensors"
                | "licenses/torch-LICENSE" => Some(("assistant", false)),
                name if self.library(name)
                    || name
                        .strip_prefix("licenses/torch-NOTICE")
                        .is_some_and(|suffix| !suffix.contains(['/', '+'])) =>
                {
                    Some(("assistant", false))
                }
                _ => None,
            },
        }
    }

    fn verify_pair(&self, dir: &Path, embedded: &Pack, assistant: &Pack) -> Result<()> {
        let qa = format!("{}inbox-qa-pack", self.resources);
        let inner = format!("{qa}/manifest.json");
        let pin = assistant
            .files
            .get(&inner)
            .context("Missing Assistant manifest")?;
        let host = embedded
            .files
            .get(self.host)
            .context("Missing Embedded companion")?;
        ensure!(
            assistant
                .files
                .get(self.manifest)
                .is_some_and(|p| p.bytes <= 256 * 1024)
                && pin.bytes <= 64 * 1024,
            "Invalid manifest size"
        );
        for path in ["datasets/argos_actors.csv", "datasets/native-defaults.json"] {
            ensure!(
                embedded
                    .files
                    .contains_key(&format!("{}{path}", self.resources)),
                "Incomplete Embedded datasets"
            );
        }
        for path in [
            WORKER,
            "model/generator/config.json",
            "model/generator/merges.txt",
            "model/generator/vocab.json",
            "model/generator/model.safetensors",
        ] {
            ensure!(
                assistant.files.contains_key(&format!("{qa}/{path}")),
                "Incomplete Assistant pack"
            );
        }
        let native: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join(self.manifest))?)?;
        let worker: serde_json::Value = serde_json::from_slice(&fs::read(dir.join(&inner))?)?;
        let bundle = &native["inbox_qa_pack"];
        ensure!(
            native["format"] == "fleetworks-native-2"
                && native["version"] == embedded.version
                && native["revision"] == embedded.revision
                && native["target"] == embedded.target
                && native["companion"]["relative_path"] == self.host
                && native["companion"]["sha256"] == host.sha256
                && bundle["relative_path"] == qa
                && bundle["model_target"] == "gpt2-small"
                && bundle["manifest_sha256"] == pin.sha256
                && worker["target"] == embedded.target
                && worker["protocol"] == 1,
            "Incompatible offline pack manifests"
        );
        for (name, file) in embedded.files.iter().chain(&assistant.files) {
            if name != self.manifest {
                ensure!(
                    native["files"][name.as_str()] == file.sha256,
                    "Native pack pin mismatch"
                );
            }
            if file.owner == "assistant" && name != self.manifest && name != &inner {
                let relative = &name[qa.len() + 1..];
                ensure!(
                    worker["files"][relative] == file.sha256,
                    "Assistant pack pin mismatch"
                );
            }
        }
        let pins = worker["files"]
            .as_object()
            .context("Missing Assistant pins")?;
        let native_pins = native["files"].as_object().context("Missing native pins")?;
        ensure!(
            pins.len() <= 32
                && pins.len() + 2 == assistant.files.len()
                && native_pins
                    .keys()
                    .filter(|path| self.owner(path).is_some())
                    .count()
                    + 1
                    == embedded.files.len() + assistant.files.len(),
            "Incomplete offline pack inventory"
        );
        Ok(())
    }
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate(pack: &Pack, layout: &Layout, paths: &mut BTreeSet<String>) -> Result<()> {
    ensure!(
        pack.version.len() <= 160
            && semver::Version::parse(&pack.version)?.build.is_empty()
            && hex(&pack.revision, 40)
            && !pack.revision.trim_matches('0').is_empty()
            && hex(&pack.sha256, 64)
            && pack.signature == format!("{}-{}-{}.zip", pack.product, pack.version, pack.target)
            && (1..=2 << 30).contains(&pack.bytes)
            && (1..=4 << 30).contains(&pack.unpacked_bytes)
            && (1..=128).contains(&pack.files.len()),
        "Invalid pack identity or size"
    );
    let mut remaining = pack.unpacked_bytes;
    for (name, file) in &pack.files {
        ensure!(
            name.len() <= 1024
                && name.split('/').all(|part| {
                    !matches!(part, "" | "." | "..")
                        && part.len() <= 255
                        && part
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
                })
                && paths.insert(name.to_ascii_lowercase()),
            "Unsafe or duplicate pack path"
        );
        ensure!(
            file.owner == pack.product
                && file.version == pack.version
                && layout.owner(name) == Some((file.owner.as_str(), file.executable))
                && hex(&file.sha256, 64)
                && file.bytes > 0,
            "Invalid pack member"
        );
        remaining = remaining
            .checked_sub(file.bytes)
            .context("Pack exceeds signed size")?;
    }
    ensure!(remaining == 0, "Incomplete pack size");
    Ok(())
}

fn extract(dir: &Path, pack: &Pack, path: &Path) -> Result<()> {
    ensure!(path.symlink_metadata()?.is_file(), "Invalid pack archive");
    let mut source = File::open(path)?;
    ensure!(
        source.metadata()?.len() == pack.bytes,
        "Archive size changed"
    );
    // The pack producer emits single-disk ZIPs without comments. Compare the
    // original count too, since ZipArchive indexes duplicate names only once.
    let mut footer = [0u8; 22];
    source.seek(SeekFrom::End(-22))?;
    source.read_exact(&mut footer)?;
    ensure!(
        &footer[..8] == b"PK\x05\x06\0\0\0\0"
            && footer[20..] == [0; 2]
            && footer[8..10] == footer[10..12]
            && u16::from_le_bytes([footer[10], footer[11]]) as usize == pack.files.len(),
        "Unexpected ZIP directory"
    );
    let mut archive = zip::ZipArchive::new(source)?;
    ensure!(
        archive.offset() == 0
            && archive.len() == pack.files.len()
            && !archive.has_overlapping_files()?,
        "Invalid pack ZIP layout"
    );
    let mut buffer = vec![0u8; 128 * 1024];
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let name = entry.name();
        let member = pack.files.get(name).context("Undeclared pack member")?;
        let mode = if member.executable {
            0o100755
        } else {
            0o100644
        };
        ensure!(
            entry.name_raw() == name.as_bytes()
                && !entry.encrypted()
                && entry.unix_mode() == Some(mode)
                && entry.size() == member.bytes,
            "Invalid pack member type, permissions or size"
        );
        let dest = dir.join(name);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dest.parent().context("Missing directory")?)?;
        let mut out = File::create_new(&dest)?;
        let mut digest = Sha256::new();
        let mut input = entry.take(member.bytes + 1);
        loop {
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            ensure!(input.limit() > 0, "Excess pack member data");
            out.write_all(&buffer[..count])?;
            digest.update(&buffer[..count]);
        }
        ensure!(
            input.limit() == 1 && format!("{:x}", digest.finalize()) == member.sha256,
            "Corrupt pack member"
        );
        out.set_permissions(fs::Permissions::from_mode(if member.executable {
            0o700
        } else {
            0o600
        }))?;
        out.sync_all()?;
    }
    Ok(())
}

pub(super) fn install(root: &Path, packages: &[Pack], archives: &[PathBuf]) -> Result<PathBuf> {
    let [first, second] = packages else {
        anyhow::bail!("Expected both offline packs")
    };
    let (embedded, assistant) = match (first.product.as_str(), second.product.as_str()) {
        ("embedded", "assistant") => (first, second),
        ("assistant", "embedded") => (second, first),
        _ => anyhow::bail!("Invalid offline pack products"),
    };
    ensure!(
        archives.len() == 2
            && first.version == second.version
            && first.revision == second.revision
            && first.target == second.target
            && root.symlink_metadata()?.is_dir(),
        "Mismatched offline pack pair"
    );
    let layout = Layout::new(&first.target)?;
    let mut paths = BTreeSet::new();
    for package in packages {
        validate(package, &layout, &mut paths)?;
    }
    let stage = tempfile::Builder::new()
        .prefix("release-")
        .tempdir_in(root)?;
    fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o700))?;
    let mut dirs = BTreeSet::new();
    for (package, archive) in packages.iter().zip(archives) {
        extract(stage.path(), package, archive)?;
        for name in package.files.keys() {
            dirs.extend(Path::new(name).ancestors().skip(1));
        }
    }
    layout.verify_pair(stage.path(), embedded, assistant)?;
    for dir in dirs.into_iter().rev() {
        File::open(stage.path().join(dir))?.sync_all()?;
    }
    File::open(root)?.sync_all()?;
    Ok(stage.keep())
}

#[cfg(test)]
mod tests {
    use super::super::Member;
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;
    use zip::{write::SimpleFileOptions, ZipWriter};

    const LINUX: &str = "x86_64-unknown-linux-gnu";
    const VERSION: &str = "1.0.0";
    const REVISION: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn digest(data: &[u8]) -> String {
        format!("{:x}", Sha256::digest(data))
    }

    fn fixture(dir: &Path, target: &str) -> Result<(Vec<Pack>, Vec<PathBuf>)> {
        let layout = Layout::new(target)?;
        let qa = format!("{}inbox-qa-pack", layout.resources);
        let mut data = BTreeMap::from([(layout.host.to_owned(), b"host".to_vec())]);
        for path in ["datasets/argos_actors.csv", "datasets/native-defaults.json"] {
            data.insert(format!("{}{path}", layout.resources), b"dataset".to_vec());
        }
        let mut pins = BTreeMap::new();
        for path in [
            WORKER,
            "model/generator/config.json",
            "model/generator/merges.txt",
            "model/generator/vocab.json",
            "model/generator/model.safetensors",
            if layout.linux {
                "lib/libruntime.so.1.2"
            } else {
                "lib/libruntime.dylib"
            },
        ] {
            data.insert(format!("{qa}/{path}"), path.as_bytes().to_vec());
            pins.insert(path, digest(path.as_bytes()));
        }
        let inner = serde_json::to_vec(&json!({"target":target,"protocol":1,"files":pins}))?;
        data.insert(format!("{qa}/manifest.json"), inner.clone());
        let files: BTreeMap<_, _> = data
            .iter()
            .map(|(name, bytes)| (name, digest(bytes)))
            .collect();
        let manifest = json!({
            "format": "fleetworks-native-2", "version": VERSION, "revision": REVISION,
            "target":target, "files": files,
            "companion":{"relative_path":layout.host,"sha256":digest(b"host")},
            "inbox_qa_pack":{"relative_path":qa,"manifest_sha256":digest(&inner),"model_target":"gpt2-small"},
        });
        data.insert(layout.manifest.to_owned(), serde_json::to_vec(&manifest)?);
        let mut packages = Vec::new();
        let mut paths = Vec::new();
        for product in ["assistant", "embedded"] {
            let signature = format!("{product}-{VERSION}-{target}.zip");
            let path = dir.join(&signature);
            let mut zip = ZipWriter::new(File::create_new(&path)?);
            let mut files = BTreeMap::new();
            for (name, bytes) in &data {
                let (owner, executable) = layout.owner(name).unwrap();
                if owner != product {
                    continue;
                }
                zip.start_file(
                    name,
                    SimpleFileOptions::default().unix_permissions(if executable {
                        0o755
                    } else {
                        0o644
                    }),
                )?;
                zip.write_all(bytes)?;
                files.insert(
                    name.clone(),
                    Member {
                        owner: product.into(),
                        version: VERSION.into(),
                        executable,
                        bytes: bytes.len() as u64,
                        sha256: digest(bytes),
                    },
                );
            }
            zip.finish()?;
            packages.push(Pack {
                product: product.into(),
                version: VERSION.into(),
                revision: REVISION.into(),
                target: target.into(),
                signature,
                sha256: digest(&fs::read(&path)?),
                bytes: path.metadata()?.len(),
                unpacked_bytes: files.values().map(|m| m.bytes).sum(),
                files,
            });
            paths.push(path);
        }
        Ok((packages, paths))
    }

    #[test]
    fn native_library_names_are_platform_specific() -> Result<()> {
        let linux = Layout::new(LINUX)?;
        let mac = Layout::new("x86_64-apple-darwin")?;
        assert!(linux.library("lib/libtorch_cpu.so.1.2"));
        assert!(!linux.library("lib/libtorch_cpu.so.1."));
        assert!(!mac.library("lib/libtorch_cpu.so"));
        assert!(mac.library("lib/libtorch_cpu.dylib"));
        assert!(!linux.library("lib/libtorch_cpu.dylib"));
        Ok(())
    }

    #[test]
    fn layout_and_private_executables_survive_extraction() -> Result<()> {
        for target in [LINUX, "aarch64-apple-darwin", "x86_64-apple-darwin"] {
            let dir = tempfile::tempdir()?;
            let (pair, paths) = fixture(dir.path(), target)?;
            let stage = install(dir.path(), &pair, &paths)?;
            let layout = Layout::new(target)?;
            for exe in [
                layout.host.to_owned(),
                format!("{}inbox-qa-pack/{WORKER}", layout.resources),
            ] {
                assert_eq!(
                    stage.join(exe).metadata()?.permissions().mode() & 0o777,
                    0o700
                );
            }
            assert_eq!(
                stage.join(layout.manifest).metadata()?.permissions().mode() & 0o777,
                0o600
            );
            assert_ne!(install(dir.path(), &pair, &paths)?, stage);
            assert_eq!(fs::read(stage.join(layout.host))?, b"host");
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn corrupt_second_pack_retains_previous_selector_and_cleans_stage() -> Result<()> {
        use super::super::{activate, discover};
        let dir = tempfile::tempdir()?;
        let base = dir.path();
        let (mut pair, paths) = fixture(base, LINUX)?;
        let active = activate(base, &pair, &paths)?;
        let selector = fs::read(base.join("active.json"))?;
        let before = fs::read_dir(base)?.count();
        assert_eq!(discover(base, VERSION, REVISION)?, Some(active.clone()));
        assert!(discover(base, "2.0.0", REVISION)?.is_none());
        pair[1].files.get_mut("bin/argos-api-host").unwrap().sha256 = "a".repeat(64);
        assert!(activate(base, &pair, &paths).is_err());
        assert_eq!(fs::read_dir(base)?.count(), before);
        assert_eq!(fs::read(base.join("active.json"))?, selector);
        assert_eq!(discover(base, VERSION, REVISION)?, Some(active));
        Ok(())
    }

    #[test]
    fn rejects_unsafe_paths_case_aliases_misownership_and_mismatched_identity() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut pair, paths) = fixture(dir.path(), LINUX)?;
        let pack = &mut pair[0];
        let lib = "share/fleetworks/resources/inbox-qa-pack/lib";
        let name = format!("{lib}/libruntime.so.1.2");
        for other in [
            "../escape",
            "/absolute",
            "a\\b",
            "libRuntime.so.1.2",
            "libtorch.dylib",
        ] {
            let member = Member {
                owner: "assistant".into(),
                version: VERSION.into(),
                executable: false,
                bytes: 1,
                sha256: digest(b"x"),
            };
            let bad = format!("{lib}/{other}");
            pack.files.insert(bad.clone(), member);
            pack.unpacked_bytes += 1;
            assert!(validate(pack, &Layout::new(LINUX)?, &mut BTreeSet::new()).is_err());
            pack.files.remove(&bad);
            pack.unpacked_bytes -= 1;
        }
        pack.files.get_mut(&name).unwrap().owner = "embedded".into();
        assert!(validate(pack, &Layout::new(LINUX)?, &mut BTreeSet::new()).is_err());
        pack.files.get_mut(&name).unwrap().owner = "assistant".into();
        pack.files.get_mut(&name).unwrap().executable = true;
        assert!(validate(pack, &Layout::new(LINUX)?, &mut BTreeSet::new()).is_err());
        pack.files.get_mut(&name).unwrap().executable = false;
        pack.revision = "a".repeat(40);
        assert!(install(dir.path(), &pair, &paths).is_err());
        Ok(())
    }

    #[test]
    fn archive_links_and_wrong_modes_are_rejected_before_writing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut pair, paths) = fixture(dir.path(), LINUX)?;
        let pack = &mut pair[1];
        let host = "bin/argos-api-host";
        pack.files.retain(|name, _| name == host);
        pack.unpacked_bytes = 4;
        for link in [false, true] {
            let mut zip = ZipWriter::new(File::create(&paths[1])?);
            if link {
                zip.add_symlink(host, "host", SimpleFileOptions::default())?;
            } else {
                zip.start_file(host, SimpleFileOptions::default().unix_permissions(0o644))?;
                zip.write_all(b"host")?;
            }
            zip.finish()?;
            pack.bytes = paths[1].metadata()?.len();
            assert!(extract(dir.path(), pack, &paths[1]).is_err());
            assert!(!dir.path().join("bin").exists());
        }
        Ok(())
    }
}
