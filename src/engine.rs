//! The rejoin engine: per-instance workers, housekeeping, heartbeat sequencer, recovery, account switching, live panel.
use crate::hb::*;
use crate::hook::*;
use crate::roblox::*;
use crate::sys::*;
use crate::ui::{self, Cell, Kind, Spans, Table};
use crate::util::*;
use crate::{cells, logi};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

pub const CONSOLE_HELP: &str = "คำสั่ง: rejoin <เลข|all> | pause <เลข|all> | resume <เลข|all> | status | ram | shot | streamer | help | quit";
pub fn reason(k: &str) -> &'static str {
    match k {
        "dead" => "แอปปิด/ค้าง (ไม่พบโปรเซส)", "background" => "แอปไม่ได้อยู่หน้าจอ", "noheartbeat" => "ไม่มี heartbeat จากสคริปต์ในเกม",
        "disconnected" => "พบหน้าต่าง Disconnected (เช่น Error Code 277)", "notingame" => "ไม่ได้อยู่ในเกม", "timed" => "รีจอยตามเวลาที่ตั้งไว้",
        _ => "?",
    }
}
pub fn state_label(s: &str) -> (&'static str, &'static str) {
    match s {
        "queued" => ("รอคิวเปิด", "dim"), "launching" => ("กำลังเปิดแอป", "cyan"), "joining" => ("กำลังเข้าเกม", "yellow"),
        "ok" => ("ปกติ", "bold green"), "unknown" => ("ไม่ทราบสถานะ", "magenta"), "backoff" => ("รอรีจอย", "bold red"),
        "stopped" => ("หยุดแล้ว", "dim"), "paused" => ("หยุดชั่วคราว", "yellow"), _ => ("?", ""),
    }
}
fn lbl(s: &str) -> String {
    let (l, _) = state_label(s);
    if l == "?" { s.to_string() } else { l.to_string() }
}

pub struct IState {
    pub cookie: Option<String>,
    pub session: Option<Arc<Mutex<Session>>>,
    pub uid: Option<i64>,
    pub user: String,
    pub cookie_bad: bool,
    pub pres_at: f64,
    pub pres_val: Option<bool>,
    pub cmd: String,
    pub paused: bool,
    pub state: String,
    pub detail: String,
    pub fails: i64,
    pub rejoins: i64,
    pub launched_at: f64,
    pub ok_since: Option<f64>,
    pub next_at: f64,
    pub fail_ts: VecDeque<f64>,
    pub alert_at: f64,
    pub banned: bool,
    pub bad_handled: bool,
    pub mod_at: f64,
    pub chal_at: f64,
    pub acct_since: f64,
    pub proc_miss_at: f64,
    pub hb_seen: bool,
    pub hb_miss: i64,
    pub hb_warned: bool,
}
pub struct Inst {
    pub idx: usize,
    pub pkg: String,
    pub label: String,
    pub wake: Event,
    pub st: Mutex<IState>,
}
impl Inst {
    pub fn new(idx: usize, pkg: &str, cookie: Option<String>) -> Arc<Inst> {
        Arc::new(Inst {
            idx, pkg: pkg.to_string(), label: format!("#{} {}", idx, pkg), wake: Event::new(),
            st: Mutex::new(IState {
                cookie, session: None, uid: None, user: String::new(), cookie_bad: false, pres_at: 0.0, pres_val: None, cmd: String::new(),
                paused: false, state: "queued".into(), detail: String::new(), fails: 0, rejoins: 0, launched_at: 0.0, ok_since: None, next_at: 0.0,
                fail_ts: VecDeque::new(), alert_at: 0.0, banned: false, bad_handled: false, mod_at: 0.0, chal_at: 0.0, acct_since: now(),
                proc_miss_at: 0.0, hb_seen: false, hb_miss: 0, hb_warned: false,
            }),
        })
    }
    pub fn set_state(&self, state: &str, detail: &str) {
        let mut s = self.st.lock().unwrap();
        s.state = state.to_string();
        s.detail = detail.to_string();
    }
}
fn f(a: &str, b: &str) -> (String, String) { (a.to_string(), b.to_string()) }

pub struct Engine {
    pub cfg: Arc<Config>,
    pub hook: Arc<Hook>,
    uri: String,
    pub insts: Vec<Arc<Inst>>,
    hb: Option<Arc<Heartbeats>>,
    chook: Arc<ConsoleHook>,
    pub stop: Event,
    gate: Mutex<f64>,
    events: Mutex<VecDeque<(String, String, String)>>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    pub t0: f64,
    last_ram_alert: Mutex<f64>,
    swap_lock: Mutex<()>,
    bad_spares: Mutex<HashSet<String>>,
    last_dropall: Mutex<f64>,
    remote: Mutex<Option<Arc<RemoteBot>>>,
}
const MIN: f64 = 60.0;
const HK_TICK: f64 = 30.0;

