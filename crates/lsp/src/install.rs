//! Servers Pensive installs itself, when a machine has none: pinned releases, verified by
//! checksum, unpacked into a cache shared by every project and every running Pensive, and
//! published whole or not at all. No package manager, Node or toolchain is needed.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail};
use sha2::{Digest, Sha256, Sha512};

use crate::servers::{ServerCommand, ServerKind};

const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;
const MAX_UNPACKED: u64 = 512 * 1024 * 1024;
/// How long to wait for another Pensive installing the same release.
const LOCK_WAIT: Duration = Duration::from_secs(180);

#[derive(Clone, Debug)]
struct Release {
    server: String,
    target: String,
    version: String,
    url: String,
    checksum: String,
    archive: String,
    executable: String,
}

impl Release {
    fn for_target(kind: ServerKind, target: &str) -> Result<Self> {
        let releases: serde_json::Value = serde_json::from_str(include_str!("releases.json"))?;
        let release = releases
            .as_array()
            .into_iter()
            .flatten()
            .find(|release| release["server"] == kind.program() && release["target"] == target)
            .ok_or_else(|| anyhow!("Pensive has no {} release for {target}", kind.program()))?;
        let field = |name: &str| {
            release[name]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("the {} release has no {name}", kind.program()))
        };
        Ok(Self {
            server: field("server")?,
            target: field("target")?,
            version: field("version")?,
            url: field("url")?,
            checksum: field("checksum")?,
            archive: field("archive")?,
            executable: field("executable")?,
        })
    }

    fn installed(&self, directory: &Path) -> bool {
        directory.join(&self.executable).is_file()
            && (self.server != "tsgo" || directory.join("lib/lib.d.ts").is_file())
            && fs::read_to_string(directory.join(".complete"))
                .is_ok_and(|value| value == self.checksum)
    }
}

/// The servers installed in one cache folder.
pub(crate) struct Installs {
    directory: PathBuf,
}

impl Installs {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// This cache's release of `kind` for this platform, downloaded first when it isn't here.
    pub fn install_for(&self, kind: ServerKind) -> Result<ServerCommand> {
        let release = Release::for_target(kind, target()?)?;
        self.install(kind, &release, download)
    }

    fn install(
        &self,
        kind: ServerKind,
        release: &Release,
        fetch: impl FnOnce(&str, &Path) -> Result<()>,
    ) -> Result<ServerCommand> {
        if !self.directory.is_absolute() {
            bail!("the language server cache must be an absolute path");
        }
        let parent = self.directory.join(&release.server).join(&release.version);
        let destination = parent.join(&release.target);
        let command = || kind.command(destination.join(&release.executable));
        if release.installed(&destination) {
            return Ok(command());
        }
        fs::create_dir_all(&parent)
            .with_context(|| format!("Couldn't make {}", parent.display()))?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(parent.join(format!("{}.lock", release.target)))?;
        let started = Instant::now();
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if started.elapsed() < LOCK_WAIT => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => bail!("Couldn't lock the language server cache: {error}"),
            }
        }
        // Another Pensive may have finished it meanwhile.
        if release.installed(&destination) {
            return Ok(command());
        }
        let staging = tempfile::Builder::new()
            .prefix(".install-")
            .tempdir_in(&parent)?;
        let archive = staging.path().join("download");
        fetch(&release.url, &archive)
            .with_context(|| format!("Couldn't download {}", release.url))?;
        verify(&archive, &release.checksum)?;
        let unpacked = staging.path().join("tool");
        fs::create_dir(&unpacked)?;
        extract(release, &archive, &unpacked)?;
        let executable = unpacked.join(&release.executable);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))?;
        }
        if !executable.is_file()
            || (release.server == "tsgo" && !unpacked.join("lib/lib.d.ts").is_file())
        {
            bail!("the {} archive is missing files", release.server);
        }
        fs::write(unpacked.join(".complete"), &release.checksum)?;
        // Only an incomplete folder for this exact release is ever replaced.
        if destination.exists() {
            fs::remove_dir_all(&destination)?;
        }
        fs::rename(unpacked, &destination)?;
        Ok(command())
    }
}

fn target() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("x86_64-pc-windows-msvc"),
        ("windows", "aarch64") => Ok("aarch64-pc-windows-msvc"),
        ("macos", "x86_64") => Ok("x86_64-apple-darwin"),
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        ("linux", "x86_64") if !cfg!(target_env = "musl") => Ok("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") if !cfg!(target_env = "musl") => Ok("aarch64-unknown-linux-gnu"),
        (os, arch) => bail!("Pensive can't install language servers on {os}/{arch}"),
    }
}

/// Whether `program --version` succeeds within a few seconds. rustup's `rust-analyzer` proxy
/// is on the `PATH` even without the component, and fails.
pub(crate) fn runs(program: &Path, root: &Path) -> bool {
    let mut command = Command::new(program);
    command
        .arg("--version")
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::hide_window(&mut command);
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if started.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                child.kill().ok();
                child.wait().ok();
                return false;
            }
        }
    }
}

