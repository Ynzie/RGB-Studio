//! Updates from GitHub Releases.
//!
//! Publishing (tools\publish-update.ps1) uploads two files to a release:
//!   RGB-Studio-Setup.exe         the installer
//!   RGB-Studio-Setup.exe.sha256  its SHA-256
//! This checks the repo's latest release and, when the user clicks Install,
//! downloads both (GitHub hosts only) and checks the hash. Running the
//! installer is left to the app.

use crate::settings::truthy;
use async_trait::async_trait;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::future::Future;
use std::io::{self, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{mpsc, Mutex as AsyncMutex, OwnedMutexGuard};
use tokio::task::spawn_blocking;
use tokio::time::timeout;

pub use url::Url;

/// Where this app is published.
pub const OWNER: &str = "Ynzie";
pub const REPO: &str = "RGB-Studio";
/// GitHub wants every request to name its program; a `Fetch` sends this.
pub const USER_AGENT: &str = "RGB-Studio-Updater";

const ASSET: &str = "RGB-Studio-Setup.exe";
/// Installers in the update folder are this, the version, and ".exe".
const SAVED_AS: &str = "RGB-Studio-Setup-";
const MAX_INSTALLER: u64 = 600 * 1024 * 1024;
const MAX_RELEASE: u64 = 5 * 1024 * 1024;
const MAX_CHECKSUM: u64 = 64 * 1024;
const MAX_REDIRECTS: usize = 5;
/// How long the server may say nothing, as long as v1.1.1 waited.
const SILENCE: Duration = Duration::from_secs(300);

/// Makes the requests. It must not follow redirects by itself: every address
/// is checked here before it is asked for.
#[async_trait]
pub trait Fetch: Send + Sync {
    /// Sends a GET with this `Accept` header and `USER_AGENT`, and returns as
    /// soon as the headers are there. Any status is an answer, not an error.
    async fn get(&self, url: &Url, accept: &str) -> Result<Response, String>;
}

pub struct Response {
    pub status: u16,
    pub location: Option<String>,
    pub content_length: Option<u64>,
    pub body: Box<dyn Body>,
}

#[async_trait]
pub trait Body: Send {
    /// The next part, `None` at the end.
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, String>;
}

pub struct UpdaterConfig {
    pub owner: String,
    pub repo: String,
    /// The running version.
    pub version: String,
    /// Where installers are downloaded to.
    pub dir: PathBuf,
    pub log: Box<dyn Fn(&str) + Send + Sync>,
    /// Gets each new status, in order.
    pub on_status: Box<dyn Fn(&Value) + Send + Sync>,
}

/// A release newer than the running version.
#[derive(Debug, Clone)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub sum_url: String,
    pub size: u64,
    pub page: String,
}

/// A downloaded installer that matched its checksum.
#[derive(Debug, Clone, PartialEq)]
pub struct Installer {
    pub path: PathBuf,
    /// What it has to match again when it is run: until then others could
    /// change the file. Lower case.
    pub sha256: String,
}

pub struct Updater {
    cfg: UpdaterConfig,
    fetch: Arc<dyn Fetch>,
    state: Mutex<State>,
    /// One check at a time, so an older answer can't replace a newer one.
    checking: AsyncMutex<()>,
    /// Held while the installer is being written. A cancelled download may
    /// still be removing its file when the next one starts.
    writing: Arc<AsyncMutex<()>>,
}

struct State {
    status: Value,
    latest: Option<Release>,
    phase: Phase,
    /// Manual checks that have not ended.
    looking: usize,
    /// What the status was before they showed `checking`.
    before_looking: Value,
    /// Statuses `on_status` has not had yet.
    unsent: VecDeque<Value>,
    sending: bool,
}

