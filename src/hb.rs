//! Heartbeat: Lua script rendering, autoexec installer, record store and the local-only HTTP receiver.
use crate::ui::{say};
use crate::util::*;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const LUA_TEMPLATE: &str = include_str!("../data/heartbeat.lua.tpl");
pub const HB_MARK: &str = "-- GARNT TOOL REJOIN heartbeat";
pub const CUSTOM_MARK: &str = "-- GARNT custom script";

pub fn cap_txt(rec: &HbRec) -> String {
    let c = &rec.cap;
    if c.is_empty() { return String::new(); }
    let num: String = c.chars().filter(|x| x.is_ascii_digit()).collect();
    if c == "off" { return format!(" | cap: ไม่ได้ตั้งให้ ID นี้ ({})", hide_id(&rec.uid)); }
    if c == "nofn" { return " | cap: เอ็กซิคิวเตอร์ไม่มี setfpscap".into(); }
    if c == "err" { return " | cap: เรียกแล้ว error".into(); }
    if c.starts_with("noeff") { return format!(" | cap: ตั้งแล้วแต่ไม่ติด (FPS จริง {} ตัวรันอาจไม่รองรับหรือมีตั้งค่าทับ)", num); }
    if c.starts_with("ign") { return format!(" | cap: เรียกแล้วแต่ไม่ติด (อ่านกลับได้ {})", num); }
    if c.starts_with("set") { return format!(" | cap {} ✓", num); }
    String::new()
}
/// -> (default_cap, {uid: cap}); invalid entries are dropped.
pub fn fps_caps(cfg: &Config) -> (i64, Vec<(i64, i64)>) {
    let fc = cfg.get("heartbeat.fps_cap");
    let default = fc["default"].as_i64().unwrap_or(0).clamp(0, FPS_CAP_MAX);
    let mut caps = vec![];
    if let Some(acc) = fc["accounts"].as_object() {
        for (uid, rec) in acc {
            let cap = if rec.is_object() { rec["cap"].as_i64() } else { rec.as_i64() };
            if let (true, Some(cap)) = (is_digits(uid), cap) {
                if (FPS_CAP_MIN..=FPS_CAP_MAX).contains(&cap) { if let Ok(u) = uid.parse::<i64>() { caps.push((u, cap)); } }
            }
        }
    }
    caps.sort();
    (default, caps)
}
pub struct LuaOpts { pub show_fps: bool, pub default_cap: i64, pub caps: Vec<(i64, i64)>, pub gfx: i64, pub volume: i64, pub reduce_motion: bool }
pub fn lua_opts(cfg: &Config) -> LuaOpts {
    let (default_cap, caps) = fps_caps(cfg);
    LuaOpts { show_fps: cfg.get("heartbeat.show_fps").as_bool().unwrap_or(true), default_cap, caps,
              gfx: cfg.get("heartbeat.graphics").as_i64().unwrap_or(1), volume: cfg.get("heartbeat.volume").as_i64().unwrap_or(0),
              reduce_motion: cfg.get("heartbeat.reduce_motion").as_bool().unwrap_or(true) }
}
pub fn render_lua(inst_id: &str, port: i64, interval: i64, o: &LuaOpts) -> String {
    let rows = o.caps.iter().map(|(u, c)| format!("    [{}] = {}", u, c)).collect::<Vec<_>>().join(",\n");
    let id: String = inst_id.chars().filter(|c| c.is_alphanumeric() || *c == '_' || *c == '.' || *c == '-').collect();
    LUA_TEMPLATE.replace("__PORT__", &port.to_string()).replace("__INTERVAL__", &interval.to_string())
        .replace("__SHOWFPS__", if o.show_fps { "true" } else { "false" })
        .replace("__DEFCAP__", &o.default_cap.to_string())
        .replace("__GFX__", &o.gfx.clamp(0, 10).to_string())
        .replace("__VOL__", &o.volume.clamp(-1, 100).to_string())
        .replace("__RMOTION__", if o.reduce_motion { "true" } else { "false" })
        .replace("__CAPS__", &(rows.clone() + if rows.is_empty() { "" } else { "," }))
        .replace("__ID__", &id)
}
fn render_for(cfg: &Config, ident: &str) -> String {
    render_lua(ident, cfg.i("heartbeat.port"), cfg.i("heartbeat.interval"), &lua_opts(cfg))
}
pub fn write_heartbeat_files(cfg: &Config) -> Vec<String> {
    let d = paths().base.join("heartbeat");
    let _ = fs::create_dir_all(&d);
    let mut det = cfg.detected();
    if det.is_empty() { det.push("1".into()); }
    let mut out = vec![];
    for (i, pkg) in det.iter().enumerate() {
        let p = d.join(format!("heartbeat_{}_{}.lua", i + 1, pkg.rsplit('.').next().unwrap_or(pkg)));
        let _ = fs::write(&p, render_for(cfg, pkg));
        out.push(p.to_string_lossy().to_string());
    }
    out
}
fn peer_uid(client_port: u32, server_port: u32) -> Option<i64> {
    for f in ["/proc/net/tcp6", "/proc/net/tcp"] {
        let Ok(txt) = fs::read_to_string(f) else { continue };
        for line in txt.lines().skip(1) {
            let p: Vec<&str> = line.split_whitespace().collect();
            if p.len() > 7 {
                let lp = p[1].rsplit(':').next().and_then(|x| u32::from_str_radix(x, 16).ok());
                let rp = p[2].rsplit(':').next().and_then(|x| u32::from_str_radix(x, 16).ok());
                if lp == Some(client_port) && rp == Some(server_port) { return p[7].parse().ok(); }
            }
        }
    }
    None
}
fn uid_packages() -> HashMap<i64, String> {
    cached("uidmap", 600.0, || {
        let (_, out) = sh("pm list packages -U", is_root(), 40);
        let r = rx(r"^package:([\w.]+)\s+uid:(\d+)");
        let mut d = HashMap::new();
        for l in out.lines() {
            if let Some(m) = r.captures(l.trim()) { if let Ok(u) = m[2].parse() { d.insert(u, m[1].to_string()); } }
        }
        d
    })
}
/// -> [(dir, ident)]
pub fn autoexec_targets(cfg: &Config) -> Vec<(String, String)> {
    let mut out = vec![];
    for d in cfg.list("autoexec.dirs") {
        if d.contains("{pkg}") {
            for p in cfg.detected() { out.push((d.replace("{pkg}", &p), p)); }
        } else {
            out.push((d, "auto".to_string()));
        }
    }
    out
}
fn exec_missing(d: &str) -> bool {
    known_exec_dirs().iter().any(|k| k == d) && !Path::new(d).parent().map_or(false, |p| p.is_dir())
}
/// Create/refresh heartbeat.lua. -> [(path, created|updated|ok|skipped|error: ..)]
pub fn install_autoexec(cfg: &Config) -> Vec<(String, String)> {
    let fname = cfg.s("autoexec.filename");
    let mut res = vec![];
    for (d, ident) in autoexec_targets(cfg) {
        if exec_missing(&d) { continue; }
        let path = Path::new(&d).join(&fname);
        let ps = path.to_string_lossy().to_string();
        let src = render_for(cfg, &ident);
        let mut old: Option<String> = None;
        if path.exists() {
            let o = fs::read_to_string(&path).unwrap_or_default();
            if !o.starts_with(HB_MARK) { res.push((ps, "skipped".into())); continue; }
            if o == src { res.push((ps, "ok".into())); continue; }
            old = Some(o);
        }
        let r = fs::create_dir_all(&d).and_then(|_| fs::write(&path, &src));
        match r {
            Ok(_) => res.push((ps, if old.is_none() { "created".into() } else { "updated".into() })),
            Err(e) => res.push((ps, format!("error: {}", e))),
        }
    }
    res
}
pub fn report_autoexec(cfg: &Config, results: &[(String, String)], quiet_ok: bool) {
    for (path, st) in results {
        if st == "ok" && quiet_ok { continue; }
        let name = match st.as_str() {
            "created" => "สร้างแล้ว".to_string(), "updated" => "อัปเดตแล้ว".to_string(), "ok" => "พร้อมใช้งาน".to_string(),
            "skipped" => "ข้าม (มีไฟล์ชื่อเดียวกันที่ไม่ใช่ของเครื่องมือ)".to_string(), o => o.to_string(),
        };
        say(&format!("heartbeat.lua: {} → {}", name, path), if st.starts_with("error") { "red" } else if st != "skipped" { "green" } else { "yellow" });
    }
    if results.iter().any(|(_, s)| s == "created") && !cfg.b("autoexec.enabled_once") {
        cfg.set("autoexec.enabled_once", true.into());
        cfg.set("heartbeat.enabled", true.into());
        cfg.save();
        say("เปิดใช้ heartbeat ให้แล้ว (ปิดได้ที่ เมนู 7 > Heartbeat > 1)", "cyan");
    }
}
pub fn custom_targets(cfg: &Config) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (d, _) in autoexec_targets(cfg) {
        if exec_missing(&d) { continue; }
        if !out.contains(&d) { out.push(d); }
    }
    out
}
fn is_custom(path: &Path) -> bool {
    fs::read(path).map(|b| b.starts_with(CUSTOM_MARK.as_bytes())).unwrap_or(false)
}
pub fn install_custom_script(cfg: &Config, name: &str, code: &str) -> Vec<(String, String)> {
    if !rx(r"^[\w.\- ]{1,60}\.(?:lua|txt)$").is_match(name) || name == cfg.s("autoexec.filename") {
        return vec![(if name.is_empty() { "-".into() } else { name.to_string() }, "error: ชื่อไฟล์ไม่ถูกต้อง (ใช้ .lua หรือ .txt และห้ามซ้ำ heartbeat)".into())];
    }
    let body = format!("{}\n{}", CUSTOM_MARK, code.replace("\r\n", "\n"));
    let mut res = vec![];
    for d in custom_targets(cfg) {
        let path = Path::new(&d).join(name);
        let ps = path.to_string_lossy().to_string();
        let existed = path.exists();
        if existed && !is_custom(&path) { res.push((ps, "skipped".into())); continue; }
        match fs::create_dir_all(&d).and_then(|_| fs::write(&path, &body)) {
            Ok(_) => res.push((ps, if existed { "updated".into() } else { "created".into() })),
            Err(e) => res.push((ps, format!("error: {}", e))),
        }
    }
    res
}
pub fn remove_custom_script(cfg: &Config, name: &str) -> Vec<(String, String)> {
    let mut res = vec![];
    for d in custom_targets(cfg) {
        let path = Path::new(&d).join(name);
        if path.exists() && is_custom(&path) {
            match fs::remove_file(&path) {
                Ok(_) => res.push((path.to_string_lossy().to_string(), "removed".into())),
                Err(e) => res.push((path.to_string_lossy().to_string(), format!("error: {}", e))),
            }
        }
    }
    res
}

