//! Discord webhook (events + screenshots), console webhook mirror, and the Telegram remote bot.
use crate::tr::tr;
use crate::util::*;
use crate::{logi, logw};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub fn hook_re() -> regex::Regex { rx(r"^https://(?:canary\.|ptb\.)?discord(?:app)?\.com/api/webhooks/\d+/[\w-]+$") }
pub fn ping_re() -> regex::Regex { rx(r"^(?:\s*(?:@everyone|@here|<@!?\d{5,25}>|<@&\d{5,25}>)){1,5}\s*$") }
const PING_EVENTS: [&str; 4] = ["crash", "alert", "ban", "captcha"];
fn ev_color(e: &str) -> i64 {
    match e {
        "status" => 0xF1C40F, "start" => 0x2ECC71, "crash" => 0xE74C3C, "rejoin" => 0x3498DB, "stop" => 0x95A5A6,
        "test" => 0x9B59B6, "update" => 0xF39C12, "alert" => 0xE67E22, "ban" => 0xC0392B, "captcha" => 0x8E44AD, _ => 0,
    }
}
fn footer(w: &Value) -> String {
    let dn = w["device_name"].as_str().unwrap_or("").replace(['\r', '\n'], " ");
    let dn = trunc(dn.trim(), 40);
    format!("GARNT TOOL REJOIN{}", if dn.is_empty() { String::new() } else { format!(" • {}", dn) })
}
fn ping_for(w: &Value, event: &str) -> String {
    let p = w["ping"].as_str().unwrap_or("").trim().to_string();
    if PING_EVENTS.contains(&event) && !p.is_empty() && ping_re().is_match(&p) { p } else { String::new() }
}
fn retry_after(text: &str) -> f64 {
    serde_json::from_str::<Value>(text).ok().and_then(|j| j["retry_after"].as_f64()).unwrap_or(2.0).min(10.0)
}

pub struct Hook {
    pub cfg: Arc<Config>,
}
impl Hook {
    pub fn new(cfg: Arc<Config>) -> Hook { Hook { cfg } }
    pub fn send(&self, event: &str, title: &str, desc: &str, fields: Vec<(String, String)>, shot: Option<String>, sync: bool) -> bool {
        let w = self.cfg.get("webhook");
        if event != "test" && !(w["enabled"].as_bool().unwrap_or(false) && w["events"][event].as_bool().unwrap_or(false)) {
            return true;
        }
        let url = w["url"].as_str().unwrap_or("").to_string();
        if url.is_empty() { return false; }
        let flds: Vec<Value> = fields.iter().map(|(k, v)| {
            let val = scrub(&tr(v));
            json!({"name": scrub(&tr(k)), "value": if val.is_empty() { "-".to_string() } else { val }, "inline": true})
        }).collect();
        let embed = json!({"title": scrub(&tr(title)), "description": scrub(&tr(desc)), "color": ev_color(event),
            "timestamp": chrono::Utc::now().to_rfc3339(), "footer": {"text": footer(&w)}, "fields": flds});
        let shot = shot.filter(|s| w["send_screenshot"].as_bool().unwrap_or(false) && std::path::Path::new(s).exists());
        let mut payload = json!({"username": "GARNT TOOL REJOIN", "embeds": [embed]});
        let ping = ping_for(&w, event);
        if !ping.is_empty() { payload["content"] = json!(ping); }
        if sync { return post_embed(&url, payload, shot); }
        std::thread::spawn(move || { post_embed(&url, payload, shot); });
        true
    }
}
fn multipart(boundary: &str, payload_json: &str, fname: &str, file: &[u8], ctype: &str, field: &str, with_payload: bool) -> Vec<u8> {
    let mut b: Vec<u8> = vec![];
    if with_payload {
        b.extend(format!("--{}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\r\n{}\r\n", boundary, payload_json).as_bytes());
    }
    b.extend(format!("--{}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n", boundary, field, fname, ctype).as_bytes());
    b.extend(file);
    b.extend(format!("\r\n--{}--\r\n", boundary).as_bytes());
    b
}
fn post_embed(url: &str, mut payload: Value, shot: Option<String>) -> bool {
    for _ in 0..2 {
        let res = if let Some(sp) = &shot {
            let name = std::path::Path::new(sp).file_name().unwrap().to_string_lossy().to_string();
            payload["embeds"][0]["image"] = json!({"url": format!("attachment://{}", name)});
            let Ok(data) = fs::read(sp) else { return false };
            let boundary = format!("----garnt{}", uuid::Uuid::new_v4().simple());
            let body = multipart(&boundary, &payload.to_string(), &name, &data, "image/png", "file", true);
            ureq::post(url).timeout(Duration::from_secs(25)).set("Content-Type", &format!("multipart/form-data; boundary={}", boundary)).send_bytes(&body)
        } else {
            ureq::post(url).timeout(Duration::from_secs(15)).send_json(payload.clone())
        };
        let (code, text) = match res {
            Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
            Err(ureq::Error::Status(c, r)) => (c, r.into_string().unwrap_or_default()),
            Err(e) => { logw!("webhook ล้มเหลว: {}", scrub(&e.to_string())); return false; }
        };
        if code == 429 { sleep(retry_after(&text)); continue; }
        if code >= 300 { logw!("webhook HTTP {}", code); return false; }
        return true;
    }
    false
}