impl State {
    fn show(&mut self, status: Value) {
        self.status = status.clone();
        self.unsent.push_back(status);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Downloading,
    /// The installer is the app's now.
    Installing,
}

/// 1.2.10 > 1.2.9 ; ignores a leading "v" and anything after "-"
pub fn newer(a: &str, b: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        let v = v.strip_prefix(['v', 'V']).unwrap_or(v);
        let v = v.split('-').next().unwrap_or("");
        v.split('.')
            .map(|n| {
                let digits = n.bytes().take_while(u8::is_ascii_digit);
                digits.fold(0u64, |sum, d| {
                    sum.saturating_mul(10).saturating_add(u64::from(d - b'0'))
                })
            })
            .collect()
    }
    let (mut x, mut y) = (parts(a), parts(b));
    let len = x.len().max(y.len());
    x.resize(len, 0);
    y.resize(len, 0);
    x > y
}

impl Updater {
    /// Also removes the installers from earlier updates.
    pub fn new(cfg: UpdaterConfig, fetch: Arc<dyn Fetch>) -> Self {
        clean_up(&cfg.dir);
        Updater {
            cfg,
            fetch,
            state: Mutex::new(State {
                status: json!({"state": "idle"}),
                latest: None,
                phase: Phase::Idle,
                looking: 0,
                before_looking: Value::Null,
                unsent: VecDeque::new(),
                sending: false,
            }),
            checking: AsyncMutex::default(),
            writing: Arc::default(),
        }
    }

    pub fn status(&self) -> Value {
        self.state().status.clone()
    }

    pub fn latest(&self) -> Option<Release> {
        self.state().latest.clone()
    }

    /// Looks for a newer release. Only a manual check shows that it is looking,
    /// or that it failed. During a download or an install nothing changes.
    pub async fn check(&self, manual: bool) -> Value {
        if self.state().phase != Phase::Idle {
            return self.status();
        }
        // Declared before `turn`, so it is dropped after the turn is given up.
        let _looking = manual.then(|| self.look());
        let turn = if manual {
            self.checking.lock().await
        } else {
            match self.checking.try_lock() {
                Ok(turn) => turn,
                Err(_) => return self.status(),
            }
        };
        let failed = match self.find().await {
            Ok((latest, status)) => {
                let mut state = self.state();
                if state.phase == Phase::Idle {
                    state.latest = latest;
                    state.show(status);
                }
                None
            }
            Err(e) => {
                let mut state = self.state();
                if manual && state.phase == Phase::Idle {
                    let error = format!("Couldn\u{2019}t reach GitHub ({e})");
                    state.show(json!({"state": "error", "error": error}));
                }
                Some(e)
            }
        };
        drop(turn);
        if let Some(e) = failed {
            self.log(&format!("update check failed: {e}"));
        }
        self.send_statuses();
        self.status()
    }

    /// Downloads the release the last check found and verifies it. The app then
    /// runs the file, and calls `install_failed` if it can't.
    pub async fn download(&self) -> Result<Installer, String> {
        let release = {
            let mut state = self.state();
            if state.phase != Phase::Idle {
                return Err("an update is already being installed".into());
            }
            let Some(release) = state.latest.clone() else {
                return Err("there is no update to install".into());
            };
            state.phase = Phase::Downloading;
            state.show(downloading(&release.version, 0));
            release
        };
        let mut unfinished = Unfinished {
            updater: self,
            version: &release.version,
            done: false,
        };
        self.send_statuses();
        let result = self.fetch_installer(&release).await;
        unfinished.done = true;
        match &result {
            Ok(_) => {
                {
                    let mut state = self.state();
                    state.phase = Phase::Installing;
                    state.show(json!({"state": "installing", "version": release.version}));
                }
                self.send_statuses();
                self.log(&format!("installing update {}", release.version));
            }
            Err(e) => self.failed(&release.version, e),
        }
        result
    }

    /// The downloaded installer could not be started.
    pub fn install_failed(&self, error: &str) {
        let version = {
            let state = self.state();
            match &state.latest {
                Some(release) if state.phase == Phase::Installing => release.version.clone(),
                _ => return,
            }
        };
        self.failed(
            &version,
            &format!("couldn\u{2019}t start the installer: {error}"),
        );
    }