impl Engine {
    pub fn new(cfg: Arc<Config>, hook: Arc<Hook>, uri: String, insts: Vec<Arc<Inst>>, hb: Option<Arc<Heartbeats>>, chook: Arc<ConsoleHook>) -> Arc<Engine> {
        Arc::new(Engine { cfg, hook, uri, insts, hb, chook, stop: Event::new(), gate: Mutex::new(0.0), events: Mutex::new(VecDeque::new()),
            threads: Mutex::new(vec![]), t0: now(), last_ram_alert: Mutex::new(0.0), swap_lock: Mutex::new(()), bad_spares: Mutex::new(HashSet::new()),
            last_dropall: Mutex::new(0.0), remote: Mutex::new(None) })
    }
    pub fn event(&self, msg: &str, style: &str) {
        let msg = scrub(msg).replace('\n', " ");
        let ts = chrono::Local::now().format("%H:%M:%S").to_string();
        { let mut e = self.events.lock().unwrap(); if e.len() >= 10 { e.pop_front(); } e.push_back((ts.clone(), msg.clone(), style.to_string())); }
        logi!("{}", msg);
        self.chook.push(&format!("{} {}", ts, msg));
    }
    fn interval(&self) -> f64 { self.cfg.i("check_interval").max(10) as f64 }
    fn mode(&self) -> &'static str { if is_root() { "ROOT" } else { "ไม่รูท" } }
    fn latest(&self, inst: &Inst) -> Option<HbRec> {
        let hb = self.hb.as_ref()?;
        let (user, la) = { let s = inst.st.lock().unwrap(); (s.user.clone(), s.launched_at) };
        hb.latest(&inst.pkg, inst.idx, &user, la)
    }
    pub fn start(self: &Arc<Self>) {
        self.event(&format!("เริ่มทำงาน {} อินสแตนซ์ (โหมด {})", self.insts.len(), self.mode()), "green");
        self.hook.send("start", "▶️ เริ่มรีจอยอัตโนมัติ", &format!("เริ่มจัดการ {} อินสแตนซ์", self.insts.len()),
            vec![f("โหมด", self.mode()), f("ตรวจทุก", &format!("{}s", self.interval() as i64)),
                 f("แพ็กเกจ", &self.insts.iter().map(|i| i.pkg.clone()).collect::<Vec<_>>().join(", "))], None, false);
        SNAP_FG.store(is_root() && self.cfg.b("auto.foreground_check"), Ordering::Relaxed);
        let mut ths = self.threads.lock().unwrap();
        for i in &self.insts {
            let (e, i) = (self.clone(), i.clone());
            ths.push(std::thread::spawn(move || e.worker(i)));
        }
        let e = self.clone(); ths.push(std::thread::spawn(move || e.housekeeper()));
        let e = self.clone(); ths.push(std::thread::spawn(move || e.hb_sequencer()));
        drop(ths);
        let bot = RemoteBot::new(self.cfg.clone(), self.clone());
        if bot.start() {
            *self.remote.lock().unwrap() = Some(bot);
            self.event("บอท Telegram ควบคุมระยะไกลทำงาน (/help)", "green");
        }
    }
    pub fn shutdown(&self) {
        self.stop.set();
        if let Some(r) = self.remote.lock().unwrap().as_ref() { r.close(); }
        for i in &self.insts { i.wake.set(); }
        let ths: Vec<_> = self.threads.lock().unwrap().drain(..).collect();
        let end = now() + 5.0;
        for t in ths {
            while !t.is_finished() && now() < end { sleep(0.05); }
            if t.is_finished() { let _ = t.join(); }
        }
        wake_lock(false);
        SNAP_FG.store(false, Ordering::Relaxed);
        let up = fmt_dur(now() - self.t0);
        self.event(&format!("หยุดการทำงาน (รันมา {})", up), "");
        let fields: Vec<(String, String)> = self.insts.iter().map(|i| (i.pkg.clone(), format!("รีจอย {} ครั้ง", i.st.lock().unwrap().rejoins))).collect();
        self.hook.send("stop", "⏹️ หยุดรีจอยอัตโนมัติ", &format!("รันมาแล้ว {}", up), fields, None, true);
    }
    /// All instances are checked on the same time grid so one snapshot serves every instance.
    fn next_tick(&self) -> f64 {
        let iv = self.interval();
        self.t0 + (((now() - self.t0) / iv).floor() + 1.0) * iv
    }

