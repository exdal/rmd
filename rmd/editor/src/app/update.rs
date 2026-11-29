use std::{
    env::{self, consts::EXE_SUFFIX},
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    mem,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, TryRecvError, channel},
    },
    thread,
    time::Duration,
};

#[cfg(unix)]
use std::{fs::Permissions, os::unix::fs::PermissionsExt};

use ring::digest::{Context, SHA256};
use serde::Deserialize;

use crate::build_info::{REPOSITORY_URL, SELF_UPDATE, TARGET, VERSION};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15);

const DOWNLOAD_BODY_TIMEOUT: Duration = Duration::from_secs(30 * 60);

const DOWNLOAD_CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub asset: Option<Asset>,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Default)]
pub enum UpdateCheck {
    #[default]
    Idle,
    Checking(Receiver<Option<Release>>),
    Current,
    Available(Release),
    Downloading {
        release: Release,
        progress: Arc<AtomicU64>,
        receiver: Receiver<Result<(), String>>,
    },
    Installed(Release),
    Failed {
        release: Release,
        error: String,
    },
}

impl UpdateCheck {
    pub fn start(&mut self) {
        if !matches!(self, Self::Idle) {
            return;
        }

        let Some(repo) = REPOSITORY_URL.and_then(github_repo) else {
            *self = Self::Current;

            return;
        };

        let url = format!("https://api.github.com/repos/{repo}/releases/latest");
        let (sender, receiver) = channel();
        *self = Self::Checking(receiver);

        thread::spawn(move || {
            let release = match fetch_latest(&url) {
                Ok(latest) => is_newer(&latest.tag_name, VERSION).then(|| Release {
                    asset: select_asset(latest.assets, TARGET, SELF_UPDATE),
                    version: latest.tag_name,
                    url: latest.html_url,
                }),
                Err(error) => {
                    log::warn!("checking for updates: {error}");
                    None
                },
            };
            let _ = sender.send(release);
        });
    }

    pub fn start_download(&mut self) {
        let Self::Available(release) = &*self else {
            return;
        };

        let Some(asset) = release.asset.clone() else {
            return;
        };

        let release = release.clone();
        let progress = Arc::new(AtomicU64::new(0));
        let (sender, receiver) = channel();
        let worker_progress = Arc::clone(&progress);

        thread::spawn(move || {
            let result = download_and_install(&asset, &worker_progress);
            if let Err(error) = &result {
                log::warn!("installing update: {error}");
            }
            let _ = sender.send(result);
        });

        *self = Self::Downloading {
            release,
            progress,
            receiver,
        };
    }

    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Checking(_) | Self::Downloading { .. })
    }

    pub fn poll(&mut self) {
        match self {
            Self::Checking(receiver) => match receiver.try_recv() {
                Ok(release) => *self = release.map_or(Self::Current, Self::Available),
                Err(TryRecvError::Disconnected) => *self = Self::Current,
                Err(TryRecvError::Empty) => {},
            },

            Self::Downloading { receiver, .. } => {
                let result = match receiver.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Disconnected) => Err("the download stopped unexpectedly".to_string()),
                    Err(TryRecvError::Empty) => return,
                };

                let Self::Downloading { release, .. } = mem::take(self) else {
                    return;
                };

                *self = match result {
                    Ok(()) => Self::Installed(release),
                    Err(error) => Self::Failed { release, error },
                };
            },

            _ => {},
        }
    }
}

pub fn cleanup_previous_update() {
    let Ok(exe) = env::current_exe() else {
        return;
    };

    for path in [sibling(&exe, ".", ".old"), sibling(&exe, ".", ".download")] {
        let _ = fs::remove_file(path);
    }
}

fn fetch_latest(url: &str) -> Result<GithubRelease, ureq::Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build()
        .into();

    agent
        .get(url)
        .header("User-Agent", format!("rmd/{VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .call()?
        .body_mut()
        .read_json()
}

fn select_asset(assets: Vec<GithubAsset>, target: &str, is_enabled: bool) -> Option<Asset> {
    if !is_enabled {
        return None;
    }

    let name = format!("rmd-{target}{EXE_SUFFIX}");
    let asset = assets.into_iter().find(|asset| asset.name == name)?;
    let sha256 = asset.digest?.strip_prefix("sha256:")?.to_ascii_lowercase();

    Some(Asset {
        url: asset.browser_download_url,
        size: asset.size,
        sha256,
    })
}

fn download_and_install(asset: &Asset, progress: &AtomicU64) -> Result<(), String> {
    let exe = env::current_exe().map_err(|error| format!("could not locate the running executable: {error}"))?;
    let body = fetch_asset(&asset.url).map_err(|error| format!("download failed: {error}"))?;

    install(&exe, body, asset, progress).map_err(|error| error.to_string())
}

fn fetch_asset(url: &str) -> Result<impl Read, ureq::Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(DOWNLOAD_TIMEOUT))
        .timeout_recv_response(Some(DOWNLOAD_TIMEOUT))
        .timeout_recv_body(Some(DOWNLOAD_BODY_TIMEOUT))
        .build()
        .into();

    let response = agent
        .get(url)
        .header("User-Agent", format!("rmd/{VERSION}"))
        .header("Accept", "application/octet-stream")
        .call()?;

    Ok(response.into_body().into_reader())
}

