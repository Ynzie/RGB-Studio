//! The updater against a made-up GitHub. Nothing here touches the network.

mod common;

use async_trait::async_trait;
use common::DataDir;
use rgb_core::updater::{newer, Body, Fetch, Response, Updater, UpdaterConfig, Url};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;

const LATEST: &str = "https://api.github.com/repos/Ynzie/RGB-Studio/releases/latest";
const BASE: &str = "https://github.com/Ynzie/RGB-Studio/releases/download/v1.2.0";
const CDN: &str = "https://release-assets.githubusercontent.com";
const NAME: &str = "RGB-Studio-Setup-1.2.0.exe";
const INSTALLER: &[u8] = b"pretend this is an installer";
const LIMIT: usize = 600 * 1024 * 1024;

#[derive(Clone)]
enum Step {
    Chunk(Vec<u8>),
    /// A chunk of this many zeros. Untouched zeros take no real memory.
    Zeros(usize),
    Wait(Arc<Semaphore>),
    Fail(&'static str),
    Hang,
    /// Changes the .part file once all of it is written.
    Tamper(PathBuf, u64),
    /// Once the .part file is there, puts a link to `target` at `at`.
    #[cfg(unix)]
    Link {
        part: PathBuf,
        target: PathBuf,
        at: PathBuf,
    },
}

#[derive(Clone, Default)]
struct Reply {
    status: u16,
    location: Option<String>,
    length: Option<u64>,
    steps: Vec<Step>,
    /// The answer waits for a permit.
    hold: Option<Arc<Semaphore>>,
    fail: Option<&'static str>,
}

fn ok(body: impl Into<Vec<u8>>) -> Reply {
    Reply {
        status: 200,
        steps: vec![Step::Chunk(body.into())],
        ..Reply::default()
    }
}

fn redirect(to: &str) -> Reply {
    Reply {
        status: 302,
        location: Some(to.into()),
        ..Reply::default()
    }
}

fn code(status: u16) -> Reply {
    Reply {
        status,
        ..Reply::default()
    }
}

fn steps(steps: Vec<Step>) -> Reply {
    Reply {
        status: 200,
        steps,
        ..Reply::default()
    }
}

/// Each address has a list of replies; the last one stays.
#[derive(Default)]
struct Fake {
    routes: Mutex<HashMap<String, VecDeque<Reply>>>,
    asked: Mutex<Vec<(String, String)>>,
}

impl Fake {
    fn on(&self, url: &str, reply: Reply) {
        self.routes
            .lock()
            .unwrap()
            .entry(url.into())
            .or_default()
            .push_back(reply);
    }

    fn set(&self, url: &str, reply: Reply) {
        self.routes
            .lock()
            .unwrap()
            .insert(url.into(), VecDeque::from([reply]));
    }