    fn failed(&self, version: &str, error: &str) {
        self.log(&format!("update failed: {error}"));
        {
            let mut state = self.state();
            state.phase = Phase::Idle;
            state.show(json!({"state": "error", "version": version, "error": error}));
        }
        self.send_statuses();
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn log(&self, line: &str) {
        let _ = catch_unwind(AssertUnwindSafe(|| (self.cfg.log)(line)));
    }

    /// Shows `checking` for as long as the returned value lives, or until there
    /// is a result.
    fn look(&self) -> Looking<'_> {
        {
            let mut state = self.state();
            state.looking += 1;
            if state.phase == Phase::Idle {
                if state.status["state"] != "checking" {
                    state.before_looking = state.status.clone();
                }
                state.show(json!({"state": "checking"}));
            }
        }
        let looking = Looking(self);
        self.send_statuses();
        looking
    }

    /// Calls `on_status` with no lock held. Whoever gets here first sends for
    /// everyone, which keeps the order.
    fn send_statuses(&self) {
        loop {
            let status = {
                let mut state = self.state();
                if state.sending {
                    return;
                }
                let Some(status) = state.unsent.pop_front() else {
                    return;
                };
                state.sending = true;
                status
            };
            // A window that is gone must not end the updates.
            let _ = catch_unwind(AssertUnwindSafe(|| (self.cfg.on_status)(&status)));
            self.state().sending = false;
        }
    }

    /// The latest release, if it is newer, and the status that says so.
    async fn find(&self) -> Result<(Option<Release>, Value), String> {
        let UpdaterConfig {
            owner,
            repo,
            version: current,
            ..
        } = &self.cfg;
        let url = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
        let response = self.open(&url, "application/vnd.github+json").await?;
        let body = read_all(response, MAX_RELEASE).await?;
        let rel: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;

        let asset = |name: &str| {
            let assets = rel["assets"].as_array()?;
            assets.iter().find(|a| a["name"] == name)
        };
        let link = |asset: &Value| {
            let url = asset["browser_download_url"].as_str()?;
            is_release_file(url, owner, repo).then(|| url.to_string())
        };
        let tag = rel["tag_name"].as_str().unwrap_or("");
        let version = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
        let installer = asset(ASSET);
        let url = installer.and_then(link);
        let sum_url = asset(&format!("{ASSET}.sha256")).and_then(link);
        let unwanted = truthy(&rel["draft"]) || truthy(&rel["prerelease"]);
        let (Some(installer), Some(url), Some(sum_url), true, false) =
            (installer, url, sum_url, is_version(version), unwanted)
        else {
            let note = "No installable release on GitHub yet.";
            let status = json!({"state": "none", "current": current, "note": note});
            return Ok((None, status));
        };
        if !newer(version, current) {
            return Ok((None, json!({"state": "none", "current": current})));
        }
        let release = Release {
            version: version.into(),
            notes: first_2000(rel["body"].as_str().unwrap_or("")),
            url,
            sum_url,
            size: installer["size"].as_u64().unwrap_or(0),
            page: rel["html_url"].as_str().unwrap_or("").into(),
        };
        let status = json!({"state": "available", "current": current,
            "version": release.version, "notes": release.notes});
        Ok((Some(release), status))
    }

    /// Follows redirects, but only to GitHub's own hosts.
    async fn open(&self, url: &str, accept: &str) -> Result<Response, String> {
        let mut url = Url::parse(url).map_err(|e| e.to_string())?;
        for _ in 0..=MAX_REDIRECTS {
            check_address(&url)?;
            let response = patiently(self.fetch.get(&url, accept)).await?;
            match &response.location {
                Some(to) if (300..400).contains(&response.status) => {
                    url = url.join(to).map_err(|e| e.to_string())?;
                }
                _ if (200..300).contains(&response.status) => return Ok(response),
                _ => return Err(format!("HTTP {}", response.status)),
            }
        }
        Err("too many redirects".into())
    }

    async fn fetch_installer(&self, release: &Release) -> Result<Installer, String> {
        const ANY: &str = "application/octet-stream";
        let response = self.open(&release.sum_url, ANY).await?;
        let sum = read_all(response, MAX_CHECKSUM).await?;
        let sum = String::from_utf8_lossy(&sum);
        // Some editors start a file with a byte order mark.
        let sum = sum.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        let sum: String = sum.chars().take(64).collect();
        if sum.len() != 64 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("the release has no valid checksum".into());
        }
        let expected = sum.to_ascii_lowercase();