// ---------------------------------------------------------------- record store
#[derive(Clone, Default)]
pub struct HbRec {
    pub ts: f64,
    pub user: String,
    pub uid: String,
    pub place: String,
    pub job: String,
    pub err: String,
    pub fps: String,
    pub cap: String,
}
pub struct Heartbeats {
    inner: Mutex<HbInner>,
    pub single: AtomicBool,
}
#[derive(Default)]
struct HbInner {
    d: HashMap<String, HbRec>,
    by_user: HashMap<String, HbRec>,
}
fn keep(s: &str, allow: impl Fn(char) -> bool, n: usize) -> String {
    s.chars().filter(|c| allow(*c)).take(n).collect()
}
impl Heartbeats {
    pub fn new() -> Heartbeats { Heartbeats { inner: Mutex::new(HbInner::default()), single: AtomicBool::new(false) } }
    pub fn put(&self, q: &HashMap<String, String>, peer_pkg: Option<String>) -> bool {
        let g = |k: &str| q.get(k).cloned().unwrap_or_default();
        let key = peer_pkg.unwrap_or_else(|| keep(&g("id"), |c| c.is_alphanumeric() || "_.-".contains(c), 64));
        if key.is_empty() { return false; }
        let rec = HbRec {
            ts: now(), user: keep(&g("user"), |c| c.is_alphanumeric() || "_ .-".contains(c), 30),
            uid: trunc(&g("uid"), 20), place: trunc(&g("place"), 20), job: trunc(&g("job"), 64),
            err: keep(&g("err"), |c| c.is_alphanumeric() || "_ .:()-".contains(c), 120),
            fps: keep(&g("fps"), |c| c.is_ascii_digit(), 4), cap: keep(&g("cap"), |c| c.is_ascii_alphanumeric(), 12),
        };
        let mut i = self.inner.lock().unwrap();
        if !rec.user.is_empty() { i.by_user.insert(rec.user.clone(), rec.clone()); add_user(&rec.user); }
        i.d.insert(key, rec);
        true
    }
    /// Strict order: pkg -> idx -> user -> auto (single instance only).
    pub fn latest(&self, pkg: &str, idx: usize, user: &str, launched_at: f64) -> Option<HbRec> {
        let i = self.inner.lock().unwrap();
        let mut order: Vec<Option<&HbRec>> = vec![i.d.get(pkg), i.d.get(&idx.to_string())];
        if !user.is_empty() { order.push(i.by_user.get(user)); }
        if self.single.load(Ordering::Relaxed) { order.push(i.d.get("auto")); }
        let recs: Vec<&HbRec> = order.into_iter().flatten().collect();
        for r in &recs { if r.ts >= launched_at { return Some((*r).clone()); } }
        recs.first().map(|r| (*r).clone())
    }
}

