//! `rcad mcp` moving onto a new build of itself between tool calls.
//!
//! Agents start `rcad mcp` once and keep it for their whole session, so when the `rcad` they started
//! is replaced (the nightly installed over `~/.local/share/rcad/rcad`) they would stay on the old one.
//! Between requests the server looks at the file it was started from; once that is a different,
//! complete file that runs (`--version`), it writes what the session holds (the open document as a
//! snapshot with its path and active Part Studio, what the client said at `initialize`, and any input
//! already read but not handled) to a handoff file, stops its kernel worker and `exec`s the new file
//! with the same arguments. The process, its pipes and so the JSON-RPC stream stay the same; the new
//! program reads the handoff before the next request, so the client sees nothing but a note in the
//! next tool result.
//!
//! Unix only (Windows can't replace a running program's image); `RCAD_MCP_NO_RESTART=1` turns it off.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Session;

/// Where the handoff file is named for the new program.
pub const HANDOFF_ENV: &str = "RCAD_MCP_HANDOFF";
/// Set to 1 to keep running the program that was started.
pub const OFF_ENV: &str = "RCAD_MCP_NO_RESTART";
/// A file younger than this may still be being written: wait until it has been left alone this long.
const SETTLE: Duration = Duration::from_secs(3);
/// How long the new program may take to print its version.
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);

/// What the client sent with `initialize`, kept across restarts (the new program never sees it).
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Client {
    pub initialized: bool,
    pub protocol_version: Option<String>,
    pub capabilities: Value,
    pub client_info: Value,
}

/// Everything the next program needs to carry on.
#[derive(Serialize, Deserialize)]
pub struct Handoff {
    /// The version (build) that wrote it.
    pub from: String,
    pub client: Client,
    /// Input read from stdin but not yet handled (the request that found the new build, and any after it).
    #[serde(with = "bytes_b64")]
    pub pending: Vec<u8>,
    /// The whole document as `save_document` would write it, unsaved changes included. None in bridge mode.
    pub document: Option<String>,
    pub path: Option<String>,
    /// The active Part Studio.
    pub studio: usize,
    /// Build-cache keys of the Part Studios as opened or last saved.
    pub saved_keys: Vec<u64>,
    /// A hash of the tool list, to tell the client when it changed.
    pub tools_hash: u64,
}

mod bytes_b64 {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(b))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let t = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD.decode(t).map_err(serde::de::Error::custom)
    }
}

/// FNV-1a: a hash that stays the same from one build to the next.
pub fn stable_hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// This build's version: the package version, or the release's `VERSION` file beside the program
/// (`0.14.0-nightly.20261207+3cc855e`) when it is for this version.
pub fn build_label(exe: Option<&Path>) -> String {
    let pkg = env!("CARGO_PKG_VERSION");
    let file = exe.and_then(|e| std::fs::canonicalize(e).ok()).and_then(|e| std::fs::read_to_string(e.with_file_name("VERSION")).ok());
    match file.map(|f| f.trim().to_string()) {
        Some(f) if f == pkg || f.starts_with(&format!("{pkg}-")) || f.starts_with(&format!("{pkg}+")) => f,
        _ => pkg.to_string(),
    }
}

/// stdin with the input the previous program had read but not handled in front of it. Read through a
/// `BufReader` of our own (not `std::io::stdin()`'s, whose buffer can't be got at), so what is buffered
/// can be handed on.
pub struct Input {
    pending: Vec<u8>,
    pos: usize,
    #[cfg(unix)]
    raw: std::mem::ManuallyDrop<std::fs::File>,
    #[cfg(not(unix))]
    raw: std::io::Stdin,
}