        let response = self.open(&release.url, ANY).await?;
        let total = response.content_length.filter(|n| *n > 0);
        let total = total.unwrap_or(release.size);
        if total > MAX_INSTALLER {
            return Err(too_large());
        }
        let turn = self.writing.clone().lock_owned().await;
        let path = self
            .cfg
            .dir
            .join(format!("{SAVED_AS}{}.exe", release.version));
        // A few chunks may wait for a slow disk.
        let (parts, queue) = mpsc::channel(8);
        let sha256 = expected.clone();
        let writer = spawn_blocking(move || save(turn, path, &expected, queue));
        let received = self.receive(release, response.body, total, parts).await;
        // Waited for even after a failure: the files are gone once it ends.
        let saved = writer.await;
        received?;
        let mut saved = saved.map_err(|e| save_error(io::Error::other(e)))??;
        saved.keep = true;
        Ok(Installer {
            path: saved.path.clone(),
            sha256,
        })
    }

    /// Hands the installer to the writer as it arrives.
    async fn receive(
        &self,
        release: &Release,
        mut body: Box<dyn Body>,
        total: u64,
        writer: mpsc::Sender<Part>,
    ) -> Result<(), String> {
        let mut got = 0u64;
        let mut shown = None;
        while let Some(chunk) = patiently(body.chunk()).await? {
            got = got.saturating_add(chunk.len() as u64);
            if got > MAX_INSTALLER {
                return Err(too_large());
            }
            let percent = got.saturating_mul(100).checked_div(total).unwrap_or(0);
            if shown != Some(percent) {
                shown = Some(percent);
                self.state().show(downloading(&release.version, percent));
                self.send_statuses();
            }
            if writer.send(Part::Data(chunk)).await.is_err() {
                return Ok(()); // the writer knows why
            }
        }
        let _ = writer.send(Part::End).await;
        Ok(())
    }
}

/// A manual check, ended or given up. The last one to go must not leave
/// `checking` behind.
struct Looking<'a>(&'a Updater);

impl Drop for Looking<'_> {
    fn drop(&mut self) {
        {
            let mut state = self.0.state();
            state.looking -= 1;
            if state.looking == 0 && state.status["state"] == "checking" {
                let before = state.before_looking.clone();
                state.show(before);
            }
        }
        self.0.send_statuses();
    }
}

/// Puts things right if the download is given up halfway.
struct Unfinished<'a> {
    updater: &'a Updater,
    version: &'a str,
    done: bool,
}

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.updater
                .failed(self.version, "the download was cancelled");
        }
    }
}

enum Part {
    Data(Vec<u8>),
    /// All of it has arrived. Without this the file is incomplete.
    End,
}

/// The installer's files, removed again unless the download is kept.
struct Saved {
    part: PathBuf,
    path: PathBuf,
    renamed: bool,
    keep: bool,
    _turn: OwnedMutexGuard<()>,
}

