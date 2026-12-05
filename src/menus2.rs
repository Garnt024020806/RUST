//! Menus part 2: social (block/friend), open/close all, update, bench, backup/log/alert, extras, doctor, language, watchdog.
use crate::cells;
use crate::hb::*;
use crate::hook::*;
use crate::menus::*;
use crate::roblox::*;
use crate::sys::*;
use crate::tr::tr;
use crate::ui::*;
use crate::util::*;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::sync::Arc;

fn rt(title: &str, cols: &[&str]) -> Table { Table::new(title, Kind::Rounded).cols(cols) }

// ---------------------------------------------------------------- social
fn social_accounts(cfg: &Config) -> Vec<Acct> {
    let mut out = vec![];
    for (pkg, ck) in cookie_pairs(cfg).0 {
        let mut s = make_session(&ck);
        let (uid, name, err) = who_am_i(&mut s);
        match uid { Some(u) => out.push(Acct { pkg, sess: s, uid: u, name }), None => say(&format!("{}: คุกกี้ใช้ไม่ได้ ({})", pkg, err.unwrap_or_default()), "red") }
    }
    out
}
fn pick_accounts(n: usize) -> R<Vec<usize>> {
    let v = ask("เลือกบัญชี (เช่น 1,3 หรือ all, Enter=all):")?.trim().to_lowercase();
    if v.is_empty() || v == "all" || v == "a" { return Ok((0..n).collect()); }
    let idx: HashSet<usize> = v.replace(' ', "").split(',').filter(|x| is_digits(x)).filter_map(|x| x.parse().ok()).collect();
    Ok((0..n).filter(|i| idx.contains(&(i + 1))).collect())
}
fn show_social(rows: &[(String, String, bool, String)]) {
    let mut t = rt("", &["แพ็กเกจ", "บัญชี", "ผล"]);
    for (pkg, name, ok, msg) in rows {
        t.row(cells![pkg.clone(), hide_name(name), cs(&format!("{}{}", if *ok { "✓ " } else { "✗ " }, msg), if *ok { "green" } else { "red" })]);
    }
    t.print();
}
fn pick_target(accts: &mut Vec<Acct>) -> R<Option<(i64, String)>> {
    let src = ask("เลือกเป้าหมายจาก: 1=บัญชีในคุกกี้, 2=พิมพ์ชื่อ/ID Roblox (Enter=1):")?;
    if src.is_empty() || src == "1" {
        let v = ask("เลือกเลขบัญชีเป้าหมาย (ตามตารางด้านบน):")?;
        if let Some(n) = in_range(&v, 1, accts.len() as i64) { let a = &accts[n as usize - 1]; return Ok(Some((a.uid, a.name.clone()))); }
        return Ok(None);
    }
    let who = ask("ชื่อผู้ใช้หรือ User ID เป้าหมาย:")?;
    if who.is_empty() { return Ok(None); }
    Ok(resolve_user(&mut accts[0].sess, &who))
}
fn dedup(accts: Vec<Acct>) -> Vec<Acct> {
    let mut seen = HashSet::new();
    accts.into_iter().filter(|a| seen.insert(a.uid)).collect()
}
fn summary(accts: &[Acct], stats: &[[i64; 3]], l1: &str, l2: &str, fails: &[(String, String, String)]) {
    let mut t = rt("", &["แพ็กเกจ", "บัญชี", "ผล"]);
    for (a, s) in accts.iter().zip(stats) {
        t.row(cells![a.pkg.clone(), hide_name(&a.name), cs(&format!("{} {} | {} {} | ล้ม {}", l1, s[0], l2, s[1], s[2]), if s[2] == 0 { "green" } else { "red" })]);
    }
    t.print();
    for (pkg, tn, msg) in fails.iter().take(8) { say(&format!("{} → {}: {}", pkg, hide_name(tn), msg), "red"); }
    if fails.len() > 8 { say(&format!("...และอีก {} รายการ", fails.len() - 8), "red"); }
}
fn gap_of(cfg: &Config) -> f64 { cfg.get("block_gap_sec").as_i64().unwrap_or(20).max(0) as f64 }
/// One pairwise action with 429 retry; returns (ok, msg)
fn paired(accts: &mut [Acct], i: usize, tuid: i64, action: &str, gap: f64, last: &mut [f64]) -> R<(bool, String)> {
    let uid = accts[i].uid;
    let pkg = accts[i].pkg.clone();
    let mut res = (false, String::new());
    for attempt in 0..3 {
        let wait = last[i] + gap - now();
        if wait > 0.0 { sleep_i(wait)?; }
        res = social_call(&mut accts[i].sess, action, tuid, uid);
        last[i] = now();
        if res.0 || !res.1.starts_with("HTTP 429") || attempt == 2 { break; }
        say(&format!("{}: ส่งถี่เกิน (429) รอ 60 วินาทีแล้วลองใหม่", pkg), "yellow");
        sleep_i(60.0)?;
    }
    Ok(res)
}
fn block_each_other(cfg: &Config, accts: Vec<Acct>) -> R<()> {
    let mut accts = dedup(accts);
    let n = accts.len();
    if n < 2 { say("ต้องมีบัญชีที่ใช้ได้อย่างน้อย 2 บัญชี", "red"); return pause(); }
    let gap = gap_of(cfg);
    let est = (((n - 1) as f64 * gap.max(n as f64) / 60.0).round() as i64).max(1);
    if !confirm(&format!("บล็อกกันเอง {} บัญชี ({} การบล็อก) ใช้เวลาประมาณ {} นาที?", n, n * (n - 1), est))? { return Ok(()); }
    say("กำลังอ่านรายการบล็อกของแต่ละบัญชี...", "dim");
    let mut have: Vec<Option<HashSet<i64>>> = vec![];
    for a in accts.iter_mut() { ensure_tracker(&mut a.sess, a.uid, false); have.push(blocked_ids(&mut a.sess)); }
    let mut stats = vec![[0i64; 3]; n];
    let mut fails: Vec<(String, String, String)> = vec![];
    let mut last = vec![0.0f64; n];
    let r: R<()> = (|| {
        for k in 1..n {
            say(&format!("รอบ {}/{}", k, n - 1), "bold");
            for i in 0..n {
                let j = (i + k) % n;
                let (tuid, tname) = (accts[j].uid, accts[j].name.clone());
                if accts[i].uid == tuid { continue; }
                if have[i].as_ref().map_or(false, |h| h.contains(&tuid)) { stats[i][1] += 1; continue; }
                let (ok, msg) = paired(&mut accts, i, tuid, "block", gap, &mut last)?;
                say(&format!("  {} → {}: {}{}", accts[i].pkg, hide_name(&tname), if ok { "✓ " } else { "✗ " }, msg), if ok { "green" } else { "red" });
                if ok { stats[i][0] += 1; } else { stats[i][2] += 1; fails.push((accts[i].pkg.clone(), tname, msg)); }
                sleep_i(1.0)?;
            }
        }
        Ok(())
    })();
    if r.is_err() { say("หยุดแล้ว (Ctrl+C) สรุปเท่าที่ทำไปแล้ว", "yellow"); }
    summary(&accts, &stats, "บล็อกใหม่", "บล็อกอยู่แล้ว", &fails);
    pause()
}
fn unblock_each_other(cfg: &Config, accts: Vec<Acct>) -> R<()> {
    let mut accts = dedup(accts);
    let n = accts.len();
    if n < 2 { say("ต้องมีบัญชีที่ใช้ได้อย่างน้อย 2 บัญชี", "red"); return pause(); }
    let gap = gap_of(cfg);
    say("กำลังอ่านรายการบล็อกของแต่ละบัญชี...", "dim");
    let mut have: Vec<Option<HashSet<i64>>> = vec![];
    for a in accts.iter_mut() { ensure_tracker(&mut a.sess, a.uid, false); have.push(blocked_ids(&mut a.sess)); }
    let todo = |i: usize, j: usize, accts: &[Acct], have: &[Option<HashSet<i64>>]| accts[i].uid != accts[j].uid && have[i].as_ref().map_or(true, |h| h.contains(&accts[j].uid));
    let per: Vec<usize> = (0..n).map(|i| (0..n).filter(|j| todo(i, *j, &accts, &have)).count()).collect();
    let total: usize = per.iter().sum();
    if total == 0 { say("ไม่มีคู่ไหนบล็อกกันอยู่ ไม่ต้องทำอะไร", "green"); return pause(); }
    let est = ((*per.iter().max().unwrap() as f64 * gap / 60.0).round() as i64).max(1);
    if !confirm(&format!("ปลดบล็อกกันเอง {} คู่ (ทิศทาง) ใช้เวลาประมาณ {} นาที?", total, est))? { return Ok(()); }
    let mut stats: Vec<[i64; 3]> = (0..n).map(|i| [0, (n - 1 - per[i]) as i64, 0]).collect();
    let mut fails: Vec<(String, String, String)> = vec![];
    let mut last = vec![0.0f64; n];
    let r: R<()> = (|| {
        for k in 1..n {
            if !(0..n).any(|i| todo(i, (i + k) % n, &accts, &have)) { continue; }
            say(&format!("รอบ {}/{}", k, n - 1), "bold");
            for i in 0..n {
                let j = (i + k) % n;
                if !todo(i, j, &accts, &have) { continue; }
                let (tuid, tname) = (accts[j].uid, accts[j].name.clone());
                let (ok, msg) = paired(&mut accts, i, tuid, "unblock", gap, &mut last)?;
                say(&format!("  {} → {}: {}{}", accts[i].pkg, hide_name(&tname), if ok { "✓ " } else { "✗ " }, msg), if ok { "green" } else { "red" });
                if ok { stats[i][0] += 1; } else { stats[i][2] += 1; fails.push((accts[i].pkg.clone(), tname, msg)); }
                sleep_i(1.0)?;
            }
        }
        Ok(())
    })();
    if r.is_err() { say("หยุดแล้ว (Ctrl+C) สรุปเท่าที่ทำไปแล้ว", "yellow"); }
    summary(&accts, &stats, "ปลดบล็อก", "ไม่ได้บล็อกอยู่", &fails);
    pause()
}
pub fn menu_social(cfg: &Cfg) -> R<()> {
    if cookie_pairs(cfg).0.is_empty() { say("ยังไม่มีคุกกี้ใน cookie.txt (เมนู 8)", "red"); return pause(); }
    say("กำลังตรวจบัญชีจากคุกกี้...", "dim");
    let mut accts = social_accounts(cfg);
    if accts.is_empty() { return pause(); }
    loop {
        banner(cfg);
        let mut t = rt("บล็อก / เพื่อน (ด้วยบัญชีจากคุกกี้)", &["#", "รายการ"]);
        t.row(cells!["1", "บล็อกผู้ใช้"]);
        t.row(cells!["2", "เลิกบล็อกผู้ใช้"]);
        t.row(cells!["3", "เพิ่มเพื่อน (ส่งคำขอไปยังผู้ใช้)"]);
        t.row(cells!["4", "เพิ่มเพื่อนระหว่างบัญชีของเราเอง (ส่งคำขอ + กดรับให้อัตโนมัติ)"]);
        t.row(cells!["5", "บล็อกกันเองทั้งหมด (ทุกบัญชีในคุกกี้บล็อกกันเอง ไม่ต้องเลือกเป้าหมาย)"]);
        t.row(cells!["6", "ปลดบล็อกกันเองทั้งหมด (ทุกบัญชีในคุกกี้ปลดบล็อกกันเอง เฉพาะคู่ที่บล็อกกันอยู่)"]);
        t.print();
        let mut a = Table::new("", Kind::Simple).cols(&["#", "แพ็กเกจ", "บัญชี"]);
        for (n, ac) in accts.iter().enumerate() { a.row(cells![(n + 1).to_string(), ac.pkg.clone(), hide_name(&ac.name)]); }
        a.print();
        let c = ask("เลือกหมายเลข (0=กลับ)")?;
        match c.as_str() {
            "0" => return Ok(()),
            "1" | "2" | "3" => {
                let action = match c.as_str() { "1" => "block", "2" => "unblock", _ => "friend" };
                let Some((tid, tname)) = pick_target(&mut accts)? else { say("ไม่พบเป้าหมายนี้", "red"); pause()?; continue };
                let sel = pick_accounts(accts.len())?;
                if !sel.is_empty() && confirm(&format!("{} {} ({}) ด้วย {} บัญชี?", social_name(action), hide_name(&tname), tid, sel.len()))? {
                    let mut rows = vec![];
                    let r: R<()> = (|| {
                        for i in sel {
                            let (uid, pkg, name) = (accts[i].uid, accts[i].pkg.clone(), accts[i].name.clone());
                            if uid == tid { rows.push((pkg, name, false, "เป็นบัญชีเดียวกับเป้าหมาย ข้าม".to_string())); continue; }
                            let (ok, msg) = social_call(&mut accts[i].sess, action, tid, uid);
                            rows.push((pkg, name, ok, msg));
                            sleep_i(1.5)?;
                        }
                        Ok(())
                    })();
                    let _ = r;
                    show_social(&rows);
                    pause()?;
                }
            }
            "6" | "5" => {
                // the helpers consume the accounts, so re-read them afterwards
                let list = std::mem::take(&mut accts);
                if c == "5" { block_each_other(cfg, list)?; } else { unblock_each_other(cfg, list)?; }
                accts = social_accounts(cfg);
                if accts.is_empty() { return Ok(()); }
            }
            "4" => {
                let sel = pick_accounts(accts.len())?;
                if sel.len() < 2 { say("ต้องเลือกอย่างน้อย 2 บัญชี", "red"); pause()?; continue; }
                if !confirm(&format!("เพิ่มเพื่อนระหว่าง {} บัญชี?", sel.len()))? { continue; }
                let mut seen = HashSet::new();
                let sel: Vec<usize> = sel.into_iter().filter(|i| seen.insert(accts[*i].uid)).collect();
                let gap = cfg.get("friend_gap_sec").as_i64().unwrap_or(8).max(0) as f64;
                let mut last = std::collections::HashMap::new();
                let mut rows = vec![];
                for x in 0..sel.len() {
                    for y in x + 1..sel.len() {
                        let (i, j) = (sel[x], sel[y]);
                        let (u1, u2) = (accts[i].uid, accts[j].uid);
                        let (mut ok, mut msg) = friend_post(&mut accts[i].sess, &friend_url(u2), u1, &mut last, gap, 4)?;
                        if ok { let r = friend_post(&mut accts[j].sess, &accept_url(u1), u2, &mut last, gap, 4)?; ok = r.0; msg = r.1; }
                        let (p1, p2) = (accts[i].pkg.clone(), accts[j].pkg.clone());
                        rows.push((format!("{} ↔ {}", p1, p2), format!("{} ↔ {}", hide_name(&accts[i].name), hide_name(&accts[j].name)), ok, msg.clone()));
                        say(&format!("{} ↔ {}: {}{}", p1, p2, if ok { "✓ " } else { "✗ " }, msg), if ok { "green" } else { "red" });
                    }
                }
                let shown: Vec<(String, String, bool, String)> = rows.iter().map(|(a, b, c, d)| (a.clone(), b.clone(), *c, d.clone())).collect();
                // names are already masked for this table
                let mut t = rt("", &["แพ็กเกจ", "บัญชี", "ผล"]);
                for (p, n, ok, m) in &shown { t.row(cells![p.clone(), n.clone(), cs(&format!("{}{}", if *ok { "✓ " } else { "✗ " }, m), if *ok { "green" } else { "red" })]); }
                t.print();
                pause()?;
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- open / close all
fn launch_all_roblox(cfg: &Config) -> R<()> {
    let pkgs = selected_packages(cfg);
    if pkgs.is_empty() { say("ไม่พบแพ็กเกจ Roblox ไปที่เมนู 6 เพื่อสแกนก่อน", "red"); return pause(); }
    let delay = cfg.get("open_all_delay").as_i64().unwrap_or(10).max(0);
    if !confirm(&format!("เปิด Roblox {} อินสแตนซ์ ห่างกันตัวละ {} วินาที?", pkgs.len(), delay))? { return Ok(()); }
    let mut done = 0;
    let r: R<()> = (|| {
        for (i, pkg) in pkgs.iter().enumerate() {
            let (rc, out) = sh(&format!("monkey -p {} -c android.intent.category.LAUNCHER 1", quote(pkg)), is_root(), 30);
            let ok = rc == 0;
            let msg = { let m = trunc(scrub(out.trim()).as_str(), 120); if m.is_empty() { "ok".to_string() } else { m } };
            if ok { done += 1; }
            say(&format!("[{}/{}] {}: {}", i + 1, pkgs.len(), pkg, msg), if ok { "green" } else { "red" });
            if i + 1 < pkgs.len() && delay > 0 { say(&format!("รอ {} วินาทีก่อนเปิดตัวถัดไป...", delay), "dim"); sleep_i(delay as f64)?; }
        }
        Ok(())
    })();
    if r.is_err() { say("หยุดแล้ว (Ctrl+C)", "yellow"); }
    say(&format!("เปิดสำเร็จ {}/{} อินสแตนซ์", done, pkgs.len()), if done == pkgs.len() { "green" } else { "yellow" });
    pause()
}
fn kill_all_roblox(cfg: &Config) -> R<()> {
    let pkgs = cfg.detected();
    if pkgs.is_empty() { say("ไม่พบแพ็กเกจ Roblox ไปที่เมนู 6 เพื่อสแกนก่อน", "red"); return pause(); }
    if !is_root() { say("ปิดแอปอื่นไม่ได้ถ้าไม่มีรูท (force-stop ต้องใช้สิทธิ์รูท)", "red"); return pause(); }
    if !confirm(&format!("ปิด Roblox ทั้งหมด {} อินสแตนซ์ (ทุกตัวที่สแกนเจอ ไม่ใช่เฉพาะที่เลือก)?", pkgs.len()))? { return Ok(()); }
    let mut done = 0;
    for (i, pkg) in pkgs.iter().enumerate() {
        let c = stop_cmd(pkg, "close_all");
        let (rc, out) = if c.is_empty() { (1, "ไม่อนุญาตให้ปิดแอปนี้".to_string()) } else { sh(&c, true, 20) };
        let ok = rc == 0;
        if ok { done += 1; }
        say(&format!("[{}/{}] {}: {}", i + 1, pkgs.len(), pkg, if ok { "ปิดแล้ว".to_string() } else { let m = trunc(scrub(out.trim()).as_str(), 120); if m.is_empty() { "ล้มเหลว".into() } else { m } }), if ok { "green" } else { "red" });
    }
    say(&format!("ปิดสำเร็จ {}/{} อินสแตนซ์", done, pkgs.len()), if done == pkgs.len() { "green" } else { "yellow" });
    pause()
}
pub fn menu_open_all(cfg: &Cfg) -> R<()> {
    loop {
        banner(cfg);
        let mut t = rt("เปิด / ปิด Roblox ทั้งหมด", &["#", "รายการ", "ค่า"]);
        t.row(cells!["1", "เปิด Roblox ทุกอินสแตนซ์ที่เลือกตอนนี้ (ทีละตัว ไม่ force-stop)", ""]);
        t.row(cells!["2", "หน่วงระหว่างตัว (วินาที, 0-600)", cfg.get("open_all_delay").as_i64().unwrap_or(10).to_string()]);
        t.row(cells!["3", "ปิด Roblox ทั้งหมด (force-stop ทุกอินสแตนซ์ที่สแกนเจอ ต้องใช้รูท)", ""]);
        t.print();
        match ask("เลือกหมายเลข (0=กลับ)")?.as_str() {
            "0" => return Ok(()),
            "1" => launch_all_roblox(cfg)?,
            "3" => kill_all_roblox(cfg)?,
            "2" => {
                let v = ask("ค่าหน่วงใหม่ (0-600):")?;
                if let Some(n) = in_range(&v, 0, 600) { cfg.set("open_all_delay", json!(n)); cfg.save(); }
                else if !v.is_empty() { say("ค่าต้องอยู่ระหว่าง 0-600", "red"); pause()?; }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- update (Rust build: version check only)
pub const UPDATE_URL: &str = "https://raw.githubusercontent.com/Garnt024020806/TOOL/main/rejoin.py";
fn remote_version(timeout: u64) -> Result<Option<String>, String> {
    let r = ureq::get(UPDATE_URL).timeout(std::time::Duration::from_secs(timeout)).set("Cache-Control", "no-cache").call().map_err(|e| format!("{}", e))?;
    let txt = r.into_string().unwrap_or_default();
    Ok(rx(r#"(?m)^VERSION\s*=\s*"([^"]+)""#).captures(&txt).map(|m| m[1].to_string()))
}
pub fn check_new_version(cfg: Option<&Config>, hook: Option<&Hook>) -> Option<String> {
    let remote = remote_version(10).ok()??;
    if ver_tuple(&remote) <= ver_tuple(VERSION) { *UPDATE_REMOTE.lock().unwrap() = None; return None; }
    *UPDATE_REMOTE.lock().unwrap() = Some(remote.clone());
    crate::logi!("มีเวอร์ชันใหม่ v{} (ตอนนี้ v{})", remote, VERSION);
    if let (Some(c), Some(h)) = (cfg, hook) {
        if c.s("update.notified") != remote {
            c.set("update.notified", json!(remote));
            c.save();
            h.send("update", "🆕 มีเวอร์ชันใหม่", &format!("v{} -> v{}  (เมนู 15 หรือ rejoin-rs update)", VERSION, remote), vec![], None, false);
        }
    }
    Some(remote)
}
pub fn start_update_watch(cfg: Arc<Config>, hook: Arc<Hook>) {
    if !cfg.get("update.check").as_bool().unwrap_or(true) { return; }
    std::thread::spawn(move || loop {
        check_new_version(Some(&cfg), Some(&hook));
        let h = cfg.i("update.hours").max(1) as u64;
        std::thread::sleep(std::time::Duration::from_secs(h * 3600));
    });
}
/// A compiled binary cannot replace itself from a .py file: check the version and say how to rebuild.
pub fn run_update() -> &'static str {
    say(&format!("เวอร์ชันปัจจุบัน v{} กำลังเช็คเวอร์ชันบน GitHub...", VERSION), "dim");
    match remote_version(20) {
        Err(e) => { say(&format!("ต่อ GitHub ไม่ได้: {}", trunc(&scrub(&e), 80)), "red"); "error" }
        Ok(None) => { say("ไฟล์บน GitHub ไม่มี VERSION ไม่อัปเดต", "red"); "error" }
        Ok(Some(r)) => {
            let (rt_, lt) = (ver_tuple(&r), ver_tuple(VERSION));
            if rt_ == lt { say(&format!("ตัวนี้เป็นเวอร์ชันล่าสุดแล้ว (v{}) ไม่ต้องอัปเดต", VERSION), "green"); "latest" }
            else if rt_ < lt { say(&format!("เครื่องใหม่กว่า GitHub (เครื่อง v{} / GitHub v{}) ไม่ลดเวอร์ชัน", VERSION, r), "yellow"); "newer_local" }
            else {
                say(&format!("มีเวอร์ชันใหม่ v{} (ตอนนี้ v{})", r, VERSION), "yellow");
                say("นี่คือเวอร์ชัน Rust (ไบนารี) อัปเดตตัวเองจากไฟล์ rejoin.py ไม่ได้ ให้ดึงซอร์สใหม่แล้ว cargo build --release", "yellow");
                "available"
            }
        }
    }
}
pub fn menu_update() -> R<()> {
    say("1) เช็คเวอร์ชันบน GitHub   0) กลับ", "cyan");
    let c = ask_d("เลือก (Enter=1):", "1")?;
    if c == "1" { run_update(); } else { return Ok(()); }
    pause()
}

// ---------------------------------------------------------------- bench
fn sysread(path: &str) -> Option<String> {
    if let Ok(s) = fs::read_to_string(path) { let s = s.trim().to_string(); if !s.is_empty() { return Some(s); } }
    if is_root() { let (rc, out) = sh(&format!("cat {}", quote(path)), true, 5); if rc == 0 && !out.trim().is_empty() { return Some(out.trim().to_string()); } }
    None
}
fn prop(name: &str) -> String { let (rc, o) = sh(&format!("getprop {}", name), false, 5); if rc == 0 { o.trim().to_string() } else { String::new() } }
fn cpu_work(sec: f64) -> u64 {
    let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(sec);
    let (mut h, mut n) = (0x9E3779B97F4A7C15u64, 0u64);
    while std::time::Instant::now() < end {
        for _ in 0..5000 { h ^= h << 13; h ^= h >> 7; h ^= h << 17; h = h.wrapping_mul(0x2545F4914F6CDD1D).rotate_left(5); }
        n += 5000;
    }
    std::hint::black_box(h);
    n
}
fn cpu_model() -> String {
    if let Ok(txt) = fs::read_to_string("/proc/cpuinfo") {
        for key in ["Hardware", "model name", "Processor"] {
            if let Some(m) = rx(&format!(r"(?m)^{}\s*:\s*(.+)$", key)).captures(&txt) { if !m[1].trim().is_empty() { return m[1].trim().to_string(); } }
        }
    }
    let a = prop("ro.soc.model"); if !a.is_empty() { return a; }
    let b = prop("ro.board.platform"); if !b.is_empty() { b } else { "?".into() }
}
fn fmt_mhz(k: Option<String>) -> String { k.filter(|x| is_digits(x)).map_or("?".into(), |x| format!("{} MHz", x.parse::<i64>().unwrap_or(0) / 1000)) }
fn bench_cpu() -> Vec<(String, String)> {
    let secs = 4.0;
    let cores = cpu_count();
    let mut rows = vec![("รุ่น CPU".to_string(), cpu_model()), ("สถาปัตยกรรม".into(), std::env::consts::ARCH.into()), ("จำนวนคอร์".into(), cores.to_string())];
    let base = "/sys/devices/system/cpu/cpu0/cpufreq/";
    rows.push(("ความเร็ว (ตอนนี้ / สูงสุด)".into(), format!("{} / {}", fmt_mhz(sysread(&format!("{}scaling_cur_freq", base))), fmt_mhz(sysread(&format!("{}cpuinfo_max_freq", base))))));
    say(&format!("กำลังทดสอบ CPU 1 คอร์ ({} วินาที) ...", secs as i64), "dim");
    let t0 = std::time::Instant::now();
    let n1 = cpu_work(secs);
    let single = n1 as f64 / t0.elapsed().as_secs_f64();
    rows.push(("คะแนน 1 คอร์".into(), format!("{:.0} k ops/s", single / 1000.0)));
    if cores > 1 {
        say(&format!("กำลังทดสอบ CPU ทุกคอร์ ({} คอร์ x {} วินาที) ...", cores, secs as i64), "dim");
        let t0 = std::time::Instant::now();
        let hs: Vec<_> = (0..cores).map(|_| std::thread::spawn(move || cpu_work(secs))).collect();
        sleep((secs / 2.0).max(1.0));
        let usage = cpu_read(1.0).now;
        let total: u64 = hs.into_iter().map(|h| h.join().unwrap_or(0)).sum();
        let multi = total as f64 / t0.elapsed().as_secs_f64();
        rows.push(("คะแนนทุกคอร์".into(), format!("{:.0} k ops/s", multi / 1000.0)));
        rows.push(("ประสิทธิภาพเพิ่มขึ้น".into(), format!("x{:.2} จาก {} คอร์ (เต็ม = x{})", multi / single, cores, cores)));
        if let Some(u) = usage { rows.push(("CPU ใช้งานระหว่างเทส".into(), format!("{:.0}%", u))); }
        if multi / single < cores as f64 * 0.6 { rows.push(("หมายเหตุ".into(), "ได้ไม่ถึง 60% ของคอร์ที่มี: อาจโดนจำกัด CPU / แชร์เครื่องกับคนอื่น / มีแอปอื่นกินอยู่".into())); }
    }
    rows
}
fn bench_ram() -> Vec<(String, String)> {
    let mut rows = vec![];
    let mut info = std::collections::HashMap::new();
    if let Ok(t) = fs::read_to_string("/proc/meminfo") {
        for l in t.lines() { if let Some((k, v)) = l.split_once(':') { if let Some(n) = v.split_whitespace().next().and_then(|x| x.parse::<i64>().ok()) { info.insert(k.to_string(), n / 1024); } } }
    }
    let (total, avail) = (info.get("MemTotal").copied(), mem_available_mb());
    rows.push(("RAM ทั้งหมด".into(), total.map_or("?".into(), |t| format!("{} MB", t))));
    rows.push(("RAM ว่าง".into(), avail.map_or("?".into(), |a| format!("{} MB", a))));
    if let (Some(t), Some(a)) = (total, avail) { rows.push(("ใช้ไปแล้ว".into(), format!("{} MB ({:.0}%)", t - a, 100.0 * (t - a) as f64 / t as f64))); }
    if let Some(st) = info.get("SwapTotal").filter(|x| **x > 0) { rows.push(("Swap (ใช้/ทั้งหมด)".into(), format!("{} / {} MB", st - info.get("SwapFree").copied().unwrap_or(0), st))); }
    let size_mb = 8i64.max(64i64.min((avail.unwrap_or(256) as f64 * 0.15) as i64)) as usize;
    let size = size_mb * 1024 * 1024;
    say(&format!("กำลังทดสอบความเร็วแรม (บล็อก {} MB) ...", size_mb), "dim");
    let t0 = std::time::Instant::now();
    let mut a = vec![0u8; size];
    let mut i = 0; while i < size { a[i] = 1; i += 4096; }
    let alloc = size_mb as f64 / t0.elapsed().as_secs_f64().max(1e-6);
    let pat: Vec<u8> = (0..size).map(|i| (i % 256) as u8).collect();
    let t0 = std::time::Instant::now();
    a.copy_from_slice(&pat);
    let write = size_mb as f64 / t0.elapsed().as_secs_f64().max(1e-6);
    let mut b = vec![0u8; size];
    let (mut rounds, t0) = (0u64, std::time::Instant::now());
    while t0.elapsed().as_secs_f64() < 3.0 { b.copy_from_slice(&a); std::hint::black_box(&b); rounds += 1; }
    let copy = size_mb as f64 * rounds as f64 / t0.elapsed().as_secs_f64().max(1e-6);
    let ok = b == pat;
    rows.push(("จองแรม + แตะทุกหน้า".into(), format!("{:.0} MB/s", alloc)));
    rows.push(("เขียน".into(), format!("{:.0} MB/s", write)));
    rows.push(("คัดลอก".into(), format!("{:.0} MB/s", copy)));
    rows.push(("ตรวจความถูกต้องของข้อมูล".into(), if ok { "ผ่าน".into() } else { "ไม่ผ่าน ⚠ แรมอาจมีปัญหา".into() }));
    rows
}
fn gpu_load_paths() -> Vec<String> {
    let mut p: Vec<String> = ["/sys/class/kgsl/kgsl-3d0/gpubusy", "/sys/class/kgsl/kgsl-3d0/gpu_busy_percentage", "/sys/kernel/gpu/gpu_busy", "/sys/class/misc/mali0/device/utilization", "/sys/devices/platform/mali/utilization"].iter().map(|s| s.to_string()).collect();
    if let Ok(rd) = fs::read_dir("/sys/class/devfreq") {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if rx(r"(?i)gpu|kgsl|mali|g3d").is_match(&n) { p.push(format!("/sys/class/devfreq/{}/load", n)); }
        }
    }
    p
}
fn parse_load(s: &str) -> Option<f64> {
    let n: Vec<i64> = rx(r"\d+").find_iter(s).filter_map(|m| m.as_str().parse().ok()).collect();
    if n.len() >= 2 && n[1] > 0 { return Some((100.0 * n[0] as f64 / n[1] as f64).min(100.0)); }
    if n.len() == 1 { return Some(n[0] as f64); }
    None
}
fn bench_gpu() -> Vec<(String, String)> {
    let mut rows = vec![];
    let mut gles = String::new();
    for root in [false, true] {
        if root && !is_root() { break; }
        let (rc, out) = sh("dumpsys SurfaceFlinger | grep -i -m1 'GLES'", root, 15);
        if rc == 0 && !out.trim().is_empty() { gles = out.trim().to_string(); break; }
    }
    rows.push(("GPU / OpenGL ES".to_string(), if gles.is_empty() { "อ่านไม่ได้ (dumpsys SurfaceFlinger ต้องใช้สิทธิ์ ลองโหมดรูท)".to_string() } else { trunc(&gles, 110) }));
    let ver = prop("ro.opengles.version");
    if is_digits(&ver) { let v: i64 = ver.parse().unwrap_or(0); rows.push(("OpenGL ES ที่รองรับ".into(), format!("{}.{}", v >> 16, v & 0xFFFF))); }
    for (label, key) in [("ไดรเวอร์ EGL", "ro.hardware.egl"), ("Vulkan", "ro.hardware.vulkan"), ("แพลตฟอร์ม", "ro.board.platform")] {
        let v = prop(key); if !v.is_empty() { rows.push((label.into(), v)); }
    }
    if rx(r"(?i)swiftshader|llvmpipe|softpipe|software|angle").is_match(&format!("{} {}", gles, prop("ro.hardware.egl"))) {
        rows.push(("⚠ คำเตือน".into(), "ดูเหมือนเป็นซอฟต์แวร์เรนเดอร์ (ไม่มี GPU จริง) กราฟิกจะกิน CPU และช้ากว่ามาก".into()));
    }
    let path = gpu_load_paths().into_iter().find(|p| sysread(p).and_then(|s| parse_load(&s)).is_some());
    if let Some(p) = path {
        say("กำลังวัดโหลด GPU 5 วินาที ...", "dim");
        let mut vals = vec![];
        for _ in 0..5 { sleep(1.0); if let Some(v) = sysread(&p).and_then(|s| parse_load(&s)) { vals.push(v); } }
        if !vals.is_empty() { rows.push(("โหลด GPU (เฉลี่ย / สูงสุด)".into(), format!("{:.0}% / {:.0}%", vals.iter().sum::<f64>() / vals.len() as f64, vals.iter().cloned().fold(0.0, f64::max)))); }
    } else { rows.push(("โหลด GPU".into(), "อ่านไม่ได้ (เครื่องนี้ไม่เปิด sysfs ของ GPU ให้อ่าน)".into())); }
    for p in ["/sys/class/kgsl/kgsl-3d0/devfreq/cur_freq", "/sys/class/kgsl/kgsl-3d0/gpuclk"] {
        if let Some(s) = sysread(p).filter(|s| is_digits(s)) { let n: i64 = s.parse().unwrap_or(0); rows.push(("ความเร็ว GPU".into(), format!("{} MHz", if n > 100000 { n / 1000000 } else { n }))); break; }
    }
    rows.push(("หมายเหตุ".into(), "Termux สร้างงานกราฟิกจริงไม่ได้ จึงวัดได้แค่ข้อมูล + โหลด; วัดคะแนนจริงใช้ GFXBench / 3DMark".into()));
    rows
}
fn show_bench(title: &str, rows: &[(String, String)]) {
    let mut t = Table::new(title, Kind::Rounded).col_style("รายการ", "bold").cols(&["ผล"]);
    for (k, v) in rows { t.row(cells![k.clone(), v.clone()]); }
    t.print();
    crate::logi!("bench {}: {}", title, rows.iter().map(|(a, b)| format!("{}={}", a, b)).collect::<Vec<_>>().join("; "));
}
pub fn menu_bench(cfg: &Cfg) -> R<()> {
    loop {
        banner(cfg);
        let mut t = rt("เทสเครื่อง Cloud Phone", &["#", "รายการ"]);
        t.row(cells!["1", "CPU — ข้อมูลคอร์ + คะแนน 1 คอร์ / ทุกคอร์"]);
        t.row(cells!["2", "RAM — ความจุ + ความเร็วเขียน/คัดลอก + ตรวจความถูกต้อง"]);
        t.row(cells!["3", "GPU — รุ่น/ไดรเวอร์ + โหลด (ถ้าอ่านได้)"]);
        t.row(cells!["4", "ทดสอบทั้งหมด (ใช้เวลาราว 30 วินาที)"]);
        t.print();
        say("แนะนำ: หยุดรีจอย/ปิดเกมก่อนเทส เพื่อให้ผลไม่เพี้ยน", "dim");
        let c = ask("เลือกหมายเลข (0=กลับ)")?;
        if c == "0" { return Ok(()); }
        let picks: Vec<&str> = if c == "4" { vec!["1", "2", "3"] } else if ["1", "2", "3"].contains(&c.as_str()) { vec![c.as_str()] } else { vec![] };
        if picks.is_empty() { continue; }
        for k in picks {
            check_intr().map_err(|e| e)?;
            match k { "1" => show_bench("ทดสอบ CPU", &bench_cpu()), "2" => show_bench("ทดสอบ RAM", &bench_ram()), _ => show_bench("ทดสอบ GPU", &bench_gpu()) }
        }
        pause()?;
    }
}

// ---------------------------------------------------------------- backup / log / alert
fn backup_files() -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(&paths().backup).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".json")).collect()).unwrap_or_default();
    v.sort_by(|a, b| b.cmp(a));
    v
}
pub fn export_config(cfg: &Config, tag: &str) -> std::io::Result<String> {
    fs::create_dir_all(&paths().backup)?;
    let path = paths().backup.join(format!("{}-{}.json", tag, chrono::Local::now().format("%Y%m%d-%H%M%S")));
    fs::write(&path, serde_json::to_string_pretty(&cfg.with(|d| d.clone())).unwrap_or_default())?;
    for n in backup_files().into_iter().filter(|n| n.starts_with("config-")).skip(10) { let _ = fs::remove_file(paths().backup.join(n)); }
    Ok(path.to_string_lossy().to_string())
}
fn import_config(cfg: &Config, name: &str) -> Result<(), String> {
    let path = paths().backup.join(std::path::Path::new(name).file_name().ok_or("bad name")?);
    let raw: Value = serde_json::from_str(&fs::read_to_string(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if !raw.is_object() { return Err("ไฟล์ไม่ใช่ค่าตั้งค่า".into()); }
    let new = merge(&defaults(), &raw);
    export_config(cfg, "before-import").map_err(|e| e.to_string())?;
    cfg.with(|d| *d = new);
    cfg.save();
    Ok(())
}
fn log_files() -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = fs::read_dir(&paths().logs).map(|rd| rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("rejoin.log")).map(|e| e.path()).collect()).unwrap_or_default();
    v.sort();
    v
}
#[derive(Default)]
struct LogRow { crash: i64, rejoin: i64, reasons: std::collections::HashMap<String, i64> }
fn log_summary(hours: i64) -> Vec<(String, LogRow)> {
    let since = chrono::Local::now().timestamp() as f64 - hours as f64 * 3600.0;
    let (ts_re, crash_re, rej_re) = (rx(r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d),\d+ \[\w+\] (.*)$"), rx(r"^(#\d+ \S+): (.+?) \(ครั้งที่ \d+\) รีจอยใน \d+s$"), rx(r"^(#\d+ \S+): รีจอยแล้ว \(ครั้งที่ \d+\)$"));
    let mut out: Vec<(String, LogRow)> = vec![];
    fn row<'a>(out: &'a mut Vec<(String, LogRow)>, k: &str) -> &'a mut LogRow {
        if let Some(p) = out.iter().position(|(n, _)| n == k) { return &mut out[p].1; }
        out.push((k.to_string(), LogRow::default()));
        &mut out.last_mut().unwrap().1
    }
    for fp in log_files() {
        let Ok(md) = fs::metadata(&fp) else { continue };
        let mt = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64());
        if mt < since { continue; }
        let mut s = String::new();
        if fs::File::open(&fp).and_then(|mut f| f.read_to_string(&mut s)).is_err() { let b = fs::read(&fp).unwrap_or_default(); s = String::from_utf8_lossy(&b).to_string(); }
        for line in s.lines() {
            let Some(m) = ts_re.captures(line) else { continue };
            let Ok(nd) = chrono::NaiveDateTime::parse_from_str(&m[1], "%Y-%m-%d %H:%M:%S") else { continue };
            let Some(lt) = nd.and_local_timezone(chrono::Local).single() else { continue };
            if (lt.timestamp() as f64) < since { continue; }
            let msg = m[2].to_string();
            if let Some(c) = crash_re.captures(&msg) { let r = row(&mut out, &c[1]); r.crash += 1; *r.reasons.entry(c[2].to_string()).or_insert(0) += 1; }
            else if let Some(c) = rej_re.captures(&msg) { row(&mut out, &c[1]).rejoin += 1; }
        }
    }
    out
}
fn show_log_tail(n: usize) {
    let fp = paths().logs.join("rejoin.log");
    let Ok(b) = fs::read(&fp) else { say("ยังไม่มีไฟล์ log", "yellow"); return };
    let s = String::from_utf8_lossy(&b).to_string();
    let lines: Vec<&str> = s.lines().collect();
    for l in lines.iter().skip(lines.len().saturating_sub(n)) { say(&trunc(l, 200), ""); }
}
fn menu_alert(cfg: &Cfg) -> R<()> {
    let rows: [(&str, &str, Option<(i64, i64)>); 5] = [("enabled", "เปิดการแจ้งเตือนผิดปกติ", None), ("storm_count", "หลุด/ค้างกี่ครั้งถึงแจ้ง (2-50)", Some((2, 50))),
        ("storm_window_min", "ภายในกี่นาที (1-1440)", Some((1, 1440))), ("cooldown_min", "เว้นกี่นาทีก่อนแจ้งซ้ำ (1-1440)", Some((1, 1440))),
        ("low_ram_mb", "แจ้งเมื่อแรมว่างต่ำกว่า MB (0=ใช้ค่าของล้างแรม)", Some((0, 100000)))];
    loop {
        banner(cfg);
        let mut t = rt("แจ้งเตือนผิดปกติ (ส่งเข้า Discord ผ่านเหตุการณ์ \"แจ้งเตือนผิดปกติ\" ในเมนู 10)", &["#", "รายการ", "ค่า"]);
        for (i, (k, label, rng)) in rows.iter().enumerate() {
            let key = format!("alert.{}", k);
            t.row(cells![(i + 1).to_string(), *label, if rng.is_none() { onoff(cfg.b(&key)) } else { cs(&cfg.s(&key), "") }]);
        }
        t.print();
        let c = ask("เลือกหมายเลข (0=กลับ)")?;
        if c == "0" { return Ok(()); }
        if c == "1" { cfg.set("alert.enabled", json!(!cfg.b("alert.enabled"))); }
        else if let Some(i) = in_range(&c, 2, rows.len() as i64) {
            let (k, label, rng) = rows[i as usize - 1];
            let (lo, hi) = rng.unwrap();
            let v = ask(&format!("{}:", label))?;
            if let Some(n) = in_range(&v, lo, hi) { cfg.set(&format!("alert.{}", k), json!(n)); }
            else { say(&format!("ค่าต้องอยู่ระหว่าง {}-{}", lo, hi), "red"); pause()?; continue; }
        } else { continue; }
        cfg.save();
    }
}
pub fn menu_tools(cfg: &Cfg) -> R<()> {
    loop {
        banner(cfg);
        let mut t = rt("สำรอง/กู้ค่า + log + แจ้งเตือน", &["#", "รายการ"]);
        t.row(cells!["1", "สำรองค่าตั้งค่า (config.json -> backup/)"]);
        t.row(cells!["2", "กู้ค่าตั้งค่าจากไฟล์สำรอง"]);
        t.row(cells!["3", "ดู log ล่าสุด 30 บรรทัด"]);
        t.row(cells!["4", "สรุปรีจอย/หลุดต่ออินสแตนซ์ (ย้อนหลัง N ชั่วโมง)"]);
        t.row(cells!["5", "ตั้งค่าแจ้งเตือนผิดปกติ (รีจอยถี่ / แรมต่ำ)"]);
        t.print();
        match ask("เลือกหมายเลข (0=กลับ)")?.as_str() {
            "0" => return Ok(()),
            "1" => {
                match export_config(cfg, "config") {
                    Ok(p) => { say(&format!("สำรองแล้ว: {}", p), "green"); say("ไฟล์นี้มี URL Webhook และ token บอท Telegram อยู่ ห้ามแชร์ให้ใคร (คุกกี้ไม่ได้อยู่ในไฟล์นี้)", "yellow"); }
                    Err(e) => say(&format!("สำรองไม่ได้: {}", trunc(&scrub(&e.to_string()), 80)), "red"),
                }
                pause()?;
            }
            "2" => {
                let names = backup_files();
                if names.is_empty() { say(&format!("ยังไม่มีไฟล์สำรองใน {}", paths().backup.display()), "yellow"); }
                else {
                    for (i, n) in names.iter().take(15).enumerate() { say(&format!("  {}) {}", i + 1, n), ""); }
                    let v = ask("เลือกไฟล์ (0=ยกเลิก):")?;
                    if let Some(i) = in_range(&v, 1, names.len().min(15) as i64) {
                        if confirm(&format!("กู้ค่าจาก {} (ค่าปัจจุบันจะถูกสำรองไว้ก่อน)?", names[i as usize - 1]))? {
                            match import_config(cfg, &names[i as usize - 1]) { Ok(_) => say("กู้ค่าแล้ว", "green"), Err(e) => say(&format!("กู้ไม่ได้: {}", trunc(&scrub(&e), 80)), "red") }
                        }
                    }
                }
                pause()?;
            }
            "3" => { show_log_tail(30); pause()?; }
            "4" => {
                let v = ask_d("ย้อนหลังกี่ชั่วโมง (1-168, Enter=24):", "24")?;
                let hrs = in_range(&v, 1, 168).unwrap_or(24);
                let mut data = log_summary(hrs);
                if data.is_empty() { say(&format!("ไม่พบเหตุการณ์หลุด/รีจอยใน {} ชั่วโมงที่ผ่านมา", hrs), "yellow"); }
                else {
                    data.sort_by_key(|(_, d)| std::cmp::Reverse(d.crash));
                    let mut tb = rt(&format!("สรุปย้อนหลัง {} ชั่วโมง", hrs), &["อินสแตนซ์", "หลุด/ค้าง", "รีจอยแล้ว", "สาเหตุบ่อยสุด"]);
                    for (label, d) in &data {
                        let top = d.reasons.iter().max_by_key(|(_, n)| **n).map(|(k, _)| k.clone()).unwrap_or_else(|| "-".into());
                        tb.row(cells![label.clone(), d.crash.to_string(), d.rejoin.to_string(), top]);
                    }
                    tb.print();
                }
                pause()?;
            }
            "5" => menu_alert(cfg)?,
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- import script
pub fn menu_import_script(cfg: &Cfg) -> R<()> {
    say("นำเข้าสคริปต์ของคุณลงโฟลเดอร์ autoexec ของเอ็กซิคิวเตอร์ทุกตัวที่ติดตั้งอยู่", "cyan");
    say("  1) วางโค้ดเอง   2) อ่านจากไฟล์   3) ดาวน์โหลดจากลิงก์ https   4) ลบสคริปต์ที่นำเข้าไว้", "");
    let c = ask("เลือก (0=กลับ):")?;
    if !["1", "2", "3", "4"].contains(&c.as_str()) { return Ok(()); }
    let name = ask_d("ชื่อไฟล์ (.lua/.txt, Enter=custom.lua):", "custom.lua")?;
    if c == "4" {
        let res = remove_custom_script(cfg, &name);
        for (p, st) in &res { say(&format!("{} → {}", p, st), if st == "removed" { "green" } else { "red" }); }
        if res.is_empty() { say("ไม่พบไฟล์ที่นำเข้าด้วยชื่อนี้ (ไฟล์ที่ไม่ใช่ของเครื่องมือจะไม่ถูกลบ)", "yellow"); }
        return pause();
    }
    let code: String;
    if c == "1" {
        say("วางโค้ด แล้วพิมพ์ END ในบรรทัดใหม่เพื่อจบ", "dim");
        let mut lines = vec![];
        loop { let ln = ask("")?; if ln.trim() == "END" { break; } lines.push(ln); }
        code = lines.join("\n");
    } else if c == "2" {
        let p = ask("พาธไฟล์:")?;
        let p = if let Some(r) = p.strip_prefix("~/") { format!("{}/{}", std::env::var("HOME").unwrap_or_default(), r) } else { p };
        match fs::read(&p) { Ok(b) => code = String::from_utf8_lossy(&b[..b.len().min(1 << 20)]).to_string(), Err(e) => { say(&format!("อ่านไฟล์ไม่ได้: {}", trunc(&scrub(&e.to_string()), 80)), "red"); return pause(); } }
    } else {
        let u = ask("ลิงก์ https:")?;
        if !u.to_lowercase().starts_with("https://") { say("รองรับเฉพาะลิงก์ https", "red"); return pause(); }
        match ureq::get(&u).timeout(std::time::Duration::from_secs(20)).call().map_err(|e| e.to_string()).and_then(|r| r.into_string().map_err(|e| e.to_string())) {
            Ok(t) => code = trunc(&t, 1 << 20),
            Err(e) => { say(&format!("ดาวน์โหลดไม่สำเร็จ: {}", trunc(&scrub(&e), 80)), "red"); return pause(); }
        }
        say("ตรวจโค้ดที่ดาวน์โหลดมาให้แน่ใจก่อนใช้ (สคริปต์จะรันในเกมของทุกบัญชี)", "yellow");
    }
    if code.trim().is_empty() { say("ไม่มีโค้ด", "red"); return pause(); }
    let res = install_custom_script(cfg, &name, &code);
    for (p, st) in &res {
        let label = match st.as_str() { "created" => "สร้างแล้ว", "updated" => "อัปเดตแล้ว", "skipped" => "ข้าม (มีไฟล์ชื่อนี้ที่ไม่ใช่ของเครื่องมือ)", o => o };
        say(&format!("{} → {}", p, label), if st.starts_with("error") { "red" } else if st != "skipped" { "green" } else { "yellow" });
    }
    if res.is_empty() { say("ไม่พบโฟลเดอร์ autoexec ของเอ็กซิคิวเตอร์ที่ติดตั้งอยู่ (ตั้งที่ เมนู 7 > Heartbeat > 6)", "yellow"); }
    pause()
}

// ---------------------------------------------------------------- extras (Telegram / ban / rotate)
pub fn menu_extra(cfg: &Cfg) -> R<()> {
    loop {
        banner(cfg);
        let spare = read_cookies().iter().enumerate().filter(|(i, c)| *i >= cfg.detected().len() && !c.is_empty()).count();
        let tok = cfg.s("remote.bot_token");
        let mut t = rt("ฟีเจอร์เสริม", &["#", "รายการ", "ค่า"]);
        t.row(cells!["1", "ตรวจแบน/คำเตือนทุกกี่นาที", cfg.s("auto.ban_check_min")]);
        t.row(cells!["2", "สลับบัญชีตามเวลา (นาที, 0=ปิด) ใช้บัญชีสำรองใน cookie.txt", cfg.s("auto.rotate_min")]);
        t.row(cells!["3", "บัญชีสำรองใน cookie.txt (บรรทัดที่เกินจำนวนอินสแตนซ์)", spare.to_string()]);
        t.row(cells!["4", "บอท Telegram ควบคุมระยะไกล", onoff(cfg.b("remote.enabled"))]);
        t.row(cells!["5", "Bot token", if tok.is_empty() { "(ยังไม่ตั้ง)".to_string() } else { format!("{}…{}", trunc(&tok, 6), tok.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<String>()) }]);
        let chat = cfg.s("remote.chat_id");
        t.row(cells!["6", "Chat ID ที่อนุญาต", if chat.is_empty() { "(ยังไม่ตั้ง)".to_string() } else { chat.clone() }]);
        t.row(cells!["7", "ทดสอบบอท", ""]);
        t.print();
        say("ตัวเปิด/ปิดฟีเจอร์ตรวจแบน, หยุดเมื่อเจอ Captcha, สลับบัญชี, รีจอยทุกตัวเมื่อหลุด อยู่ที่ เมนู 7", "dim");
        let c = ask("เลือกหมายเลข (0=กลับ)")?;
        match c.as_str() {
            "0" => return Ok(()),
            "1" | "2" => {
                let (key, lo, hi) = if c == "1" { ("auto.ban_check_min", 1, 1440) } else { ("auto.rotate_min", 0, 10080) };
                let v = ask(&format!("ค่าใหม่ ({}-{}):", lo, hi))?;
                if let Some(n) = in_range(&v, lo, hi) { cfg.set(key, json!(n)); } else if !v.is_empty() { say(&format!("ค่าต้องอยู่ระหว่าง {}-{}", lo, hi), "red"); pause()?; }
            }
            "4" => cfg.set("remote.enabled", json!(!cfg.b("remote.enabled"))),
            "5" => {
                let v = ask("วาง Bot token จาก @BotFather (Enter=ลบ):")?;
                if v.is_empty() { cfg.set("remote.bot_token", json!("")); cfg.set("remote.enabled", json!(false)); }
                else if tg_token_re().is_match(&v) { cfg.set("remote.bot_token", json!(v)); add_secret(&v); }
                else { say("รูปแบบ token ไม่ถูกต้อง", "red"); pause()?; }
            }
            "6" => {
                let v = ask("Chat ID ของคุณ (ตัวเลข, ส่งข้อความหาบอท @userinfobot เพื่อดู):")?;
                if tg_chat_re().is_match(&v) { cfg.set("remote.chat_id", json!(v)); } else if !v.is_empty() { say("ต้องเป็นตัวเลข", "red"); pause()?; }
            }
            "7" => {
                if !(tg_token_re().is_match(&cfg.s("remote.bot_token")) && tg_chat_re().is_match(&cfg.s("remote.chat_id"))) { say("ตั้ง token และ Chat ID ก่อน", "red"); }
                else {
                    let text = format!("{}{}", tr("GARNT TOOL REJOIN: ทดสอบบอท ✅\n"), tr(TG_HELP));
                    let ok = tg_api(&cfg.s("remote.bot_token"), "sendMessage", &[("chat_id", cfg.s("remote.chat_id")), ("text", text)], 20).map_or(false, |r| r.0 == 200);
                    say(if ok { "ส่งสำเร็จ" } else { "ส่งไม่สำเร็จ ตรวจสอบ token / Chat ID (ต้องกด Start กับบอทก่อน)" }, if ok { "green" } else { "red" });
                }
                pause()?;
            }
            _ => {}
        }
        cfg.save();
    }
}

// ---------------------------------------------------------------- doctor / language / watchdog
pub fn menu_doctor(cfg: &Cfg) -> R<()> {
    let mut rows: Vec<(bool, String, String)> = vec![];
    let mut add = |g: bool, y: &str, n: &str| rows.push((g, y.to_string(), n.to_string()));
    add(paths().storage_ok, "ที่เก็บข้อมูล /sdcard/Download เขียนได้", "เขียน /sdcard/Download ไม่ได้ ตอนนี้ใช้โฟลเดอร์สำรอง (กดอนุญาตที่เก็บข้อมูลให้ Termux)");
    add(is_root(), "โหมดรูท (su ใช้ได้)", "ไม่รูท: ใช้ได้แต่ตรวจโปรเซส/หน้าจอ/ใส่คุกกี้ไม่ได้");
    let det = cfg.detected();
    add(!det.is_empty(), &format!("พบแพ็กเกจ Roblox {} ตัว", det.len()), "ยังไม่พบแพ็กเกจ Roblox (เมนู 6)");
    add(!det.is_empty() && det.iter().all(|p| parse_link(&link_for(cfg, p)).is_some()), "ตั้งลิงก์เกมครบทุกแพ็กเกจ", "ยังไม่ตั้งลิงก์เกม หรือลิงก์ผิดรูปแบบ (เมนู 5)");
    add(which("termux-wake-lock").is_some(), "มีคำสั่ง termux-wake-lock", "ไม่มี termux-wake-lock (ติดตั้ง Termux:API เพื่อกันเครื่องหลับ)");
    add(which("java").is_some(), "มี Java", "ไม่มี Java (pkg install openjdk-17)");
    let port = cfg.i("heartbeat.port") as u16;
    let free = std::net::TcpListener::bind(("127.0.0.1", port)).is_ok();
    add(free, &format!("พอร์ต heartbeat {} ว่าง", port), &format!("พอร์ต heartbeat {} ถูกใช้อยู่ (เครื่องมืออื่นรันอยู่ หรือเปลี่ยนพอร์ตที่เมนู 7)", port));
    let nd = autoexec_targets(cfg).iter().filter(|(d, _)| { let t = d.trim_end_matches('/'); std::path::Path::new(t).parent().map_or(false, |p| p.is_dir()) || std::path::Path::new(d).is_dir() }).count();
    add(nd > 0, &format!("พบโฟลเดอร์ autoexec {} โฟลเดอร์", nd), "ไม่พบโฟลเดอร์ autoexec ของเอ็กซิคิวเตอร์ (heartbeat จะไม่ถูกติดตั้งอัตโนมัติ)");
    match ureq::get("https://www.roblox.com/").timeout(std::time::Duration::from_secs(6)).call() {
        Ok(_) | Err(ureq::Error::Status(_, _)) => add(true, "ต่อเน็ต/Roblox ได้", ""),
        Err(e) => add(false, "", &format!("ต่อ Roblox ไม่ได้: {}", match e { ureq::Error::Transport(t) => format!("{:?}", t.kind()), _ => "error".into() })),
    }
    add(!cfg.s("webhook.url").is_empty(), "ตั้ง Discord webhook แล้ว", "ยังไม่ตั้ง Discord webhook (ไม่บังคับ)");
    banner(cfg);
    let mut t = Table::new("ตรวจระบบ", Kind::Rounded).cols(&["", "รายการ"]);
    let mut ok = 0;
    for (g, y, n) in &rows { if *g { ok += 1; } t.row(cells![if *g { "✅" } else { "⚠️" }, if *g { y.clone() } else { n.clone() }]); }
    t.print();
    say(&format!("สรุป: ผ่าน {} | เตือน {}", ok, rows.len() - ok), if ok == rows.len() { "green" } else { "yellow" });
    pause()
}
pub fn language_label() -> String {
    if crate::tr::lang_en() { "Language: English (EN)  — press to switch to Thai".to_string() } else { "ภาษา / Language: ไทย (TH)  — กดเพื่อสลับเป็น English".to_string() }
}
pub fn toggle_language(cfg: &Cfg) {
    let en = !crate::tr::lang_en();
    crate::tr::set_lang_en(en);
    cfg.set("ui.lang", json!(if en { "en" } else { "th" }));
    cfg.save();
    say(if en { "Language: English" } else { "ภาษา: ไทย" }, "green");
}
pub fn run_watchdog() -> i32 {
    detect_root();
    let cfg = Arc::new(Config::new());
    let hook = Hook::new(cfg.clone());
    say("Watchdog ทำงาน (Ctrl+C เพื่อหยุด) — เครื่องมือจะสตาร์ทเองถ้าถูกฆ่า", "cyan");
    let exe = std::env::current_exe().unwrap_or_else(|_| "rejoin-rs".into());
    let mut n = 0u64;
    loop {
        let t0 = now();
        let rc = std::process::Command::new(&exe).env("GARNT_AUTOSTART", "1").status().map(|s| s.code().unwrap_or(1)).unwrap_or(1);
        if rc == 0 || intr_pending() { return 0; }
        let up = (now() - t0) as u64;
        n = if up >= 600 { 1 } else { n + 1 };
        hook.send("crash", &format!("🛡️ Watchdog: เครื่องมือถูกปิด/ล่ม (รหัส {}) กำลังเริ่มใหม่", rc), &format!("Watchdog: เครื่องมือหยุดหลังรันมา {}s สตาร์ทใหม่ครั้งที่ {}", up, n), vec![], None, true);
        if sleep_i(60f64.min(5.0 * n as f64)).is_err() { return 0; }
    }
}