    // -- housekeeping
    fn housekeeper(self: Arc<Self>) {
        let c = &self.cfg;
        let mut last_ram = now();
        let mut last_rep = now();
        let mut last_rot = now();
        while !self.stop.wait(HK_TICK) {
            let t = now();
            let rm = c.i("auto.rotate_min");
            if rm > 0 && is_root() && t - last_rot >= rm as f64 * MIN {
                last_rot = t;
                let cand: Vec<&Arc<Inst>> = self.insts.iter().filter(|i| { let s = i.st.lock().unwrap(); s.cookie.is_some() && !s.paused && (s.state == "ok" || s.state == "unknown") }).collect();
                if !cand.is_empty() && !self.spare_cookies().is_empty() {
                    let pick = cand.iter().min_by(|a, b| a.st.lock().unwrap().acct_since.partial_cmp(&b.st.lock().unwrap().acct_since).unwrap()).unwrap();
                    pick.st.lock().unwrap().cmd = "rotate".into();
                    pick.wake.set();
                }
            }
            if c.b("ram.enabled") && is_root() {
                let free = mem_available_mb();
                let due = c.i("ram.interval_min") > 0 && t - last_ram >= c.i("ram.interval_min") as f64 * MIN;
                let low = c.i("ram.min_free_mb") > 0 && free.map_or(false, |f| f < c.i("ram.min_free_mb")) && t - last_ram >= MIN;
                let busy = self.insts.iter().any(|i| { let s = i.st.lock().unwrap().state.clone(); s == "queued" || s == "launching" });
                if (due || low) && !busy {
                    self.clear_ram(if low { "แรมว่างต่ำ" } else { "ตามเวลา" });
                    last_ram = now();
                }
            }
            self.check_low_ram();
            let pm = c.i("webhook.periodic_min");
            if pm > 0 && t - last_rep >= pm as f64 * MIN {
                last_rep = t;
                self.report(Some(pm), None);
            }
        }
    }
    fn alert_on(&self) -> bool { self.cfg.b("alert.enabled") }
    fn cool(&self) -> f64 { let v = self.cfg.i("alert.cooldown_min"); (if v <= 0 { 30 } else { v }) as f64 * MIN }
    fn check_storm(&self, inst: &Arc<Inst>) {
        let t = now();
        let mut s = inst.st.lock().unwrap();
        if s.fail_ts.len() >= 50 { s.fail_ts.pop_front(); }
        s.fail_ts.push_back(t);
        if !self.alert_on() { return; }
        let limit = self.cfg.i("alert.storm_count").clamp(2, 50);
        let win = self.cfg.i("alert.storm_window_min").max(1) as f64 * MIN;
        let n = s.fail_ts.iter().filter(|x| t - **x <= win).count() as i64;
        if n >= limit && t - s.alert_at >= self.cool() {
            s.alert_at = t;
            let user = if s.user.is_empty() { "-".to_string() } else { s.user.clone() };
            drop(s);
            let wm = (win / MIN) as i64;
            self.event(&format!("{}: หลุด/ค้าง {} ครั้งใน {} นาที (ผิดปกติ)", inst.label, n, wm), "bold red");
            self.hook.send("alert", "🚨 รีจอยถี่ผิดปกติ", &inst.label,
                vec![f("แพ็กเกจ", &inst.pkg), f("บัญชี", &user), f("หลุดในช่วงเวลา", &format!("{} ครั้ง / {} นาที", n, wm))], None, false);
        }
    }
    fn check_low_ram(&self) {
        if !self.alert_on() { return; }
        let lim = { let v = self.cfg.i("alert.low_ram_mb"); if v != 0 { v } else { self.cfg.i("ram.min_free_mb") } };
        let free = mem_available_mb();
        let t = now();
        let mut last = self.last_ram_alert.lock().unwrap();
        if let (true, Some(fr)) = (lim > 0, free) {
            if fr < lim && t - *last >= self.cool() {
                *last = t;
                drop(last);
                self.event(&format!("แรมว่างต่ำ {} MB (เกณฑ์ {} MB)", fr, lim), "bold red");
                self.hook.send("alert", "🚨 แรมว่างต่ำ", &format!("แรมว่าง {} MB ต่ำกว่าเกณฑ์ {} MB", fr, lim),
                    vec![f("แรมว่าง", &format!("{} MB", fr)), f("เกณฑ์", &format!("{} MB", lim))], None, false);
            }
        }
    }
    pub fn clear_ram(&self, why: &str) {
        let (ok, before, after) = drop_ram(self.cfg.b("ram.kill_cached"), Some(&self.cfg));
        let o = |v: Option<i64>| v.map_or("None".to_string(), |x| x.to_string());
        if ok { self.event(&format!("ล้างแรม ({}): ว่าง {} → {} MB | {}", why, o(before), o(after), ram_detail()), "cyan"); }
        else { self.event(&format!("ล้างแรมไม่สำเร็จ: {}", ram_detail()), "red"); }
    }
    fn fps_txt(&self, inst: &Inst) -> String {
        if let Some(rec) = self.latest(inst) {
            if !rec.fps.is_empty() && now() - rec.ts <= self.cfg.i("heartbeat.timeout") as f64 {
                return format!(" | FPS {}{}", rec.fps, cap_txt(&rec));
            }
        }
        String::new()
    }
    pub fn report(&self, minutes: Option<i64>, shot: Option<String>) {
        let w = self.cfg.get("webhook");
        if !(w["enabled"].as_bool().unwrap_or(false) && !w["url"].as_str().unwrap_or("").is_empty()
             && (w["events"]["status"].as_bool().unwrap_or(false) || minutes.is_none())) { return; }
        let mut shot = shot;
        if shot.is_none() && minutes.is_some() && is_root() && w["send_screenshot"].as_bool().unwrap_or(false) { shot = take_shot("status"); }
        let mem = mem_available_mb();
        let mut fields: Vec<(String, String)> = self.insts.iter().map(|i| {
            let s = i.st.lock().unwrap();
            let base = format!("{} | รีจอย {} | ล้มเหลว {}{}", lbl(&s.state), s.rejoins, s.fails, if s.user.is_empty() { String::new() } else { format!(" | {}", s.user) });
            drop(s);
            (i.label.clone(), base + &self.fps_txt(i))
        }).take(22).collect();
        fields.push(f("RAM ว่าง", &mem.map_or("-".to_string(), |m| format!("{} MB", m))));
        fields.push(f("รันมาแล้ว", &fmt_dur(now() - self.t0)));
        fields.push(f("CPU", &cpu_text()));
        self.hook.send("status", "📸 รายงานสถานะ", &match minutes { None => "รายงานตามคำสั่ง".to_string(), Some(m) => format!("รายงานประจำทุก {} นาที", m) }, fields, shot, false);
    }

