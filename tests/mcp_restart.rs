//! `rcad mcp` moving onto a new build of itself between calls (src/agent_restart.rs): the client keeps
//! talking on the same pipes, and the open document, unsaved changes included, carries on.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

/// A folder with `bin/rcad`, the program under test (a hard link, or a copy).
fn setup(name: &str) -> (PathBuf, PathBuf) {
    let d = std::env::temp_dir().join(format!("rcad-restart-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("bin")).unwrap();
    let bin = d.join("bin/rcad");
    if std::fs::hard_link(env!("CARGO_BIN_EXE_rcad"), &bin).is_err() {
        std::fs::copy(env!("CARGO_BIN_EXE_rcad"), &bin).unwrap();
    }
    (d, bin)
}

/// Put a new file at `bin` the way an installer does: written beside it, then renamed over it. Its time
/// stamp is a minute old, so it counts as settled at once.
fn replace(bin: &Path, content: Option<&[u8]>) {
    let tmp = bin.with_file_name(".rcad.new");
    match content {
        Some(c) => std::fs::write(&tmp, c).unwrap(),
        None => {
            std::fs::copy(env!("CARGO_BIN_EXE_rcad"), &tmp).unwrap();
        }
    }
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    let f = std::fs::File::options().write(true).open(&tmp).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
    drop(f);
    std::fs::rename(&tmp, bin).unwrap();
}

fn same_file(a: &Path, b: &Path) -> bool {
    let (Ok(a), Ok(b)) = (std::fs::metadata(a), std::fs::metadata(b)) else { return false };
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

struct Mcp {
    child: std::process::Child,
    lines: Receiver<String>,
    id: u64,
    stderr: PathBuf,
}

impl Mcp {
    fn start(dir: &Path, bin: &Path, env: &[(&str, &str)]) -> Mcp {
        let stderr = dir.join("stderr.txt");
        let mut c = Command::new(bin);
        c.arg("mcp").current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(std::fs::File::create(&stderr).unwrap());
        for (k, v) in env {
            c.env(k, v);
        }
        let mut child = c.spawn().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for l in out.lines() {
                let Ok(l) = l else { break };
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        Mcp { child, lines, id: 0, stderr }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn send(&mut self, text: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        stdin.write_all(text.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    fn reply(&mut self) -> Value {
        let l = self.lines.recv_timeout(Duration::from_secs(180)).unwrap_or_else(|_| panic!("no reply; stderr:\n{}", self.log()));
        serde_json::from_str(&l).unwrap()
    }

    fn msg(&mut self, method: &str, params: Value) -> String {
        self.id += 1;
        format!("{}\n", json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}))
    }

    fn req(&mut self, method: &str, params: Value) -> Value {
        let m = self.msg(method, params);
        self.send(&m);
        let r = self.reply();
        assert_eq!(r["id"], json!(self.id), "{r}");
        r
    }

    /// The call's result (the first text, parsed), with whether it failed.
    fn call(&mut self, name: &str, args: Value) -> (Value, bool) {
        let r = self.req("tools/call", json!({"name": name, "arguments": args}));
        let text = r["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
        (serde_json::from_str(&text).unwrap_or(json!(text)), r["result"]["isError"] == json!(true))
    }

    fn ok(&mut self, name: &str, args: Value) -> Value {
        let (v, err) = self.call(name, args);
        assert!(!err, "{name}: {v}\nstderr:\n{}", self.log());
        v
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.stderr).unwrap_or_default()
    }

    fn init(&mut self) {
        let r = self.req("initialize", json!({"protocolVersion": "2025-03-26", "capabilities": {"roots": {}}, "clientInfo": {"name": "test", "version": "1"}}));
        assert_eq!(r["result"]["capabilities"]["tools"]["listChanged"], json!(true));
        self.send("{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n");
    }

    /// The kernel workers (children) of the server.
    fn children(&self) -> Vec<String> {
        let pid = self.pid();
        std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default().split_whitespace().map(String::from).collect()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn running(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "))
}

/// A part, saved, then changed without saving.
fn model(m: &mut Mcp) {
    m.ok("new_document", json!({"units": "mm"}));
    m.ok("create_sketch", json!({"plane": "top"}));
    m.ok("sketch_add", json!({"sketch_id": 1, "items": [{"type": "rect", "corner1": [0, 0], "corner2": [20, 10]}]}));
    m.ok("add_feature", json!({"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": 5}}));
    m.ok("save_document", json!({"path": "part.json"}));
    // unsaved from here on
    m.ok("set_variable", json!({"name": "t", "expr": "7"}));
    m.ok("create_sketch", json!({"plane": "top"}));
    m.ok("sketch_add", json!({"sketch_id": 3, "items": [{"type": "circle", "center": [40, 0], "radius": 3}]}));
    m.ok("add_feature", json!({"kind": "extrude", "params": {"profiles": [{"sketch": 3}], "depth": "t"}}));
}

fn check_model(d: &Value) {
    assert_eq!(d["features"].as_array().unwrap().len(), 4, "{d}");
    assert_eq!(d["variables"], json!([{"name": "t", "expr": "7"}]), "{d}");
    assert_eq!(d["parts"].as_array().unwrap().len(), 2, "{d}");
}

#[cfg(target_os = "linux")]
#[test]
fn switches_to_a_new_build_between_calls_and_keeps_the_document() {
    let (dir, bin) = setup("switch");
    let mut m = Mcp::start(&dir, &bin, &[]);
    m.init();
    model(&mut m);
    let pid = m.pid();
    let exe = PathBuf::from(format!("/proc/{pid}/exe"));
    assert!(same_file(&exe, &bin));
    let old_workers = m.children();
    assert_eq!(old_workers.len(), 1, "{old_workers:?}");
    let saved = std::fs::read_to_string(dir.join("part.json")).unwrap();

    // 1. a new build found as requests come in: two sent at once, so the second is already read
    // (buffered) when the first takes the server over to the new build
    replace(&bin, None);
    let a = m.msg("tools/call", json!({"name": "describe", "arguments": {}}));
    let b = m.msg("tools/list", json!({}));
    m.send(&(a + &b));
    let r1 = m.reply();
    let r2 = m.reply();
    assert_eq!(r1["id"], json!(m.id - 1), "{r1}");
    assert_eq!(r2["id"], json!(m.id), "{r2}");
    assert!(r2["result"]["tools"].as_array().is_some_and(|t| t.len() > 50), "{r2}");
    let d: Value = serde_json::from_str(r1["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let note = d["rcad_updated"].as_str().unwrap_or_else(|| panic!("no note: {d}\n{}", m.log()));
    assert!(note.contains("rcad updated") && note.contains("part.json reopened with its unsaved changes"), "{note}");
    assert!(d["rcad_version"].as_str().unwrap().starts_with(env!("CARGO_PKG_VERSION")));
    check_model(&d);
    // the same process, now running the new file; the old kernel worker is gone and one new one runs
    assert_eq!(m.pid(), pid);
    assert!(same_file(&exe, &bin), "still on the old build");
    let start = Instant::now();
    while old_workers.iter().any(|w| running(w)) {
        assert!(start.elapsed() < Duration::from_secs(10), "the old kernel worker {old_workers:?} is still running");
        std::thread::sleep(Duration::from_millis(50));
    }
    let kids = m.children();
    assert_eq!(kids.len(), 1, "{kids:?}");
    assert!(kids.iter().all(|k| running(k)), "{kids:?}");
    // the note comes once; the stream carries on as before
    let d = m.ok("describe", json!({}));
    assert!(d.get("rcad_updated").is_none(), "{d}");
    assert_eq!(m.req("ping", json!({}))["result"], json!({}));
    // nothing was written to the document until the agent saved
    assert_eq!(std::fs::read_to_string(dir.join("part.json")).unwrap(), saved);

    // 2. while idle: the server moves over by itself, before the next request
    let workers = m.children();
    replace(&bin, None);
    let start = Instant::now();
    while !same_file(&exe, &bin) {
        assert!(start.elapsed() < Duration::from_secs(30), "didn't switch while idle\n{}", m.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    let d = m.ok("describe", json!({}));
    assert!(d["rcad_updated"].as_str().is_some_and(|n| n.contains("unsaved changes")), "{d}");
    check_model(&d);
    assert!(workers.iter().all(|w| !running(w)), "{workers:?}");

    // saving after it all writes the unsaved changes made before both switches
    let v = m.ok("save_document", json!({}));
    assert_eq!(v["saved"], json!("part.json"));
    let text = std::fs::read_to_string(dir.join("part.json")).unwrap();
    assert!(text.contains("\"t\""), "the variable isn't in the saved file");
    assert_eq!(m.log().matches("handing over").count(), 2, "{}", m.log());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn a_broken_new_build_is_not_switched_to() {
    let (dir, bin) = setup("broken");
    let mut m = Mcp::start(&dir, &bin, &[]);
    m.init();
    model(&mut m);
    let exe = PathBuf::from(format!("/proc/{}/exe", m.pid()));

    // a program that fails, then one that isn't a program at all
    replace(&bin, Some(b"#!/bin/sh\nexit 3\n"));
    for _ in 0..3 {
        let d = m.ok("describe", json!({}));
        assert!(d.get("rcad_updated").is_none(), "{d}");
        check_model(&d);
    }
    // idle polls don't try it again either
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(m.log().matches("doesn't run").count(), 1, "{}", m.log());
    replace(&bin, Some(b"\x7fELF truncated"));
    let d = m.ok("describe", json!({}));
    assert!(d.get("rcad_updated").is_none(), "{d}");
    assert_eq!(m.log().matches("doesn't run").count(), 2, "{}", m.log());
    assert!(!m.log().contains("handing over"), "{}", m.log());
    assert!(!same_file(&exe, &bin));

    // a good build after them is taken
    replace(&bin, None);
    let d = m.ok("describe", json!({}));
    assert!(d["rcad_updated"].as_str().is_some(), "{d}\n{}", m.log());
    check_model(&d);
    assert!(same_file(&exe, &bin));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn no_restart_when_turned_off() {
    let (dir, bin) = setup("off");
    let mut m = Mcp::start(&dir, &bin, &[("RCAD_MCP_NO_RESTART", "1")]);
    m.init();
    let exe = PathBuf::from(format!("/proc/{}/exe", m.pid()));
    m.ok("new_document", json!({}));
    replace(&bin, None);
    std::thread::sleep(Duration::from_secs(3));
    let d = m.ok("describe", json!({}));
    assert!(d.get("rcad_updated").is_none(), "{d}");
    assert!(!same_file(&exe, &bin));
    let _ = std::fs::remove_dir_all(&dir);
}