fn install(exe: &Path, body: impl Read, asset: &Asset, progress: &AtomicU64) -> io::Result<()> {
    let download = sibling(exe, ".", ".download");
    let result = write_download(&download, body, asset, progress).and_then(|()| replace_exe(exe, &download));
    if result.is_err() {
        let _ = fs::remove_file(&download);
    }

    result
}

fn write_download(path: &Path, body: impl Read, asset: &Asset, progress: &AtomicU64) -> io::Result<()> {
    let mut file = File::create(path).map_err(failed("write", path))?;
    let mut hash = Context::new(&SHA256);
    let mut buffer = vec![0; DOWNLOAD_CHUNK];
    let mut written = 0u64;

    let mut body = body.take(asset.size.saturating_add(1));
    loop {
        let read = body
            .read(&mut buffer)
            .map_err(|error| io::Error::new(error.kind(), format!("the download was interrupted: {error}")))?;
        if read == 0 {
            break;
        }

        let chunk = &buffer[..read];
        hash.update(chunk);
        file.write_all(chunk).map_err(failed("write", path))?;
        written += read as u64;
        progress.fetch_add(read as u64, Ordering::Relaxed);
    }

    if written != asset.size {
        return Err(io::Error::other(format!(
            "the download was {written} bytes, expected {}",
            asset.size
        )));
    }

    let digest = hash.finish();
    let hex = digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if hex != asset.sha256 {
        return Err(io::Error::other("the download did not match its checksum"));
    }

    file.sync_all().map_err(failed("write", path))
}

#[cfg(unix)]
fn replace_exe(exe: &Path, download: &Path) -> io::Result<()> {
    let permissions = fs::metadata(exe)
        .map(|metadata| metadata.permissions())
        .unwrap_or_else(|_| Permissions::from_mode(0o755));
    fs::set_permissions(download, permissions).map_err(failed("set permissions on", download))?;

    fs::rename(download, exe).map_err(failed("replace", exe))
}

#[cfg(windows)]
fn replace_exe(exe: &Path, download: &Path) -> io::Result<()> {
    // a running executable can be renamed but not deleted
    let old = sibling(exe, ".", ".old");
    fs::rename(exe, &old).map_err(failed("replace", exe))?;

    if let Err(error) = fs::rename(download, exe) {
        let _ = fs::rename(&old, exe);

        return Err(failed("replace", exe)(error));
    }

    hide_file(&old);

    Ok(())
}

#[cfg(windows)]
fn hide_file(path: &Path) {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};

    let wide = path.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    if unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN) } == 0 {
        log::warn!("could not hide {}", path.display());
    }
}

