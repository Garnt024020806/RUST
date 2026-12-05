//! Cookies + Roblox web API (cookie check / presence / moderation / challenge / social calls).
use crate::sys::*;
use crate::ui::{say};
use crate::util::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;

pub const UA: &str = "Mozilla/5.0 (Linux; Android 12; Mobile) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Mobile Safari/537.36";
const COOKIE_TEMPLATE: &str = "# GARNT TOOL REJOIN - cookie.txt\n# ใส่คุกกี้ .ROBLOSECURITY ของบัญชีตัวเอง 1 บรรทัด / 1 บัญชี\n# เรียงตามอินสแตนซ์ที่ตรวจพบ (บรรทัดแรก = แพ็กเกจแรก) ห้ามแชร์ไฟล์นี้ให้ใคร\n# บรรทัดว่างและบรรทัดที่ขึ้นต้นด้วย # จะถูกข้าม\n# บรรทัดที่มีแค่ - = อินสแตนซ์นั้นยังไม่มีคุกกี้ (ใช้คงลำดับ)\n";

// ---------------------------------------------------------------- tiny HTTP session
pub struct Resp {
    pub status: u16,
    headers: Vec<(String, String)>,
    pub text: String,
}
impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        let n = name.to_lowercase();
        self.headers.iter().find(|(k, _)| *k == n).map(|(_, v)| v.as_str())
    }
    pub fn json(&self) -> Option<Value> {
        serde_json::from_str(&self.text).ok()
    }
}
fn to_resp(r: ureq::Response, jar: &mut Vec<(String, String)>) -> Resp {
    let status = r.status();
    let mut headers = vec![];
    for n in r.headers_names() {
        for v in r.all(&n) {
            headers.push((n.to_lowercase(), v.to_string()));
        }
    }
    for (k, v) in &headers {
        if k == "set-cookie" {
            if let Some((nv, _)) = v.split_once(';').or(Some((v.as_str(), ""))) {
                if let Some((name, val)) = nv.split_once('=') {
                    let name = name.trim().to_string();
                    if name != ".ROBLOSECURITY" && !name.is_empty() {
                        jar.retain(|(n, _)| *n != name);
                        jar.push((name, val.trim().to_string()));
                    }
                }
            }
        }
    }
    let text = r.into_string().unwrap_or_default();
    Resp { status, headers, text }
}
pub struct Session {
    cookie: String,
    pub jar: Vec<(String, String)>,
    pub hdr: Vec<(String, String)>,
    pub home_done: bool,
    agent: ureq::Agent,
}
impl Session {
    pub fn new(cookie: &str) -> Session {
        Session { cookie: cookie.to_string(), jar: vec![], hdr: vec![], home_done: false,
                  agent: ureq::AgentBuilder::new().redirects(5).build() }
    }
    pub fn set_header(&mut self, k: &str, v: &str) {
        self.hdr.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
        self.hdr.push((k.to_string(), v.to_string()));
    }
    pub fn has_header(&self, k: &str) -> bool {
        self.hdr.iter().any(|(n, _)| n.eq_ignore_ascii_case(k))
    }
    pub fn set_cookie(&mut self, name: &str, val: &str) {
        self.jar.retain(|(n, _)| n != name);
        self.jar.push((name.to_string(), val.to_string()));
    }
    pub fn has_cookie(&self, name: &str) -> bool {
        self.jar.iter().any(|(n, _)| n == name)
    }
    fn prep(&self, mut req: ureq::Request, timeout: u64) -> ureq::Request {
        req = req.set("User-Agent", UA).timeout(Duration::from_secs(timeout));
        let mut ck = format!(".ROBLOSECURITY={}", self.cookie);
        for (n, v) in &self.jar {
            ck.push_str(&format!("; {}={}", n, v));
        }
        req = req.set("Cookie", &ck);
        for (k, v) in &self.hdr {
            req = req.set(k, v);
        }
        req
    }
    fn finish(&mut self, r: Result<ureq::Response, ureq::Error>) -> Result<Resp, String> {
        match r {
            Ok(resp) => Ok(to_resp(resp, &mut self.jar)),
            Err(ureq::Error::Status(_, resp)) => Ok(to_resp(resp, &mut self.jar)),
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn get(&mut self, url: &str, params: &[(&str, &str)], timeout: u64) -> Result<Resp, String> {
        let mut req = self.prep(self.agent.get(url), timeout);
        for (k, v) in params {
            req = req.query(k, v);
        }
        let r = req.call();
        self.finish(r)
    }
    pub fn post(&mut self, url: &str, body: &Value, timeout: u64) -> Result<Resp, String> {
        let req = self.prep(self.agent.post(url), timeout);
        let r = req.send_json(body.clone());
        self.finish(r)
    }
}
pub fn make_session(cookie: &str) -> Session {
    Session::new(cookie)
}
/// -> (user_id, name, error)
pub fn who_am_i(s: &mut Session) -> (Option<i64>, String, Option<String>) {
    match s.get("https://users.roblox.com/v1/users/authenticated", &[], 12) {
        Ok(r) => {
            if r.status == 401 { return (None, String::new(), Some("คุกกี้หมดอายุ/ไม่ถูกต้อง".into())); }
            if r.status != 200 { return (None, String::new(), Some(format!("HTTP {}", r.status))); }
            let Some(j) = r.json() else { return (None, String::new(), Some("bad json".into())) };
            let name = j.get("name").and_then(|v| v.as_str()).unwrap_or("?").to_string();
            add_user(&name);
            match j.get("id").and_then(|v| v.as_i64()) {
                Some(id) => (Some(id), name, None),
                None => (None, String::new(), Some("bad json".into())),
            }
        }
        Err(e) => (None, String::new(), Some(trunc(&scrub(&e), 80))),
    }
}
/// Some(true/false) or None (unknown)
pub fn in_game(s: &mut Session, uid: i64) -> Option<bool> {
    let url = "https://presence.roblox.com/v1/presence/users";
    let body = json!({"userIds": [uid]});
    let mut r = s.post(url, &body, 12).ok()?;
    if r.status == 403 {
        if let Some(t) = r.header("x-csrf-token").map(|x| x.to_string()) {
            s.set_header("X-CSRF-TOKEN", &t);
            r = s.post(url, &body, 12).ok()?;
        }
    }
    if r.status != 200 { return None; }
    let j = r.json()?;
    Some(j["userPresences"][0]["userPresenceType"].as_i64() == Some(2))
}
/// Account restriction check (read-only): Some("restricted") | Some("ok") | None
pub fn mod_status(s: &mut Session) -> Option<&'static str> {
    let r = s.get("https://usermoderation.roblox.com/v2/not-approved", &[], 12).ok()?;
    if r.status == 200 {
        let j = if r.text.is_empty() { json!({}) } else { r.json().unwrap_or(json!({})) };
        if let Some(o) = j.as_object() {
            if o.get("restriction").map_or(false, |v| !v.is_null()) || o.get("source").map_or(false, |v| !v.is_null()) {
                return Some("restricted");
            }
        }
        return Some("ok");
    }
    None
}
/// Ask gamejoin whether Roblox demands a challenge (Captcha / FaceID / 2-step). Detection only.
/// -> Some(type) ("" = none) or None when unknown.
pub fn join_challenge(s: &mut Session, place_id: &str) -> Option<String> {
    let url = "https://gamejoin.roblox.com/v1/join-game";
    let pid: i64 = place_id.parse().ok()?;
    let body = json!({"placeId": pid, "gameJoinAttemptId": uuid::Uuid::new_v4().to_string()});
    let mut r = s.post(url, &body, 12).ok()?;
    if r.status == 403 && r.header("rblx-challenge-type").map_or(true, |x| x.is_empty()) {
        if let Some(t) = r.header("x-csrf-token").map(|x| x.to_string()) {
            s.set_header("X-CSRF-TOKEN", &t);
            r = s.post(url, &body, 12).ok()?;
        }
    }
    let mut ch = r.header("rblx-challenge-type").unwrap_or("").to_string();
    if ch.is_empty() {
        if let Some(j) = r.json() {
            ch = j.get("rblx-challenge-type").map(|v| v.as_str().map(|x| x.to_string()).unwrap_or(v.to_string())).unwrap_or_default();
        }
    }
    let clean: String = ch.chars().filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-').collect();
    Some(trunc(&clean, 40))
}

// ---------------------------------------------------------------- cookie file
pub fn clean_cookie(line: &str) -> String {
    let mut c = line.trim().trim_matches(|x| x == '"' || x == '\'').trim_end_matches(';').trim().to_string();
    if c.to_uppercase().starts_with(".ROBLOSECURITY=") {
        c = c.split_once('=').unwrap().1.trim().trim_matches(|x| x == '"' || x == '\'').to_string();
    }
    c
}
pub fn ensure_cookie_file() -> bool {
    let p = &paths().cookie;
    if !p.exists() {
        let _ = fs::write(p, COOKIE_TEMPLATE);
        return true;
    }
    false
}
/// One entry per cookie line; a line that is just '-' is a placeholder -> "".
pub fn read_cookies() -> Vec<String> {
    let Ok(txt) = fs::read_to_string(&paths().cookie) else { return vec![] };
    let txt = txt.trim_start_matches('\u{feff}');
    let mut res = vec![];
    for line in txt.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') { continue; }
        res.push(if l == "-" { String::new() } else { clean_cookie(l) });
    }
    for c in &res { add_secret(c); }
    res
}
/// Map cookie lines to detected instances in order (placeholders skipped). -> (pairs, number of cookies)
pub fn cookie_pairs(cfg: &Config) -> (Vec<(String, String)>, usize) {
    let ck = read_cookies();
    let det = cfg.detected();
    let pairs = det.iter().enumerate().filter(|(i, _)| *i < ck.len() && !ck[*i].is_empty()).map(|(i, p)| (p.clone(), ck[i].clone())).collect();
    (pairs, ck.iter().filter(|c| !c.is_empty()).count())
}
fn write_cookie_lines(upd: &BTreeMap<usize, String>) {
    let p = &paths().cookie;
    let mut raw: Vec<String> = match fs::read_to_string(p) {
        Ok(t) => t.trim_start_matches('\u{feff}').lines().map(|s| s.to_string()).collect(),
        Err(_) => COOKIE_TEMPLATE.lines().map(|s| s.to_string()).collect(),
    };
    let mut pos: Vec<usize> = raw.iter().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.trim().starts_with('#')).map(|(n, _)| n).collect();
    for (&i, v) in upd {
        if i < pos.len() {
            raw[pos[i]] = v.clone();
        } else {
            while pos.len() < i {
                raw.push("-".into());
                pos.push(raw.len() - 1);
            }
            raw.push(v.clone());
            pos.push(raw.len() - 1);
        }
    }
    let tmp = format!("{}.tmp", p.display());
    if fs::write(&tmp, raw.join("\n") + "\n").is_ok() {
        let _ = fs::rename(&tmp, p);
    }
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
    for v in upd.values() { add_secret(v); }
}
/// found = {pkg: cookie}; updates cookie.txt in place (comments kept, order by detected instance, gaps '-').
pub fn store_cookies(cfg: &Config, found: &[(String, String)]) -> usize {
    let det = cfg.detected();
    let mut upd = BTreeMap::new();
    for (p, c) in found {
        if let Some(i) = det.iter().position(|x| x == p) { upd.insert(i, c.clone()); }
    }
    if upd.is_empty() { return 0; }
    write_cookie_lines(&upd);
    upd.len()
}
/// upd = {line_index: cookie or '-'}
pub fn set_cookie_lines(upd: &[(usize, String)]) {
    let m: BTreeMap<usize, String> = upd.iter().map(|(i, v)| (*i, if v.is_empty() { "-".to_string() } else { v.clone() })).collect();
    write_cookie_lines(&m);
}

