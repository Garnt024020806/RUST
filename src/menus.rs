//! Menus part 1: banner, start, status, settings, scan, cookies, auto, heartbeat, performance, webhook, list.
use crate::cells;
use crate::engine::*;
use crate::hb::*;
use crate::hook::*;
use crate::roblox::*;
use crate::sys::*;
use crate::tr::tr;
use crate::ui::*;
use crate::util::*;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;

pub type Cfg = Arc<Config>;
pub struct Acct { pub pkg: String, pub sess: Session, pub uid: i64, pub name: String }

pub fn in_range(v: &str, lo: i64, hi: i64) -> Option<i64> {
    if is_digits(v) { v.parse::<i64>().ok().filter(|n| *n >= lo && *n <= hi) } else { None }
}
fn rows_table(title: &str, cols: &[&str]) -> Table { Table::new(title, Kind::Rounded).cols(cols) }
pub fn mode_cell() -> (String, &'static str) {
    if is_root() { ("ROOT".into(), "bold green") } else { ("ไม่รูท".into(), "bold yellow") }
}
pub fn selected_packages(cfg: &Config) -> Vec<String> {
    let sel = cfg.list("packages");
    cfg.detected().into_iter().filter(|p| sel.is_empty() || sel.contains(p)).collect()
}
pub fn refresh_packages(cfg: &Config) -> Vec<String> {
    let found = scan_packages(&prefixes(cfg));
    if !found.is_empty() {
        let sel: Vec<String> = cfg.list("packages").into_iter().filter(|p| found.contains(p)).collect();
        cfg.set("detected", json!(found));
        cfg.set("packages", json!(sel));
        cfg.save();
    }
    found
}
pub fn banner(cfg: &Config) {
    clear_screen();
    print_lines(&LOGO.trim_matches('\n').lines().map(|l| paint(l, "bold cyan")).collect::<Vec<_>>());
    print_lines(&[paint(&format!("      T O O L   R E J O I N   •   ควายเผือก rejoin   •   v{}", VERSION), "bold magenta")]);
    let link = !cfg.s("game_link").is_empty();
    let (m, ms) = mode_cell();
    let wh = cfg.b("webhook.enabled");
    let line = format!("{}{}{}{}{}{}{}{}", paint("โหมด: ", "dim"), paint(&tr(&m), ms), paint("   อินสแตนซ์: ", "dim"), paint(&cfg.detected().len().to_string(), "bold"),
        paint("   ลิงก์เกม: ", "dim"), paint(if link { "ตั้งแล้ว" } else { "ยังไม่ตั้ง" }, if link { "green" } else { "red" }),
        paint("   Webhook: ", "dim"), paint(if wh { "เปิด" } else { "ปิด" }, if wh { "green" } else { "red" }));
    // translate the static labels
    print_lines(&[tr(&line).replace("โหมด: ", &tr("โหมด: "))]);
    print_lines(&[paint(&format!("{}{}", tr("โฟลเดอร์: "), base_str()), "dim")]);
    if let Some(r) = UPDATE_REMOTE.lock().unwrap().clone() {
        print_lines(&[paint(&tr(&format!("🆕 มีเวอร์ชันใหม่ v{} (ตอนนี้ v{}) → เลือกเมนู 15 เพื่ออัปเดต", r, VERSION)), "bold yellow")]);
    }
    print_lines(&[String::new()]);
}

