//! GARNT TOOL REJOIN v2.7 — Rust port of rejoin.py (Roblox auto-rejoin for UG Phone + Termux).
mod engine;
mod hb;
mod hook;
mod menus;
mod menus2;
mod roblox;
mod sys;
mod tr;
mod ui;
mod util;

use hook::Hook;
use menus::*;
use menus2::*;
use std::sync::Arc;
use tr::tr;
use ui::*;
use util::*;

const MENU: [(&str, &str); 17] = [
    ("1", "เริ่มรีจอยอัตโนมัติ"), ("2", "แสดงอินสแตนซ์ / สถานะ"), ("3", "ตั้งค่า (ลิงก์เกม, ช่วงเวลาตรวจสอบ, หน่วงการเปิด)"), ("4", "สแกนแพ็กเกจ"),
    ("5", "คุกกี้ (ล็อกอิน / ดึงจากแอป Roblox / ล็อกเอาต์)"), ("6", "ตั้งค่าอัตโนมัติ"), ("7", "Discord Webhook"), ("8", "บล็อก / เลิกบล็อก / เพิ่มเพื่อน (ด้วยคุกกี้)"),
    ("9", "เปิด / ปิด Roblox ทั้งหมด (ตั้งหน่วงเวลาได้)"), ("10", "แสดงรายการอินสแตนซ์"), ("11", "อัปเดตเครื่องมือ (เช็คเวอร์ชันก่อน)"),
    ("12", "เทสเครื่อง Cloud Phone (CPU / RAM / GPU)"), ("13", "สำรอง/กู้ค่า + ดู log + แจ้งเตือนผิดปกติ"), ("14", "ฟีเจอร์เสริม (บอท Telegram / ตรวจแบน / สลับบัญชี)"),
    ("15", "ภาษา / Language"), ("16", "ตรวจระบบ (สิทธิ์ / รูท / ลิงก์ / พอร์ต / autoexec / เน็ต)"), ("0", "ออก"),
];
const MENU_GROUPS: [(&str, &[&str]); 6] = [
    ("เริ่มใช้งาน", &["1", "2", "10", "9"]), ("ตั้งค่า", &["3", "4", "6", "5"]), ("บัญชี Roblox", &["8"]),
    ("แจ้งเตือน / ควบคุมระยะไกล", &["7", "14"]), ("เครื่องมือ / ระบบ", &["13", "12", "16", "11"]), ("อื่น ๆ", &["15", "0"]),
];

/// Make sure Java exists (Termux only); never fatal.
fn ensure_java() -> bool {
    if which("java").is_some() { return true; }
    if which("pkg").is_none() { say("ไม่พบ Java และไม่มีคำสั่ง pkg (ไม่ใช่ Termux?) ข้ามการติดตั้ง", "yellow"); return false; }
    say("ไม่พบ Java กำลังติดตั้ง openjdk-17 (ครั้งเดียว อาจใช้เวลาสักครู่)...", "yellow");
    let ok = std::process::Command::new("pkg").args(["install", "-y", "openjdk-17"]).status().map(|s| s.success()).unwrap_or(false) && which("java").is_some();
    logi!("ติดตั้ง Java: {}", if ok { "สำเร็จ" } else { "ล้มเหลว" });
    say(if ok { "ติดตั้ง Java สำเร็จ" } else { "ติดตั้ง Java ไม่สำเร็จ ลองเอง: pkg install openjdk-17" }, if ok { "green" } else { "red" });
    ok
}

