//! Shared helpers: paths, secret scrubbing, streamer masking, logging, shell, TTL cache, config.
use regex::Regex;
use serde_json::{json, Map, Value};
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const VERSION: &str = "2.7";
pub const FPS_CAP_MIN: i64 = 5;
pub const FPS_CAP_MAX: i64 = 240;
pub const ARCEUS_AUTOEXEC: &str = "/storage/emulated/0/Arceus X/Autoexec";
pub const EXTRA_EXEC_DIRS: [&str; 8] = [
    "/storage/emulated/0/Fluxus/Autoexec", "/storage/emulated/0/Codex/Autoexec",
    "/storage/emulated/0/Cryptic/Autoexec", "/storage/emulated/0/Punk/Autoexec",
    "/storage/emulated/0/Trigon/Autoexec", "/storage/emulated/0/FrostWare/Autoexec",
    "/storage/emulated/0/Evon/Autoexec", "/storage/emulated/0/RonixExploit/Autoexec",
];
pub fn known_exec_dirs() -> Vec<String> {
    let mut v = vec!["/storage/emulated/0/Delta/Autoexecute".to_string(), ARCEUS_AUTOEXEC.to_string()];
    v.extend(EXTRA_EXEC_DIRS.iter().map(|s| s.to_string()));
    v
}
pub const TERMUX: &str = "/data/data/com.termux/files";
pub const MAX_SHOTS: usize = 20;
pub const LOGO: &str = r#"
 ██████╗  █████╗ ██████╗ ███╗   ██╗████████╗
██╔════╝ ██╔══██╗██╔══██╗████╗  ██║╚══██╔══╝
██║  ███╗███████║██████╔╝██╔██╗ ██║   ██║   
██║   ██║██╔══██║██╔══██╗██║╚██╗██║   ██║   
╚██████╔╝██║  ██║██║  ██║██║ ╚████║   ██║   
 ╚═════╝ ╚═╝  ╚═╝╚═╝  ╚═╝╚═╝  ╚═══╝   ╚═╝ 
"#;

// ---------------------------------------------------------------- small helpers
pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}
pub fn sleep(sec: f64) {
    if sec > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(sec));
    }
}
pub fn fmt_dur(sec: f64) -> String {
    let s = sec.max(0.0) as i64;
    format!("{:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}
pub fn rx(p: &str) -> Regex {
    Regex::new(p).expect("bad regex")
}
/// shlex.quote
pub fn quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}
pub fn trunc(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
pub fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}
pub fn parse_i(s: &str) -> Option<i64> {
    s.trim().parse::<i64>().ok()
}
pub fn geteuid() -> u32 {
    unsafe { libc::geteuid() }
}
pub fn which(name: &str) -> Option<String> {
    let path = std::env::var("PATH").unwrap_or_default();
    for d in path.split(':') {
        let p = Path::new(d).join(name);
        if p.is_file() {
            return Some(p.to_string_lossy().to_string());
        }
    }
    None
}
pub fn getenv_path_fix() {
    for p in ["/system/bin", "/system/xbin"] {
        let cur = std::env::var("PATH").unwrap_or_default();
        if !cur.contains(p) {
            std::env::set_var("PATH", format!("{}:{}", cur, p));
        }
    }
}

// ---------------------------------------------------------------- interrupt (Ctrl+C)
pub static INTERRUPT: AtomicBool = AtomicBool::new(false);
extern "C" fn on_sigint(_: libc::c_int) {
    INTERRUPT.store(true, Ordering::SeqCst);
}
pub fn install_sigint() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_sigint as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = 0; // no SA_RESTART: blocking reads/selects return EINTR
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
    }
}
/// Raised where Python raised KeyboardInterrupt.
#[derive(Debug, Clone, Copy)]
pub struct Intr;
pub type R<T> = Result<T, Intr>;
pub fn check_intr() -> R<()> {
    if INTERRUPT.swap(false, Ordering::SeqCst) { Err(Intr) } else { Ok(()) }
}
pub fn intr_pending() -> bool {
    INTERRUPT.load(Ordering::SeqCst)
}
pub fn clear_intr() {
    INTERRUPT.store(false, Ordering::SeqCst);
}

