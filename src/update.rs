//! Updates from the GitHub releases of the repository this build was made
//! for (see docs/tips/desktop-and-mobile-releases.html).
//!
//! Each release carries `latest.json`, naming its installer with the
//! installer's size, SHA-256 and Ed25519 signature. A newer installer is
//! downloaded, checked against the public key built into the app, and run
//! silently over the installed copy, which it starts again afterwards.
//!
//! The repository and the public key come from the build environment
//! (`QUICKSWITCH_UPDATE_REPO`, `QUICKSWITCH_UPDATE_PUBLIC_KEY`), set by the
//! release workflow. A build without them (a local build, or a fork without
//! its own key) has updates switched off, so a fork never takes this
//! repository's versions.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::changelog::{is_newer, parse_version};
use crate::command::{AppCommand, CommandSender};

/// "owner/name" of the GitHub repository whose releases this build follows.
pub const BUILT_REPO: Option<&str> = option_env!("QUICKSWITCH_UPDATE_REPO");
/// Base64 Ed25519 public key that signs those releases.
pub const BUILT_PUBLIC_KEY: Option<&str> = option_env!("QUICKSWITCH_UPDATE_PUBLIC_KEY");
/// This build's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// First check after start, then every `CHECK_EVERY`.
const FIRST_CHECK: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How often the worker reminds the app to see whether it may install.
const TICK: Duration = Duration::from_secs(60);
/// A downloaded update installs by itself after QuickSwitch has been closed this long.
pub const IDLE_BEFORE_INSTALL: Duration = Duration::from_secs(10 * 60);
const FEED_LIMIT: u64 = 1024 * 1024;
const INSTALLER_LIMIT: u64 = 200 * 1024 * 1024;

/// Where updates come from: a repository and the key its releases are signed with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub repo: String,
    pub key: [u8; 32],
}

impl Source {
    /// The source built into this copy, if both parts were given at build time.
    pub fn built_in() -> Option<Source> {
        Source::from_parts(BUILT_REPO?, BUILT_PUBLIC_KEY?)
    }

    /// `repo` must look like "owner/name" and `key` decode to 32 bytes.
    pub fn from_parts(repo: &str, key: &str) -> Option<Source> {
        let repo = repo.trim();
        let (owner, name) = repo.split_once('/')?;
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        if !ok(owner) || !ok(name) {
            return None;
        }
        Some(Source {
            repo: repo.to_string(),
            key: decode_public_key(key)?,
        })
    }

    pub fn feed_url(&self) -> String {
        format!("https://github.com/{}/releases/latest/download/latest.json", self.repo)
    }

    pub fn installer_url(&self, feed: &Feed) -> String {
        format!(
            "https://github.com/{}/releases/download/v{}/{}",
            self.repo, feed.version, feed.installer
        )
    }

    pub fn release_page(&self, version: &str) -> String {
        format!("https://github.com/{}/releases/tag/v{version}", self.repo)
    }
}

/// A base64 Ed25519 public key as its 32 bytes.
pub fn decode_public_key(text: &str) -> Option<[u8; 32]> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(text.trim()).ok()?;
    bytes.try_into().ok()
}

/// One release's lines in the feed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FeedVersion {
    pub version: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub changes: Vec<String>,
}

/// `latest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Feed {
    pub version: String,
    pub installer: String,
    pub size: u64,
    pub sha256: String,
    pub signature: String,
    #[serde(default)]
    pub changes: Vec<FeedVersion>,
    #[serde(default, rename = "publishedAt")]
    pub published_at: Option<String>,
}

/// The installer name a release of `version` must have.
pub fn installer_name(version: &str) -> String {
    format!("QuickSwitch-{version}-setup.exe")
}

/// Parse `latest.json`. The installer must carry the name the release
/// workflow gives it, so the feed can't point anywhere else.
pub fn parse_feed(text: &str) -> Result<Feed, String> {
    let feed: Feed = serde_json::from_str(text).map_err(|e| format!("The update feed can't be read: {e}"))?;
    if parse_version(&feed.version).is_none() {
        return Err(format!(
            "The update feed names an unreadable version “{}”.",
            feed.version
        ));
    }
    if feed.installer != installer_name(&feed.version) {
        return Err(format!(
            "The update feed names an unexpected installer “{}”.",
            feed.installer
        ));
    }
    Ok(feed)
}