impl Input {
    pub fn stdin(pending: Vec<u8>) -> Input {
        #[cfg(unix)]
        let raw = {
            use std::os::fd::FromRawFd;
            // fd 0 stays open for the next program: never closed here
            std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(0) })
        };
        #[cfg(not(unix))]
        let raw = std::io::stdin();
        Input { pending, pos: 0, raw }
    }

    fn rest(&self) -> &[u8] {
        &self.pending[self.pos..]
    }
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos < self.pending.len() {
            let n = buf.len().min(self.pending.len() - self.pos);
            buf[..n].copy_from_slice(&self.pending[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        self.raw.read(buf)
    }
}

/// What has been read from stdin but not yet handled.
pub fn unread(r: &std::io::BufReader<Input>) -> Vec<u8> {
    let mut v = r.buffer().to_vec();
    v.extend_from_slice(r.get_ref().rest());
    v
}

/// Whether a request is waiting (buffered, or on stdin within `wait`). Without a way to wait, true.
pub fn input_waiting(r: &std::io::BufReader<Input>, wait: Duration) -> bool {
    if !r.buffer().is_empty() || !r.get_ref().rest().is_empty() {
        return true;
    }
    #[cfg(unix)]
    {
        #[repr(C)]
        struct PollFd {
            fd: i32,
            events: i16,
            revents: i16,
        }
        #[cfg(target_os = "linux")]
        type Nfds = u64;
        #[cfg(not(target_os = "linux"))]
        type Nfds = u32;
        unsafe extern "C" {
            fn poll(fds: *mut PollFd, n: Nfds, timeout: i32) -> i32;
        }
        let mut p = PollFd { fd: 0, events: 1 /* POLLIN */, revents: 0 };
        // readable, closed (POLLHUP) or failed: let the read find out which
        unsafe { poll(&mut p, 1, wait.as_millis() as i32) != 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = wait;
        true
    }
}

/// The identity of a file: a different one is a new build.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Sig {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: std::time::SystemTime,
}

#[cfg(unix)]
fn sig(p: &Path) -> Option<Sig> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(p).ok()?;
    m.is_file().then(|| Sig { dev: m.dev(), ino: m.ino(), len: m.len(), mtime: m.modified().unwrap_or(std::time::UNIX_EPOCH) })
}

/// Watches the program's file for a new build.
pub struct Watch {
    /// The path the program was started by (through PATH and symlinks as they are each time).
    pub launch: PathBuf,
    start: Sig,
    /// A new build that didn't run: not tried again until the file changes once more.
    rejected: Option<Sig>,
    /// A new build first seen at this time (to let a copy in progress finish).
    seen: Option<(Sig, Instant)>,
    pub label: String,
}

impl Watch {
    /// None when switching is off or not possible here (Windows, the bridge, no file to watch).
    pub fn new(bridged: bool) -> Option<Watch> {
        if bridged || std::env::var(OFF_ENV).is_ok_and(|v| !v.is_empty() && v != "0") {
            return None;
        }
        Self::new_unix()
    }

    #[cfg(not(unix))]
    fn new_unix() -> Option<Watch> {
        None
    }

    #[cfg(unix)]
    fn new_unix() -> Option<Watch> {
        let argv0 = PathBuf::from(std::env::args_os().next()?);
        let launch = if argv0.components().count() > 1 {
            std::env::current_dir().ok()?.join(&argv0)
        } else {
            use std::os::unix::fs::PermissionsExt;
            std::env::split_paths(&std::env::var_os("PATH")?)
                .map(|d| d.join(&argv0))
                .find(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))?
        };
        let start = sig(&launch)?;
        // only when that file is the program running (not a wrapper, nor already replaced)
        #[cfg(target_os = "linux")]
        let me = sig(Path::new("/proc/self/exe"));
        #[cfg(not(target_os = "linux"))]
        let me = std::env::current_exe().ok().and_then(|e| sig(&e));
        if me.is_none_or(|m| (m.dev, m.ino) != (start.dev, start.ino)) {
            eprintln!("rcad mcp: {} is not the running program; not watching it for updates", launch.display());
            return None;
        }
        let label = build_label(Some(&launch));
        Some(Watch { launch, start, rejected: None, seen: None, label })
    }

    /// A new build at the launch path that is complete and runs, once per change. Cheap when nothing
    /// changed (one stat).
    #[cfg(unix)]
    pub fn ready(&mut self) -> Option<PathBuf> {
        let now = sig(&self.launch)?;
        if now == self.start || Some(now) == self.rejected {
            return None;
        }
        // settled: left alone for SETTLE, by its time stamp or by our watching
        let old = now.mtime.elapsed().is_ok_and(|e| e >= SETTLE);
        let watched = match self.seen {
            Some((s, t)) if s == now => t.elapsed() >= SETTLE,
            _ => {
                self.seen = Some((now, Instant::now()));
                false
            }
        };
        if !old && !watched {
            return None;
        }
        match runs(&self.launch) {
            Ok(_) if sig(&self.launch) == Some(now) => Some(self.launch.clone()),
            // changed again while it ran: look again later
            Ok(_) => None,
            Err(e) => {
                eprintln!("rcad mcp: warning: {} changed but the new program doesn't run ({e}); staying on {}", self.launch.display(), self.label);
                self.rejected = Some(now);
                None
            }
        }
    }

    #[cfg(not(unix))]
    pub fn ready(&mut self) -> Option<PathBuf> {
        None
    }

    /// The exec failed after all: don't try this build again.
    pub fn reject_current(&mut self) {
        #[cfg(unix)]
        {
            self.rejected = sig(&self.launch);
        }
    }
}