    // -- console commands
    fn take_cmd(&self, inst: &Inst) -> String {
        let mut s = inst.st.lock().unwrap();
        let c = std::mem::take(&mut s.cmd);
        drop(s);
        inst.wake.clear();
        c
    }
    fn manual(&self, inst: &Arc<Inst>) {
        let cmd = self.take_cmd(inst);
        match cmd.as_str() {
            "pause" => {
                inst.set_state("paused", "หยุดชั่วคราวด้วยคำสั่ง (พิมพ์ resume)");
                inst.st.lock().unwrap().paused = true;
                self.event(&format!("{}: หยุดชั่วคราว", inst.label), "yellow");
            }
            "rotate" => { self.switch(inst, "rotate"); }
            "hbfail" => self.recover(inst, "noheartbeat"),
            "rejoin" | "resume" => {
                { let mut s = inst.st.lock().unwrap(); s.paused = false; s.fails = 0; s.ok_since = None; s.chal_at = 0.0; }
                self.event(&format!("{}: รีจอยด้วยคำสั่ง", inst.label), "cyan");
                self.launch(inst, "rejoin", true);
            }
            _ => {}
        }
    }
    pub fn targets(&self, arg: &str) -> Vec<Arc<Inst>> {
        if ["all", "a", "*"].contains(&arg) { return self.insts.clone(); }
        match arg.parse::<usize>() { Ok(n) if is_digits(arg) => self.insts.iter().filter(|i| i.idx == n).cloned().collect(), _ => vec![] }
    }
    /// Typed console command; returns true to quit.
    pub fn console(self: &Arc<Self>, line: &str) -> bool {
        let line = line.trim();
        if line.is_empty() { return false; }
        self.event(&format!("› {}", line), "dim");
        let parts: Vec<&str> = line.split_whitespace().collect();
        let cmd = parts[0].to_lowercase();
        let args: Vec<String> = parts[1..].iter().map(|a| a.to_lowercase()).collect();
        match cmd.as_str() {
            "quit" | "exit" | "q" => return true,
            "help" | "?" | "h" => self.event(CONSOLE_HELP, "cyan"),
            "rejoin" | "r" | "pause" | "p" | "resume" => {
                let act = match cmd.as_str() { "r" => "rejoin", "p" => "pause", o => o };
                let ts = args.first().map(|a| self.targets(a)).unwrap_or_default();
                if ts.is_empty() { self.event(&format!("ใช้: {} <เลขอินสแตนซ์|all>", cmd), "red"); }
                else {
                    for i in &ts { i.st.lock().unwrap().cmd = act.to_string(); i.wake.set(); }
                    self.event(&format!("สั่ง {} อินสแตนซ์ {}", act, ts.iter().map(|i| i.idx.to_string()).collect::<Vec<_>>().join(", ")), "cyan");
                }
            }
            "status" => {
                for i in &self.insts {
                    let s = i.st.lock().unwrap();
                    let m = format!("#{} {} | {}", i.idx, lbl(&s.state), if s.detail.is_empty() { "-".to_string() } else { s.detail.clone() });
                    drop(s);
                    self.event(&m, "");
                }
            }
            "streamer" | "hide" => {
                let on = if args.is_empty() { !streamer() } else { ["on", "1", "yes", "y"].contains(&args[0].as_str()) };
                STREAMER.store(on, Ordering::Relaxed);
                self.cfg.set("ui.streamer_mode", on.into());
                self.cfg.save();
                self.event(&format!("โหมดซ่อนชื่อบัญชี (streamer): {}", if on { "เปิด" } else { "ปิด" }), "cyan");
            }
            "ram" | "shot" => {
                if !is_root() { self.event(&format!("คำสั่ง {} ต้องใช้รูท", cmd), "red"); }
                else { let e = self.clone(); std::thread::spawn(move || e.cmd_root(&cmd)); }
            }
            _ => self.event(&format!("ไม่รู้จักคำสั่ง: {} (พิมพ์ help)", cmd), "red"),
        }
        false
    }
    pub fn cmd_root(&self, cmd: &str) {
        if cmd == "ram" { self.clear_ram("คำสั่ง"); return; }
        let path = take_shot("console");
        match &path {
            Some(p) => self.event(&format!("บันทึกภาพหน้าจอ: {}", std::path::Path::new(p).file_name().unwrap().to_string_lossy()), "cyan"),
            None => self.event("แคปหน้าจอไม่สำเร็จ", "red"),
        }
        if path.is_some() { self.report(None, path); }
    }