/// Check a downloaded installer against the feed and the public key: size,
/// then SHA-256, then the signature.
pub fn verify(bytes: &[u8], feed: &Feed, key: &[u8; 32]) -> Result<(), String> {
    if bytes.len() as u64 != feed.size {
        return Err(format!(
            "The update's size doesn't match ({} bytes, expected {}), so it wasn't installed.",
            bytes.len(),
            feed.size
        ));
    }
    let digest = Sha256::digest(bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if !hex.eq_ignore_ascii_case(feed.sha256.trim()) {
        return Err("The update's checksum doesn't match, so it wasn't installed.".into());
    }
    let signature = base64::engine::general_purpose::STANDARD
        .decode(feed.signature.trim())
        .ok()
        .and_then(|s| <[u8; 64]>::try_from(s).ok())
        .ok_or("The update's signature can't be read, so it wasn't installed.")?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(key)
        .map_err(|_| "The built-in update key is invalid, so no update can be installed.".to_string())?;
    key.verify_strict(bytes, &ed25519_dalek::Signature::from_bytes(&signature))
        .map_err(|_| "The update's signature doesn't match, so it wasn't installed.".to_string())
}

/// How this copy was put on the PC, which decides what an update may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// By the installer: updates download and install.
    Installed,
    /// From the portable ZIP: a new version is announced, never installed.
    Portable,
    /// Anything else (a build folder): checked and announced only.
    Other,
}

/// Whether `exe_dir` is the folder the installer recorded (`InstallLocation`,
/// which Inno Setup writes with a trailing backslash).
pub fn same_dir(exe_dir: &Path, install_location: &str) -> bool {
    let norm = |s: &str| s.trim().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    !install_location.trim().is_empty() && norm(&exe_dir.to_string_lossy()) == norm(install_location)
}

/// What the Updates tab shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// This build doesn't update itself (why, for the tab).
    Off(String),
    NotChecked,
    Checking,
    UpToDate,
    Downloading(String),
    /// Downloaded and checked, waiting to install.
    Ready(String),
    /// Newer version out, but this copy doesn't install it (portable or a
    /// build folder): the release page to get it from.
    Available {
        version: String,
        page: String,
    },
    Failed(String),
}

/// State plus when the last check finished ("14:05").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    pub state: State,
    pub checked_at: Option<String>,
}

/// A downloaded, checked installer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub path: PathBuf,
    pub feed: Feed,
}

#[derive(Debug)]
pub enum Event {
    Info(Info),
    Ready(Ready),
    /// Periodic reminder: see whether a ready update may install now.
    Tick,
}

pub enum Request {
    CheckNow,
    SetAutoCheck(bool),
    Shutdown,
}

/// The background thread that checks and downloads.
pub struct UpdateWorker {
    tx: Sender<Request>,
}

impl UpdateWorker {
    pub fn start(sender: CommandSender, source: Source, kind: InstallKind, dir: PathBuf, auto_check: bool) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let spawned = std::thread::Builder::new()
            .name("updates".into())
            .spawn(move || run(sender, source, kind, dir, auto_check, rx));
        if let Err(e) = spawned {
            crate::os::log(&format!("Could not start the update thread: {e}"));
        }
        UpdateWorker { tx }
    }

    pub fn request(&self, r: Request) {
        let _ = self.tx.send(r);
    }
}

impl Drop for UpdateWorker {
    fn drop(&mut self) {
        // Not joined: a download in progress would hold up exiting.
        let _ = self.tx.send(Request::Shutdown);
    }
}

fn run(sender: CommandSender, source: Source, kind: InstallKind, dir: PathBuf, mut auto: bool, rx: Receiver<Request>) {
    let agent = agent();
    let mut checked_at = None;
    let mut ready: Option<Ready> = None;
    let mut next_check = Instant::now() + FIRST_CHECK;
    loop {
        let wait = next_check.saturating_duration_since(Instant::now()).min(TICK);
        let check = match rx.recv_timeout(wait) {
            Ok(Request::CheckNow) => true,
            Ok(Request::SetAutoCheck(on)) => {
                auto = on;
                false
            }
            Ok(Request::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                sender.send(AppCommand::Update(Event::Tick));
                auto && Instant::now() >= next_check
            }
        };
        if !check {
            continue;
        }
        next_check = Instant::now() + CHECK_EVERY;
        let send = |state: State, checked_at: &Option<String>| {
            sender.send(AppCommand::Update(Event::Info(Info {
                state,
                checked_at: checked_at.clone(),
            })))
        };
        send(State::Checking, &checked_at);
        let result = check_once(&agent, &source, kind, &dir, &mut ready, &|s| send(s, &checked_at));
        checked_at = Some(local_time());
        match result {
            Ok(state) => {
                if let (State::Ready(_), Some(r)) = (&state, &ready) {
                    sender.send(AppCommand::Update(Event::Ready(r.clone())));
                }
                send(state, &checked_at);
            }
            Err(msg) => send(State::Failed(msg), &checked_at),
        }
    }
}