impl Drop for Saved {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.part);
            if self.renamed {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

/// Writes the installer and checks it. Blocks for as long as the download takes.
fn save(
    turn: OwnedMutexGuard<()>,
    path: PathBuf,
    expected: &str,
    mut queue: mpsc::Receiver<Part>,
) -> Result<Saved, String> {
    let mut part = path.clone().into_os_string();
    part.push(".part");
    let mut saved = Saved {
        part: part.into(),
        path,
        renamed: false,
        keep: false,
        _turn: turn,
    };
    if let Some(dir) = saved.path.parent() {
        fs::create_dir_all(dir).map_err(save_error)?;
        if is_link(dir) {
            return Err("the updates folder is a link - not installing from it".into());
        }
    }
    // The app runs elevated and anyone can write to this folder, so what is at
    // these names (a link to some other file, say) is removed, never written
    // through. The rename below replaces in the same way.
    let _ = fs::remove_file(&saved.path);
    let _ = fs::remove_file(&saved.part);
    // Declared after `saved`, so closed before the file is removed.
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(&saved.part)
        .map_err(save_error)?;
    let mut hash = Sha256::new();
    loop {
        match queue.blocking_recv() {
            Some(Part::Data(data)) => {
                hash.update(&data);
                file.write_all(&data).map_err(save_error)?;
            }
            Some(Part::End) => break,
            None => return Err("the download was cancelled".into()),
        }
    }
    if hex(hash) != expected {
        return Err("download didn\u{2019}t match its checksum - not installing it".into());
    }
    file.sync_all().map_err(save_error)?;
    drop(file);
    fs::rename(&saved.part, &saved.path).map_err(save_error)?;
    saved.renamed = true;
    // Verify the file on disk too, right before it is run.
    if hash_file(&saved.path).map_err(save_error)? != expected {
        return Err("installer changed on disk - not installing it".into());
    }
    Ok(saved)
}

fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Ok(hex(hash)),
            Ok(n) => hash.update(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

fn save_error(e: io::Error) -> String {
    format!("couldn\u{2019}t save the installer: {e}")
}

fn too_large() -> String {
    "installer is unexpectedly large".into()
}

fn downloading(version: &str, progress: u64) -> Value {
    json!({"state": "downloading", "version": version, "progress": progress})
}

async fn patiently<T>(answer: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    timeout(SILENCE, answer)
        .await
        .unwrap_or_else(|_| Err("timed out".into()))
}

/// A whole answer that has to be small.
async fn read_all(mut response: Response, limit: u64) -> Result<Vec<u8>, String> {
    let large = || "answer is unexpectedly large".to_string();
    if response.content_length.is_some_and(|n| n > limit) {
        return Err(large());
    }
    let mut all = Vec::new();
    while let Some(chunk) = patiently(response.body.chunk()).await? {
        if (all.len() + chunk.len()) as u64 > limit {
            return Err(large());
        }
        all.extend_from_slice(&chunk);
    }
    Ok(all)
}

fn check_address(url: &Url) -> Result<(), String> {
    let host = url.host_str().unwrap_or("");
    let plain = url.username().is_empty() && url.password().is_none() && url.port().is_none();
    if url.scheme() == "https" && plain && is_github_host(host) {
        Ok(())
    } else {
        Err(format!("refusing to download from {host}"))
    }
}

/// `host` as the URL parser gives it, in lower case.
fn is_github_host(host: &str) -> bool {
    if host == "github.com" || host == "api.github.com" {
        return true;
    }
    // githubusercontent.com itself, or any name under it
    let Some(sub) = host.strip_suffix("githubusercontent.com") else {
        return false;
    };
    sub.is_empty()
        || sub.strip_suffix('.').is_some_and(|labels| {
            labels.split('.').all(|label| {
                !label.is_empty()
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        })
}

/// Whether the address is a file of one of the repository's own releases.
fn is_release_file(url: &str, owner: &str, repo: &str) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    let mut path = url.path_segments().into_iter().flatten();
    check_address(&url).is_ok()
        && url.host_str() == Some("github.com")
        && [owner, repo, "releases", "download"]
            .into_iter()
            .all(|part| path.next() == Some(part))
}

/// The version becomes part of a file name.
fn is_version(version: &str) -> bool {
    !version.is_empty()
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// As many characters as v1.1.1 kept, which counted UTF-16 units.
fn first_2000(text: &str) -> String {
    let mut units = 0;
    text.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 2000
        })
        .collect()
}

/// True for a link or a junction. The app runs elevated, so it must not work in
/// a folder that someone else picked by putting a link in place of ours.
pub fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Removes installers from earlier updates, and what was left of broken ones.
fn clean_up(dir: &Path) {
    if is_link(dir) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let name = name.to_ascii_lowercase();
        let ours = name
            .strip_prefix(&SAVED_AS.to_ascii_lowercase())
            .and_then(|rest| {
                rest.strip_suffix(".exe.part")
                    .or_else(|| rest.strip_suffix(".exe"))
            })
            .is_some_and(is_version);
        if ours {
            let _ = fs::remove_file(entry.path());
        }
    }
}