// ---------------------------------------------------------------- paths
pub struct Paths {
    pub base: PathBuf,
    pub storage_ok: bool,
    pub cfg: PathBuf,
    pub cookie: PathBuf,
    pub logs: PathBuf,
    pub backup: PathBuf,
    pub shots: PathBuf,
    pub tmp: PathBuf,
}
static PATHS: OnceLock<Paths> = OnceLock::new();
pub fn paths() -> &'static Paths {
    PATHS.get_or_init(|| {
        let (base, ok) = pick_base();
        let tmp = if Path::new(&format!("{}/usr/tmp", TERMUX)).is_dir() {
            PathBuf::from(format!("{}/usr/tmp", TERMUX))
        } else {
            std::env::temp_dir()
        };
        Paths {
            cfg: base.join("config.json"), cookie: base.join("cookie.txt"), logs: base.join("logs"),
            backup: base.join("backup"), shots: base.join("screenshots"), base, storage_ok: ok, tmp,
        }
    })
}
fn pick_base() -> (PathBuf, bool) {
    for t in ["/sdcard/Download", "/storage/emulated/0/Download"] {
        let d = Path::new(t).join("RejoinTool");
        let try_it = || -> std::io::Result<()> {
            for sub in ["logs", "screenshots"] {
                fs::create_dir_all(d.join(sub))?;
            }
            let probe = d.join(".probe");
            fs::write(&probe, "1")?;
            fs::remove_file(&probe)?;
            Ok(())
        };
        if try_it().is_ok() {
            return (d, true);
        }
    }
    let home = if Path::new(&format!("{}/home", TERMUX)).is_dir() {
        PathBuf::from(format!("{}/home", TERMUX))
    } else {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
    };
    let d = home.join("RejoinTool");
    for sub in ["logs", "screenshots"] {
        let _ = fs::create_dir_all(d.join(sub));
    }
    (d, false)
}
pub fn base_str() -> String {
    paths().base.to_string_lossy().to_string()
}

