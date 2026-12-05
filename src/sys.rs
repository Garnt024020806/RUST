//! System/Android helpers: process snapshot, memory/CPU meters, force-stop, RAM clearing,
//! package scanning, game links, launching, screenshots, wake-lock.
use crate::util::*;
use crate::logi;
use crate::logw;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub const FG_CMD: &str = "dumpsys window 2>/dev/null | grep -E 'mCurrentFocus|mFocusedApp'";
pub static SNAP_FG: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
pub struct Snap {
    pub procs: HashSet<String>,
    pub fg: String,
    pub ps_ok: bool,
}
/// ONE shell call per check cycle: process names (+ foreground info when enabled).
pub fn snapshot() -> Snap {
    let fg_on = SNAP_FG.load(Ordering::Relaxed);
    cached(&format!("snap{}", fg_on), 5.0, move || {
        let mut cmd = "ps -A -o NAME 2>/dev/null".to_string();
        if fg_on {
            cmd.push_str("; echo '@@FG@@'; ");
            cmd.push_str(FG_CMD);
        }
        let (_, out) = sh(&cmd, is_root(), 40);
        let (names, fg) = match out.split_once("@@FG@@") { Some((a, b)) => (a.to_string(), b.to_string()), None => (out.clone(), String::new()) };
        let procs: HashSet<String> = names.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        let ps_ok = procs.len() > 5;
        Snap { procs, fg, ps_ok }
    })
}
pub fn foreground_text() -> String {
    if SNAP_FG.load(Ordering::Relaxed) {
        return snapshot().fg;
    }
    cached("fg", 5.0, || sh(FG_CMD, true, 25).1)
}
pub fn proc_alive(pkg: &str) -> bool {
    let snap = snapshot();
    if snap.procs.contains(pkg) {
        return true;
    }
    if is_root() && snap.ps_ok {
        return false;
    }
    let (rc, out) = sh(&format!("pidof {}", quote(pkg)), is_root(), 10);
    if rc == 127 || out.contains("not found") {
        return false;
    }
    rx(r"\b\d+\b").is_match(&out)
}
pub fn mem_available_mb() -> Option<i64> {
    let txt = fs::read_to_string("/proc/meminfo").ok()?;
    let mut d = std::collections::HashMap::new();
    for line in txt.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if let Some(n) = v.split_whitespace().next().and_then(|x| x.parse::<i64>().ok()) {
                d.insert(k.to_string(), n);
            }
        }
    }
    let kb = d.get("MemAvailable").copied().filter(|x| *x != 0).unwrap_or(d.get("MemFree").copied().unwrap_or(0) + d.get("Cached").copied().unwrap_or(0));
    Some(kb / 1024)
}
pub fn sys_load() -> Option<f64> {
    fs::read_to_string("/proc/loadavg").ok()?.split_whitespace().next()?.parse().ok()
}
pub fn cpu_count() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

// ---------------------------------------------------------------- CPU meter
pub struct CpuRead {
    pub now: Option<f64>,
    pub avg: Option<f64>,
    pub cores: usize,
    pub approx: bool,
}
pub struct CpuMeter {
    prev: Option<(i64, i64)>,
    prev_t: f64,
}
pub static CPU: Mutex<CpuMeter> = Mutex::new(CpuMeter { prev: None, prev_t: 0.0 });
impl CpuMeter {
    fn sample() -> Option<(i64, i64)> {
        let mut line = fs::read_to_string("/proc/stat").ok().and_then(|s| s.lines().next().map(|x| x.to_string())).unwrap_or_default();
        if !line.starts_with("cpu") && is_root() {
            let (_, out) = sh("head -n 1 /proc/stat", true, 10);
            line = out.trim().lines().next().unwrap_or("").to_string();
        }
        let n: Vec<i64> = line.split_whitespace().skip(1).take(8).map(|x| x.parse::<i64>()).collect::<Result<_, _>>().ok()?;
        if !line.starts_with("cpu") || n.len() < 4 {
            return None;
        }
        Some((n[3] + if n.len() > 4 { n[4] } else { 0 }, n.iter().sum()))
    }
    fn pct(a: (i64, i64), b: (i64, i64)) -> Option<f64> {
        let (di, dt) = (b.0 - a.0, b.1 - a.1);
        if dt <= 0 { None } else { Some((100.0 * (1.0 - di as f64 / dt as f64)).clamp(0.0, 100.0)) }
    }
}
pub fn cpu_read(wait: f64) -> CpuRead {
    let cores = cpu_count();
    let Some(a) = CpuMeter::sample() else {
        let load = sys_load();
        return CpuRead { now: load.map(|l| (100.0 * l / cores as f64).min(100.0)), avg: None, cores, approx: true };
    };
    sleep(wait);
    let b = CpuMeter::sample().unwrap_or(a);
    let mut m = CPU.lock().unwrap();
    let avg = match m.prev { Some(p) if now() - m.prev_t >= 20.0 => CpuMeter::pct(p, b), _ => None };
    m.prev = Some(b);
    m.prev_t = now();
    CpuRead { now: CpuMeter::pct(a, b), avg, cores, approx: false }
}
/// Webhook text: CPU % now (1 s sample) + average since the previous report.
pub fn cpu_text() -> String {
    let r = cpu_read(1.0);
    let Some(n) = r.now else { return "-".into() };
    let mut s = if r.approx { format!("~{:.0}%", n) } else { format!("{:.0}%", n) };
    if let Some(a) = r.avg { s += &format!(" | เฉลี่ย {:.0}%", a); }
    s += &format!(" | {} คอร์", r.cores);
    if r.approx { s += " (ประมาณจากโหลดเฉลี่ย)"; }
    s
}