    // -- worker
    fn worker(self: Arc<Self>, inst: Arc<Inst>) {
        if self.launch(&inst, "start", false) {
            loop {
                let next = self.next_tick();
                inst.st.lock().unwrap().next_at = next;
                let woke = inst.wake.wait((next - now()).max(0.1));
                if self.stop.is_set() { break; }
                if woke { self.manual(&inst); }
                else if !inst.st.lock().unwrap().paused { self.tick(&inst); }
            }
        }
        inst.st.lock().unwrap().state = "stopped".into();
    }
    /// Open the game for an instance (queued by launch_delay), then reset the new round's counters.
    fn launch(&self, inst: &Arc<Inst>, kind: &str, force: bool) -> bool {
        inst.set_state("queued", "รอคิวเปิดแอป");
        let (ok, msg);
        {
            let mut last = self.gate.lock().unwrap();
            let wait = *last + self.cfg.i("launch_delay").max(0) as f64 - now();
            if wait > 0.0 && self.stop.wait(wait) { return false; }
            if self.stop.is_set() { return false; }
            inst.set_state("launching", "");
            let uri = parse_link(&link_for(&self.cfg, &inst.pkg)).map(|p| p.0).unwrap_or_else(|| self.uri.clone());
            let r = open_game(&inst.pkg, &uri, self.cfg.b("auto.force_stop") || force);
            ok = r.0; msg = r.1;
            *last = now();
        }
        {
            let mut s = inst.st.lock().unwrap();
            s.launched_at = now();
            s.pres_at = 0.0;
            s.proc_miss_at = 0.0;
            s.state = "joining".into();
            s.detail = "รอเข้าเกม".into();
        }
        if !ok { self.event(&format!("{}: เปิดเกมไม่สำเร็จ: {}", inst.label, msg), "red"); return true; }
        if kind == "start" { self.event(&format!("{}: เปิดเกมแล้ว", inst.label), "green"); }
        else {
            let (n, user) = { let mut s = inst.st.lock().unwrap(); s.rejoins += 1; (s.rejoins, s.user.clone()) };
            self.event(&format!("{}: รีจอยแล้ว (ครั้งที่ {})", inst.label, n), "cyan");
            self.hook.send("rejoin", "🔁 รีจอยแล้ว", &inst.label,
                vec![f("แพ็กเกจ", &inst.pkg), f("บัญชี", if user.is_empty() { "-" } else { &user }), f("ครั้งที่", &n.to_string())], None, false);
        }
        true
    }
    fn session_of(&self, inst: &Inst) -> Option<Arc<Mutex<Session>>> {
        let mut s = inst.st.lock().unwrap();
        let ck = s.cookie.clone()?;
        if s.session.is_none() { s.session = Some(Arc::new(Mutex::new(make_session(&ck)))); }
        s.session.clone()
    }
    fn presence(&self, inst: &Arc<Inst>) -> Option<bool> {
        let (has_cookie, bad) = { let s = inst.st.lock().unwrap(); (s.cookie.is_some(), s.cookie_bad) };
        if !(has_cookie && self.cfg.b("auto.presence_check")) || bad { return None; }
        let sess = self.session_of(inst)?;
        let uid = inst.st.lock().unwrap().uid;
        let uid = match uid {
            Some(u) => u,
            None => {
                let (u, name, err) = who_am_i(&mut sess.lock().unwrap());
                let Some(u) = u else {
                    if let Some(e) = err { if e.contains("คุกกี้") { inst.st.lock().unwrap().cookie_bad = true; self.event(&format!("{}: {}", inst.label, e), "red"); } }
                    return None;
                };
                { let mut s = inst.st.lock().unwrap(); s.uid = Some(u); s.user = name; }
                u
            }
        };
        let ttl = if self.cfg.b("performance.low_cpu") { 60.0 } else { 0.0 };
        { let s = inst.st.lock().unwrap(); if ttl > 0.0 && now() - s.pres_at < ttl - 1.0 { return s.pres_val; } }
        let v = in_game(&mut sess.lock().unwrap(), uid);
        let mut s = inst.st.lock().unwrap();
        s.pres_val = v;
        s.pres_at = now();
        v
    }
    /// None = no usable heartbeat info; else (kind, detail).
    fn hb_state(&self, inst: &Arc<Inst>) -> Option<(&'static str, String)> {
        if !(self.cfg.b("heartbeat.enabled") && self.hb.is_some()) { return None; }
        let rec = self.latest(inst)?;
        let la = inst.st.lock().unwrap().launched_at;
        if rec.ts < la { return Some(("stale", "ยังไม่มี heartbeat หลังเปิดเกมใหม่".into())); }
        let age = now() - rec.ts;
        let to = self.cfg.i("heartbeat.timeout") as f64;
        if !rec.err.is_empty() && age <= to { return Some(("err", format!("Disconnected: {}", rec.err))); }
        { let mut s = inst.st.lock().unwrap(); if !rec.user.is_empty() && s.user.is_empty() { s.user = rec.user.clone(); } }
        let who = if rec.user.is_empty() { String::new() } else { format!(" [{}]", rec.user) };
        if age <= to {
            let extra = if rec.fps.is_empty() { String::new() } else { format!(" | FPS {}{}", rec.fps, cap_txt(&rec)) };
            return Some(("ok", format!("heartbeat {}s ก่อน{}{}", age as i64, who, extra)));
        }
        Some(("stale", format!("ไม่มี heartbeat มา {}s{}", age as i64, who)))
    }
    fn hb_age(&self, inst: &Arc<Inst>) -> Option<f64> {
        if !(self.cfg.b("heartbeat.enabled") && self.hb.is_some()) { return None; }
        let rec = self.latest(inst)?;
        if rec.ts < inst.st.lock().unwrap().launched_at { return None; }
        Some(now() - rec.ts)
    }
    /// Fresh = arrived within 2 send intervals and carries no Disconnected error.
    fn hb_fresh(&self, inst: &Arc<Inst>) -> bool {
        let Some(age) = self.hb_age(inst) else { return false };
        let Some(rec) = self.latest(inst) else { return false };
        let gap = (2 * self.cfg.i("heartbeat.interval") + 5) as f64;
        age <= gap && rec.err.is_empty()
    }
    /// Order: 1) heartbeat 2) Roblox API 3) process. -> (status, detail)
    fn check(&self, inst: &Arc<Inst>) -> (String, String) {
        let t = now();
        let who = { let u = inst.st.lock().unwrap().user.clone(); if u.is_empty() { String::new() } else { format!(" [{}]", u) } };
        let hs = self.hb_state(inst);
        if let Some(("err", d)) = &hs { return ("disconnected".into(), d.clone()); }
        let mut result: Option<(String, String)> = None;
        if self.hb_fresh(inst) {
            inst.st.lock().unwrap().proc_miss_at = 0.0;
            result = Some(("ok".into(), hs.as_ref().map(|h| h.1.clone()).unwrap_or_default()));
        }
        if result.is_none() {
            match self.presence(inst) {
                Some(true) => { inst.st.lock().unwrap().proc_miss_at = 0.0; result = Some(("ok".into(), format!("อยู่ในเกม{}", who))); }
                Some(false) => result = Some(("notingame".into(), format!("{}{}", reason("notingame"), who))),
                None => {}
            }
        }
        if result.is_none() {
            if proc_alive(&inst.pkg) {
                inst.st.lock().unwrap().proc_miss_at = 0.0;
                result = Some(("ok".into(), "แอปทำงานอยู่ (ไม่มีข้อมูลสถานะเกม)".into()));
            } else if is_root() {
                let mut s = inst.st.lock().unwrap();
                if s.proc_miss_at == 0.0 { s.proc_miss_at = t; }
                let left = self.cfg.get("proc_wait").as_f64().unwrap_or(20.0) - (t - s.proc_miss_at);
                drop(s);
                if left > 0.0 { return ("procwait".into(), format!("ไม่พบโปรเซส รอเช็ก API/heartbeat อีก {}s", left as i64)); }
                return ("dead".into(), reason("dead").into());
            } else {
                return ("unknown".into(), "ไม่ทราบสถานะ (ไม่รูท/ไม่มีคุกกี้)".into());
            }
        }
        let r = result.unwrap();
        if r.0 == "ok" && is_root() && self.cfg.b("auto.foreground_check") && !foreground_text().contains(&format!("{}/", inst.pkg)) {
            return ("background".into(), reason("background").into());
        }
        r
    }
    /// Walk accounts 1 -> 2 -> ... and loop; a missing heartbeat after seq_wait triggers a rejoin command.
    fn hb_sequencer(self: Arc<Self>) {
        while !self.stop.is_set() {
            if self.cfg.b("heartbeat.enabled") && self.hb.is_some() {
                for inst in &self.insts {
                    if self.stop.is_set() { return; }
                    self.hb_wait_one(inst);
                }
            }
            if self.stop.wait(self.interval()) { return; }
        }
    }
    fn hb_wait_one(&self, inst: &Arc<Inst>) {
        let wait = { let v = self.cfg.i("heartbeat.seq_wait"); if v == 0 { 180 } else { v.max(30) } } as f64;
        let busy = ["queued", "launching", "backoff", "paused", "stopped"];
        let mut launched = inst.st.lock().unwrap().launched_at;
        let mut t_end = now() + wait;
        loop {
            {
                let s = inst.st.lock().unwrap();
                if self.stop.is_set() || s.paused || busy.contains(&s.state.as_str()) || s.proc_miss_at != 0.0 { return; }
                if s.launched_at != launched { launched = s.launched_at; t_end = now() + wait; }
            }
            if self.hb_fresh(inst) {
                let mut s = inst.st.lock().unwrap();
                s.hb_seen = true;
                s.hb_miss = 0;
                return;
            }
            if now() >= t_end { break; }
            if self.stop.wait(2.0) { return; }
        }
        {
            let mut s = inst.st.lock().unwrap();
            if !s.hb_seen {
                s.hb_miss += 1;
                if s.hb_miss >= 2 {
                    if !s.hb_warned {
                        s.hb_warned = true;
                        drop(s);
                        self.event(&format!("{}: ไม่เคยได้ heartbeat เลย หยุดรีจอยเพราะ heartbeat (ตรวจว่าลงสคริปต์แล้ว/ID ตรงกัน)", inst.label), "yellow");
                    }
                    return;
                }
            }
        }
        self.event(&format!("{}: ไม่เจอ heartbeat ใน {}s → รีจอย แล้วไปบัญชีถัดไป", inst.label, wait as i64), "yellow");
        inst.st.lock().unwrap().cmd = "hbfail".into();
        inst.wake.set();
    }
    fn tick(&self, inst: &Arc<Inst>) {
        let c = &self.cfg;
        let t = now();
        if self.guard(inst) { return; }
        let (status, detail) = self.check(inst);
        inst.st.lock().unwrap().detail = detail;
        if status == "procwait" {
            let mut s = inst.st.lock().unwrap();
            s.state = "unknown".into();
            s.ok_since = None;
            return;
        }
        if status == "ok" || status == "unknown" {
            let (fails_reset, timed);
            {
                let mut s = inst.st.lock().unwrap();
                s.state = status.clone();
                if s.ok_since.is_none() { s.ok_since = Some(t); }
                fails_reset = status == "ok" && s.fails != 0 && t - s.ok_since.unwrap() >= c.i("stable_reset") as f64;
                if fails_reset { s.fails = 0; }
                let tm = c.i("auto.timed_rejoin_min");
                timed = tm > 0 && t - s.launched_at >= tm as f64 * 60.0;
            }
            if fails_reset { self.event(&format!("{}: เสถียรครบ {}s รีเซ็ต backoff", inst.label, c.i("stable_reset")), ""); }
            if timed { self.recover(inst, "timed"); }
            return;
        }
        let elapsed = t - inst.st.lock().unwrap().launched_at;
        let jg = c.i("join_grace") as f64;
        let early = match status.as_str() { "dead" => 30f64.min(jg), "disconnected" => 15f64.min(jg), _ => jg };
        if elapsed < early { inst.st.lock().unwrap().state = "joining".into(); return; }
        self.recover(inst, &status);
    }
    fn recover(&self, inst: &Arc<Inst>, why: &str) {
        let c = &self.cfg;
        inst.st.lock().unwrap().ok_since = None;
        let mut delay = 0.0f64;
        if why != "timed" && self.challenge_pause(inst) { return; }
        if why != "timed" {
            let (fails, user) = { let mut s = inst.st.lock().unwrap(); s.fails += 1; (s.fails, s.user.clone()) };
            delay = (c.i("backoff_max") as f64).min(c.i("backoff_base") as f64 * 2f64.powi((fails - 1).min(40) as i32)).floor();
            self.event(&format!("{}: {} (ครั้งที่ {}) รีจอยใน {}s", inst.label, reason(why), fails, delay as i64), "red");
            self.check_storm(inst);
            self.drop_others(inst);
            let shot = if c.b("auto.screenshot_on_crash") { take_shot(&inst.pkg) } else { None };
            self.hook.send("crash", "⚠️ หลุด/ค้าง", &inst.label,
                vec![f("สาเหตุ", reason(why)), f("แพ็กเกจ", &inst.pkg), f("บัญชี", if user.is_empty() { "-" } else { &user }),
                     f("ล้มเหลวติดกัน", &fails.to_string()), f("รีจอยใน", &format!("{}s", delay as i64))], shot, false);
        } else {
            self.event(&format!("{}: {}", inst.label, reason(why)), "cyan");
        }
        if delay > 0.0 {
            { let mut s = inst.st.lock().unwrap(); s.state = "backoff".into(); s.next_at = now() + delay; }
            if inst.wake.wait(delay) {
                if self.stop.is_set() { return; }
                if self.take_cmd(inst) == "pause" {
                    inst.set_state("paused", "หยุดชั่วคราวด้วยคำสั่ง (พิมพ์ resume)");
                    inst.st.lock().unwrap().paused = true;
                    return;
                }
            }
        }
        self.launch(inst, "rejoin", false);
    }