fn download(url: &str, destination: &Path) -> Result<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into();
    let mut response = agent
        .get(url)
        .header("User-Agent", "Pensive-language-servers")
        .call()?;
    let mut file = File::create(destination)?;
    copy_limited(response.body_mut().as_reader(), &mut file, MAX_DOWNLOAD)?;
    file.sync_all()?;
    Ok(())
}

fn copy_limited(mut reader: impl Read, writer: &mut impl Write, limit: u64) -> Result<u64> {
    let mut total = 0;
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            return Ok(total);
        }
        total += count as u64;
        if total > limit {
            bail!("the language server archive is larger than allowed");
        }
        writer.write_all(&buffer[..count])?;
    }
}

fn verify(archive: &Path, expected: &str) -> Result<()> {
    let (algorithm, expected) = expected
        .split_once(':')
        .ok_or_else(|| anyhow!("the release's checksum has no algorithm"))?;
    let mut file = File::open(archive)?;
    let actual = match algorithm {
        "sha256" => {
            let mut hash = Sha256::new();
            io::copy(&mut file, &mut hash)?;
            format!("{:x}", hash.finalize())
        }
        "sha512" => {
            let mut hash = Sha512::new();
            io::copy(&mut file, &mut hash)?;
            format!("{:x}", hash.finalize())
        }
        _ => bail!("the release's checksum uses {algorithm}, which Pensive can't check"),
    };
    if actual != expected {
        bail!("the download's checksum doesn't match the release's");
    }
    Ok(())
}