// ---------------------------------------------------------------- secrets scrubbing
static SECRETS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
pub fn secrets() -> &'static Mutex<HashSet<String>> {
    SECRETS.get_or_init(|| Mutex::new(HashSet::new()))
}
pub fn add_secret(c: &str) {
    if !c.is_empty() && c != "-" {
        secrets().lock().unwrap().insert(c.to_string());
    }
}
struct Pats(Vec<(Regex, &'static str)>);
fn pats() -> &'static Pats {
    static P: OnceLock<Pats> = OnceLock::new();
    P.get_or_init(|| {
        Pats(vec![
            (rx(r#"_\|WARNING:[^\s"';,]+"#), "***"),
            (rx(r#"(\.ROBLOSECURITY=)[^\s;"']+"#), "${1}***"),
            (rx(r"(webhooks/\d+/)[\w-]+"), "${1}***"),
            (rx(r"[A-Fa-f0-9]{150,}"), "***"),
        ])
    })
}
pub fn scrub(s: &str) -> String {
    let mut s = s.to_string();
    for c in secrets().lock().unwrap().iter() {
        if !c.is_empty() {
            s = s.replace(c.as_str(), "***");
        }
    }
    for (p, r) in &pats().0 {
        s = p.replace_all(&s, *r).to_string();
    }
    s
}
pub fn mask(cookie: &str) -> String {
    format!("********  ({} ตัวอักษร)", cookie.chars().count())
}

// ---------------------------------------------------------------- streamer mode
pub static STREAMER: AtomicBool = AtomicBool::new(true);
static USERS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
pub fn add_user(n: &str) {
    if !n.is_empty() {
        USERS.get_or_init(|| Mutex::new(HashSet::new())).lock().unwrap().insert(n.to_string());
    }
}
pub fn streamer() -> bool {
    STREAMER.load(Ordering::Relaxed)
}
pub fn hide_name(name: &str) -> String {
    let n: Vec<char> = name.chars().collect();
    if !streamer() || n.len() <= 4 {
        return name.to_string();
    }
    n[..4].iter().collect::<String>() + &"#".repeat(n.len() - 4)
}
pub fn hide_id(uid: &str) -> String {
    let n: Vec<char> = uid.chars().collect();
    if !streamer() || n.len() <= 3 {
        return uid.to_string();
    }
    n[..3].iter().collect::<String>() + &"#".repeat(n.len() - 3)
}
fn is_wc(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
pub fn hide_users(text: &str) -> String {
    if !streamer() {
        return text.to_string();
    }
    let mut users: Vec<String> = USERS.get_or_init(|| Mutex::new(HashSet::new())).lock().unwrap().iter().cloned().collect();
    users.sort_by_key(|u| std::cmp::Reverse(u.chars().count()));
    let mut text = text.to_string();
    for u in users {
        if u.chars().count() <= 4 {
            continue;
        }
        let rep = hide_name(&u);
        let mut out = String::new();
        let mut rest = text.as_str();
        let mut prev: Option<char> = None;
        while let Some(pos) = rest.find(&u) {
            let before = rest[..pos].chars().last().or(prev);
            let after = rest[pos + u.len()..].chars().next();
            let okb = before.map_or(true, |c| !(is_wc(c) || c == '.'));
            let oka = after.map_or(true, |c| !is_wc(c));
            out.push_str(&rest[..pos]);
            if okb && oka { out.push_str(&rep); } else { out.push_str(&u); }
            prev = u.chars().last();
            rest = &rest[pos + u.len()..];
        }
        out.push_str(rest);
        text = out;
    }
    text
}

// ---------------------------------------------------------------- logging (daily rotation, 7 backups)
struct LogState {
    file: Option<fs::File>,
    day: String,
}
static LOG: OnceLock<Mutex<LogState>> = OnceLock::new();
fn log_state() -> &'static Mutex<LogState> {
    LOG.get_or_init(|| Mutex::new(LogState { file: None, day: String::new() }))
}
pub fn setup_logging() {
    let p = paths().logs.join("rejoin.log");
    let day = fs::metadata(&p).and_then(|m| m.modified()).ok()
        .map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string());
    let mut st = log_state().lock().unwrap();
    st.day = day;
    st.file = fs::OpenOptions::new().create(true).append(true).open(&p).ok();
    rotate_if_needed(&mut st);
}
fn rotate_if_needed(st: &mut LogState) {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    if st.day == today {
        return;
    }
    let dir = &paths().logs;
    let cur = dir.join("rejoin.log");
    st.file = None;
    let _ = fs::rename(&cur, dir.join(format!("rejoin.log.{}", st.day)));
    if let Ok(rd) = fs::read_dir(dir) {
        let mut olds: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("rejoin.log.")).collect();
        olds.sort();
        while olds.len() > 7 {
            let n = olds.remove(0);
            let _ = fs::remove_file(dir.join(n));
        }
    }
    st.day = today;
    st.file = fs::OpenOptions::new().create(true).append(true).open(&cur).ok();
}
pub fn log_write(level: &str, msg: &str) {
    let mut st = log_state().lock().unwrap();
    rotate_if_needed(&mut st);
    let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S,%3f").to_string();
    if let Some(f) = st.file.as_mut() {
        let _ = writeln!(f, "{} [{}] {}", ts, level, scrub(msg));
    }
}
#[macro_export]
macro_rules! logi { ($($a:tt)*) => { $crate::util::log_write("INFO", &format!($($a)*)) } }
#[macro_export]
macro_rules! logw { ($($a:tt)*) => { $crate::util::log_write("WARNING", &format!($($a)*)) } }

// ---------------------------------------------------------------- shell / root
pub static ROOT: AtomicBool = AtomicBool::new(false);
static SU: OnceLock<Mutex<Option<String>>> = OnceLock::new();
fn su_cell() -> &'static Mutex<Option<String>> {
    SU.get_or_init(|| Mutex::new(None))
}
pub fn is_root() -> bool {
    ROOT.load(Ordering::Relaxed)
}
pub fn find_su() -> Option<String> {
    if let Some(p) = which("su") {
        return Some(p);
    }
    for c in ["/system/xbin/su", "/system/bin/su", "/sbin/su", "/su/bin/su", "/debug_ramdisk/su"] {
        if Path::new(c).exists() {
            return Some(c.to_string());
        }
    }
    None
}
/// Run a shell command (as root through su when requested). Returns (rc, stdout+stderr).
pub fn sh(cmd: &str, root: bool, timeout: u64) -> (i32, String) {
    let argv: Vec<String> = if root && geteuid() != 0 {
        match su_cell().lock().unwrap().clone() {
            Some(su) => vec![su, "-c".into(), cmd.into()],
            None => return (1, String::new()),
        }
    } else {
        vec!["sh".into(), "-c".into(), cmd.into()]
    };
    run_argv(&argv, timeout)
}
pub fn run_argv(argv: &[String], timeout: u64) -> (i32, String) {
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return (1, scrub(&e.to_string())),
    };
    let out = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut hs = vec![];
    if let Some(mut so) = child.stdout.take() {
        let o = out.clone();
        hs.push(std::thread::spawn(move || {
            let mut b = [0u8; 4096];
            while let Ok(n) = so.read(&mut b) { if n == 0 { break; } o.lock().unwrap().extend_from_slice(&b[..n]); }
        }));
    }
    let err = Arc::new(Mutex::new(Vec::<u8>::new()));
    if let Some(mut se) = child.stderr.take() {
        let o = err.clone();
        hs.push(std::thread::spawn(move || {
            let mut b = [0u8; 4096];
            while let Ok(n) = se.read(&mut b) { if n == 0 { break; } o.lock().unwrap().extend_from_slice(&b[..n]); }
        }));
    }
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let rc;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => { rc = st.code().unwrap_or(1); break; }
            Ok(None) => {
                if Instant::now() >= deadline {
                    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL); }
                    let _ = child.kill();
                    let _ = child.wait();
                    sleep(0.2);
                    let mut s = String::from_utf8_lossy(&out.lock().unwrap()).to_string();
                    s.push_str(&String::from_utf8_lossy(&err.lock().unwrap()));
                    let _ = s;
                    return (124, String::new());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return (1, scrub(&e.to_string())),
        }
    }
    for h in hs { let _ = h.join(); }
    let mut s = String::from_utf8_lossy(&out.lock().unwrap()).to_string();
    s.push_str(&String::from_utf8_lossy(&err.lock().unwrap()));
    (rc, s)
}
pub fn detect_root() {
    let su = find_su();
    *su_cell().lock().unwrap() = su.clone();
    if geteuid() == 0 {
        ROOT.store(true, Ordering::Relaxed);
        return;
    }
    if su.is_none() {
        ROOT.store(false, Ordering::Relaxed);
        return;
    }
    let (_, out) = sh("id", true, 20);
    ROOT.store(out.contains("uid=0"), Ordering::Relaxed);
}