// ---------------------------------------------------------------- local HTTP receiver
pub struct HbServer {
    store: Arc<Heartbeats>,
    pub port: u16,
    prefixes: Vec<String>,
    stop: Arc<AtomicBool>,
}
fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut o: Vec<u8> = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() + 0 && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            let v = (hex(b[i + 1]) << 4) | hex(b[i + 2]);
            o.push(v);
            i += 3;
            continue;
        }
        o.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&o).to_string()
}
fn hex(c: u8) -> u8 { match c { b'0'..=b'9' => c - b'0', b'a'..=b'f' => c - b'a' + 10, _ => c - b'A' + 10 } }
impl HbServer {
    pub fn new(store: Arc<Heartbeats>, port: i64, prefixes: Vec<String>) -> HbServer {
        HbServer { store, port: port as u16, prefixes, stop: Arc::new(AtomicBool::new(false)) }
    }
    pub fn start(&self) -> std::io::Result<()> {
        let l = TcpListener::bind(("127.0.0.1", self.port))?;
        l.set_nonblocking(true)?;
        let (store, stop, prefixes, port) = (self.store.clone(), self.stop.clone(), self.prefixes.clone(), self.port);
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match l.accept() {
                    Ok((s, _)) => {
                        let (st, pf) = (store.clone(), prefixes.clone());
                        std::thread::spawn(move || handle(s, st, pf, port));
                    }
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
                }
            }
        });
        Ok(())
    }
    pub fn stop(&self) { self.stop.store(true, Ordering::Relaxed); }
}
fn handle(mut s: TcpStream, store: Arc<Heartbeats>, prefixes: Vec<String>, port: u16) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let client_port = s.peer_addr().map(|a| a.port() as u32).unwrap_or(0);
    let mut buf = [0u8; 4096];
    let n = s.read(&mut buf).unwrap_or(0);
    let req = String::from_utf8_lossy(&buf[..n]).to_string();
    let first = req.lines().next().unwrap_or("");
    let target = first.split_whitespace().nth(1).unwrap_or("");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (code, body): (u16, &str) = if path == "/ping" {
        (200, "pong")
    } else if path == "/hb" {
        let mut q: HashMap<String, String> = HashMap::new();
        for kv in query.split('&') {
            if let Some((k, v)) = kv.split_once('=') { q.entry(pct_decode(k)).or_insert_with(|| trunc(&pct_decode(v), 80)); }
        }
        let mut pkg = None;
        if let Some(uid) = peer_uid(client_port, port as u32) {
            pkg = uid_packages().get(&uid).cloned().filter(|p| prefixes.iter().any(|x| p.starts_with(x.as_str())));
        }
        if store.put(&q, pkg) { (200, "ok") } else { (400, "missing id") }
    } else {
        (404, "not found")
    };
    let reason = match code { 200 => "OK", 400 => "Bad Request", _ => "Not Found" };
    let _ = write!(s, "HTTP/1.0 {} {}\r\nContent-Length: {}\r\n\r\n{}", code, reason, body.len(), body);
}