fn run(cfg: &Cfg, hook: &Arc<Hook>) -> R<()> {
    ensure_java();
    start_update_watch(cfg.clone(), hook.clone());
    sys::apply_perf(cfg);
    logi!("เริ่มโปรแกรม โหมด={} โฟลเดอร์={}", if is_root() { "root" } else { "non-root" }, base_str());
    if !paths().storage_ok { say(&format!("เขียน /sdcard/Download ไม่ได้ (ยังไม่อนุญาตที่เก็บข้อมูล?) ใช้โฟลเดอร์สำรอง: {}", base_str()), "yellow"); }
    say("กำลังสแกนแพ็กเกจ...", "dim");
    refresh_packages(cfg);
    if cfg.b("autoexec.auto_create") { hb::report_autoexec(cfg, &hb::install_autoexec(cfg), true); }
    let det = cfg.detected();
    if (cfg.b("auto.start_on_launch") || std::env::var("GARNT_AUTOSTART").as_deref() == Ok("1")) && !det.is_empty() && det.iter().all(|p| sys::parse_link(&sys::link_for(cfg, p)).is_some()) {
        say("เริ่มอัตโนมัติใน 5 วินาที (Ctrl+C เพื่อยกเลิก)", "yellow");
        if sleep_i(5.0).is_ok() { let _ = menu_start(cfg, hook); }
    }
    loop {
        banner(cfg);
        let labels: std::collections::HashMap<&str, &str> = MENU.iter().cloned().collect();
        let mut num: std::collections::HashMap<&str, String> = Default::default();
        let mut n = 0;
        for (_, ks) in MENU_GROUPS.iter() { for k in ks.iter() { if *k != "0" { n += 1; num.insert(k, n.to_string()); } } }
        num.insert("0", "0".into());
        for (title, keys) in MENU_GROUPS.iter() {
            print_lines(&[paint(&format!("  ── {} ──", tr(title)), "bold magenta")]);
            for k in keys.iter() {
                let label = if *k == "15" { language_label() } else { tr(labels[k]) };
                print_lines(&[format!("{}{}", paint(&format!("    [{}] ", num[k]), "bold cyan"), paint(&label, if *k != "0" { "bold" } else { "red" }))]);
            }
        }
        print_lines(&[String::new()]);
        let c = ask("เลือกเมนู:")?;
        let key = num.iter().find(|(_, v)| **v == c.trim()).map(|(k, _)| k.to_string()).unwrap_or(c.clone());
        let res = match key.as_str() {
            "1" => menu_start(cfg, hook), "2" => menu_status(cfg), "3" => menu_settings(cfg), "4" => menu_scan(cfg), "5" => menu_cookie_hub(cfg),
            "6" => menu_auto(cfg), "7" => menu_webhook(cfg, hook), "8" => menu_social(cfg), "9" => menu_open_all(cfg), "10" => menu_list(cfg),
            "11" => menu_update(), "12" => menu_bench(cfg), "13" => menu_tools(cfg), "14" => menu_extra(cfg), "16" => menu_doctor(cfg),
            "15" => { toggle_language(cfg); Ok(()) }
            "0" => { say("ลาก่อน!", "cyan"); return Ok(()); }
            o if o.eq_ignore_ascii_case("l") || o.eq_ignore_ascii_case("lang") => { toggle_language(cfg); Ok(()) }
            _ => Ok(()),
        };
        res?;
    }
}

fn main() {
    install_sigint();
    getenv_path_fix();
    detect_root();
    let cfg: Cfg = Arc::new(Config::new());
    STREAMER.store(cfg.b("ui.streamer_mode"), std::sync::atomic::Ordering::Relaxed);
    tr::set_lang_en(cfg.s("ui.lang") == "en");
    tr::load_lang_override();
    setup_logging();
    for c in roblox::read_cookies() { add_secret(&c); }
    add_secret(&cfg.s("remote.bot_token"));
    let args: Vec<String> = std::env::args().skip(1).map(|a| a.to_lowercase()).collect();
    match args.first().map(|s| s.as_str()) {
        Some("update") | Some("--update") | Some("-u") => std::process::exit(if run_update() != "error" { 0 } else { 1 }),
        Some("watch") | Some("--watch") | Some("watchdog") => std::process::exit(run_watchdog()),
        Some("export-lang") | Some("--export-lang") => {
            match tr::export_lang() { Ok(p) => say(&format!("เขียนไฟล์คำแปลแล้ว: {} (แก้ได้ แล้วเปิดโปรแกรมใหม่)", p), ""), Err(e) => say(&format!("เขียนไม่ได้: {}", e), "red") }
            std::process::exit(0);
        }
        Some("rollback") | Some("--rollback") => { say("เวอร์ชัน Rust ไม่มีไฟล์ .bak ให้ย้อนกลับ (ใช้ไบนารีเดิมที่เก็บไว้เอง)", "yellow"); std::process::exit(1); }
        _ => {}
    }
    let hook = Arc::new(Hook::new(cfg.clone()));
    if run(&cfg, &hook).is_err() { clear_intr(); say("\nออกจากโปรแกรม", "cyan"); }
}