// ---------------------------------------------------------------- TTL cache
type CacheMap = HashMap<String, (Instant, Box<dyn Any + Send>)>;
static CACHE: OnceLock<Mutex<CacheMap>> = OnceLock::new();
/// TTL cache; the lock makes simultaneous callers share a single (expensive) call. `f` must not call `cached`.
pub fn cached<T: Clone + Send + 'static>(key: &str, ttl: f64, f: impl FnOnce() -> T) -> T {
    let mut m = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some((t, v)) = m.get(key) {
        if t.elapsed().as_secs_f64() < ttl {
            if let Some(x) = v.downcast_ref::<T>() {
                return x.clone();
            }
        }
    }
    let r = f();
    m.insert(key.to_string(), (Instant::now(), Box::new(r.clone())));
    r
}

// ---------------------------------------------------------------- config
pub fn defaults() -> Value {
    json!({
        "game_link": "",
        "game_links": {},
        "check_interval": 30,
        "launch_delay": 15,
        "friend_gap_sec": 8,
        "block_gap_sec": 20,
        "open_all_delay": 10,
        "package_prefix": "com.roblox.",
        "extra_prefixes": ["aya."],
        "packages": [],
        "detected": [],
        "backoff_base": 10,
        "backoff_max": 300,
        "stable_reset": 300,
        "join_grace": 90,
        "proc_wait": 20,
        "auto": {
            "start_on_launch": false, "wake_lock": true, "force_stop": true, "foreground_check": false,
            "screenshot_on_crash": true, "cookie_login_on_start": false, "cookie_pull_on_start": false,
            "presence_check": true, "timed_rejoin_min": 0, "kill_all_on_drop": false, "ban_check": true,
            "ban_check_min": 10, "captcha_pause": true, "account_switch": false, "rotate_min": 0
        },
        "heartbeat": {
            "enabled": true, "port": 8765, "interval": 15, "timeout": 90, "show_fps": true,
            "graphics": 1, "volume": 0, "reduce_motion": true, "seq_wait": 180,
            "fps_cap": {"default": 0, "accounts": {}}
        },
        "autoexec": {
            "auto_create": true, "enabled_once": false, "filename": "heartbeat.lua",
            "arceus_added": false, "extra_execs_added": false,
            "dirs": ["/storage/emulated/0/Delta/Autoexecute", "/storage/emulated/0/Arceus X/Autoexec"]
        },
        "update": {"check": true, "hours": 6, "notified": ""},
        "performance": {"low_cpu": true, "ui_refresh_sec": 2},
        "alert": {"enabled": true, "storm_count": 5, "storm_window_min": 60, "cooldown_min": 30, "low_ram_mb": 0},
        "ui": {"streamer_mode": true, "lang": "th"},
        "console_webhook": {"enabled": false, "url": "", "flush_sec": 10},
        "ram": {"enabled": true, "interval_min": 30, "min_free_mb": 300, "drop_level": 1, "kill_cached": false,
                "kill_others": false,
                "protect": ["termux", "magisk", "delta", "controlthescreenorientation"]},
        "webhook": {
            "url": "", "enabled": false, "send_screenshot": true, "periodic_min": 10,
            "events": {"start": true, "crash": true, "rejoin": true, "stop": true, "status": true, "update": true,
                       "alert": true, "ban": true, "captcha": true},
            "ping": "", "device_name": ""
        },
        "remote": {"enabled": false, "bot_token": "", "chat_id": ""}
    })
}