// ---------------------------------------------------------------- am / force-stop
pub fn am() -> String {
    if is_root() && Path::new("/system/bin/am").exists() { "/system/bin/am".into() } else { "am".into() }
}
/// The single place that builds `am force-stop`. Refuses Termux and anything that is not a plain package name.
pub fn stop_cmd(pkg: &str, why: &str) -> String {
    if !rx(r"^[A-Za-z0-9_.]+$").is_match(pkg) || pkg.to_lowercase().contains("termux") {
        logw!("force-stop REFUSED for {:?} ({})", pkg, why);
        return String::new();
    }
    logi!("force-stop {} ({})", pkg, why);
    format!("{} force-stop {}", am(), quote(pkg))
}

// ---------------------------------------------------------------- RAM clearing
pub static RAM_LAST: Mutex<String> = Mutex::new(String::new());
pub fn ram_detail() -> String { RAM_LAST.lock().unwrap().clone() }
static DROP_OK: Mutex<Option<bool>> = Mutex::new(None);
const EXTRA_PROTECT: [&str; 16] = ["kernelsu", "supersu", "cloud", "vmos", "agent", "remote", "adb", "scrcpy", "vnc", "anydesk",
    "teamviewer", "daemon", "service", "keyboard", "inputmethod", "launcher"];
pub const KEEP_PKGS: [&str; 11] = ["com.roblox.clienuU", "com.roblox.clienuV", "com.roblox.clienuW", "com.roblox.clienuX", "com.roblox.clienuY",
    "com.roblox.clienuZ", "com.termux", "com.termux.window", "com.android.systemui", "com.topjohnwu.magisk", "ahapps.controlthescreenorientation"];