// ---------------------------------------------------------------- console webhook
pub struct ConsoleHook {
    cfg: Arc<Config>,
    q: Mutex<VecDeque<String>>,
    stop: Event,
}
impl ConsoleHook {
    pub fn new(cfg: Arc<Config>) -> Arc<ConsoleHook> {
        Arc::new(ConsoleHook { cfg, q: Mutex::new(VecDeque::new()), stop: Event::new() })
    }
    pub fn url(&self) -> String {
        let u = self.cfg.s("console_webhook.url");
        if u.is_empty() { self.cfg.s("webhook.url") } else { u }
    }
    pub fn active(&self) -> bool { self.cfg.b("console_webhook.enabled") && !self.url().is_empty() }
    pub fn push(&self, line: &str) {
        if self.active() {
            let mut q = self.q.lock().unwrap();
            if q.len() >= 300 { q.pop_front(); }
            q.push_back(trunc(&scrub(line), 300));
        }
    }
    pub fn start(self: &Arc<Self>) {
        if self.active() {
            let me = self.clone();
            std::thread::spawn(move || {
                while !me.stop.wait(me.cfg.i("console_webhook.flush_sec").max(3) as f64) { me.flush(); }
            });
        }
    }
    pub fn flush(&self) -> bool {
        let lines: Vec<String> = { let mut q = self.q.lock().unwrap(); q.drain(..).collect() };
        if lines.is_empty() || self.url().is_empty() { return true; }
        let mut ok = true;
        let mut chunk: Vec<String> = vec![];
        let mut size = 0usize;
        let n = lines.len();
        for (i, ln) in lines.iter().map(|l| Some(l)).chain(std::iter::once(None)).enumerate() {
            let _ = n;
            let flush_now = match ln { None => true, Some(l) => size + l.chars().count() + 1 > 1850 };
            if flush_now {
                if !chunk.is_empty() { ok = self.post(&chunk.join("\n")) && ok; }
                chunk.clear();
                size = 0;
            }
            if let Some(l) = ln { chunk.push(l.clone()); size += l.chars().count() + 1; }
            let _ = i;
        }
        ok
    }
    pub fn post(&self, text: &str) -> bool {
        let url = self.url();
        let body = text.split('\n').map(tr).collect::<Vec<_>>().join("\n");
        for _ in 0..2 {
            let r = ureq::post(&url).timeout(Duration::from_secs(15)).send_json(json!({"username": "GARNT CONSOLE", "content": format!("```\n{}\n```", body)}));
            let (code, t) = match r {
                Ok(r) => (r.status(), String::new()),
                Err(ureq::Error::Status(c, r)) => (c, r.into_string().unwrap_or_default()),
                Err(e) => { logw!("console webhook ล้มเหลว: {}", scrub(&e.to_string())); return false; }
            };
            if code == 429 { sleep(retry_after(&t)); continue; }
            return code < 300;
        }
        false
    }
    pub fn close(&self) {
        self.stop.set();
        self.flush();
    }
}

// ---------------------------------------------------------------- Telegram remote bot
pub fn tg_token_re() -> regex::Regex { rx(r"^\d{5,15}:[\w-]{30,60}$") }
pub fn tg_chat_re() -> regex::Regex { rx(r"^-?\d{3,20}$") }
pub const TG_HELP: &str = "/status — สถานะทุกอินสแตนซ์\n/rejoin <n|all> — รีจอยทันที\n/pause <n|all> — หยุดชั่วคราว\n/resume <n|all> — เล่นต่อ\n/shot — แคปหน้าจอ (รูท)\n/ram — ล้างแรม (รูท)";