/// Same idea as the Python merge(), with one fix: a default that is an EMPTY dict is a free-form map
/// (game_links, fps_cap.accounts), so whatever the saved file holds is kept instead of being dropped.
pub fn merge(base: &Value, new: &Value) -> Value {
    let (Some(b), n) = (base.as_object(), new.as_object()) else { return base.clone() };
    let mut out = Map::new();
    for (k, v) in b {
        let nv = n.and_then(|m| m.get(k)).filter(|x| !x.is_null());
        let merged = match v {
            Value::Object(vo) if vo.is_empty() => match nv { Some(x) if x.is_object() => x.clone(), _ => v.clone() },
            Value::Object(_) => merge(v, nv.filter(|x| x.is_object()).unwrap_or(&Value::Null)),
            _ => nv.cloned().unwrap_or_else(|| v.clone()),
        };
        out.insert(k.clone(), merged);
    }
    Value::Object(out)
}

pub struct Config {
    pub d: Mutex<Value>,
    save_lock: Mutex<()>,
}
impl Config {
    pub fn new() -> Config {
        let d = Config::load();
        Config { d: Mutex::new(d), save_lock: Mutex::new(()) }
    }
    fn load() -> Value {
        let p = &paths().cfg;
        let raw: Value = match fs::read_to_string(p) {
            Ok(s) => match serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')) {
                Ok(v) if v.is_object() => v,
                _ => {
                    let _ = fs::copy(p, format!("{}.bak", p.display()));
                    json!({})
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(_) => {
                let _ = fs::copy(p, format!("{}.bak", p.display()));
                json!({})
            }
        };
        let mut d = merge(&defaults(), &raw);
        {
            let a = d["autoexec"].as_object_mut().unwrap();
            let push = |a: &mut Map<String, Value>, dir: &str| {
                let dirs = a.get_mut("dirs").and_then(|x| x.as_array_mut()).unwrap();
                if !dirs.iter().any(|x| x.as_str() == Some(dir)) { dirs.push(json!(dir)); }
            };
            if !a.get("arceus_added").and_then(|x| x.as_bool()).unwrap_or(false) {
                push(a, ARCEUS_AUTOEXEC);
                a.insert("arceus_added".into(), json!(true));
            }
            if !a.get("extra_execs_added").and_then(|x| x.as_bool()).unwrap_or(false) {
                for x in EXTRA_EXEC_DIRS { push(a, x); }
                a.insert("extra_execs_added".into(), json!(true));
            }
        }
        crate::tr::set_lang_en(d["ui"]["lang"].as_str() == Some("en"));
        d
    }
    pub fn save(&self) {
        let _g = self.save_lock.lock().unwrap();
        let d = self.d.lock().unwrap().clone();
        let p = &paths().cfg;
        let tmp = format!("{}.tmp", p.display());
        if let Ok(s) = serde_json::to_string_pretty(&d) {
            if fs::write(&tmp, s).is_ok() {
                let _ = fs::rename(&tmp, p);
            }
        }
    }
    pub fn reload(&self) {
        *self.d.lock().unwrap() = Config::load();
    }
    pub fn get(&self, path: &str) -> Value {
        let d = self.d.lock().unwrap();
        let mut cur: &Value = &d;
        for k in path.split('.') {
            match cur.get(k) {
                Some(v) => cur = v,
                None => return Value::Null,
            }
        }
        cur.clone()
    }
    pub fn s(&self, path: &str) -> String {
        match self.get(path) { Value::String(s) => s, Value::Null => String::new(), v => v.to_string() }
    }
    pub fn i(&self, path: &str) -> i64 {
        match self.get(path) {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
            Value::String(s) => s.trim().parse().unwrap_or(0),
            Value::Bool(b) => b as i64,
            _ => 0,
        }
    }
    pub fn f(&self, path: &str) -> f64 {
        match self.get(path) { Value::Number(n) => n.as_f64().unwrap_or(0.0), Value::String(s) => s.parse().unwrap_or(0.0), _ => 0.0 }
    }
    pub fn b(&self, path: &str) -> bool {
        match self.get(path) { Value::Bool(b) => b, Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0, Value::String(s) => !s.is_empty(), _ => false }
    }
    pub fn list(&self, path: &str) -> Vec<String> {
        self.get(path).as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default()
    }
    pub fn set(&self, path: &str, v: Value) {
        let mut d = self.d.lock().unwrap();
        let keys: Vec<&str> = path.split('.').collect();
        let mut cur: &mut Value = &mut d;
        for k in &keys[..keys.len() - 1] {
            if !cur.get(*k).map_or(false, |x| x.is_object()) {
                cur[*k] = json!({});
            }
            cur = cur.get_mut(*k).unwrap();
        }
        cur[keys[keys.len() - 1]] = v;
    }
    pub fn with<T>(&self, f: impl FnOnce(&mut Value) -> T) -> T {
        let mut d = self.d.lock().unwrap();
        f(&mut d)
    }
    pub fn detected(&self) -> Vec<String> {
        self.list("detected")
    }
}

// ---------------------------------------------------------------- Event (threading.Event), interruptible sleep
use std::sync::Condvar;
pub struct Event {
    m: Mutex<bool>,
    cv: Condvar,
}
impl Event {
    pub fn new() -> Event {
        Event { m: Mutex::new(false), cv: Condvar::new() }
    }
    pub fn set(&self) {
        *self.m.lock().unwrap() = true;
        self.cv.notify_all();
    }
    pub fn clear(&self) {
        *self.m.lock().unwrap() = false;
    }
    pub fn is_set(&self) -> bool {
        *self.m.lock().unwrap()
    }
    /// Waits up to `timeout` seconds; returns true if the event is set.
    pub fn wait(&self, timeout: f64) -> bool {
        let g = self.m.lock().unwrap();
        if *g {
            return true;
        }
        let t = Duration::from_secs_f64(timeout.max(0.0).min(86400.0 * 30.0));
        let (g2, _) = self.cv.wait_timeout_while(g, t, |s| !*s).unwrap();
        *g2
    }
}
/// time.sleep() that raises Intr when Ctrl+C was pressed.
pub fn sleep_i(sec: f64) -> R<()> {
    let end = Instant::now() + Duration::from_secs_f64(sec.max(0.0));
    loop {
        check_intr()?;
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}
pub static UPDATE_REMOTE: Mutex<Option<String>> = Mutex::new(None);
pub fn ver_tuple(v: &str) -> Vec<u64> {
    let r: Vec<u64> = rx(r"\d+").find_iter(v).filter_map(|m| m.as_str().parse().ok()).collect();
    if r.is_empty() { vec![0] } else { r }
}