fn extract(release: &Release, archive: &Path, destination: &Path) -> Result<()> {
    match release.archive.as_str() {
        "gz" => {
            copy_limited(
                flate2::read::GzDecoder::new(File::open(archive)?),
                &mut File::create(destination.join(&release.executable))?,
                MAX_UNPACKED,
            )?;
        }
        "zip" => {
            let mut zip = zip::ZipArchive::new(File::open(archive)?)?;
            let entry = zip.by_name(&release.executable)?;
            copy_limited(
                entry,
                &mut File::create(destination.join(&release.executable))?,
                MAX_UNPACKED,
            )?;
        }
        // An npm package.
        "tgz" => {
            let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?));
            let mut remaining = MAX_UNPACKED;
            for entry in archive.entries()? {
                let mut entry = entry?;
                let path = entry.path()?;
                let relative = path
                    .strip_prefix("package")
                    .map_err(|_| anyhow!("the archive has a file outside its package"))?;
                if relative
                    .components()
                    .any(|component| !matches!(component, Component::Normal(_)))
                {
                    bail!("the archive has a path that leaves its folder");
                }
                let output = destination.join(relative);
                let kind = entry.header().entry_type();
                if kind.is_dir() {
                    fs::create_dir_all(output)?;
                } else if kind.is_file() {
                    if let Some(parent) = output.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    remaining -= copy_limited(&mut entry, &mut File::create(output)?, remaining)?;
                } else {
                    bail!("the archive has a link or special file");
                }
            }
        }
        other => bail!("Pensive can't unpack a {other} archive"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    fn fixture() -> (tempfile::TempDir, Installs, Release, Vec<u8>) {
        let directory = tempfile::tempdir().unwrap();
        let installs = Installs::new(directory.path().join("cache"));
        let mut encoder = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        encoder.write_all(b"fixture executable").unwrap();
        let bytes = encoder.finish().unwrap();
        let release = Release {
            server: "rust-analyzer".into(),
            target: "test-target".into(),
            version: "test-version".into(),
            url: "https://example.invalid/server.gz".into(),
            checksum: format!("sha256:{:x}", Sha256::digest(&bytes)),
            archive: "gz".into(),
            executable: "rust-analyzer".into(),
        };
        (directory, installs, release, bytes)
    }

    #[test]
    fn pinned_releases_cover_every_desktop_and_use_checked_https_archives() {
        for target in [
            "x86_64-pc-windows-msvc",
            "aarch64-pc-windows-msvc",
            "x86_64-apple-darwin",
            "aarch64-apple-darwin",
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
        ] {
            for kind in ServerKind::ALL {
                let release = Release::for_target(kind, target).unwrap();
                assert!(release.url.starts_with(match kind {
                    ServerKind::RustAnalyzer =>
                        "https://github.com/rust-lang/rust-analyzer/releases/download/",
                    ServerKind::TsGo => "https://registry.npmjs.org/@typescript/native-preview-",
                }));
                let (algorithm, hash) = release.checksum.split_once(':').unwrap();
                assert_eq!(hash.len(), if algorithm == "sha256" { 64 } else { 128 });
                assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
                assert!(
                    release
                        .executable
                        .split('/')
                        .all(|part| !part.is_empty() && part != "..")
                );
            }
        }
    }

    #[test]
    fn an_install_is_published_whole_and_reused_offline() {
        let (_directory, installs, release, bytes) = fixture();
        let command = installs
            .install(ServerKind::RustAnalyzer, &release, |_, path| {
                Ok(fs::write(path, &bytes)?)
            })
            .unwrap();
        assert_eq!(fs::read(&command.program).unwrap(), b"fixture executable");
        let cached = installs
            .install(ServerKind::RustAnalyzer, &release, |_, _| {
                panic!("a cached install needs no download")
            })
            .unwrap();
        assert_eq!(cached.program, command.program);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(command.program).unwrap().permissions().mode();
            assert_ne!(mode & 0o111, 0);
        }
    }

    #[test]
    fn a_bad_checksum_leaves_nothing_behind() {
        let (_directory, installs, release, _) = fixture();
        let error = installs
            .install(ServerKind::RustAnalyzer, &release, |_, path| {
                Ok(fs::write(path, b"corrupted download")?)
            })
            .unwrap_err();
        assert!(error.to_string().contains("checksum"), "{error}");
        let parent = installs
            .directory
            .join(&release.server)
            .join(&release.version);
        assert!(!parent.join(&release.target).exists());
        assert!(fs::read_dir(parent).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".install-")
        }));
    }

    #[test]
    fn two_installs_at_once_share_one_download() {
        let (_directory, installs, release, bytes) = fixture();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let downloads = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let installs = Installs::new(installs.directory.clone());
                let (release, bytes) = (release.clone(), bytes.clone());
                let (barrier, downloads) = (barrier.clone(), downloads.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    installs
                        .install(ServerKind::RustAnalyzer, &release, |_, path| {
                            downloads.fetch_add(1, Ordering::Relaxed);
                            std::thread::sleep(Duration::from_millis(50));
                            Ok(fs::write(path, bytes)?)
                        })
                        .unwrap()
                        .program
                })
            })
            .collect();
        let paths: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        assert_eq!(paths[0], paths[1]);
        assert_eq!(downloads.load(Ordering::Relaxed), 1);
    }

    fn npm_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let encoder = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        let mut archive = tar::Builder::new(encoder);
        for (path, bytes) in files {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(bytes.len() as u64);
            header.set_cksum();
            archive.append_data(&mut header, path, *bytes).unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn tsgos_package_keeps_its_standard_library() {
        let (_directory, installs, mut release, _) = fixture();
        release.server = "tsgo".into();
        release.executable = "lib/tsgo".into();
        release.archive = "tgz".into();
        let bytes = npm_archive(&[
            ("package/lib/tsgo", b"native binary"),
            ("package/lib/lib.d.ts", b"standard library"),
            ("package/LICENSE", b"license"),
        ]);
        release.checksum = format!("sha512:{:x}", Sha512::digest(&bytes));
        let command = installs
            .install(ServerKind::TsGo, &release, |_, path| {
                Ok(fs::write(path, &bytes)?)
            })
            .unwrap();
        let lib = command.program.parent().unwrap();
        assert_eq!(fs::read(lib.join("lib.d.ts")).unwrap(), b"standard library");
        assert_eq!(
            fs::read(lib.parent().unwrap().join("LICENSE")).unwrap(),
            b"license"
        );
        assert_eq!(command.args, ["--lsp", "--stdio"]);
    }

    #[test]
    fn a_zip_gives_up_only_the_named_executable() {
        let (directory, _installs, mut release, _) = fixture();
        release.archive = "zip".into();
        release.executable = "rust-analyzer.exe".into();
        let path = directory.path().join("release.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("rust-analyzer.exe", options).unwrap();
        zip.write_all(b"windows executable").unwrap();
        zip.start_file("../outside", options).unwrap();
        zip.write_all(b"must not extract").unwrap();
        zip.finish().unwrap();
        let destination = directory.path().join("extracted");
        fs::create_dir(&destination).unwrap();
        extract(&release, &path, &destination).unwrap();
        assert_eq!(
            fs::read(destination.join("rust-analyzer.exe")).unwrap(),
            b"windows executable"
        );
        assert!(!directory.path().join("outside").exists());
    }

    #[test]
    fn links_in_an_archive_and_oversized_files_are_refused() {
        let (directory, _installs, mut release, _) = fixture();
        release.archive = "tgz".into();
        let path = directory.path().join("links.tgz");
        let encoder = flate2::write::GzEncoder::new(
            File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut archive = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        archive
            .append_link(&mut header, "package/link", "../../outside")
            .unwrap();
        archive.into_inner().unwrap().finish().unwrap();
        let destination = directory.path().join("extracted");
        fs::create_dir(&destination).unwrap();
        assert!(extract(&release, &path, &destination).is_err());
        assert!(copy_limited(&b"too large"[..], &mut vec![], 3).is_err());
    }
}