fn failed(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> io::Error {
    let path = path.display().to_string();

    move |error| io::Error::new(error.kind(), format!("could not {action} {path}: {error}"))
}

fn sibling(exe: &Path, prefix: &str, suffix: &str) -> PathBuf {
    let mut name = OsString::from(prefix);
    name.push(exe.file_name().unwrap_or_default());
    name.push(suffix);

    exe.with_file_name(name)
}

fn github_repo(url: &str) -> Option<&str> {
    let repo = url.strip_prefix("https://github.com/")?.trim_end_matches('/');
    let (owner, name) = repo.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/')).then_some(repo)
}

fn is_newer(tag: &str, current: &str) -> bool {
    let parse = |version: &str| semver::Version::parse(version.strip_prefix('v').unwrap_or(version)).ok();

    match (parse(tag), parse(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Cursor, sync::atomic::AtomicU64};

    #[cfg(unix)]
    use std::{os::unix::fs::PermissionsExt, sync::atomic::Ordering};

    use ring::digest::{SHA256, digest};

    use super::{Asset, EXE_SUFFIX, GithubAsset, github_repo, install, is_newer, select_asset, sibling};
    use crate::testing::TempDir;

    #[test]
    fn only_github_repositories_are_checked() {
        assert_eq!(github_repo("https://github.com/exdal/dmed"), Some("exdal/dmed"));
        assert_eq!(github_repo("https://github.com/exdal/dmed/"), Some("exdal/dmed"));
        assert_eq!(github_repo("https://gitlab.com/exdal/dmed"), None);
        assert_eq!(github_repo("https://github.com/exdal"), None);
        assert_eq!(github_repo("https://github.com/exdal/dmed/tree/master"), None);
    }

    #[test]
    fn only_a_strictly_newer_release_is_offered() {
        assert!(is_newer("v1.8.0", "1.7.0"));
        assert!(is_newer("v1.7.1", "1.7.0"));
        assert!(!is_newer("v1.7.0", "1.7.0"));
        assert!(!is_newer("v1.6.0", "1.7.0"));
        assert!(!is_newer("nightly", "1.7.0"));
    }

    #[test]
    fn a_prerelease_ranks_below_its_final_release() {
        assert!(is_newer("v1.8.0-preview1", "1.7.0"));
        assert!(is_newer("v1.7.0", "1.7.0-preview1"));
        assert!(!is_newer("v1.7.0-preview1", "1.7.0"));
    }

    fn sample_assets(digest: Option<&str>) -> Vec<GithubAsset> {
        let asset = |name: String, size, digest: Option<&str>| GithubAsset {
            browser_download_url: format!("https://example.com/{name}"),
            name,
            size,
            digest: digest.map(str::to_string),
        };

        vec![
            asset("rmd-server-x86_64-unknown-linux-gnu".into(), 1, Some("sha256:aa")),
            asset(format!("rmd-aarch64-apple-darwin{EXE_SUFFIX}"), 2, Some("sha256:bb")),
            asset(format!("rmd-x86_64-unknown-linux-gnu{EXE_SUFFIX}"), 3, digest),
        ]
    }

    #[test]
    fn the_asset_for_this_target_needs_a_sha256_digest() {
        let target = "x86_64-unknown-linux-gnu";

        let asset = select_asset(sample_assets(Some("sha256:ABCD")), target, true).unwrap();
        assert_eq!(asset.url, format!("https://example.com/rmd-{target}{EXE_SUFFIX}"));
        assert_eq!(asset.size, 3);
        assert_eq!(asset.sha256, "abcd");

        assert_eq!(select_asset(sample_assets(None), target, true), None);
        assert_eq!(select_asset(sample_assets(Some("md5:abcd")), target, true), None);
        assert_eq!(select_asset(sample_assets(Some("sha256:abcd")), target, false), None);
        assert_eq!(select_asset(sample_assets(Some("sha256:abcd")), "riscv64", true), None);
    }

    fn asset_for(content: &[u8]) -> Asset {
        let sha256 = digest(&SHA256, content)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();

        Asset {
            url: String::new(),
            size: content.len() as u64,
            sha256,
        }
    }

    #[cfg(unix)]
    #[test]
    fn install_replaces_the_executable_and_keeps_its_mode() {
        let dir = TempDir::new("self-update");
        let exe = dir.join("rmde");
        fs::write(&exe, b"old").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o750)).unwrap();

        let progress = AtomicU64::new(0);
        install(&exe, Cursor::new(b"new build"), &asset_for(b"new build"), &progress).unwrap();

        assert_eq!(fs::read(&exe).unwrap(), b"new build");
        assert_eq!(fs::metadata(&exe).unwrap().permissions().mode() & 0o777, 0o750);
        assert_eq!(progress.load(Ordering::Relaxed), 9);
        assert!(!sibling(&exe, ".", ".download").exists());
    }

    #[cfg(windows)]
    #[test]
    fn install_replaces_the_executable_and_hides_the_old_one() {
        use std::os::windows::fs::MetadataExt;

        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;

        let dir = TempDir::new("self-update-windows");
        let exe = dir.join("rmde.exe");
        fs::write(&exe, b"old").unwrap();

        let progress = AtomicU64::new(0);
        install(&exe, Cursor::new(b"new build"), &asset_for(b"new build"), &progress).unwrap();

        let old = sibling(&exe, ".", ".old");
        assert_eq!(fs::read(&exe).unwrap(), b"new build");
        assert_eq!(fs::read(&old).unwrap(), b"old");
        assert_ne!(fs::metadata(&old).unwrap().file_attributes() & FILE_ATTRIBUTE_HIDDEN, 0);
        assert!(!sibling(&exe, ".", ".download").exists());
    }

    #[test]
    fn a_bad_download_leaves_the_executable_untouched() {
        let dir = TempDir::new("self-update-bad");
        let exe = dir.join("rmde");
        fs::write(&exe, b"old").unwrap();
        let progress = AtomicU64::new(0);

        let mut truncated = asset_for(b"new build");
        truncated.size += 1;
        let mut corrupt = asset_for(b"new build");
        corrupt.sha256 = asset_for(b"other build").sha256;

        for asset in [truncated, corrupt] {
            assert!(install(&exe, Cursor::new(b"new build"), &asset, &progress).is_err());
            assert_eq!(fs::read(&exe).unwrap(), b"old");
            assert!(!sibling(&exe, ".", ".download").exists());
        }
    }
}