pub fn tg_api(token: &str, method: &str, form: &[(&str, String)], timeout: u64) -> Result<(u16, String), String> {
    let url = format!("https://api.telegram.org/bot{}/{}", token, method);
    let pairs: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
    match ureq::post(&url).timeout(Duration::from_secs(timeout)).send_form(&pairs) {
        Ok(r) => Ok((r.status(), r.into_string().unwrap_or_default())),
        Err(ureq::Error::Status(c, r)) => Ok((c, r.into_string().unwrap_or_default())),
        Err(e) => Err(e.to_string()),
    }
}
pub struct RemoteBot {
    pub cfg: Arc<Config>,
    pub eng: Arc<crate::engine::Engine>,
    stop: Event,
    t0: f64,
}
impl RemoteBot {
    pub fn new(cfg: Arc<Config>, eng: Arc<crate::engine::Engine>) -> Arc<RemoteBot> {
        Arc::new(RemoteBot { cfg, eng, stop: Event::new(), t0: now() })
    }
    fn ready(&self) -> bool {
        self.cfg.b("remote.enabled") && tg_token_re().is_match(&self.cfg.s("remote.bot_token")) && tg_chat_re().is_match(&self.cfg.s("remote.chat_id"))
    }
    pub fn start(self: &Arc<Self>) -> bool {
        if !self.ready() { return false; }
        add_secret(&self.cfg.s("remote.bot_token"));
        let me = self.clone();
        std::thread::spawn(move || me.run_loop());
        true
    }
    pub fn close(&self) { self.stop.set(); }
    fn say(&self, text: &str) {
        let t = trunc(&hide_users(&scrub(&tr(text))), 3500);
        let _ = tg_api(&self.cfg.s("remote.bot_token"), "sendMessage", &[("chat_id", self.cfg.s("remote.chat_id")), ("text", t)], 35);
    }
    fn photo(&self, path: &str) {
        let Ok(data) = fs::read(path) else { return };
        let boundary = format!("----garnt{}", uuid::Uuid::new_v4().simple());
        let mut body: Vec<u8> = format!("--{}\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n{}\r\n", boundary, self.cfg.s("remote.chat_id")).into_bytes();
        body.extend(multipart(&boundary, "", "shot.png", &data, "image/png", "photo", false));
        let url = format!("https://api.telegram.org/bot{}/sendPhoto", self.cfg.s("remote.bot_token"));
        let _ = ureq::post(&url).timeout(Duration::from_secs(40)).set("Content-Type", &format!("multipart/form-data; boundary={}", boundary)).send_bytes(&body);
    }
    fn run_loop(self: Arc<Self>) {
        let mut offset: Option<i64> = None;
        let token = self.cfg.s("remote.bot_token");
        let chat = self.cfg.s("remote.chat_id");
        while !self.stop.is_set() {
            let mut form = vec![("timeout", "25".to_string()), ("allowed_updates", "[\"message\"]".to_string())];
            if let Some(o) = offset { form.push(("offset", o.to_string())); }
            let res = tg_api(&token, "getUpdates", &form, 40);
            let Ok((_, text)) = res else { self.stop.wait(10.0); continue };
            let Ok(j) = serde_json::from_str::<Value>(&text) else { self.stop.wait(10.0); continue };
            if j["ok"].as_bool() != Some(true) {
                logw!("telegram: {}", scrub(&trunc(j["description"].as_str().unwrap_or(""), 80)));
                self.stop.wait(15.0);
                continue;
            }
            for u in j["result"].as_array().cloned().unwrap_or_default() {
                offset = u["update_id"].as_i64().map(|x| x + 1);
                let m = &u["message"];
                let cid = m["chat"]["id"].as_i64().map(|x| x.to_string()).unwrap_or_default();
                if cid != chat { continue; }
                if m["date"].as_f64().unwrap_or(0.0) < self.t0 - 30.0 { continue; }
                if let Some(out) = self.handle(m["text"].as_str().unwrap_or("")) { self.say(&out); }
            }
        }
    }
    fn handle(&self, text: &str) -> Option<String> {
        let parts: Vec<&str> = text.split_whitespace().collect();
        if parts.is_empty() || !parts[0].starts_with('/') { return None; }
        let cmd = parts[0][1..].split('@').next().unwrap_or("").to_lowercase();
        let args: Vec<String> = parts[1..].iter().map(|a| a.to_lowercase()).collect();
        let e = &self.eng;
        match cmd.as_str() {
            "start" | "help" => Some(TG_HELP.to_string()),
            "status" => {
                let v: Vec<String> = e.insts.iter().map(|i| {
                    let s = i.st.lock().unwrap();
                    format!("#{} {} | {}{}", i.idx, crate::engine::state_label(&s.state).0, if s.detail.is_empty() { "-".to_string() } else { s.detail.clone() },
                            if s.user.is_empty() { String::new() } else { format!(" | {}", s.user) })
                }).collect();
                Some(if v.is_empty() { "-".into() } else { v.join("\n") })
            }
            "rejoin" | "pause" | "resume" => {
                let ts = if let Some(a) = args.first() { e.targets(a) } else { vec![] };
                if ts.is_empty() { return Some(format!("ใช้: /{} <เลขอินสแตนซ์|all>", cmd)); }
                for i in &ts { i.st.lock().unwrap().cmd = cmd.clone(); i.wake.set(); }
                let ids = ts.iter().map(|i| i.idx.to_string()).collect::<Vec<_>>().join(", ");
                e.event(&format!("รีโมต: {} อินสแตนซ์ {}", cmd, ids), "cyan");
                Some(format!("รับคำสั่ง {}: {}", cmd, ids))
            }
            "shot" | "ram" => {
                if !is_root() { return Some("คำสั่งนี้ต้องใช้รูท".into()); }
                if cmd == "ram" {
                    let e2 = e.clone();
                    std::thread::spawn(move || e2.cmd_root("ram"));
                    return Some("กำลังล้างแรม".into());
                }
                match crate::sys::take_shot("remote") { Some(p) => { self.photo(&p); None } None => Some("แคปหน้าจอไม่สำเร็จ".into()) }
            }
            _ => Some("ไม่รู้จักคำสั่ง (พิมพ์ /help)".into()),
        }
    }
}
#[allow(dead_code)]
fn _unused() { logi!("x"); }