    // -- moderation, cookie health, challenge pause, account switching, drop-all
    fn guard(&self, inst: &Arc<Inst>) -> bool {
        let handle = { let mut s = inst.st.lock().unwrap(); let h = s.cookie_bad && !s.bad_handled; if h { s.bad_handled = true; } h };
        if handle {
            let user = inst.st.lock().unwrap().user.clone();
            self.hook.send("alert", "🍪 คุกกี้หมดอายุ/ใช้ไม่ได้", &inst.label, vec![f("แพ็กเกจ", &inst.pkg), f("บัญชี", if user.is_empty() { "-" } else { &user })], None, false);
            if self.switch(inst, "cookie") { return true; }
        }
        self.moderation(inst)
    }
    fn moderation(&self, inst: &Arc<Inst>) -> bool {
        let a = &self.cfg;
        { let s = inst.st.lock().unwrap(); if !(a.b("auto.ban_check") && s.cookie.is_some()) || s.cookie_bad { return false; } }
        let t = now();
        let gap = { let v = a.get("auto.ban_check_min").as_i64().unwrap_or(10); v.max(1) } as f64 * MIN;
        { let mut s = inst.st.lock().unwrap(); if t - s.mod_at < gap { return false; } s.mod_at = t; }
        let Some(sess) = self.session_of(inst) else { return false };
        let st = mod_status(&mut sess.lock().unwrap());
        if st == Some("ok") { inst.st.lock().unwrap().banned = false; }
        else if st == Some("restricted") {
            let first = { let mut s = inst.st.lock().unwrap(); let f = !s.banned; if f { s.banned = true; } f };
            if first {
                let user = inst.st.lock().unwrap().user.clone();
                self.event(&format!("{}: บัญชีถูกจำกัด/แบน/ถูกเตือน (ตรวจจาก Roblox)", inst.label), "bold red");
                self.hook.send("ban", "⛔ บัญชีถูกจำกัด/แบน/ถูกเตือน", &inst.label, vec![f("แพ็กเกจ", &inst.pkg), f("บัญชี", if user.is_empty() { "-" } else { &user })], None, false);
                if self.switch(inst, "banned") { return true; }
                let mut s = inst.st.lock().unwrap();
                s.paused = true;
                s.state = "paused".into();
                s.detail = format!("บัญชีถูกจำกัด/แบน หยุดรีจอยแล้ว (พิมพ์ resume {} ถ้าต้องการลองต่อ)", inst.idx);
                return true;
            }
        }
        false
    }
    /// Before rejoining a failing instance: does Roblox demand Captcha/FaceID? Then pause and tell the owner (never solved here).
    fn challenge_pause(&self, inst: &Arc<Inst>) -> bool {
        { let s = inst.st.lock().unwrap(); if !(self.cfg.b("auto.captcha_pause") && s.cookie.is_some()) || s.cookie_bad { return false; } }
        let t = now();
        { let mut s = inst.st.lock().unwrap(); if t - s.chal_at < 300.0 { return false; } s.chal_at = t; }
        let pid = parse_link(&link_for(&self.cfg, &inst.pkg)).map(|p| p.1).unwrap_or_default();
        if !is_digits(&pid) { return false; }
        let Some(sess) = self.session_of(inst) else { return false };
        let ch = join_challenge(&mut sess.lock().unwrap(), &pid);
        let ch = match ch { Some(c) if !c.is_empty() => c, _ => return false };
        let user = {
            let mut s = inst.st.lock().unwrap();
            s.paused = true;
            s.state = "paused".into();
            s.detail = format!("Roblox ขอให้ยืนยันตัวตน ({}) ทำเองในแอป แล้วพิมพ์ resume {}", ch, inst.idx);
            s.user.clone()
        };
        self.event(&format!("{}: ต้องยืนยัน {} หยุดรีจอยตัวนี้ไว้", inst.label, ch), "bold red");
        let shot = if self.cfg.b("auto.screenshot_on_crash") { take_shot(&inst.pkg) } else { None };
        self.hook.send("captcha", "🧩 ต้องยืนยัน Captcha/FaceID", &inst.label,
            vec![f("ชนิด", &ch), f("แพ็กเกจ", &inst.pkg), f("บัญชี", if user.is_empty() { "-" } else { &user })], shot, false);
        true
    }
    /// Cookie lines beyond the number of detected instances = spare accounts -> [(line_index, cookie)]
    fn spare_cookies(&self) -> Vec<(usize, String)> {
        let n = self.cfg.detected().len();
        let bad = self.bad_spares.lock().unwrap();
        read_cookies().into_iter().enumerate().filter(|(i, c)| *i >= n && !c.is_empty() && !bad.contains(c)).collect()
    }
    /// Swap this instance onto the next usable spare account (root only).
    fn switch(&self, inst: &Arc<Inst>, why: &str) -> bool {
        if !self.cfg.b("auto.account_switch") { return false; }
        if !is_root() { self.event(&format!("{}: สลับบัญชีไม่ได้ (ต้องใช้รูท)", inst.label), "yellow"); return false; }
        let det = self.cfg.detected();
        let Some(li) = det.iter().position(|p| *p == inst.pkg) else { return false };
        let _g = self.swap_lock.lock().unwrap();
        let running: HashSet<String> = self.insts.iter().filter_map(|i| i.st.lock().unwrap().cookie.clone()).collect();
        for (si, ck) in self.spare_cookies() {
            if running.contains(&ck) { continue; }
            let mut s = make_session(&ck);
            let (uid, name, _) = who_am_i(&mut s);
            let Some(uid) = uid else { self.bad_spares.lock().unwrap().insert(ck); continue };
            if mod_status(&mut s) == Some("restricted") { self.bad_spares.lock().unwrap().insert(ck); continue; }
            if self.insts.iter().any(|i| i.st.lock().unwrap().uid == Some(uid)) { continue; }
            let (ok, msg) = inject_cookie(&inst.pkg, &ck);
            if !ok { self.event(&format!("{}: สลับบัญชีไม่สำเร็จ: {}", inst.label, msg), "red"); return false; }
            let old = inst.st.lock().unwrap().cookie.clone().unwrap_or_default();
            set_cookie_lines(&[(li, ck.clone()), (si, old.clone())]);
            if why != "rotate" && !old.is_empty() { self.bad_spares.lock().unwrap().insert(old); }
            {
                let mut st = inst.st.lock().unwrap();
                st.cookie = Some(ck.clone());
                st.session = Some(Arc::new(Mutex::new(s)));
                st.uid = Some(uid);
                st.user = name.clone();
                st.cookie_bad = false; st.banned = false; st.bad_handled = false;
                st.acct_since = now();
            }
            let l = match why { "cookie" => "คุกกี้ตาย", "banned" => "บัญชีถูกแบน", "rotate" => "หมุนเวียนตามเวลา", o => o };
            self.event(&format!("{}: สลับไปบัญชี {} ({})", inst.label, name, l), "bold cyan");
            self.hook.send("rejoin", "🔀 สลับบัญชี", &inst.label, vec![f("สาเหตุ", l), f("บัญชีใหม่", &name), f("แพ็กเกจ", &inst.pkg)], None, false);
            self.launch(inst, "rejoin", true);
            return true;
        }
        self.event(&format!("{}: ไม่มีบัญชีสำรองที่ใช้ได้ใน cookie.txt", inst.label), "yellow");
        false
    }
    /// auto.kill_all_on_drop: one instance dropped -> rejoin the healthy ones too (2 min cooldown).
    fn drop_others(&self, inst: &Arc<Inst>) {
        if !self.cfg.b("auto.kill_all_on_drop") || self.insts.len() < 2 { return; }
        let t = now();
        { let mut l = self.last_dropall.lock().unwrap(); if t - *l < 120.0 { return; } *l = t; }
        let mut hit = vec![];
        for o in &self.insts {
            if o.idx == inst.idx { continue; }
            let mut s = o.st.lock().unwrap();
            if !s.paused && (s.state == "ok" || s.state == "unknown") {
                s.cmd = "rejoin".into();
                drop(s);
                o.wake.set();
                hit.push(o.idx.to_string());
            }
        }
        if !hit.is_empty() { self.event(&format!("{} หลุด → สั่งรีจอยอินสแตนซ์ {} ด้วย", inst.label, hit.join(", ")), "yellow"); }
    }