/// Run `exe --version` (no input, a time limit): its output, or why it failed.
fn runs(exe: &Path) -> Result<String, String> {
    use std::process::{Command, Stdio};
    let mut c = Command::new(exe).arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).env_remove(HANDOFF_ENV).spawn().map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        match c.try_wait() {
            Ok(Some(st)) => {
                let mut out = String::new();
                if let Some(mut o) = c.stdout.take() {
                    let _ = o.read_to_string(&mut out);
                }
                return if st.success() && !out.trim().is_empty() { Ok(out.trim().to_string()) } else { Err(format!("--version: {st}")) };
            }
            Ok(None) if start.elapsed() < VERSION_TIMEOUT => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = c.kill();
                let _ = c.wait();
                return Err(format!("--version took over {} s", VERSION_TIMEOUT.as_secs()));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Write the handoff (only this user can read it) and return its path.
pub fn write_handoff(h: &Handoff) -> Result<PathBuf, String> {
    use std::io::Write;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let path = std::env::temp_dir().join(format!("rcad-mcp-handoff-{}-{nanos}.json", std::process::id()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(serde_json::to_string(h).map_err(|e| e.to_string())?.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// The handoff the program that exec'd this one left, if any (read once, then deleted).
pub fn take_handoff() -> Option<Handoff> {
    let path = std::env::var_os(HANDOFF_ENV)?;
    // not for the kernel worker or anything else started from here
    unsafe { std::env::remove_var(HANDOFF_ENV) };
    let text = std::fs::read_to_string(&path);
    let _ = std::fs::remove_file(&path);
    match text.map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())) {
        Ok(h) => Some(h),
        Err(e) => {
            eprintln!("rcad mcp: can't read the handoff {}: {e}", Path::new(&path).display());
            None
        }
    }
}

/// Replace this program with `exe` (same arguments, same pipes), passing it `handoff`. Returns only on failure.
#[cfg(unix)]
pub fn exec(exe: &Path, handoff: &Path) -> String {
    use std::os::unix::process::CommandExt;
    let mut args = std::env::args_os();
    let argv0 = args.next().unwrap_or_else(|| exe.as_os_str().to_owned());
    std::process::Command::new(exe).arg0(argv0).args(args).env(HANDOFF_ENV, handoff).exec().to_string()
}

#[cfg(not(unix))]
pub fn exec(_exe: &Path, _handoff: &Path) -> String {
    "not supported here".into()
}

impl Session {
    /// What the next program needs of this session.
    pub(super) fn handoff_state(&mut self) -> (String, Option<String>, usize, Vec<u64>) {
        let (json, cur) = self.workspace_json();
        let mut keys: Vec<u64> = self.saved_keys.iter().copied().collect();
        keys.sort_unstable();
        (json, self.path.clone(), cur, keys)
    }

    /// Carry on with the document the previous program had open. Returns what to tell the agent.
    pub(super) fn restore(&mut self, document: &str, path: Option<String>, studio: usize, saved_keys: &[u64]) -> Result<String, String> {
        let ws = crate::workspace::Workspace::from_json(document).map_err(|e| e.to_string())?;
        let cur = studio.min(ws.studios.len().saturating_sub(1));
        self.doc = ws.studios.get(cur).map(|s| s.doc.clone()).unwrap_or_default();
        self.ws = ws;
        self.cur = cur;
        let p = path.as_deref().map(Path::new);
        self.kernel.cache_dirs = crate::build_cache::dirs_for(p);
        crate::cam_sim_saves::set_doc(p);
        self.saved_keys = saved_keys.iter().copied().collect();
        self.path = path.clone();
        let built = self.rebuild();
        let empty = self.ws.studios.len() <= 1 && self.doc.features.is_empty() && self.ws.assemblies.is_empty() && self.ws.drawings.is_empty() && self.ws.cams.is_empty();
        let mut what = match &path {
            Some(p) => {
                let same = std::fs::read_to_string(p).ok().is_some_and(|t| t == document);
                // a working copy: the link beside it (the revision it was opened at) is on disk and untouched
                let name = match crate::remote::link_for(Path::new(p)) {
                    Some(l) => {
                        format!("{}'s {} (working copy {p}, still against the revision it was opened at)", l.host, if l.remote_path.is_empty() { &l.id } else { &l.remote_path })
                    }
                    None => p.clone(),
                };
                format!("{name} reopened{}", if same { "" } else { " with its unsaved changes" })
            }
            None if empty => "no document was open".to_string(),
            None => "the unsaved document reopened".to_string(),
        };
        if self.ws.studios.len() > 1 {
            what += &format!(", Part Studio {} active", self.cur);
        }
        if let Err(e) = built {
            what += &format!(" (rebuilding it failed: {e})");
        }
        Ok(what)
    }
}