// ---------------------------------------------------------------- start
pub fn menu_start(cfg: &Cfg, hook: &Arc<Hook>) -> R<()> {
    let parsed = parse_link(&cfg.s("game_link")).unwrap_or((String::new(), String::new()));
    let pkgs = selected_packages(cfg);
    if pkgs.is_empty() { say("ไม่พบแพ็กเกจ Roblox ไปที่เมนู 6 เพื่อสแกนก่อน", "red"); return pause(); }
    let nolink: Vec<&String> = pkgs.iter().filter(|p| parse_link(&link_for(cfg, p)).is_none()).collect();
    if !nolink.is_empty() {
        let extra = if nolink.len() == pkgs.len() { String::new() } else { format!(" | แอปที่ยังไม่มีลิงก์: {}", nolink.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")) };
        say(&format!("ยังไม่ได้ตั้งลิงก์เกม (หรือลิงก์ไม่ถูกต้อง) ไปที่เมนู 5 ก่อน{}", extra), "red");
        return pause();
    }
    if cfg.b("auto.cookie_pull_on_start") && is_root() {
        let have: Vec<String> = cookie_pairs(cfg).0.into_iter().map(|p| p.0).collect();
        let need: Vec<String> = pkgs.iter().filter(|p| !have.contains(p)).cloned().collect();
        if !need.is_empty() {
            say(&format!("กำลังดึงคุกกี้จากแอป {} อินสแตนซ์ที่ยังไม่มีคุกกี้...", need.len()), "dim");
            let mut got = vec![];
            for (pkg, ck, name, msg) in pull_validated(&need) {
                let ok = ck.is_some();
                if let Some(c) = ck { got.push((pkg.clone(), c)); }
                say(&format!("{}: {}", pkg, if ok { format!("ได้คุกกี้ของ {}", hide_name(&name.unwrap_or_default())) } else { msg }), if ok { "green" } else { "yellow" });
            }
            if !got.is_empty() { store_cookies(cfg, &got); }
        }
    }
    if cfg.b("auto.cookie_login_on_start") {
        if is_root() {
            let pairs: Vec<(String, String)> = cookie_pairs(cfg).0.into_iter().filter(|(p, _)| pkgs.contains(p)).collect();
            for (pkg, ok, msg) in cookie_login(&pairs) { say(&format!("{}: {}", pkg, msg), if ok { "green" } else { "red" }); }
        } else { say("ข้ามการล็อกอินด้วยคุกกี้: ต้องใช้รูท", "yellow"); }
    }
    if cfg.b("autoexec.auto_create") { report_autoexec(cfg, &install_autoexec(cfg), true); }
    let cmap: std::collections::HashMap<String, String> = cookie_pairs(cfg).0.into_iter().collect();
    let det = cfg.detected();
    let insts: Vec<Arc<Inst>> = pkgs.iter().map(|p| Inst::new(det.iter().position(|x| x == p).unwrap() + 1, p, cmap.get(p).cloned())).collect();
    let (mut hb, mut hbs): (Option<Arc<Heartbeats>>, Option<HbServer>) = (None, None);
    if cfg.b("heartbeat.enabled") {
        let h = Arc::new(Heartbeats::new());
        let s = HbServer::new(h.clone(), cfg.i("heartbeat.port"), prefixes(cfg));
        h.single.store(insts.len() == 1, Ordering::Relaxed);
        match s.start() {
            Ok(_) => {
                say(&format!("รับ heartbeat ที่ 127.0.0.1:{} (ทดสอบ: curl http://127.0.0.1:{}/ping)", s.port, s.port), "green");
                hb = Some(h);
                hbs = Some(s);
            }
            Err(e) => say(&format!("เปิดพอร์ต heartbeat ไม่ได้ ({}) ข้ามการใช้ heartbeat", e), "red"),
        }
    }
    if cfg.b("auto.wake_lock") { wake_lock(true); }
    apply_perf(cfg);
    let refresh = if cfg.b("performance.low_cpu") { cfg.i("performance.ui_refresh_sec").max(1) as f64 } else { 0.5 };
    let chook = ConsoleHook::new(cfg.clone());
    chook.start();
    let eng = Engine::new(cfg.clone(), hook.clone(), parsed.0, insts, hb, chook.clone());
    eng.start();
    let (e1, e2) = (eng.clone(), eng.clone());
    let _ = run_live(&mut |buf| e1.render(buf), &mut |ln| e2.console(ln), refresh, false);
    say("\nกำลังหยุด...", "yellow");
    eng.shutdown();
    chook.close();
    if let Some(s) = hbs { s.stop(); }
    say("หยุดการทำงานแล้ว", "green");
    pause()
}

// ---------------------------------------------------------------- status
fn status_view(cfg: &Config, pairs: &[(String, String)], n_ck: usize) -> Vec<String> {
    let det = cfg.detected();
    let cmap: std::collections::HashMap<&String, &String> = pairs.iter().map(|(a, b)| (a, b)).collect();
    let fg = if is_root() { foreground_text() } else { String::new() };
    let mut t = Table::new("อินสแตนซ์ที่ตรวจพบ", Kind::Rounded).expand().cols(&["#", "แพ็กเกจ", "เลือกรัน", "คุกกี้", "ทำงานอยู่", "อยู่หน้าจอ"]);
    let sel = selected_packages(cfg);
    for (i, pkg) in det.iter().enumerate() {
        let alive = proc_alive(pkg);
        let run = if alive { cs("ใช่", "green") } else if is_root() { cs("ไม่", "red") } else { cs("ไม่ทราบ", "magenta") };
        let front = if !is_root() { cs("-", "") } else if fg.contains(&format!("{}/", pkg)) { cs("ใช่", "green") } else { cs("ไม่", "dim") };
        t.row(cells![(i + 1).to_string(), pkg.clone(), onoff(sel.contains(pkg)), if cmap.contains_key(pkg) { "มี" } else { "-" }, run, front]);
    }
    let (mem, load) = (mem_available_mb(), sys_load());
    let foot = format!("โหมด: {} | ตรวจทุก {}s | หน่วงเปิด {}s | คุกกี้ในไฟล์: {} บรรทัด | RAM ว่าง {} MB | โหลด {}{}",
        if is_root() { "ROOT" } else { "ไม่รูท" }, cfg.s("check_interval"), cfg.s("launch_delay"), n_ck,
        mem.map_or("?".to_string(), |m| m.to_string()), load.map_or("?".to_string(), |l| format!("{:.1}", l)),
        if is_root() { "" } else { " | โหมดไม่รูทตรวจโปรเซส/หน้าจอไม่ได้" });
    let mut out = t.render();
    out.push(paint(&scrub(&tr(&foot)), "dim"));
    out.push(paint(&tr("แผงสดรีเฟรชอัตโนมัติ — กด Enter หรือ Ctrl+C เพื่อกลับเมนู"), "yellow"));
    out
}
pub fn menu_status(cfg: &Cfg) -> R<()> {
    if cfg.detected().is_empty() { say("ยังไม่พบแพ็กเกจ ลองเมนู 6 (สแกนแพ็กเกจ)", "red"); return pause(); }
    let (pairs, n) = cookie_pairs(cfg);
    let refresh = if cfg.b("performance.low_cpu") { cfg.i("performance.ui_refresh_sec").max(1) as f64 } else { 1.0 };
    let c = cfg.clone();
    let _ = run_live(&mut |_| status_view(&c, &pairs, n), &mut |_| true, refresh, true);
    Ok(())
}

// ---------------------------------------------------------------- multi map / settings / scan
fn trunc_dots(s: &str, n: usize) -> String { if s.chars().count() > n { format!("{}…", trunc(s, n)) } else { s.to_string() } }
fn gl_get(cfg: &Config, pkg: &str) -> String { cfg.get("game_links").get(pkg).and_then(|v| v.as_str().map(|s| s.to_string())).unwrap_or_default() }
pub fn menu_multi_map(cfg: &Cfg) -> R<()> {
    loop {
        banner(cfg);
        let det = cfg.detected();
        let mut t = rows_table("ตั้งแมพแยกตามแอป (Multi Map)", &["#", "แพ็กเกจ", "ลิงก์ที่ใช้เปิดจริง", "Place ID"]);
        for (i, pkg) in det.iter().enumerate() {
            let own = if parse_link(&gl_get(cfg, pkg)).is_some() { gl_get(cfg, pkg) } else { String::new() };
            let link = link_for(cfg, pkg);
            let parsed = parse_link(&link);
            let shown = { let s = trunc_dots(&link, 50); if s.is_empty() { "(ยังไม่ตั้ง)".to_string() } else { s } };
            let cell = if !own.is_empty() { cs(&shown, "green") } else { cs(&format!("{}{}", shown, if link.is_empty() { "" } else { " [หลัก]" }), "dim") };
            let pid = parsed.map(|p| p.1).filter(|x| !x.is_empty()).unwrap_or_else(|| "-".into());
            t.row(cells![(i + 1).to_string(), pkg.clone(), cell, pid]);
        }
        t.print();
        say("เลขแอป (เช่น 1,3) = ตั้งแมพให้แอปนั้น | a = ทุกแอป | c = ล้างแมพเฉพาะแอปทั้งหมด (กลับไปใช้ลิงก์หลัก)", "dim");
        let c = ask("เลือก (0=กลับ)")?.to_lowercase().replace(' ', "");
        if c == "0" || c.is_empty() { return Ok(()); }
        if c == "c" { cfg.set("game_links", json!({})); cfg.save(); continue; }
        let targets: Vec<String> = if c == "a" { det.clone() } else {
            let mut seen = vec![];
            for x in c.split(',') { if let Some(n) = in_range(x, 1, det.len() as i64) { if !seen.contains(&n) { seen.push(n); } } }
            seen.iter().map(|n| det[*n as usize - 1].clone()).collect()
        };
        if targets.is_empty() { say("เลือกไม่ถูกต้อง", "red"); pause()?; continue; }
        let v = ask(&format!("วางลิงก์เกม / Place ID สำหรับ {} แอป (- = ล้างแมพเฉพาะแอป, Enter=ยกเลิก):", targets.len()))?;
        if v == "-" {
            cfg.with(|d| { if let Some(o) = d["game_links"].as_object_mut() { for p in &targets { o.remove(p); } } });
        } else if !v.is_empty() && parse_link(&v).is_none() {
            say("รูปแบบลิงก์ไม่ถูกต้อง", "red"); pause()?; continue;
        } else if !v.is_empty() {
            cfg.with(|d| { if !d["game_links"].is_object() { d["game_links"] = json!({}); } for p in &targets { d["game_links"][p.as_str()] = json!(v); } });
        }
        cfg.save();
    }
}
pub fn menu_settings(cfg: &Cfg) -> R<()> {
    loop {
        banner(cfg);
        let p = parse_link(&cfg.s("game_link"));
        let mut t = rows_table("ตั้งค่า", &["#", "รายการ", "ค่าปัจจุบัน"]);
        let link = cfg.s("game_link");
        t.row(cells!["1", "ลิงก์เกม / Place ID", { let s = trunc_dots(&link, 60); if s.is_empty() { "(ยังไม่ตั้ง)".to_string() } else { s } }]);
        t.row(cells!["2", "ช่วงเวลาตรวจสอบ (วินาที)", cfg.s("check_interval")]);
        t.row(cells!["3", "หน่วงเวลาเปิดแต่ละอินสแตนซ์ (วินาที)", cfg.s("launch_delay")]);
        t.row(cells!["4", "ซ่อนชื่อบัญชี (streamer mode: โชว์ 4 ตัวแรก ที่เหลือเป็น #)", onoff(cfg.b("ui.streamer_mode"))]);
        let ngl = cfg.get("game_links").as_object().map_or(0, |o| o.values().filter(|v| v.as_str().map_or(false, |s| parse_link(s).is_some())).count());
        t.row(cells!["5", "ตั้งแมพแยกตามแอป (Multi Map)", if ngl > 0 { format!("{} แอป", ngl) } else { "ไม่ได้ใช้".to_string() }]);
        t.print();
        if let Some(p) = p { say(&format!("ลิงก์ที่ใช้เปิดจริง: {}", p.0), "dim"); }
        let c = ask("เลือกหมายเลข (0=กลับ)")?;
        match c.as_str() {
            "0" => return Ok(()),
            "1" => {
                let v = ask("วางลิงก์เกม (roblox.com/games/..., ลิงก์ private server, ลิงก์แชร์ หรือ Place ID):")?;
                if !v.is_empty() && parse_link(&v).is_none() { say("รูปแบบลิงก์ไม่ถูกต้อง", "red"); pause()?; }
                else if !v.is_empty() { cfg.set("game_link", json!(v)); cfg.save(); }
            }
            "5" => menu_multi_map(cfg)?,
            "4" => { let n = !cfg.b("ui.streamer_mode"); cfg.set("ui.streamer_mode", json!(n)); STREAMER.store(n, Ordering::Relaxed); cfg.save(); }
            "2" | "3" => {
                let (key, lo) = if c == "2" { ("check_interval", 10) } else { ("launch_delay", 0) };
                let v = ask(&format!("ค่าใหม่ (วินาที, ต่ำสุด {}):", lo))?;
                if is_digits(&v) && v.parse::<i64>().unwrap_or(-1) >= lo { cfg.set(key, json!(v.parse::<i64>().unwrap())); cfg.save(); }
                else if !v.is_empty() { say(&format!("ต้องเป็นตัวเลข >= {}", lo), "red"); pause()?; }
            }
            _ => {}
        }
    }
}
pub fn menu_scan(cfg: &Cfg) -> R<()> {
    say(&format!("กำลังสแกนแพ็กเกจ {} ...", prefixes(cfg).iter().map(|p| format!("{}*", p)).collect::<Vec<_>>().join(", ")), "cyan");
    let mut found = refresh_packages(cfg);
    if found.is_empty() {
        say("ไม่พบแพ็กเกจ (ถ้าอินสแตนซ์ใช้ชื่ออื่น พิมพ์ชื่อแพ็กเกจเองได้ คั่นด้วยคอมมา)", "red");
        let v = ask("แพ็กเกจ (Enter=ข้าม):")?;
        let r = rx(r"^[\w.]+$");
        let names: Vec<String> = v.split(',').map(|x| x.trim().to_string()).filter(|x| r.is_match(x)).collect();
        if !names.is_empty() { cfg.set("detected", json!(names)); cfg.save(); found = names; } else { return pause(); }
    }
    let mut t = rows_table("แพ็กเกจที่พบ", &["#", "แพ็กเกจ", "เลือกรัน"]);
    let sel = selected_packages(cfg);
    for (i, p) in found.iter().enumerate() { t.row(cells![(i + 1).to_string(), p.clone(), onoff(sel.contains(p))]); }
    t.print();
    let v = ask("เลือกที่จะรัน เช่น 1,3 | all=ทั้งหมด | Enter=คงเดิม:")?.to_lowercase();
    if v == "all" { cfg.set("packages", json!([])); }
    else if !v.is_empty() {
        let mut idx: Vec<usize> = rx(r"\d+").find_iter(&v).filter_map(|m| m.as_str().parse::<usize>().ok()).filter(|n| *n > 0 && *n <= found.len()).collect();
        idx.sort(); idx.dedup();
        if !idx.is_empty() { cfg.set("packages", json!(idx.iter().map(|i| found[i - 1].clone()).collect::<Vec<_>>())); }
    }
    cfg.save();
    say("บันทึกแล้ว", "green");
    pause()
}

// ---------------------------------------------------------------- cookies
pub fn menu_cookie(cfg: &Cfg) -> R<()> {
    if ensure_cookie_file() { say(&format!("สร้างไฟล์ตัวอย่างแล้ว: {}", paths().cookie.display()), "green"); }
    let (pairs, n_ck) = cookie_pairs(cfg);
    if n_ck == 0 {
        say(&format!("ยังไม่มีคุกกี้ใน cookie.txt  (1 บรรทัด / 1 บัญชี เรียงตามอินสแตนซ์)\nไฟล์: {}", paths().cookie.display()), "yellow");
        return pause();
    }
    let det = cfg.detected();
    if n_ck > det.len() { say(&format!("คุกกี้มากกว่าอินสแตนซ์ ({} > {}) ส่วนเกินจะถูกข้าม", n_ck, det.len()), "yellow"); }
    let mut t = rows_table("คุกกี้ที่จับคู่กับอินสแตนซ์ (ตามลำดับ)", &["บรรทัด", "แพ็กเกจ", "คุกกี้", "ผลตรวจ"]);
    let mut valid = vec![];
    for (i, (pkg, ck)) in pairs.iter().enumerate() {
        let (uid, name, err) = who_am_i(&mut make_session(ck));
        if uid.is_some() { valid.push((pkg.clone(), ck.clone())); }
        let res = if uid.is_some() { cs(&format!("ใช้ได้: {}", hide_name(&name)), "green") } else { cs(&format!("ใช้ไม่ได้: {}", err.unwrap_or_default()), "red") };
        t.row(cells![(i + 1).to_string(), pkg.clone(), mask(ck), res]);
    }
    t.print();
    if !is_root() { say("โหมดไม่รูท: ตรวจคุกกี้ได้อย่างเดียว การใส่คุกกี้ลงแอปต้องใช้รูท", "yellow"); return pause(); }
    if !valid.is_empty() && confirm(&format!("ใส่คุกกี้ที่ใช้ได้ {} ตัวลงแอป (แอปจะถูก force-stop)?", valid.len()))? {
        for (pkg, ok, msg) in cookie_login(&valid) { say(&format!("{}: {}", pkg, msg), if ok { "green" } else { "red" }); }
    }
    pause()
}
pub fn menu_cookie_pull(cfg: &Cfg) -> R<()> {
    if !is_root() { say("การดึงคุกกี้จากแอปต้องใช้สิทธิ์รูท", "yellow"); return pause(); }
    let det = cfg.detected();
    if det.is_empty() { say("ยังไม่พบแพ็กเกจ ลองเมนู 6 (สแกนแพ็กเกจ)", "red"); return pause(); }
    say(&format!("กำลังอ่านคุกกี้จากแอป {} อินสแตนซ์ แล้วตรวจกับ Roblox API...", det.len()), "dim");
    let results = pull_validated(&det);
    let mut t = rows_table("คุกกี้ที่ดึงจากแอป Roblox", &["#", "แพ็กเกจ", "บัญชี", "ผล"]);
    let mut found = vec![];
    for (i, (pkg, ck, name, msg)) in results.iter().enumerate() {
        if let Some(c) = ck { found.push((pkg.clone(), c.clone())); }
        let res = match ck { Some(c) => cs(&format!("ดึงได้ ใช้ได้: {}", mask(c)), "green"), None => cs(msg, "red") };
        t.row(cells![(i + 1).to_string(), pkg.clone(), name.as_ref().map(|n| hide_name(n)).unwrap_or_else(|| "-".into()), res]);
    }
    t.print();
    if !found.is_empty() && confirm(&format!("บันทึก {} ตัวลง cookie.txt (แทนที่บรรทัดของอินสแตนซ์นั้น)?", found.len()))? {
        let n = store_cookies(cfg, &found);
        say(&format!("บันทึกแล้ว {} บรรทัด → {}", n, paths().cookie.display()), "green");
        say("ตอนรีจอยจะใช้คุกกี้เหล่านี้เช็คสถานะในเกมผ่าน API (เปิด \"ตรวจสถานะในเกมผ่าน Roblox API\" ที่เมนู 7)", "dim");
    }
    pause()
}
pub fn menu_logout(cfg: &Cfg) -> R<()> {
    if !is_root() { say("ล็อกเอาต์ต้องใช้สิทธิ์รูท", "red"); return pause(); }
    let det = cfg.detected();
    if det.is_empty() { say("ไม่พบแพ็กเกจ Roblox ไปที่เมนู 6 เพื่อสแกนก่อน", "red"); return pause(); }
    for (i, p) in det.iter().enumerate() { say(&format!("  {}) {}", i + 1, p), ""); }
    let v = ask("เลือกแพ็กเกจที่จะล็อกเอาต์ เช่น 1,3 | all=ทั้งหมด | 0=ยกเลิก:")?.to_lowercase();
    if v.is_empty() || v == "0" { return Ok(()); }
    let mut idx: Vec<usize> = if v == "all" { (1..=det.len()).collect() } else { rx(r"\d+").find_iter(&v).filter_map(|m| m.as_str().parse().ok()).filter(|n: &usize| *n > 0 && *n <= det.len()).collect() };
    idx.sort(); idx.dedup();
    if idx.is_empty() { return pause(); }
    if !confirm(&format!("ล็อกเอาต์ {} แพ็กเกจ (แอปจะถูก force-stop และคุกกี้ในแอปถูกลบ)?", idx.len()))? { return Ok(()); }
    for i in idx {
        let p = &det[i - 1];
        let (ok, msg) = logout_package(p);
        say(&format!("{}: {}", p, msg), if ok { "green" } else { "red" });
    }
    say("ไฟล์ cookie.txt ไม่ถูกแก้ไข (ใส่คุกกี้กลับได้จากเมนูนี้ข้อ 1)", "dim");
    pause()
}
pub fn menu_cookie_hub(cfg: &Cfg) -> R<()> {
    loop {
        banner(cfg);
        let mut t = rows_table("คุกกี้", &["#", "รายการ"]);
        t.row(cells!["1", "ตรวจ / ใส่คุกกี้จาก cookie.txt ลงแอป (ล็อกอินด้วยคุกกี้)"]);
        t.row(cells!["2", "ดึงคุกกี้จากแอป Roblox มาเก็บใน cookie.txt (ไว้เช็คสถานะผ่าน API) — รูท"]);
        t.row(cells!["3", "ล็อกเอาต์แพ็กเกจ (ลบคุกกี้ในแอป + appStorage) — รูท"]);
        t.print();
        match ask("เลือกหมายเลข (0=กลับ)")?.as_str() {
            "0" => return Ok(()),
            "1" => menu_cookie(cfg)?, "2" => menu_cookie_pull(cfg)?, "3" => menu_logout(cfg)?, _ => {}
        }
    }
}

// ---------------------------------------------------------------- auto settings
const AUTO_ITEMS: [(&str, &str, bool); 12] = [
    ("start_on_launch", "เริ่มรีจอยทันทีเมื่อเปิดเครื่องมือ", false), ("wake_lock", "เปิด Wake-lock ขณะรัน", false),
    ("force_stop", "Force-stop ก่อนเปิดเกมใหม่", true), ("foreground_check", "ตรวจว่าแอปอยู่หน้าจอ", true),
    ("screenshot_on_crash", "แคปหน้าจอเมื่อหลุด/ค้าง", true), ("cookie_login_on_start", "ล็อกอินด้วยคุกกี้อัตโนมัติก่อนเริ่ม", true),
    ("presence_check", "ตรวจสถานะในเกมผ่าน Roblox API (ต้องมีคุกกี้)", false),
    ("cookie_pull_on_start", "ดึงคุกกี้จากแอปมาเก็บอัตโนมัติก่อนเริ่ม (เฉพาะอินสแตนซ์ที่ยังไม่มีคุกกี้)", true),
    ("kill_all_on_drop", "ถ้าหลุด 1 อินสแตนซ์ ให้รีจอยทุกอินสแตนซ์ด้วย", false),
    ("ban_check", "ตรวจแบน/คำเตือนของบัญชีผ่าน Roblox API (แจ้งเตือน + หยุดตัวนั้น)", false),
    ("captcha_pause", "หยุดรีจอยเมื่อ Roblox ขอ Captcha/FaceID (แจ้งให้ทำเอง)", false),
    ("account_switch", "สลับไปใช้บัญชีสำรองจาก cookie.txt เมื่อคุกกี้ตาย/ถูกแบน", true),
];
pub fn menu_auto(cfg: &Cfg) -> R<()> {
    loop {
        banner(cfg);
        let mut t = rows_table("ตั้งค่าอัตโนมัติ", &["#", "รายการ", "ค่า", "หมายเหตุ"]);
        for (i, (k, label, ro)) in AUTO_ITEMS.iter().enumerate() {
            t.row(cells![(i + 1).to_string(), *label, onoff(cfg.b(&format!("auto.{}", k))), if *ro { "เฉพาะรูท" } else { "" }]);
        }
        let n = AUTO_ITEMS.len();
        t.row(cells![(n + 1).to_string(), "รีจอยตามเวลา (นาที, 0=ปิด)", cfg.s("auto.timed_rejoin_min"), ""]);
        t.row(cells![(n + 2).to_string(), "เวลารอเข้าเกมหลังเปิดแอป (วินาที)", cfg.s("join_grace"), ""]);
        t.row(cells![(n + 3).to_string(), "Heartbeat (สคริปต์ในเกม) ...", onoff(cfg.b("heartbeat.enabled")), "เมนูย่อย"]);
        t.row(cells![(n + 4).to_string(), "ประสิทธิภาพ: ล้างแรม / ลดการใช้ CPU ...", "", "เมนูย่อย"]);
        t.print();
        let c = ask("เลือกหมายเลขเพื่อสลับ/แก้ไข (0=กลับ)")?;
        if c == "0" { return Ok(()); }
        if let Some(i) = in_range(&c, 1, n as i64) {
            let key = format!("auto.{}", AUTO_ITEMS[i as usize - 1].0);
            cfg.set(&key, json!(!cfg.b(&key)));
            cfg.save();
        } else if c == (n + 3).to_string() { menu_heartbeat(cfg)?; }
        else if c == (n + 4).to_string() { menu_perf(cfg)?; }
        else if c == (n + 1).to_string() || c == (n + 2).to_string() {
            let v = ask("ค่าใหม่ (ตัวเลข):")?;
            if is_digits(&v) {
                let x: i64 = v.parse().unwrap_or(0);
                if c == (n + 1).to_string() { cfg.set("auto.timed_rejoin_min", json!(x)); } else { cfg.set("join_grace", json!(x.max(30))); }
                cfg.save();
            }
        }
    }
}

// ---------------------------------------------------------------- FPS cap
fn fps_cap_summary(cfg: &Config) -> String {
    let (d, caps) = fps_caps(cfg);
    if d == 0 && caps.is_empty() { return "ไม่ตั้ง".into(); }
    format!("{} บัญชี, ค่าเริ่มต้น {}", caps.len(), if d > 0 { d.to_string() } else { "ไม่แตะ".to_string() })
}
/// -> (ok, value); Enter = clear (None)
fn read_cap(prompt: &str, allow_zero: bool) -> R<(bool, Option<i64>)> {
    let v = ask(prompt)?;
    if v.is_empty() { return Ok((true, None)); }
    if is_digits(&v) { let n: i64 = v.parse().unwrap_or(-1); if (FPS_CAP_MIN..=FPS_CAP_MAX).contains(&n) || (allow_zero && n == 0) { return Ok((true, Some(n))); } }
    say(&format!("ค่าต้องอยู่ระหว่าง {}-{}", FPS_CAP_MIN, FPS_CAP_MAX), "red");
    pause()?;
    Ok((false, None))
}
fn fps_accounts(cfg: &Config) -> Vec<Acct> {
    let det = cfg.detected();
    let txt: std::collections::HashMap<String, String> = cookie_pairs(cfg).0.into_iter().collect();
    let mut pulled: std::collections::HashMap<String, String> = Default::default();
    if is_root() {
        for (pkg, ck, _, msg) in pull_validated(&det) {
            match ck { Some(c) => { pulled.insert(pkg, c); } None => say(&format!("{}: ดึงคุกกี้จากแอปไม่ได้ ({})", pkg, msg), "yellow") }
        }
    } else { say("ไม่รูท: ดึงคุกกี้จากแอปไม่ได้ ใช้เฉพาะคุกกี้ใน cookie.txt", "yellow"); }
    let mut out = vec![];
    for pkg in det {
        let Some(ck) = pulled.get(&pkg).or(txt.get(&pkg)).cloned() else { continue };
        let mut s = make_session(&ck);
        let (uid, name, err) = who_am_i(&mut s);
        match uid { Some(u) => out.push(Acct { pkg, sess: s, uid: u, name }), None => say(&format!("{}: คุกกี้ใช้ไม่ได้ ({})", pkg, err.unwrap_or_default()), "red") }
    }
    out
}
pub fn menu_fps_cap(cfg: &Cfg) -> R<()> {
    cfg.with(|d| {
        if !d["heartbeat"]["fps_cap"].is_object() { d["heartbeat"]["fps_cap"] = json!({}); }
        if d["heartbeat"]["fps_cap"].get("default").is_none() { d["heartbeat"]["fps_cap"]["default"] = json!(0); }
        if !d["heartbeat"]["fps_cap"]["accounts"].is_object() { d["heartbeat"]["fps_cap"]["accounts"] = json!({}); }
    });
    if !is_root() && cookie_pairs(cfg).0.is_empty() { say("ยังไม่มีคุกกี้ใน cookie.txt (เมนู 8) และไม่รูทจึงดึงจากแอปไม่ได้", "red"); return pause(); }
    say("กำลังดึงคุกกี้จากทุกแอป แล้วอ่าน Roblox ID...", "dim");
    let accts = fps_accounts(cfg);
    if accts.is_empty() { say("ไม่พบบัญชีที่ใช้ได้", "red"); return pause(); }
    let apply = |cfg: &Cfg| -> R<()> {
        cfg.save();
        if cfg.b("autoexec.auto_create") { report_autoexec(cfg, &install_autoexec(cfg), false); }
        say("สคริปต์ใหม่จะมีผลตอนเข้าเกมครั้งถัดไป (รีจอยหรือเปิดเกมใหม่) ต้องมี setfpscap ในเอ็กซิคิวเตอร์", "dim");
        pause()
    };
    let set_cap = |cfg: &Cfg, uid: i64, name: &str, cap: Option<i64>| {
        cfg.with(|d| {
            let acc = d["heartbeat"]["fps_cap"]["accounts"].as_object_mut().unwrap();
            match cap { Some(c) if c > 0 => { acc.insert(uid.to_string(), json!({"name": name, "cap": c})); } _ => { acc.remove(&uid.to_string()); } }
        });
    };
    loop {
        banner(cfg);
        let mut t = rows_table("FPS cap ต่อบัญชี (จับคู่ด้วย Roblox ID)", &["#", "แพ็กเกจ", "บัญชี", "Roblox ID", "FPS cap"]);
        for (n, a) in accts.iter().enumerate() {
            let rec = cfg.get("heartbeat.fps_cap.accounts").get(a.uid.to_string()).cloned().unwrap_or(Value::Null);
            let cap = if rec.is_object() { rec["cap"].as_i64() } else { rec.as_i64() };
            t.row(cells![(n + 1).to_string(), a.pkg.clone(), hide_name(&a.name), hide_id(&a.uid.to_string()), match cap { Some(c) if c > 0 => c.to_string(), _ => "ไม่ตั้ง".to_string() }]);
        }
        t.print();
        let n = accts.len();
        let dflt = cfg.i("heartbeat.fps_cap.default");
        let mut a = Table::new("", Kind::Simple).cols(&["#", "รายการ", "ค่า"]);
        a.row(cells![(n + 1).to_string(), "ตั้งเท่ากันทุกบัญชีในตาราง", ""]);
        a.row(cells![(n + 2).to_string(), "ค่าเริ่มต้นของบัญชีที่ไม่อยู่ในตาราง (0=ไม่แตะ)", if dflt > 0 { dflt.to_string() } else { "ไม่แตะ".to_string() }]);
        a.row(cells![(n + 3).to_string(), "ล้างค่าทั้งหมด", ""]);
        a.print();
        let c = ask("เลือกหมายเลข (0=กลับ)")?;
        if c == "0" { return Ok(()); }
        if let Some(i) = in_range(&c, 1, n as i64) {
            let ac = &accts[i as usize - 1];
            let (ok, cap) = read_cap(&format!("FPS cap ของ {} ({}-{}, Enter=ล้าง):", hide_name(&ac.name), FPS_CAP_MIN, FPS_CAP_MAX), false)?;
            if !ok { continue; }
            set_cap(cfg, ac.uid, &ac.name, cap);
            apply(cfg)?;
        } else if c == (n + 1).to_string() {
            let (ok, cap) = read_cap(&format!("FPS cap สำหรับทุกบัญชี ({}-{}, Enter=ล้าง):", FPS_CAP_MIN, FPS_CAP_MAX), false)?;
            if !ok { continue; }
            for ac in &accts { set_cap(cfg, ac.uid, &ac.name, cap); }
            apply(cfg)?;
        } else if c == (n + 2).to_string() {
            let (ok, cap) = read_cap(&format!("ค่าเริ่มต้น ({}-{}, 0 หรือ Enter=ไม่แตะ):", FPS_CAP_MIN, FPS_CAP_MAX), true)?;
            if !ok { continue; }
            cfg.set("heartbeat.fps_cap.default", json!(cap.unwrap_or(0)));
            apply(cfg)?;
        } else if c == (n + 3).to_string() && confirm("ล้าง FPS cap ทั้งหมด?")? {
            cfg.set("heartbeat.fps_cap.accounts", json!({}));
            cfg.set("heartbeat.fps_cap.default", json!(0));
            apply(cfg)?;
        }
    }
}

// ---------------------------------------------------------------- heartbeat menu
pub fn menu_heartbeat(cfg: &Cfg) -> R<()> {
    loop {
        banner(cfg);
        let mut t = rows_table("Heartbeat (สคริปต์ในเกม ส่งสัญญาณมาที่เครื่องมือ)", &["#", "รายการ", "ค่า"]);
        let vol = cfg.i("heartbeat.volume");
        let gfx = cfg.i("heartbeat.graphics");
        t.row(cells!["1", "เปิดใช้ heartbeat (เปิดเมื่อติดตั้งสคริปต์ในทุกโคลนแล้ว)", onoff(cfg.b("heartbeat.enabled"))]);
        t.row(cells!["2", "พอร์ตรับสัญญาณ (127.0.0.1)", cfg.s("heartbeat.port")]);
        t.row(cells!["3", "สคริปต์ส่งทุก (วินาที)", cfg.s("heartbeat.interval")]);
        t.row(cells!["4", "ถือว่าหยุดส่งเมื่อเงียบเกิน (วินาที)", cfg.s("heartbeat.timeout")]);
        t.row(cells!["5", "สร้างไฟล์สคริปต์ .lua ให้แต่ละอินสแตนซ์ (โฟลเดอร์ heartbeat/)", ""]);
        t.row(cells!["6", "โฟลเดอร์ autoexec ของเอ็กซิคิวเตอร์ (Delta / Arceus X, ใส่ {pkg} = แยกโฟลเดอร์ต่อโคลน)", cfg.list("autoexec.dirs").join(", ")]);
        t.row(cells!["7", "สร้าง/อัปเดต heartbeat.lua ในโฟลเดอร์นั้นอัตโนมัติ", onoff(cfg.b("autoexec.auto_create"))]);
        t.row(cells!["8", "สร้าง/อัปเดต heartbeat.lua ตอนนี้", ""]);
        t.row(cells!["9", "แสดงตัวเลข FPS บนจอเกม (ลากได้ ไม่มีกรอบ ปรับขนาดตามจอ)", onoff(cfg.b("heartbeat.show_fps"))]);
        t.row(cells!["10", "FPS cap ต่อบัญชี (ดึง Roblox ID จากคุกกี้) ...", fps_cap_summary(cfg)]);
        t.row(cells!["11", "นำเข้าสคริปต์ของคุณลง autoexec (วางโค้ด / ไฟล์ / ลิงก์)", ""]);
        t.row(cells!["13", "กราฟิกในเกม ระดับ (1-10, 0=ไม่แตะ)", if gfx != 0 { gfx.to_string() } else { "ไม่แตะ".to_string() }]);
        t.row(cells!["14", "ระดับเสียงในเกม (0-100, - = ไม่แตะ)", if vol >= 0 { vol.to_string() } else { "ไม่แตะ".to_string() }]);
        t.row(cells!["15", "เปิด Reduce Motion ในเกม", onoff(cfg.b("heartbeat.reduce_motion"))]);
        t.row(cells!["12", "เช็ก heartbeat ทีละบัญชี: รอแต่ละบัญชีนานสุด (วินาที) ไม่เจอ = รีจอย", cfg.s("heartbeat.seq_wait")]);
        t.print();
        let c = ask("เลือกหมายเลข (0=กลับ)")?;
        let resync = |cfg: &Cfg, loud: bool| -> R<()> {
            if cfg.b("autoexec.auto_create") {
                report_autoexec(cfg, &install_autoexec(cfg), !loud);
                if loud { say("สคริปต์ใหม่จะโหลดตอนเข้าเกมครั้งถัดไป (รีจอยหรือเปิดเกมใหม่)", "dim"); pause()?; }
            }
            Ok(())
        };
        match c.as_str() {
            "0" => return Ok(()),
            "1" => cfg.set("heartbeat.enabled", json!(!cfg.b("heartbeat.enabled"))),
            "2" | "3" | "4" | "12" => {
                let (key, lo, hi) = match c.as_str() { "2" => ("port", 1024, 65535), "3" => ("interval", 5, 120), "4" => ("timeout", 30, 600), _ => ("seq_wait", 30, 900) };
                let v = ask(&format!("ค่าใหม่ ({}-{}):", lo, hi))?;
                if let Some(n) = in_range(&v, lo, hi) {
                    cfg.set(&format!("heartbeat.{}", key), json!(n));
                    if cfg.b("autoexec.auto_create") { report_autoexec(cfg, &install_autoexec(cfg), true); }
                } else if !v.is_empty() { say(&format!("ค่าต้องอยู่ระหว่าง {}-{}", lo, hi), "red"); pause()?; }
            }
            "5" => {
                for p in write_heartbeat_files(cfg) { say(&format!("สร้างแล้ว: {}", p), "green"); }
                say("คัดลอกไฟล์ของแต่ละโคลนไปไว้ในโฟลเดอร์ autoexec ของเอ็กซิคิวเตอร์ในโคลนนั้น (หรือรันตอนเข้าเกม)", "dim");
                pause()?;
            }
            "6" => {
                let v = ask("พาธโฟลเดอร์ autoexec (Enter=ไม่เปลี่ยน, คั่นหลายโฟลเดอร์ด้วยคอมมา):")?;
                if !v.is_empty() {
                    let dirs: Vec<String> = v.split(',').map(|x| x.trim().to_string()).filter(|x| x.starts_with('/')).collect();
                    if !dirs.is_empty() { cfg.set("autoexec.dirs", json!(dirs)); }
                }
            }
            "7" => cfg.set("autoexec.auto_create", json!(!cfg.b("autoexec.auto_create"))),
            "8" => { report_autoexec(cfg, &install_autoexec(cfg), false); pause()?; }
            "9" => { cfg.set("heartbeat.show_fps", json!(!cfg.b("heartbeat.show_fps"))); resync(cfg, true)?; }
            "10" => menu_fps_cap(cfg)?,
            "11" => crate::menus2::menu_import_script(cfg)?,
            "13" | "14" | "15" => {
                if c == "13" {
                    let v = ask("ระดับกราฟิก (0-10, 0=ไม่แตะ):")?;
                    if let Some(n) = in_range(&v, 0, 10) { cfg.set("heartbeat.graphics", json!(n)); }
                    else if !v.is_empty() { say("ค่าต้องอยู่ระหว่าง 0-10", "red"); pause()?; continue; }
                } else if c == "14" {
                    let v = ask("ระดับเสียง (0-100, - = ไม่แตะ):")?;
                    if v == "-" { cfg.set("heartbeat.volume", json!(-1)); }
                    else if let Some(n) = in_range(&v, 0, 100) { cfg.set("heartbeat.volume", json!(n)); }
                    else if !v.is_empty() { say("ค่าต้องอยู่ระหว่าง 0-100 หรือ -", "red"); pause()?; continue; }
                } else {
                    cfg.set("heartbeat.reduce_motion", json!(!cfg.b("heartbeat.reduce_motion")));
                }
                resync(cfg, true)?;
            }
            _ => {}
        }
        cfg.save();
    }
}

// ---------------------------------------------------------------- performance
pub fn menu_perf(cfg: &Cfg) -> R<()> {
    loop {
        banner(cfg);
        let mut t = rows_table("ประสิทธิภาพ: ล้างแรม / ลดการใช้ CPU", &["#", "รายการ", "ค่า"]);
        t.row(cells!["1", "ล้างแรมอัตโนมัติ (เฉพาะรูท)", onoff(cfg.b("ram.enabled"))]);
        t.row(cells!["2", "ล้างแรมทุก (นาที, 0=ไม่ล้างตามเวลา)", cfg.s("ram.interval_min")]);
        t.row(cells!["3", "ล้างเมื่อแรมว่างต่ำกว่า (MB, 0=ปิด)", cfg.s("ram.min_free_mb")]);
        t.row(cells!["4", "ปิดแอปพื้นหลังที่ cached (am kill รายแอป เฉพาะแอปที่ไม่ได้ป้องกัน ไม่แตะ Termux/โคลน)", onoff(cfg.b("ram.kill_cached"))]);
        t.row(cells!["5", "ปิดแอปอื่นที่ไม่เกี่ยวข้องแบบปลอดภัย (force-stop แอปที่ติดตั้งเอง เว้น Roblox/Termux/Delta และรายชื่อข้อ 6)", onoff(cfg.b("ram.kill_others"))]);
        t.row(cells!["6", "รายชื่อแอปที่ห้ามปิด (ส่วนของชื่อแพ็กเกจ)", cfg.list("ram.protect").join(", ")]);
        t.row(cells!["7", "โหมดประหยัด CPU (ลดความสำคัญโปรเซส, เก็บสถานะเกมไว้ 60 วินาที, รีเฟรชจอช้าลง)", onoff(cfg.b("performance.low_cpu"))]);
        t.row(cells!["8", "รีเฟรชแผงสถานะทุก (วินาที, ใช้เมื่อเปิดโหมดประหยัด CPU)", cfg.s("performance.ui_refresh_sec")]);
        t.row(cells!["9", "ล้างแรมเดี๋ยวนี้", ""]);
        t.print();
        let free = mem_available_mb();
        say(&format!("RAM ว่างตอนนี้: {} MB{}", free.map_or("?".to_string(), |f| f.to_string()), if is_root() { "" } else { "  (โหมดไม่รูทล้างแรมไม่ได้)" }), "dim");
        let c = ask("เลือกหมายเลข (0=กลับ)")?;
        let tog = |k: &str| cfg.set(k, json!(!cfg.b(k)));
        match c.as_str() {
            "0" => return Ok(()),
            "1" => tog("ram.enabled"), "4" => tog("ram.kill_cached"), "5" => tog("ram.kill_others"), "7" => tog("performance.low_cpu"),
            "6" => {
                let v = ask("รายชื่อที่ห้ามปิด คั่นด้วยคอมมา (Enter=คงเดิม):")?;
                if !v.is_empty() { cfg.set("ram.protect", json!(v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect::<Vec<_>>())); }
            }
            "2" | "3" | "8" => {
                let (key, lo, hi) = match c.as_str() { "2" => ("ram.interval_min", 0, 1440), "3" => ("ram.min_free_mb", 0, 8192), _ => ("performance.ui_refresh_sec", 1, 10) };
                let v = ask(&format!("ค่าใหม่ ({}-{}):", lo, hi))?;
                if let Some(n) = in_range(&v, lo, hi) { cfg.set(key, json!(n)); }
                else if !v.is_empty() { say(&format!("ค่าต้องอยู่ระหว่าง {}-{}", lo, hi), "red"); pause()?; }
            }
            "9" => {
                let (ok, b4, af) = drop_ram(cfg.b("ram.kill_cached"), Some(cfg));
                let o = |v: Option<i64>| v.map_or("None".to_string(), |x| x.to_string());
                if ok { say(&format!("ล้างแรมแล้ว: ว่าง {} → {} MB", o(b4), o(af)), "green"); } else { say(&format!("ล้างแรมไม่สำเร็จ: {}", ram_detail()), "red"); }
                if ok {
                    say(&format!("ผลแต่ละขั้น: {}", ram_detail()), "dim");
                    if let (Some(b), Some(a)) = (b4, af) { if a - b < 100 { say("แรมว่างแทบไม่เพิ่ม: drop_caches ล้างได้เฉพาะแคช ไม่ใช่แรมที่แอปใช้อยู่", "yellow"); } }
                } else if is_root() && !(cfg.b("ram.kill_cached") || cfg.b("ram.kill_others")) {
                    say("ลองเปิดข้อ 5 (ปิดแอปอื่นแบบปลอดภัย) เมื่อ drop_caches ถูกล็อก (มักเป็นตู้คลาวด์/คอนเทนเนอร์)", "yellow");
                }
                pause()?;
            }
            _ => {}
        }
        cfg.save();
    }
}

// ---------------------------------------------------------------- webhook
pub fn menu_webhook(cfg: &Cfg, hook: &Arc<Hook>) -> R<()> {
    let names = [("start", "เริ่มทำงาน"), ("crash", "หลุด/ค้าง"), ("rejoin", "รีจอยแล้ว"), ("stop", "หยุดทำงาน"),
        ("status", "รายงานสถานะ+ภาพหน้าจอเป็นรอบ"), ("alert", "แจ้งเตือนผิดปกติ (รีจอยถี่/แรมต่ำ)"), ("ban", "บัญชีถูกจำกัด/แบน"), ("captcha", "ต้องยืนยัน Captcha/FaceID")];
    let n_shot = 3 + names.len();
    let n_per = n_shot + 1;
    let (n_cu, n_ce, n_cf, n_ct, n_test, n_ping, n_dev) = (n_per + 1, n_per + 2, n_per + 3, n_per + 4, n_per + 5, n_per + 6, n_per + 7);
    loop {
        banner(cfg);
        let mut t = rows_table("Discord Webhook", &["#", "รายการ", "ค่า"]);
        let url = scrub(&cfg.s("webhook.url"));
        t.row(cells!["1", "URL Webhook", if url.is_empty() { "(ยังไม่ตั้ง)".to_string() } else { url }]);
        t.row(cells!["2", "เปิดใช้งาน Webhook", onoff(cfg.b("webhook.enabled"))]);
        for (i, (k, label)) in names.iter().enumerate() { t.row(cells![(i + 3).to_string(), format!("แจ้งเตือน: {}", label), onoff(cfg.b(&format!("webhook.events.{}", k)))]); }
        t.row(cells![n_shot.to_string(), format!("แนบภาพหน้าจอ (รูทเท่านั้น, เก็บล่าสุด {} รูป)", MAX_SHOTS), onoff(cfg.b("webhook.send_screenshot"))]);
        t.row(cells![n_per.to_string(), "ส่งรายงานสถานะ+ภาพหน้าจอทุกกี่นาที (0=ปิด)", cfg.s("webhook.periodic_min")]);
        let cu = scrub(&cfg.s("console_webhook.url"));
        t.row(cells![n_cu.to_string(), "Console webhook: URL (ว่าง = ใช้ URL หลัก)", if cu.is_empty() { "(ใช้ URL หลัก)".to_string() } else { cu }]);
        t.row(cells![n_ce.to_string(), "Console webhook: ส่งบันทึกคอนโซลเข้า Discord", onoff(cfg.b("console_webhook.enabled"))]);
        t.row(cells![n_cf.to_string(), "Console webhook: รวมส่งทุก (วินาที, 3-300)", cfg.s("console_webhook.flush_sec")]);
        t.row(cells![n_ct.to_string(), "ทดสอบ Console webhook", ""]);
        t.row(cells![n_test.to_string(), "ส่งข้อความทดสอบ", ""]);
        let pg = cfg.s("webhook.ping");
        t.row(cells![n_ping.to_string(), "Ping ใน webhook (Discord ID หรือ @everyone / @here)", if pg.is_empty() { "(ว่าง)".to_string() } else { pg }]);
        let dn = cfg.s("webhook.device_name");
        t.row(cells![n_dev.to_string(), "ชื่ออุปกรณ์ (แสดงท้าย embed)", if dn.is_empty() { "(ว่าง)".to_string() } else { dn }]);
        t.print();
        let c = ask("เลือกหมายเลข (0=กลับ)")?;
        let cn: usize = c.parse().unwrap_or(usize::MAX);
        if c == "0" { return Ok(()); }
        if c == "1" {
            let v = ask("วาง URL Webhook (Enter=ลบ):")?;
            if v.is_empty() { cfg.set("webhook.url", json!("")); cfg.set("webhook.enabled", json!(false)); }
            else if hook_re().is_match(&v) { cfg.set("webhook.url", json!(v)); }
            else { say("รูปแบบ URL ไม่ถูกต้อง", "red"); pause()?; }
        } else if c == "2" { cfg.set("webhook.enabled", json!(!cfg.b("webhook.enabled"))); }
        else if cn >= 3 && cn < n_shot { let k = format!("webhook.events.{}", names[cn - 3].0); cfg.set(&k, json!(!cfg.b(&k))); }
        else if cn == n_shot { cfg.set("webhook.send_screenshot", json!(!cfg.b("webhook.send_screenshot"))); }
        else if cn == n_per {
            let v = ask("ทุกกี่นาที (0-1440):")?;
            if let Some(n) = in_range(&v, 0, 1440) { cfg.set("webhook.periodic_min", json!(n)); } else if !v.is_empty() { say("ต้องเป็นตัวเลข 0-1440", "red"); pause()?; }
        } else if cn == n_cu {
            let v = ask("วาง URL Console webhook (Enter=ใช้ URL หลัก):")?;
            if v.is_empty() { cfg.set("console_webhook.url", json!("")); }
            else if hook_re().is_match(&v) { cfg.set("console_webhook.url", json!(v)); }
            else { say("รูปแบบ URL ไม่ถูกต้อง", "red"); pause()?; }
        } else if cn == n_ce { cfg.set("console_webhook.enabled", json!(!cfg.b("console_webhook.enabled"))); }
        else if cn == n_cf {
            let v = ask("ค่าใหม่ (3-300):")?;
            if let Some(n) = in_range(&v, 3, 300) { cfg.set("console_webhook.flush_sec", json!(n)); } else if !v.is_empty() { say("ต้องเป็นตัวเลข 3-300", "red"); pause()?; }
        } else if cn == n_ping {
            let v = ask("Discord User ID (ตัวเลข) หรือ @everyone / @here (Enter=ลบ):")?;
            if v.is_empty() { cfg.set("webhook.ping", json!("")); }
            else {
                let v = if is_digits(&v) { format!("<@{}>", v) } else { v };
                if ping_re().is_match(&v) { cfg.set("webhook.ping", json!(v)); } else { say("รูปแบบไม่ถูกต้อง", "red"); pause()?; }
            }
        } else if cn == n_dev {
            let v = ask("ชื่ออุปกรณ์ (Enter=ลบ):")?.replace(['\r', '\n'], " ");
            cfg.set("webhook.device_name", json!(trunc(&v, 40)));
        } else if cn == n_ct {
            let ch = ConsoleHook::new(cfg.clone());
            if ch.url().is_empty() { say("ยังไม่มี URL (ตั้ง URL หลักหรือ Console URL ก่อน)", "red"); }
            else { let ok = ch.post("GARNT TOOL REJOIN: ทดสอบ console webhook ✅"); say(if ok { "ส่งสำเร็จ" } else { "ส่งไม่สำเร็จ ตรวจสอบ URL" }, if ok { "green" } else { "red" }); }
            pause()?;
        } else if cn == n_test {
            let ok = hook.send("test", "✅ ทดสอบ Webhook", "เชื่อมต่อสำเร็จ", vec![("โหมด".into(), if is_root() { "ROOT".into() } else { "ไม่รูท".into() })], None, true);
            say(if ok { "ส่งสำเร็จ" } else { "ส่งไม่สำเร็จ ตรวจสอบ URL" }, if ok { "green" } else { "red" });
            pause()?;
        }
        cfg.save();
    }
}

// ---------------------------------------------------------------- instance list
pub fn menu_list(cfg: &Cfg) -> R<()> {
    let det = cfg.detected();
    if det.is_empty() { say("ยังไม่พบแพ็กเกจ ลองเมนู 6 (สแกนแพ็กเกจ)", "red"); return pause(); }
    let (pairs, n_ck) = cookie_pairs(cfg);
    let sel = selected_packages(cfg);
    let mut who: std::collections::HashMap<String, (String, String)> = Default::default();
    if !pairs.is_empty() {
        say("กำลังดึงชื่อบัญชี / Roblox ID จากคุกกี้...", "dim");
        for (pkg, ck) in &pairs {
            let (uid, name, _) = who_am_i(&mut make_session(ck));
            if let Some(u) = uid { who.insert(pkg.clone(), (name, u.to_string())); }
        }
    }
    banner(cfg);
    let mut t = rows_table(&format!("รายการอินสแตนซ์ ({})", det.len()), &["#", "แพ็กเกจ", "Heartbeat ID", "บัญชี", "Roblox ID", "เลือกรัน", "คุกกี้"]);
    for (i, pkg) in det.iter().enumerate() {
        let (name, uid) = who.get(pkg).cloned().unwrap_or(("-".into(), "-".into()));
        let hid: String = pkg.chars().filter(|c| c.is_alphanumeric() || *c == '_' || *c == '.' || *c == '-').collect();
        let has = pairs.iter().any(|(p, _)| p == pkg);
        t.row(cells![(i + 1).to_string(), pkg.clone(), hid, name, uid, onoff(sel.contains(pkg)), if has { cs("มี", "green") } else { cs("-", "dim") }]);
    }
    t.print();
    let link = cfg.s("game_link");
    say(&format!("เลือกรัน {}/{} | คุกกี้ในไฟล์ {} บรรทัด | ลิงก์เกม: {}", sel.len(), det.len(), n_ck, { let s = trunc_dots(&link, 60); if s.is_empty() { "(ยังไม่ตั้ง)".to_string() } else { s } }), "dim");
    pause()
}