// ---------------------------------------------------------------- app cookie database (root)
fn chrome_now() -> i64 {
    ((now() + 11644473600.0) * 1000000.0) as i64
}
fn edit_cookie_db(dbfile: &str, cookie: &str) -> Result<(), String> {
    use rusqlite::types::Value as V;
    let con = rusqlite::Connection::open(dbfile).map_err(|e| e.to_string())?;
    let _ = con.busy_timeout(Duration::from_secs(10));
    let mut stmt = con.prepare("PRAGMA table_info(cookies)").map_err(|e| e.to_string())?;
    let cols: Vec<(String, String, i64, Option<String>)> = stmt.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, String>(2).unwrap_or_default(), r.get::<_, i64>(3)?, r.get::<_, Option<String>>(4)?)))
        .map_err(|e| e.to_string())?.flatten().collect();
    drop(stmt);
    if cols.is_empty() { return Err("ไม่พบตาราง cookies".into()); }
    let n = chrome_now();
    let vals: Vec<(&str, V)> = vec![
        ("creation_utc", V::Integer(n)), ("host_key", V::Text(".roblox.com".into())), ("name", V::Text(".ROBLOSECURITY".into())),
        ("value", V::Text(cookie.into())), ("encrypted_value", V::Blob(vec![])), ("path", V::Text("/".into())),
        ("expires_utc", V::Integer(n + 400 * 86400 * 1000000)), ("is_secure", V::Integer(1)), ("is_httponly", V::Integer(1)),
        ("last_access_utc", V::Integer(n)), ("has_expires", V::Integer(1)), ("is_persistent", V::Integer(1)), ("persistent", V::Integer(1)),
        ("priority", V::Integer(1)), ("samesite", V::Integer(-1)), ("source_scheme", V::Integer(2)), ("source_port", V::Integer(443)),
        ("last_update_utc", V::Integer(n)), ("top_frame_site_key", V::Text(String::new())), ("is_same_party", V::Integer(0)), ("source_type", V::Integer(0)),
    ];
    con.execute("DELETE FROM cookies WHERE name='.ROBLOSECURITY'", []).map_err(|e| e.to_string())?;
    let mut names: Vec<String> = vec![];
    let mut params: Vec<V> = vec![];
    for (name, typ, notnull, dflt) in &cols {
        if let Some((_, v)) = vals.iter().find(|(k, _)| k == name) {
            names.push(name.clone());
            params.push(v.clone());
        } else if *notnull != 0 && dflt.is_none() {
            let t = typ.to_uppercase();
            names.push(name.clone());
            params.push(if t.contains("BLOB") { V::Blob(vec![]) } else if t.contains("TEXT") || t.contains("CHAR") { V::Text(String::new()) } else { V::Integer(0) });
        }
    }
    let sql = format!("INSERT INTO cookies ({}) VALUES ({})", names.join(","), vec!["?"; names.len()].join(","));
    con.execute(&sql, rusqlite::params_from_iter(params.iter())).map_err(|e| e.to_string())?;
    Ok(())
}
pub fn find_cookie_db(pkg: &str) -> String {
    let (_, out) = sh(&format!("find /data/data/{} -maxdepth 4 -type f -name Cookies 2>/dev/null | head -n 1", quote(pkg)), true, 20);
    out.trim().lines().next().unwrap_or("").trim().to_string()
}
/// Root only: write .ROBLOSECURITY into the cloned app's WebView cookie DB.
pub fn inject_cookie(pkg: &str, cookie: &str) -> (bool, String) {
    if !is_root() { return (false, "ต้องใช้สิทธิ์รูท".into()); }
    let path = find_cookie_db(pkg);
    if path.is_empty() { return (false, "ไม่พบฐานข้อมูลคุกกี้ (เปิดแอปค้างไว้ 1 ครั้งก่อน)".into()); }
    let (_, own) = sh(&format!("stat -c '%u:%g' /data/data/{}", quote(pkg)), true, 20);
    let own = own.trim().to_string();
    if !rx(r"^\d+:\d+$").is_match(&own) { return (false, "อ่านเจ้าของโฟลเดอร์แอปไม่ได้".into()); }
    let c = stop_cmd(pkg, "inject_cookie");
    if !c.is_empty() { sh(&c, true, 20); }
    let tmp = paths().tmp.join(format!("garnt_{}.db", pkg.replace('.', "_")));
    let t = tmp.to_string_lossy().to_string();
    let res = (|| -> (bool, String) {
        let (rc, _) = sh(&format!("cp {} {} && chmod 666 {}", quote(&path), quote(&t), quote(&t)), true, 20);
        if rc != 0 { return (false, "คัดลอกฐานข้อมูลไม่สำเร็จ".into()); }
        if let Err(e) = edit_cookie_db(&t, cookie) { return (false, trunc(&scrub(&e), 100)); }
        let (rc, _) = sh(&format!("cp {} {} && chown {} {} && chmod 660 {}", quote(&t), quote(&path), own, quote(&path), quote(&path)), true, 20);
        if rc != 0 { return (false, "เขียนฐานข้อมูลกลับไม่สำเร็จ".into()); }
        sh(&format!("rm -f {p}-journal {p}-wal {p}-shm; restorecon {p}", p = quote(&path)), true, 20);
        (true, "ใส่คุกกี้แล้ว".into())
    })();
    let _ = fs::remove_file(&tmp);
    res
}
/// -> [(pkg, ok, message)]
pub fn cookie_login(pairs: &[(String, String)]) -> Vec<(String, bool, String)> {
    let mut res = vec![];
    for (pkg, ck) in pairs {
        let (uid, name, err) = who_am_i(&mut make_session(ck));
        if uid.is_none() {
            res.push((pkg.clone(), false, format!("คุกกี้ใช้ไม่ได้: {}", err.unwrap_or_default())));
            continue;
        }
        let (ok, msg) = inject_cookie(pkg, ck);
        res.push((pkg.clone(), ok, if ok { format!("{}: {}", hide_name(&name), msg) } else { msg }));
    }
    res
}
/// Root only: read .ROBLOSECURITY from the clone's WebView cookie DB (works on a copy, never edits the app).
pub fn read_app_cookie(pkg: &str) -> (Option<String>, String) {
    if !is_root() { return (None, "ต้องใช้สิทธิ์รูท".into()); }
    let path = find_cookie_db(pkg);
    if path.is_empty() { return (None, "ไม่พบฐานข้อมูลคุกกี้ (เปิดแอปค้างไว้ 1 ครั้งก่อน)".into()); }
    let tmpd = paths().tmp.join(format!("garnt_{}", uuid::Uuid::new_v4().simple()));
    let _ = fs::create_dir_all(&tmpd);
    let td = tmpd.to_string_lossy().to_string();
    let res = (|| -> (Option<String>, String) {
        let (s, t) = (quote(&path), quote(&td));
        let (rc, _) = sh(&format!("cp {} {}/ && chmod -R a+rw {}", s, t, t), true, 20);
        if rc != 0 { return (None, "คัดลอกฐานข้อมูลไม่สำเร็จ".into()); }
        sh(&format!("cp {s}-wal {s}-shm {s}-journal {t}/ 2>/dev/null; chmod -R a+rw {t}", s = s, t = t), true, 20);
        let base = std::path::Path::new(&path).file_name().unwrap().to_string_lossy().to_string();
        let con = match rusqlite::Connection::open(tmpd.join(base)) { Ok(c) => c, Err(e) => return (None, trunc(&scrub(&e.to_string()), 100)) };
        let _ = con.busy_timeout(Duration::from_secs(10));
        let sel = "SELECT value, encrypted_value FROM cookies WHERE name='.ROBLOSECURITY' AND host_key LIKE '%roblox.com'";
        let read = |sql: &str| -> Result<Vec<(String, bool)>, rusqlite::Error> {
            let mut st = con.prepare(sql)?;
            let rows = st.query_map([], |r| {
                let lossy = |v: rusqlite::types::ValueRef| -> (String, bool) {
                    match v {
                        rusqlite::types::ValueRef::Text(b) => (String::from_utf8_lossy(b).to_string(), !b.is_empty()),
                        rusqlite::types::ValueRef::Blob(b) => (String::from_utf8_lossy(b).to_string(), !b.is_empty()),
                        _ => (String::new(), false),
                    }
                };
                let a = lossy(r.get_ref(0)?);
                let b = lossy(r.get_ref(1)?);
                Ok((a.0, b.1))
            })?;
            Ok(rows.flatten().collect())
        };
        let rows = match read(&format!("{} ORDER BY last_access_utc DESC", sel)) { Ok(r) => r, Err(_) => match read(sel) { Ok(r) => r, Err(e) => return (None, trunc(&scrub(&e.to_string()), 100)) } };
        for (val, _) in &rows {
            let v = val.trim();
            if !v.is_empty() {
                let ck = clean_cookie(v);
                add_secret(&ck);
                return (Some(ck), "ok".into());
            }
        }
        if rows.iter().any(|(_, enc)| *enc) { return (None, "คุกกี้ในแอปถูกเข้ารหัส อ่านไม่ได้".into()); }
        (None, "ไม่พบคุกกี้ (ยังไม่ได้ล็อกอินในแอปนี้)".into())
    })();
    let _ = fs::remove_dir_all(&tmpd);
    res
}
/// Read each clone's cookie and check it with the Roblox API. -> [(pkg, cookie|None, name|None, message)]
pub fn pull_validated(pkgs: &[String]) -> Vec<(String, Option<String>, Option<String>, String)> {
    let mut out = vec![];
    for pkg in pkgs {
        let (ck, msg) = read_app_cookie(pkg);
        let Some(ck) = ck else { out.push((pkg.clone(), None, None, msg)); continue };
        let (uid, name, err) = who_am_i(&mut make_session(&ck));
        if uid.is_some() { out.push((pkg.clone(), Some(ck), Some(name), String::new())); }
        else { out.push((pkg.clone(), None, None, format!("คุกกี้ในแอปใช้ไม่ได้: {}", err.unwrap_or_default()))); }
    }
    out
}
/// Root only: force-stop the clone, then delete its WebView cookie DB and appStorage.json.
pub fn logout_package(pkg: &str) -> (bool, String) {
    if !is_root() { return (false, "ต้องใช้สิทธิ์รูท".into()); }
    if !rx(r"^[\w.]+$").is_match(pkg) { return (false, "ชื่อแพ็กเกจไม่ถูกต้อง".into()); }
    let c = stop_cmd(pkg, "logout");
    if !c.is_empty() { sh(&c, true, 20); }
    let path = find_cookie_db(pkg);
    let mut targets: Vec<String> = if path.is_empty() { vec![] } else { vec![path.clone(), format!("{}-journal", path), format!("{}-wal", path), format!("{}-shm", path)] };
    targets.push(format!("/data/data/{}/files/appData/LocalStorage/appStorage.json", pkg));
    for t in targets { sh(&format!("rm -f {}", quote(&t)), true, 15); }
    (true, if path.is_empty() { "ไม่พบฐานข้อมูลคุกกี้ (ลบ appStorage แล้ว)".into() } else { "ลบคุกกี้ในแอปและ appStorage แล้ว".into() })
}