    // -- live panel
    pub fn render(&self, buf: &str) -> Vec<String> {
        let t = now();
        let mem = mem_available_mb();
        let load = sys_load();
        let sp = |a: String, b: &str| -> (String, String) { (a, b.to_string()) };
        let head: Spans = vec![
            sp("โหมด: ".into(), "dim"), sp(self.mode().into(), if is_root() { "bold green" } else { "bold yellow" }),
            sp(format!("  |  ตรวจทุก {}s", self.interval() as i64), ""), sp(format!("  |  หน่วงเปิด {}s", self.cfg.s("launch_delay")), ""),
            sp(format!("  |  รันมา {}", fmt_dur(t - self.t0)), "bold"),
            sp(mem.map_or(String::new(), |m| format!("  |  RAM ว่าง {} MB", m)), ""),
            sp(load.map_or(String::new(), |l| format!("  |  โหลด {:.1}", l)), ""),
            sp("\nพิมพ์คำสั่งแล้วกด Enter (help = รายการคำสั่ง) | quit หรือ Ctrl+C = หยุดและกลับเมนู".into(), "dim"),
        ];
        let mut tb = Table::new("", Kind::Heavy).expand().cols(&["#", "แพ็กเกจ", "บัญชี", "สถานะ", "เล่นมา", "ล้มเหลว", "รีจอย", "ถัดไป", "รายละเอียด"]);
        for i in &self.insts {
            let s = i.st.lock().unwrap();
            let (label, style) = state_label(&s.state);
            let label = if label == "?" { s.state.clone() } else { label.to_string() };
            let nxt = if s.next_at > 0.0 && ["ok", "unknown", "joining", "backoff"].contains(&s.state.as_str()) { format!("{}s", (s.next_at - t).max(0.0) as i64) } else { "-".into() };
            let up = match s.ok_since { Some(o) if s.state == "ok" => fmt_dur(t - o), _ => "-".into() };
            let user = hide_name(&s.user);
            tb.row(cells![i.idx.to_string(), i.pkg.clone(), if user.is_empty() { "-".to_string() } else { user }, Cell { text: label, style: style.into() },
                          up, s.fails.to_string(), s.rejoins.to_string(), nxt, scrub(&hide_users(&s.detail))]);
        }
        let (_, th) = ui::term_size();
        let n_ev = (th as i64 - (self.insts.len() as i64 + 14)).clamp(1, 8) as usize;
        let evs: Vec<(String, String, String)> = self.events.lock().unwrap().iter().rev().take(n_ev).cloned().collect();
        let mut ev: Spans = vec![];
        for (k, (ts, msg, st)) in evs.iter().enumerate() {
            ev.push((format!("{}  ", ts), "dim".into()));
            ev.push((format!("{}{}", hide_users(msg), if k + 1 < evs.len() { "\n" } else { "" }), st.clone()));
        }
        let mut out = ui::panel(&head, "GARNT TOOL REJOIN", "cyan", true);
        out.extend(tb.render());
        out.extend(ui::panel(&vec![("› ".into(), "bold yellow".into()), (scrub(buf), "bold".into()), ("█".into(), "blink".into())], "คอนโซล", "yellow", false));
        out.extend(ui::panel(&ev, "เหตุการณ์ล่าสุด (ใหม่สุดอยู่บน)", "blue", false));
        out
    }
}