    fn asked(&self) -> Vec<String> {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .map(|a| a.0.clone())
            .collect()
    }
}

struct Chunks(VecDeque<Step>);

#[async_trait]
impl Body for Chunks {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        while let Some(step) = self.0.pop_front() {
            match step {
                Step::Chunk(c) => return Ok(Some(c)),
                Step::Zeros(n) => return Ok(Some(vec![0; n])),
                Step::Wait(gate) => gate.acquire().await.unwrap().forget(),
                Step::Fail(why) => return Err(why.into()),
                Step::Hang => std::future::pending().await,
                Step::Tamper(part, len) => {
                    while std::fs::metadata(&part).map_or(0, |m| m.len()) < len {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    let mut bytes = std::fs::read(&part).unwrap();
                    bytes[0] ^= 1;
                    std::fs::write(&part, bytes).unwrap();
                }
                #[cfg(unix)]
                Step::Link { part, target, at } => {
                    while !part.exists() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    std::os::unix::fs::symlink(target, at).unwrap();
                }
            }
        }
        Ok(None)
    }
}

#[async_trait]
impl Fetch for Fake {
    async fn get(&self, url: &Url, accept: &str) -> Result<Response, String> {
        self.asked
            .lock()
            .unwrap()
            .push((url.to_string(), accept.into()));
        let reply = {
            let mut routes = self.routes.lock().unwrap();
            let queue = routes
                .get_mut(url.as_str())
                .unwrap_or_else(|| panic!("nothing at {url}"));
            if queue.len() > 1 {
                queue.pop_front().unwrap()
            } else {
                queue[0].clone()
            }
        };
        if let Some(gate) = &reply.hold {
            gate.acquire().await.unwrap().forget();
        }
        if let Some(why) = reply.fail {
            return Err(why.into());
        }
        Ok(Response {
            status: reply.status,
            location: reply.location,
            content_length: reply.length,
            body: Box::new(Chunks(reply.steps.into())),
        })
    }
}

fn hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn release(tag: &str) -> Value {
    json!({
        "tag_name": tag, "draft": false, "prerelease": false, "body": "Faster.\nMore.",
        "html_url": "https://github.com/Ynzie/RGB-Studio/releases/tag/v1.2.0",
        "assets": [
            {"name": "RGB-Studio-Setup.exe", "size": INSTALLER.len(),
             "browser_download_url": format!("{BASE}/RGB-Studio-Setup.exe")},
            {"name": "RGB-Studio-Setup.exe.sha256", "size": 87,
             "browser_download_url": format!("{BASE}/RGB-Studio-Setup.exe.sha256")},
        ],
    })
}

/// A release 1.2.0 whose files are one redirect away, as on GitHub.
fn github() -> Arc<Fake> {
    let fake = Arc::new(Fake::default());
    fake.on(LATEST, ok(release("v1.2.0").to_string()));
    for file in ["RGB-Studio-Setup.exe", "RGB-Studio-Setup.exe.sha256"] {
        fake.on(
            &format!("{BASE}/{file}"),
            redirect(&format!("{CDN}/{file}")),
        );
    }
    let sum = format!("{}  RGB-Studio-Setup.exe\n", hex(INSTALLER));
    fake.on(&format!("{CDN}/RGB-Studio-Setup.exe.sha256"), ok(sum));
    let (a, b) = INSTALLER.split_at(7);
    fake.on(
        &format!("{CDN}/RGB-Studio-Setup.exe"),
        Reply {
            length: Some(INSTALLER.len() as u64),
            ..steps(vec![Step::Chunk(a.into()), Step::Chunk(b.into())])
        },
    );
    fake
}

struct Rig {
    updater: Arc<Updater>,
    fake: Arc<Fake>,
    statuses: Arc<Mutex<Vec<Value>>>,
    logs: Arc<Mutex<Vec<String>>>,
    dir: PathBuf,
}

impl Rig {
    fn new(fake: Arc<Fake>, data: &DataDir) -> Rig {
        let statuses = Arc::new(Mutex::new(Vec::new()));
        let logs = Arc::new(Mutex::new(Vec::new()));
        let dir = data.0.join("updates");
        let (s, l) = (statuses.clone(), logs.clone());
        let cfg = UpdaterConfig {
            owner: "Ynzie".into(),
            repo: "RGB-Studio".into(),
            version: "1.1.1".into(),
            dir: dir.clone(),
            log: Box::new(move |line| l.lock().unwrap().push(line.into())),
            on_status: Box::new(move |v| s.lock().unwrap().push(v.clone())),
        };
        Rig {
            updater: Arc::new(Updater::new(cfg, fake.clone())),
            fake,
            statuses,
            logs,
            dir,
        }
    }

    fn files(&self) -> Vec<String> {
        files(&self.dir)
    }

    fn seen(&self) -> Vec<Value> {
        std::mem::take(&mut *self.statuses.lock().unwrap())
    }

    async fn found() -> (Rig, DataDir) {
        let data = DataDir::new();
        let rig = Rig::new(github(), &data);
        rig.updater.check(false).await;
        rig.seen();
        (rig, data)
    }