// ---------------------------------------------------------------- social calls (block / unblock / friend)
pub fn social_url(action: &str) -> &'static str {
    match action {
        "block" => "https://apis.roblox.com/user-blocking-api/v1/users/{}/block-user",
        "unblock" => "https://apis.roblox.com/user-blocking-api/v1/users/{}/unblock-user",
        "friend" => "https://friends.roblox.com/v1/users/{}/request-friendship",
        _ => "https://friends.roblox.com/v1/users/{}/accept-friend-request",
    }
}
pub fn social_name(action: &str) -> &'static str {
    match action { "block" => "บล็อก", "unblock" => "เลิกบล็อก", _ => "ส่งคำขอเป็นเพื่อน" }
}
fn social_legacy(action: &str) -> Option<&'static str> {
    match action {
        "block" => Some("https://accountsettings.roblox.com/v1/users/{}/block"),
        "unblock" => Some("https://accountsettings.roblox.com/v1/users/{}/unblock"),
        _ => None,
    }
}
fn fill(url: &str, id: i64) -> String { url.replace("{}", &id.to_string()) }
/// POST with CSRF retry -> (ok, message)
pub fn api_post(s: &mut Session, url: &str, body: &Value) -> (bool, String) {
    let mut retried = false;
    if url.contains("apis.roblox.com") {
        if !s.has_header("Origin") { s.set_header("Origin", "https://www.roblox.com"); }
        if !s.has_header("Referer") { s.set_header("Referer", "https://www.roblox.com/"); }
    }
    let mut r = match s.post(url, body, 15) { Ok(r) => r, Err(e) => return (false, trunc(&scrub(&e), 80)) };
    if r.status == 403 {
        if let Some(t) = r.header("x-csrf-token").map(|x| x.to_string()) {
            s.set_header("X-CSRF-TOKEN", &t);
            r = match s.post(url, body, 15) { Ok(r) => r, Err(e) => return (false, trunc(&scrub(&e), 80)) };
            retried = true;
        }
    }
    let mut msg = String::new();
    if let Some(j) = r.json() {
        if j.is_object() {
            let first = j.get("errors").and_then(|e| e.as_array()).and_then(|a| a.first()).and_then(|f| f.get("message")).and_then(|m| m.as_str()).unwrap_or("");
            msg = if !first.is_empty() { first.to_string() } else { j.get("message").and_then(|m| m.as_str()).unwrap_or("").to_string() };
            if r.status == 200 && j.get("success") == Some(&Value::Bool(false)) {
                return (false, if msg.is_empty() { "success=false".into() } else { msg });
            }
        }
    }
    if r.status == 200 { return (true, "ok".into()); }
    if r.status == 401 { msg = "คุกกี้หมดอายุ".into(); }
    else if r.status == 429 { msg = "ส่งถี่เกินไป รอสักพัก".into(); }
    if msg.is_empty() && r.status != 401 && r.status != 429 {
        let t = trunc(&scrub(&r.text.split_whitespace().collect::<Vec<_>>().join(" ")), 70);
        msg = if t.is_empty() { "(เนื้อหาตอบกลับว่าง)".into() } else { t };
    }
    if r.status == 403 {
        msg += &format!(" [csrf: {}]", if retried { "ส่งโทเคนซ้ำแล้วยังไม่ผ่าน" } else { "เซิร์ฟเวอร์ไม่ส่งโทเคนมา" });
    }
    (false, format!("HTTP {} {}", r.status, msg).trim().to_string())
}
/// username or numeric ID -> (id, name)
pub fn resolve_user(s: &mut Session, text: &str) -> Option<(i64, String)> {
    let text = text.trim().trim_start_matches('@');
    if is_digits(text) {
        let r = s.get(&format!("https://users.roblox.com/v1/users/{}", text), &[], 12).ok()?;
        if r.status == 200 {
            let j = r.json()?;
            let name = j.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            add_user(&name);
            return Some((j.get("id")?.as_i64()?, if name.is_empty() { "?".into() } else { name }));
        }
        return None;
    }
    let r = s.post("https://users.roblox.com/v1/usernames/users", &json!({"usernames": [text], "excludeBannedUsers": false}), 12).ok()?;
    let j = r.json()?;
    let d = j.get("data")?.as_array()?.first()?.clone();
    let name = d.get("name")?.as_str()?.to_string();
    add_user(&name);
    Some((d.get("id")?.as_i64()?, name))
}
fn rand_range(lo: u64, hi: u64) -> u64 {
    let b = uuid::Uuid::new_v4().as_u128() as u64;
    lo + b % (hi - lo + 1)
}
/// Make sure the session has RBXEventTrackerV2 (browserid), which apis.roblox.com wants as BrowserTrackerID.
pub fn ensure_tracker(s: &mut Session, uid: i64, force_fake: bool) {
    if !force_fake {
        if s.has_cookie("RBXEventTrackerV2") { return; }
        if !s.home_done {
            s.home_done = true;
            let _ = s.get("https://www.roblox.com/home", &[], 15);
            if s.has_cookie("RBXEventTrackerV2") { return; }
        }
    }
    use chrono::Timelike;
    use chrono::Datelike;
    let n = chrono::Local::now();
    let h12 = if n.hour() % 12 == 0 { 12 } else { n.hour() % 12 };
    let val = format!("CreateDate={}/{}/{} {}:{:02}:{:02} {}&rbxid={}&browserid={}", n.month(), n.day(), n.year(), h12, n.minute(), n.second(),
                      if n.hour() < 12 { "AM" } else { "PM" }, uid, rand_range(10_000_000_000, 99_999_999_999));
    s.set_cookie("RBXEventTrackerV2", &val);
}
/// Some(true/false) whether this account has `tid` in its blocked list, None = unknown.
pub fn is_blocking(s: &mut Session, tid: i64) -> Option<bool> {
    let mut cursor = String::new();
    for _ in 0..10 {
        let r = s.get("https://apis.roblox.com/user-blocking-api/v1/users/get-blocked-users", &[("cursor", &cursor), ("count", "50")], 15).ok()?;
        if r.status != 200 { return None; }
        let j = r.json().unwrap_or(json!({}));
        let d = j.get("data").cloned().unwrap_or(json!({}));
        if d.get("blockedUserIds").and_then(|a| a.as_array()).map_or(false, |a| a.iter().any(|x| x.as_i64() == Some(tid))) { return Some(true); }
        cursor = d.get("cursor").and_then(|c| c.as_str()).unwrap_or("").to_string();
        if cursor.is_empty() { return Some(false); }
    }
    None
}
/// The set of user IDs this account blocks, or None when unreadable.
pub fn blocked_ids(s: &mut Session) -> Option<std::collections::HashSet<i64>> {
    let mut out = std::collections::HashSet::new();
    let mut cursor = String::new();
    for _ in 0..40 {
        let r = s.get("https://apis.roblox.com/user-blocking-api/v1/users/get-blocked-users", &[("cursor", &cursor), ("count", "50")], 15).ok()?;
        if r.status != 200 { return None; }
        let j = r.json().unwrap_or(json!({}));
        let d = j.get("data").cloned().unwrap_or(json!({}));
        if let Some(a) = d.get("blockedUserIds").and_then(|a| a.as_array()) { out.extend(a.iter().filter_map(|x| x.as_i64())); }
        cursor = d.get("cursor").and_then(|c| c.as_str()).unwrap_or("").to_string();
        if cursor.is_empty() { return Some(out); }
    }
    Some(out)
}
/// block / unblock / friend / accept -> (ok, message). user-blocking-api first, legacy URL on 404.
pub fn social_call(s: &mut Session, action: &str, tid: i64, uid: i64) -> (bool, String) {
    let body = json!({});
    let url = social_url(action);
    let web = url.contains("apis.roblox.com");
    if web { ensure_tracker(s, uid, false); }
    let (mut ok, mut msg) = api_post(s, &fill(url, tid), &body);
    if web && !ok && msg.contains("BrowserTrackerID") {
        ensure_tracker(s, uid, true);
        let r = api_post(s, &fill(url, tid), &body);
        ok = r.0; msg = r.1;
    }
    if web && !ok && msg.starts_with("HTTP 400") && (action == "block" || action == "unblock") {
        let st = is_blocking(s, tid);
        if st == Some(true) && action == "block" { return (true, "บล็อกอยู่แล้ว (ตรวจจากรายการบล็อก)".into()); }
        if st == Some(false) && action == "unblock" { return (true, "ไม่ได้บล็อกอยู่ ไม่ต้องทำอะไร".into()); }
        if let Some(b) = st { msg += &format!(" [ตรวจรายการบล็อกแล้ว: {}]", if b { "บล็อกอยู่" } else { "ไม่ได้บล็อก" }); }
    }
    if !ok && msg.starts_with("HTTP 404") {
        if let Some(legacy) = social_legacy(action) {
            let (ok2, msg2) = api_post(s, &fill(legacy, tid), &body);
            if ok2 { return (true, msg2); }
            msg += &format!(" / {}", msg2);
        }
    }
    (ok, msg)
}
/// api_post for friends: per-account spacing + wait/retry on 429.
pub fn friend_post(s: &mut Session, url: &str, key: i64, last: &mut std::collections::HashMap<i64, f64>, gap: f64, tries: usize) -> R<(bool, String)> {
    let mut msg = String::new();
    for k in 0..tries {
        let wait = last.get(&key).copied().unwrap_or(0.0) + gap - now();
        if wait > 0.0 { sleep_i(wait)?; }
        let (ok, m) = api_post(s, url, &json!({}));
        msg = m;
        last.insert(key, now());
        if ok || !msg.starts_with("HTTP 429") { return Ok((ok, msg)); }
        if k < tries - 1 {
            let w = 30 * (k as u64 + 1);
            say(&format!("โดนจำกัดความถี่ (429) รอ {} วินาทีแล้วลองใหม่...", w), "yellow");
            sleep_i(w as f64)?;
        }
    }
    Ok((false, msg))
}
pub fn friend_url(u: i64) -> String { fill(social_url("friend"), u) }
pub fn accept_url(u: i64) -> String { fill(social_url("accept"), u) }