fn third_party() -> HashSet<String> {
    let (_, o3) = sh("pm list packages -3", true, 30);
    o3.lines().filter_map(|l| l.strip_prefix("package:").map(|x| x.trim().to_string())).collect()
}
fn protect_list(cfg: &Config) -> Vec<String> {
    let mut p: Vec<String> = cfg.list("ram.protect").iter().map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect();
    p.extend(prefixes(cfg).iter().map(|x| x.to_lowercase()));
    p.extend(["termux", "magisk", "controlthescreenorientation"].iter().map(|s| s.to_string()));
    p.extend(EXTRA_PROTECT.iter().map(|s| s.to_string()));
    p
}
fn keep_set(cfg: &Config) -> HashSet<String> {
    let mut k: HashSet<String> = cfg.detected().into_iter().collect();
    k.extend(KEEP_PKGS.iter().map(|s| s.to_string()));
    k.insert(home_pkg());
    k
}
/// Root only: force-stop RUNNING user-installed apps that are not protected. -> (stopped, ps_ok)
pub fn kill_others(cfg: &Config) -> (Vec<String>, bool) {
    let third = third_party();
    let snap = snapshot();
    if !snap.ps_ok {
        return (vec![], false);
    }
    let running: HashSet<String> = snap.procs.iter().map(|p| p.split(':').next().unwrap_or("").to_string()).collect();
    let prot = protect_list(cfg);
    let keep = keep_set(cfg);
    let mut victims: Vec<String> = third.intersection(&running).cloned().collect();
    victims.sort();
    victims.retain(|p| !keep.contains(p) && !prot.iter().any(|x| p.to_lowercase().contains(x.as_str())));
    if !victims.is_empty() {
        let cmds: Vec<String> = victims.iter().map(|p| stop_cmd(p, "kill_others")).filter(|c| !c.is_empty()).collect();
        if !cmds.is_empty() {
            sh(&cmds.join("; "), true, 60);
        }
    }
    (victims, true)
}
/// Root only. Background-only `am kill <pkg>` per user app (never a global kill-all).
pub fn kill_cached_safe(cfg: &Config) -> Vec<String> {
    let third = third_party();
    let prot = protect_list(cfg);
    let keep = keep_set(cfg);
    let mut victims: Vec<String> = third.into_iter().collect();
    victims.sort();
    victims.retain(|p| !keep.contains(p) && !prot.iter().any(|x| p.to_lowercase().contains(x.as_str())));
    victims.truncate(80);
    if !victims.is_empty() {
        let cmd = victims.iter().map(|p| format!("{} kill {}", am(), quote(p))).collect::<Vec<_>>().join("; ");
        sh(&cmd, true, 60);
    }
    victims
}
/// Root only. -> (ok, before_mb, after_mb); a per-step report is left in ram_detail().
pub fn drop_ram(kill_cached: bool, cfg: Option<&Config>) -> (bool, Option<i64>, Option<i64>) {
    if !is_root() {
        *RAM_LAST.lock().unwrap() = "ต้องใช้รูท".into();
        return (false, None, None);
    }
    let before = mem_available_mb();
    let mut steps: Vec<(String, bool, String)> = vec![];
    let probed = *DROP_OK.lock().unwrap();
    if probed.is_none() {
        let (rc, _) = sh("[ -w /proc/sys/vm/drop_caches ]", true, 15);
        *DROP_OK.lock().unwrap() = Some(rc == 0);
        if rc != 0 {
            steps.push(("drop_caches".into(), false, "unavailable here (read-only), skipped from now on".into()));
        }
    }
    let mut level = 1;
    if let Some(c) = cfg {
        level = c.i("ram.drop_level").clamp(1, 3);
    }
    if *DROP_OK.lock().unwrap() == Some(true) {
        let (rc, _) = sh(&format!("echo {} > /proc/sys/vm/drop_caches", level), true, 15);
        if rc != 0 {
            *DROP_OK.lock().unwrap() = Some(false);
            steps.push(("drop_caches".into(), false, "denied, skipped from now on".into()));
        } else {
            steps.push(("drop_caches".into(), true, format!("level {}", level)));
        }
    }
    if let (true, Some(c)) = (kill_cached, cfg) {
        let v = kill_cached_safe(c);
        steps.push(("kill-cached".into(), true, if v.is_empty() { "nothing to close".into() } else { format!("background-only kill: {} apps", v.len()) }));
    }
    if let Some(c) = cfg {
        if c.b("ram.kill_others") {
            let (v, ps_ok) = kill_others(c);
            if !ps_ok {
                steps.push(("kill-others".into(), true, "skipped (no process list, not safe to guess)".into()));
            } else {
                steps.push(("kill-others".into(), true, if v.is_empty() { "nothing to close".into() } else { format!("closed {}", v.len()) }));
            }
        }
    }
    sleep(1.0);
    let detail = steps.iter().map(|(n, ok, m)| {
        let shown = if *ok && m.trim().is_empty() { "ok".to_string() } else {
            let t = trunc(&m.split_whitespace().collect::<Vec<_>>().join(" "), 80);
            if t.is_empty() { "failed".to_string() } else { t }
        };
        format!("{}: {}", n, shown)
    }).collect::<Vec<_>>().join("; ");
    logi!("ram steps: {}", detail);
    *RAM_LAST.lock().unwrap() = detail;
    (steps.iter().any(|s| s.1), before, mem_available_mb())
}
pub fn home_pkg() -> String {
    cached("home", 3600.0, || {
        let (_, o) = sh("cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.HOME", true, 15);
        let r = rx(r"^([\w.]+)/");
        for l in o.trim().lines().rev() {
            if let Some(m) = r.captures(l.trim()) {
                return m[1].to_string();
            }
        }
        String::new()
    })
}
static NICED: AtomicBool = AtomicBool::new(false);
/// Lower this process priority so the game keeps the CPU (once per run).
pub fn apply_perf(cfg: &Config) {
    if cfg.b("performance.low_cpu") && !NICED.load(Ordering::Relaxed) {
        // nice() may legitimately return -1, so a failure is judged by the OS error, not the return value
        let r = unsafe { libc::nice(10) };
        if r != -1 || std::io::Error::last_os_error().raw_os_error().unwrap_or(0) == 0 {
            NICED.store(true, Ordering::Relaxed);
        }
    }
}
pub fn wake_lock(on: bool) {
    if on {
        sh("termux-wake-lock", false, 10);
        if is_root() { sh("echo garnt_rejoin > /sys/power/wake_lock", true, 20); }
    } else {
        sh("termux-wake-unlock", false, 10);
        if is_root() { sh("echo garnt_rejoin > /sys/power/wake_unlock", true, 20); }
    }
}