    async fn fails_with(&self, error: &str) {
        assert_eq!(self.updater.download().await, Err(error.to_string()));
        assert_eq!(
            self.updater.status(),
            json!({"state": "error", "version": "1.2.0", "error": error})
        );
        assert_eq!(self.files(), Vec::<String>::new());
    }
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

async fn until(what: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !what() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("never happened");
}

#[test]
fn version_order() {
    assert!(newer("1.2.10", "1.2.9"));
    assert!(!newer("1.2.9", "1.2.10"));
    assert!(newer("v1.2.0", "1.1.9"));
    assert!(newer("2", "V1.9.9"));
    assert!(!newer("v1.1.1", "1.1.1"));
    assert!(!newer("1.1", "1.1.0"));
    assert!(!newer("1.1.1-beta", "1.1.1"));
    assert!(newer("1.2x.0", "1.1.0"));
}

#[tokio::test]
async fn status_json_matches_v111() {
    let data = DataDir::new();
    let fake = github();
    let rig = Rig::new(fake.clone(), &data);
    assert_eq!(rig.updater.status(), json!({"state": "idle"}));
    assert!(rig.updater.latest().is_none());

    let available = json!({"state": "available", "current": "1.1.1", "version": "1.2.0", "notes": "Faster.\nMore."});
    assert_eq!(rig.updater.check(true).await, available);
    assert_eq!(rig.seen(), [json!({"state": "checking"}), available]);
    let found = rig.updater.latest().unwrap();
    assert_eq!(found.version, "1.2.0");
    assert_eq!(found.size, INSTALLER.len() as u64);
    assert_eq!(
        fake.asked.lock().unwrap()[0].1,
        "application/vnd.github+json"
    );

    let installer = rig.updater.download().await.unwrap();
    assert_eq!(installer.path, rig.dir.join(NAME));
    assert_eq!(std::fs::read(&installer.path).unwrap(), INSTALLER);
    // for the app to check once more when it has the file to itself
    assert_eq!(installer.sha256, hex(INSTALLER));
    assert_eq!(rig.files(), [NAME]);
    let step =
        |progress: u64| json!({"state": "downloading", "version": "1.2.0", "progress": progress});
    let installing = json!({"state": "installing", "version": "1.2.0"});
    assert_eq!(
        rig.seen(),
        [step(0), step(25), step(100), installing.clone()]
    );
    assert_eq!(rig.updater.status(), installing);
    assert_eq!(*rig.logs.lock().unwrap(), ["installing update 1.2.0"]);
    assert_eq!(
        fake.asked.lock().unwrap().last().unwrap().1,
        "application/octet-stream"
    );

    fake.set(LATEST, ok(release("v1.1.1").to_string()));
    let fresh = Rig::new(fake, &data);
    assert_eq!(
        fresh.updater.check(false).await,
        json!({"state": "none", "current": "1.1.1"})
    );
}

#[tokio::test]
async fn progress_is_sent_once_per_percent() {
    let (rig, _data) = Rig::found().await;
    let chunks = INSTALLER.iter().map(|b| Step::Chunk(vec![*b])).collect();
    rig.fake.set(
        &format!("{CDN}/RGB-Studio-Setup.exe"),
        Reply {
            length: Some(100_000),
            ..steps(chunks)
        },
    );
    rig.updater.download().await.unwrap();
    // the start, then the first chunk, as in v1.1.1; nothing until 1% is done
    let zero = json!({"state": "downloading", "version": "1.2.0", "progress": 0});
    let installing = json!({"state": "installing", "version": "1.2.0"});
    assert_eq!(rig.seen(), [zero.clone(), zero, installing]);
}

#[tokio::test]
async fn refuses_other_hosts_and_http_redirects() {
    for (to, host) in [
        (
            "https://github.com.evil.example/x",
            "github.com.evil.example",
        ),
        ("https://evilgithub.com/x", "evilgithub.com"),
        (
            "https://githubusercontent.com.evil.example/x",
            "githubusercontent.com.evil.example",
        ),
        (
            "https://evilgithubusercontent.com/x",
            "evilgithubusercontent.com",
        ),
        (
            "https://a_b.githubusercontent.com/x",
            "a_b.githubusercontent.com",
        ),
        ("https://raw.api.github.com/x", "raw.api.github.com"),
        ("https://github.com./x", "github.com."),
        ("https://github.com@evil.example/x", "evil.example"),
        ("https://user@github.com/x", "github.com"),
        ("https://:secret@github.com/x", "github.com"),
        ("https://github.com:444/x", "github.com"),
        ("http://github.com/x", "github.com"),
        ("//evil.example/x", "evil.example"),
        ("https://127.0.0.1/x", "127.0.0.1"),
    ] {
        let (rig, _data) = Rig::found().await;
        rig.fake
            .set(&format!("{BASE}/RGB-Studio-Setup.exe"), redirect(to));
        rig.fails_with(&format!("refusing to download from {host}"))
            .await;
        // never asked for
        assert_eq!(
            rig.fake.asked().last().unwrap(),
            &format!("{BASE}/RGB-Studio-Setup.exe"),
            "{to}"
        );
    }
}

#[tokio::test]
async fn follows_allowed_and_relative_redirects_up_to_five() {
    let (rig, _data) = Rig::found().await;
    let first = format!("{CDN}/RGB-Studio-Setup.exe.sha256");
    let sum = format!("{}  RGB-Studio-Setup.exe\n", hex(INSTALLER));
    rig.fake.set(&first, redirect("/a"));
    rig.fake.set(&format!("{CDN}/a"), redirect("b"));
    rig.fake
        .set(&format!("{CDN}/b"), redirect("https://GitHub.com:443/c"));
    rig.fake.set(
        "https://github.com/c",
        redirect("https://githubusercontent.com/d"),
    );
    // that was the fifth, counting the one on github.com that leads to the CDN
    rig.fake.set("https://githubusercontent.com/d", ok(sum));
    rig.updater.download().await.unwrap();

    let (rig, _data) = Rig::found().await;
    rig.fake.set(&first, redirect(&first));
    rig.fails_with("too many redirects").await;
    let tries = rig.fake.asked().iter().filter(|u| **u == first).count();
    assert_eq!(tries, 5);
}

#[tokio::test]
async fn bad_statuses_are_errors() {
    for (reply, error) in [
        (code(404), "HTTP 404"),
        (code(302), "HTTP 302"),
        (code(500), "HTTP 500"),
    ] {
        let (rig, _data) = Rig::found().await;
        rig.fake.set(&format!("{CDN}/RGB-Studio-Setup.exe"), reply);
        rig.fails_with(error).await;
        assert!(rig
            .logs
            .lock()
            .unwrap()
            .contains(&format!("update failed: {error}")));
    }
}

#[tokio::test]
async fn rejects_wrong_checksum() {
    let (rig, _data) = Rig::found().await;
    let sum = format!("{CDN}/RGB-Studio-Setup.exe.sha256");
    rig.fake.set(
        &sum,
        ok(format!("{}  RGB-Studio-Setup.exe\n", hex(b"other"))),
    );
    rig.fails_with("download didn\u{2019}t match its checksum - not installing it")
        .await;

    for text in ["", "abc", "<html>not found</html>"] {
        rig.fake.set(&sum, ok(text));
        rig.fails_with("the release has no valid checksum").await;
    }
    // only the first 64 characters count, in either case
    rig.fake
        .set(&sum, ok(format!("\n{}junk", hex(INSTALLER).to_uppercase())));
    rig.updater.download().await.unwrap();
}

#[tokio::test]
async fn limits_the_small_answers() {
    let (rig, _data) = Rig::found().await;
    rig.fake.set(
        &format!("{CDN}/RGB-Studio-Setup.exe.sha256"),
        steps(vec![Step::Zeros(60_000), Step::Zeros(6_000)]),
    );
    rig.fails_with("answer is unexpectedly large").await;

    rig.fake.set(
        LATEST,
        Reply {
            length: Some(5 * 1024 * 1024 + 1),
            ..steps(vec![Step::Hang])
        },
    );
    assert_eq!(
        rig.updater.check(true).await,
        json!({"state": "error", "error": "Couldn\u{2019}t reach GitHub (answer is unexpectedly large)"})
    );
}

#[tokio::test]
async fn rejects_oversize_even_without_length() {
    let exe = format!("{CDN}/RGB-Studio-Setup.exe");
    let large = "installer is unexpectedly large";
    let (rig, _data) = Rig::found().await;
    rig.fake.set(
        &exe,
        steps(vec![Step::Chunk(vec![1; 1000]), Step::Zeros(LIMIT - 999)]),
    );
    rig.fails_with(large).await;

    // announced as too large: not read at all
    rig.fake.set(
        &exe,
        Reply {
            length: Some(LIMIT as u64 + 1),
            ..steps(vec![Step::Hang])
        },
    );
    rig.fails_with(large).await;
}

#[tokio::test]
async fn release_size_counts_without_content_length() {
    let data = DataDir::new();
    let fake = github();
    let mut rel = release("v1.2.0");
    rel["assets"][0]["size"] = json!(LIMIT as u64 + 1);
    fake.set(LATEST, ok(rel.to_string()));
    fake.set(
        &format!("{CDN}/RGB-Studio-Setup.exe"),
        steps(vec![Step::Hang]),
    );
    let rig = Rig::new(fake, &data);
    rig.updater.check(false).await;
    rig.fails_with("installer is unexpectedly large").await;
}

#[tokio::test]
async fn draft_or_missing_checksum_is_none() {
    let none = json!({"state": "none", "current": "1.1.1", "note": "No installable release on GitHub yet."});
    let change = |edit: &dyn Fn(&mut Value)| {
        let mut rel = release("v1.2.0");
        edit(&mut rel);
        rel
    };
    let elsewhere = |url: &str| change(&|r| r["assets"][0]["browser_download_url"] = json!(url));
    let cases = [
        change(&|r| r["draft"] = json!(true)),
        change(&|r| r["prerelease"] = json!(true)),
        change(&|r| r["tag_name"] = json!("")),
        change(&|r| {
            r["assets"].as_array_mut().unwrap().pop();
        }),
        change(&|r| {
            r["assets"].as_array_mut().unwrap().remove(0);
        }),
        change(&|r| r["assets"] = Value::Null),
        elsewhere("https://github.com/someone/else/releases/download/v1.2.0/RGB-Studio-Setup.exe"),
        elsewhere("https://github.com/Ynzie/RGB-Studio/releases/download/../../../../x/y"),
        elsewhere("https://github.com.evil.example/Ynzie/RGB-Studio/releases/download/v1.2.0/a"),
        elsewhere("http://github.com/Ynzie/RGB-Studio/releases/download/v1.2.0/a"),
        elsewhere("not an address"),
        release("v1.2.0/../../x"),
        release("v1.2.0 beta"),
        release("1.2.0\\x"),
        release("v"),
        release("v1.2.0_1"),
        json!({"message": "Not Found"}),
    ];
    for rel in cases {
        let data = DataDir::new();
        let fake = github();
        let rig = Rig::new(fake.clone(), &data);
        rig.updater.check(false).await;
        fake.set(LATEST, ok(rel.to_string()));
        assert_eq!(rig.updater.check(false).await, none, "{rel}");
        assert!(rig.updater.latest().is_none());
        assert!(rig.updater.download().await.is_err());
        assert_eq!(rig.updater.status(), none);
    }
}

#[tokio::test]
async fn offline_automatic_check_stays_quiet() {
    let data = DataDir::new();
    let fake = Arc::new(Fake::default());
    fake.on(
        LATEST,
        Reply {
            fail: Some("no network"),
            ..Reply::default()
        },
    );
    let rig = Rig::new(fake.clone(), &data);
    assert_eq!(rig.updater.check(false).await, json!({"state": "idle"}));
    assert_eq!(rig.seen(), Vec::<Value>::new());
    assert_eq!(
        *rig.logs.lock().unwrap(),
        ["update check failed: no network"]
    );

    let error = json!({"state": "error", "error": "Couldn\u{2019}t reach GitHub (no network)"});
    assert_eq!(rig.updater.check(true).await, error);
    assert_eq!(rig.seen(), [json!({"state": "checking"}), error]);

    fake.set(LATEST, ok("<html>"));
    let status = rig.updater.check(true).await;
    assert_eq!(status["state"], "error");
}

#[tokio::test(start_paused = true)]
async fn a_silent_server_is_given_up() {
    let data = DataDir::new();
    let fake = github();
    fake.set(
        LATEST,
        Reply {
            hold: Some(Arc::new(Semaphore::new(0))),
            ..ok("")
        },
    );
    let rig = Rig::new(fake.clone(), &data);
    let status = rig.updater.check(true).await;
    assert_eq!(status["error"], "Couldn\u{2019}t reach GitHub (timed out)");

    fake.set(LATEST, steps(vec![Step::Hang]));
    let status = rig.updater.check(true).await;
    assert_eq!(status["error"], "Couldn\u{2019}t reach GitHub (timed out)");
}

#[tokio::test]
async fn old_installers_removed_on_start() {
    let data = DataDir::new();
    let dir = data.0.join("updates");
    std::fs::create_dir_all(dir.join("RGB-Studio-Setup-9.exe.d")).unwrap();
    let old = [
        "RGB-Studio-Setup-1.0.0.exe",
        "RGB-Studio-Setup-1.1.0-rc.1.exe.part",
        "rgb-studio-setup-1.0.1.EXE",
    ];
    let other = [
        "RGB-Studio-Setup.exe",
        "RGB-Studio-Setup-.exe",
        "RGB-Studio-Setup-1.0.0 (1).exe",
        "RGB-Studio-Setup-1.0.0.exe.bak",
        "other.part",
    ];
    for name in old.iter().chain(&other) {
        std::fs::write(dir.join(name), "x").unwrap();
    }
    Rig::new(github(), &data);
    let mut kept: Vec<&str> = other.to_vec();
    kept.push("RGB-Studio-Setup-9.exe.d");
    kept.sort();
    assert_eq!(files(&dir), kept);
}

#[tokio::test]
async fn file_rechecked_on_disk() {
    let (rig, _data) = Rig::found().await;
    let part = rig.dir.join(format!("{NAME}.part"));
    rig.fake.set(
        &format!("{CDN}/RGB-Studio-Setup.exe"),
        steps(vec![
            Step::Chunk(INSTALLER.into()),
            Step::Tamper(part, INSTALLER.len() as u64),
        ]),
    );
    rig.fails_with("installer changed on disk - not installing it")
        .await;
}

#[tokio::test]
async fn a_failed_download_can_be_tried_again() {
    let (rig, _data) = Rig::found().await;
    let exe = format!("{CDN}/RGB-Studio-Setup.exe");
    rig.fake.set(
        &exe,
        steps(vec![
            Step::Chunk(vec![1; 10]),
            Step::Fail("connection reset"),
        ]),
    );
    rig.fails_with("connection reset").await;
    rig.fake.set(&exe, ok(INSTALLER));
    rig.updater.download().await.unwrap();
    assert_eq!(rig.files(), [NAME]);
}

#[tokio::test]
async fn a_save_that_fails_is_an_error() {
    let (rig, _data) = Rig::found().await;
    std::fs::write(&rig.dir, "a file where the folder should be").unwrap();
    let error = rig.updater.download().await.unwrap_err();
    assert!(
        error.starts_with("couldn\u{2019}t save the installer: "),
        "{error}"
    );
    assert_eq!(rig.updater.status()["error"], error.as_str());
}

#[tokio::test]
async fn a_cancelled_download_leaves_nothing() {
    let (rig, _data) = Rig::found().await;
    let exe = format!("{CDN}/RGB-Studio-Setup.exe");
    rig.fake
        .set(&exe, steps(vec![Step::Chunk(vec![1; 10]), Step::Hang]));
    let updater = rig.updater.clone();
    let task = tokio::spawn(async move { updater.download().await });
    until(|| rig.files() == [format!("{NAME}.part")]).await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    until(|| rig.files().is_empty()).await;
    assert_eq!(
        rig.updater.status(),
        json!({"state": "error", "version": "1.2.0", "error": "the download was cancelled"})
    );
    rig.fake.set(&exe, ok(INSTALLER));
    rig.updater.download().await.unwrap();
    assert_eq!(rig.files(), [NAME]);
}

#[tokio::test]
async fn check_and_second_download_wait_their_turn() {
    let (rig, _data) = Rig::found().await;
    let gate = Arc::new(Semaphore::new(0));
    rig.fake.set(
        &format!("{CDN}/RGB-Studio-Setup.exe"),
        steps(vec![
            Step::Wait(gate.clone()),
            Step::Chunk(INSTALLER.into()),
        ]),
    );
    let updater = rig.updater.clone();
    let task = tokio::spawn(async move { updater.download().await });
    until(|| {
        rig.fake
            .asked()
            .iter()
            .any(|u| u.ends_with("Setup.exe") && u.starts_with(CDN))
    })
    .await;
    rig.seen();
    let asked = rig.fake.asked().len();

    let downloading = json!({"state": "downloading", "version": "1.2.0", "progress": 0});
    assert_eq!(rig.updater.check(true).await, downloading);
    assert_eq!(rig.updater.check(false).await, downloading);
    assert!(rig.updater.download().await.is_err());
    assert_eq!(rig.updater.status(), downloading);
    assert_eq!(rig.fake.asked().len(), asked);
    assert_eq!(rig.seen(), Vec::<Value>::new());

    gate.add_permits(1);
    task.await.unwrap().unwrap();

    // installing: nothing more until the installer is reported as not started
    assert!(rig.updater.download().await.is_err());
    assert_eq!(rig.updater.check(true).await["state"], "installing");
    rig.updater.install_failed("access denied");
    let error = "couldn\u{2019}t start the installer: access denied";
    assert_eq!(
        rig.updater.status(),
        json!({"state": "error", "version": "1.2.0", "error": error})
    );
    assert_eq!(
        rig.logs.lock().unwrap().last().unwrap(),
        &format!("update failed: {error}")
    );
    gate.add_permits(1);
    rig.updater.download().await.unwrap();
}

#[tokio::test]
async fn install_failed_means_nothing_unless_installing() {
    let (rig, _data) = Rig::found().await;
    let before = rig.updater.status();
    rig.updater.install_failed("x");
    assert_eq!(rig.updater.status(), before);
}

#[tokio::test]
async fn a_check_that_ends_during_a_download_changes_nothing() {
    let (rig, _data) = Rig::found().await;
    let (answer, bytes) = (Arc::new(Semaphore::new(0)), Arc::new(Semaphore::new(0)));
    rig.fake.set(
        LATEST,
        Reply {
            hold: Some(answer.clone()),
            ..ok(release("v1.3.0").to_string())
        },
    );
    rig.fake.set(
        &format!("{CDN}/RGB-Studio-Setup.exe"),
        steps(vec![
            Step::Wait(bytes.clone()),
            Step::Chunk(INSTALLER.into()),
        ]),
    );
    let updater = rig.updater.clone();
    let check = tokio::spawn(async move { updater.check(false).await });
    until(|| rig.fake.asked().len() == 2).await;
    let updater = rig.updater.clone();
    let download = tokio::spawn(async move { updater.download().await });
    until(|| rig.updater.status()["state"] == "downloading").await;

    answer.add_permits(1);
    assert_eq!(check.await.unwrap()["state"], "downloading");
    assert_eq!(rig.updater.latest().unwrap().version, "1.2.0");
    bytes.add_permits(1);
    download.await.unwrap().unwrap();
}

#[tokio::test]
async fn checks_go_one_at_a_time() {
    let data = DataDir::new();
    let fake = github();
    let gate = Arc::new(Semaphore::new(0));
    fake.set(
        LATEST,
        Reply {
            hold: Some(gate.clone()),
            ..ok(release("v1.1.1").to_string())
        },
    );
    fake.on(LATEST, ok(release("v1.2.0").to_string()));
    let rig = Rig::new(fake.clone(), &data);
    let updater = rig.updater.clone();
    let first = tokio::spawn(async move { updater.check(true).await });
    until(|| fake.asked().len() == 1).await;

    // a second automatic one is dropped, a manual one waits
    assert_eq!(rig.updater.check(false).await, json!({"state": "checking"}));
    let updater = rig.updater.clone();
    let second = tokio::spawn(async move { updater.check(true).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(fake.asked().len(), 1);

    gate.add_permits(1);
    assert_eq!(first.await.unwrap()["state"], "none");
    assert_eq!(second.await.unwrap()["state"], "available");
    let states: Vec<Value> = rig.seen().iter().map(|s| s["state"].clone()).collect();
    // the second one shows at once that it is looking; the answers keep their order
    assert_eq!(states, ["checking", "checking", "none", "available"]);
}

#[tokio::test]
async fn callbacks_may_call_back_and_panic() {
    let data = DataDir::new();
    let slot: Arc<Mutex<Option<Arc<Updater>>>> = Arc::default();
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let (a, b, s) = (slot.clone(), slot.clone(), seen.clone());
    let cfg = UpdaterConfig {
        owner: "Ynzie".into(),
        repo: "RGB-Studio".into(),
        version: "1.1.1".into(),
        dir: data.0.join("updates"),
        log: Box::new(move |_| {
            a.lock().unwrap().as_ref().unwrap().status();
        }),
        on_status: Box::new(move |status| {
            s.lock().unwrap().push(status.clone());
            let updater = b.lock().unwrap().clone().unwrap();
            updater.latest();
            if status["state"] == "installing" {
                updater.install_failed("no");
            }
            panic!("a window that is gone");
        }),
    };
    let updater = Arc::new(Updater::new(cfg, github()));
    *slot.lock().unwrap() = Some(updater.clone());
    updater.check(false).await;
    updater.download().await.unwrap();
    assert_eq!(seen.lock().unwrap().last().unwrap()["state"], "error");
}

/// A check held at the server, then started as the app would.
fn held_release(fake: &Fake) -> Arc<Semaphore> {
    let gate = Arc::new(Semaphore::new(0));
    fake.set(
        LATEST,
        Reply {
            hold: Some(gate.clone()),
            ..ok(release("v1.2.0").to_string())
        },
    );
    gate
}

fn start_check(rig: &Rig) -> tokio::task::JoinHandle<Value> {
    let updater = rig.updater.clone();
    tokio::spawn(async move { updater.check(true).await })
}

async fn give_up(check: tokio::task::JoinHandle<Value>) {
    check.abort();
    assert!(check.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn a_dropped_manual_check_puts_the_status_back() {
    let data = DataDir::new();
    let fake = github();
    fake.set(LATEST, ok(release("v1.1.1").to_string()));
    let rig = Rig::new(fake.clone(), &data);
    let before = rig.updater.check(false).await;
    rig.seen();

    held_release(&fake);
    let check = start_check(&rig);
    until(|| fake.asked().len() == 2).await;
    give_up(check).await;
    assert_eq!(rig.updater.status(), before);
    assert_eq!(rig.seen(), [json!({"state": "checking"}), before.clone()]);

    fake.set(
        LATEST,
        Reply {
            fail: Some("no network"),
            ..Reply::default()
        },
    );
    assert_eq!(rig.updater.check(false).await, before);
}

#[tokio::test]
async fn a_dropped_check_leaves_another_ones_checking() {
    // the one that is waiting its turn, then the one at the server
    for drop_first in [false, true] {
        let data = DataDir::new();
        let fake = github();
        let gate = held_release(&fake);
        let rig = Rig::new(fake.clone(), &data);
        let first = start_check(&rig);
        until(|| fake.asked().len() == 1).await;
        let second = start_check(&rig);
        until(|| rig.statuses.lock().unwrap().len() == 2).await;
        let (dropped, kept) = if drop_first {
            (first, second)
        } else {
            (second, first)
        };
        give_up(dropped).await;
        assert_eq!(rig.updater.status(), json!({"state": "checking"}));
        gate.add_permits(2);
        assert_eq!(kept.await.unwrap()["state"], "available");
        assert_eq!(rig.updater.status()["state"], "available");
    }
}

#[tokio::test]
async fn two_dropped_checks_restore_what_was_there_before_both() {
    let data = DataDir::new();
    let fake = github();
    held_release(&fake);
    let rig = Rig::new(fake.clone(), &data);
    let first = start_check(&rig);
    until(|| fake.asked().len() == 1).await;
    let second = start_check(&rig);
    until(|| rig.statuses.lock().unwrap().len() == 2).await;
    give_up(second).await;
    give_up(first).await;
    assert_eq!(rig.updater.status(), json!({"state": "idle"}));
    assert_eq!(rig.seen().last().unwrap(), &json!({"state": "idle"}));
}

#[tokio::test]
async fn a_checksum_with_a_byte_order_mark_is_read() {
    let (rig, _data) = Rig::found().await;
    let sum = format!("\u{feff}{}  RGB-Studio-Setup.exe\r\n", hex(INSTALLER));
    rig.fake
        .set(&format!("{CDN}/RGB-Studio-Setup.exe.sha256"), ok(sum));
    rig.updater.download().await.unwrap();
}

/// The app runs as admin and anyone can write to the update folder, so a link
/// left there must not lead a write elsewhere.
#[cfg(unix)]
#[tokio::test]
async fn links_in_the_update_folder_are_not_followed() {
    use std::os::unix::fs::symlink;
    let (rig, data) = Rig::found().await;
    let target = data.0.join("precious");
    std::fs::write(&target, "keep me").unwrap();
    std::fs::create_dir_all(&rig.dir).unwrap();
    let part = rig.dir.join(format!("{NAME}.part"));
    let path = rig.dir.join(NAME);
    symlink(&target, &part).unwrap();
    symlink(&target, &path).unwrap();
    rig.updater.download().await.unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"keep me");
    assert!(std::fs::symlink_metadata(&path).unwrap().is_file());
    assert_eq!(rig.files(), [NAME]);

    // one that turns up at the final name during the download
    rig.updater.install_failed("x");
    rig.fake.set(
        &format!("{CDN}/RGB-Studio-Setup.exe"),
        steps(vec![
            Step::Chunk(INSTALLER.into()),
            Step::Link {
                part,
                target: target.clone(),
                at: path.clone(),
            },
        ]),
    );
    rig.updater.download().await.unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"keep me");
    assert!(std::fs::symlink_metadata(&path).unwrap().is_file());
}

/// The same for the folder itself: neither the clean-up nor a download may work
/// in the folder it leads to.
#[cfg(unix)]
#[tokio::test]
async fn an_update_folder_that_is_a_link_is_refused() {
    let data = DataDir::new();
    let elsewhere = data.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join(NAME), "keep me").unwrap();
    std::os::unix::fs::symlink(&elsewhere, data.0.join("updates")).unwrap();

    let rig = Rig::new(github(), &data);
    assert_eq!(std::fs::read(elsewhere.join(NAME)).unwrap(), b"keep me");
    rig.updater.check(false).await;
    let error = rig.updater.download().await.unwrap_err();
    assert_eq!(
        error,
        "the updates folder is a link - not installing from it"
    );
    assert_eq!(std::fs::read(elsewhere.join(NAME)).unwrap(), b"keep me");
    assert_eq!(rig.files(), [NAME]);
}

#[tokio::test]
async fn a_folder_in_the_way_is_a_save_error() {
    for name in [NAME.to_string(), format!("{NAME}.part")] {
        let (rig, _data) = Rig::found().await;
        let inside = rig.dir.join(&name).join("x");
        std::fs::create_dir_all(&inside).unwrap();
        let error = rig.updater.download().await.unwrap_err();
        assert!(
            error.starts_with("couldn\u{2019}t save the installer: "),
            "{error}"
        );
        assert!(inside.is_dir());
        assert_eq!(rig.files(), [name]);
    }
}