fn check_once(
    agent: &ureq::Agent,
    source: &Source,
    kind: InstallKind,
    dir: &Path,
    ready: &mut Option<Ready>,
    progress: &dyn Fn(State),
) -> Result<State, String> {
    let text = get(agent, &source.feed_url(), FEED_LIMIT)
        .and_then(|b| String::from_utf8(b).map_err(|_| "The update feed isn't text.".into()))?;
    let feed = parse_feed(&text)?;
    if !is_newer(&feed.version, VERSION) {
        return Ok(State::UpToDate);
    }
    if kind != InstallKind::Installed {
        return Ok(State::Available {
            page: source.release_page(&feed.version),
            version: feed.version,
        });
    }
    if let Some(r) = ready.as_ref()
        && r.feed == feed
        && r.path.is_file()
    {
        return Ok(State::Ready(feed.version));
    }
    progress(State::Downloading(feed.version.clone()));
    let bytes = get(agent, &source.installer_url(&feed), INSTALLER_LIMIT)?;
    verify(&bytes, &feed, &source.key)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not keep the update: {e}"))?;
    // Only this version's installer stays.
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let path = dir.join(&feed.installer);
    std::fs::write(&path, &bytes).map_err(|e| format!("Could not keep the update: {e}"))?;
    let version = feed.version.clone();
    *ready = Some(Ready { path, feed });
    Ok(State::Ready(version))
}

fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(Duration::from_secs(120)))
        .user_agent(format!("QuickSwitch/{VERSION} (update check)"))
        .build()
        .new_agent()
}

fn get(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut response = agent.get(url).call().map_err(|e| {
        crate::os::log(&format!("Update request to {url} failed: {e}"));
        match e {
            ureq::Error::StatusCode(404) => "The latest release has no update feed.".to_string(),
            ureq::Error::StatusCode(code) => format!("GitHub answered with error {code}. Try again later."),
            _ => "Couldn't reach GitHub to check for updates.".to_string(),
        }
    })?;
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| {
            crate::os::log(&format!("Update download from {url} failed: {e}"));
            "The download was interrupted. Try again later.".to_string()
        })
}

/// The time now as "14:05".
fn local_time() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

/// How this copy was installed.
pub fn install_kind(exe: &Path) -> InstallKind {
    if crate::config::portable_dir().is_some() {
        return InstallKind::Portable;
    }
    match (exe.parent(), installer_location()) {
        (Some(dir), Some(loc)) if same_dir(dir, &loc) => InstallKind::Installed,
        _ => InstallKind::Other,
    }
}

/// `InstallLocation` from the installer's uninstall entry (AppId in
/// packaging/QuickSwitch.iss).
fn installer_location() -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::{HSTRING, w};
    let key = HSTRING::from(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{6B0E8C1A-4F43-4B8E-9A55-2F3C9D1E7A21}_is1",
    );
    let name = w!("InstallLocation");
    let mut size: u32 = 0;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if err.is_err() {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if err.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Folder for downloaded installers: `%LOCALAPPDATA%\QuickSwitch\updates`.
pub fn download_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("QuickSwitch").join("updates"))
}

/// Check the downloaded installer once more, then start it silently and
/// detached, with no handles of ours, so it outlives this process. The
/// caller exits right after; the installer starts QuickSwitch again.
pub fn start_installer(ready: &Ready, source: &Source) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    let bytes = std::fs::read(&ready.path).map_err(|e| format!("The downloaded update is gone: {e}"))?;
    verify(&bytes, &ready.feed, &source.key)?;
    drop(bytes);
    Command::new(&ready.path)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/relaunch=1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not start the update: {e}"))
}