// ---------------------------------------------------------------- packages / links
/// package_prefix + extra_prefixes, de-duplicated, order kept.
pub fn prefixes(cfg: &Config) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut all = vec![cfg.s("package_prefix")];
    all.extend(cfg.list("extra_prefixes"));
    for x in all {
        let x = x.trim().to_string();
        if !x.is_empty() && !out.contains(&x) { out.push(x); }
    }
    out
}
pub fn scan_packages(prefix: &[String]) -> Vec<String> {
    let mut out = String::new();
    let roots: Vec<bool> = if is_root() { vec![true, false] } else { vec![false] };
    'o: for root in roots {
        for cmd in ["pm list packages", "cmd package list packages"] {
            let (_, o) = sh(cmd, root, 40);
            if o.contains("package:") { out = o; break 'o; }
        }
    }
    let mut pk: Vec<String> = vec![];
    for line in out.lines() {
        if let Some(name) = line.trim().strip_prefix("package:") {
            let name = name.trim().to_string();
            if prefix.iter().any(|p| name.starts_with(p.as_str())) && !pk.contains(&name) { pk.push(name); }
        }
    }
    let main = prefix.first().cloned().unwrap_or_default();
    pk.sort_by_key(|p| (p != "com.roblox.client", !p.starts_with(&main), p.clone()));
    pk
}
/// Return (uri, place_id) or None. Accepts place id, roblox:// link, /games/ link, private-server and share links.
pub fn parse_link(link: &str) -> Option<(String, String)> {
    let s = link.trim();
    if s.is_empty() { return None; }
    if rx(r"^\d{3,}$").is_match(s) {
        return Some((format!("roblox://placeID={}", s), s.to_string()));
    }
    let low = s.to_lowercase();
    if low.starts_with("roblox://") || low.starts_with("robloxmobile://") {
        let pid = rx(r"place[iI][dD]=(\d+)").captures(s).map(|m| m[1].to_string()).unwrap_or_default();
        return Some((s.to_string(), pid));
    }
    if let Some(m) = rx(r"roblox\.com/(?:[a-z]{2}(?:-[a-z]{2})?/)?games/(\d+)").captures(s) {
        let pid = m[1].to_string();
        let tail = rx(r"privateServerLinkCode=([\w-]+)").captures(s).map(|c| format!("&linkCode={}", &c[1])).unwrap_or_default();
        return Some((format!("roblox://placeID={}{}", pid, tail), pid));
    }
    if rx(r"^https?://(www\.)?(roblox\.com|ro\.blox\.com)/").is_match(s) {
        return Some((s.to_string(), String::new()));
    }
    None
}
/// The game link an app must use: its own multi-map entry if valid, else the main link.
pub fn link_for(cfg: &Config, pkg: &str) -> String {
    let own = cfg.get("game_links").get(pkg).and_then(|v| v.as_str().map(|s| s.to_string())).unwrap_or_default();
    if !own.is_empty() && parse_link(&own).is_some() { own } else { cfg.s("game_link") }
}
pub fn open_game(pkg: &str, uri: &str, force_stop: bool) -> (bool, String) {
    if is_root() && force_stop {
        let c = stop_cmd(pkg, "relaunch");
        if !c.is_empty() { sh(&c, true, 20); }
        sleep(2.0);
    }
    let tail = format!("-a android.intent.action.VIEW -d {} -p {} -f 0x10008000", quote(uri), quote(pkg));
    let (rc, out) = sh(&format!("{} start {}", am(), tail), is_root(), 30);
    if rc != 0 || rx(r"(?i)Error|Exception|unable to resolve").is_match(&out) {
        let (rc2, out2) = sh(&format!("monkey -p {} -c android.intent.category.LAUNCHER 1", quote(pkg)), is_root(), 30);
        if rc2 != 0 {
            return (false, trunc(scrub(&format!("{}{}", out, out2)).trim(), 200));
        }
        return (true, "เปิดแอปแล้วแต่ลิงก์เกมไม่ทำงาน (ใช้ launcher แทน)".into());
    }
    (true, "ok".into())
}
pub fn take_shot(pkg: &str) -> Option<String> {
    if !is_root() { return None; }
    let name = format!("{}_{}.png", chrono::Local::now().format("%Y%m%d_%H%M%S"), pkg.rsplit('.').next().unwrap_or(pkg));
    let path = paths().shots.join(name);
    let p = path.to_string_lossy().to_string();
    sh(&format!("screencap -p {}", quote(&p)), true, 20);
    if fs::metadata(&path).map(|m| m.len() > 0).unwrap_or(false) {
        prune_shots();
        return Some(p);
    }
    None
}
pub fn prune_shots() {
    let Ok(rd) = fs::read_dir(&paths().shots) else { return };
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = rd.flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".png"))
        .filter_map(|e| e.metadata().ok().and_then(|m| m.modified().ok()).map(|t| (t, e.path()))).collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, f) in files.into_iter().skip(MAX_SHOTS) {
        let _ = fs::remove_file(f);
    }
}
