//! UI language (TH / EN). The English table is embedded from data/en.json (extracted from rejoin.py);
//! BASE/lang_en.json can override entries. Same lookup order as the Python tr().
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

static LANG_EN: AtomicBool = AtomicBool::new(false);
pub fn set_lang_en(on: bool) {
    LANG_EN.store(on, Ordering::Relaxed);
}
pub fn lang_en() -> bool {
    LANG_EN.load(Ordering::Relaxed)
}

struct Tpl {
    rx: Regex,
    english: String,
    chunk: String,
    specs: Vec<String>,
}
struct State {
    en: Vec<(String, String)>,
    map: HashMap<String, String>,
    tpl: Vec<Tpl>,
    frag: Vec<(String, String)>,
    built: bool,
    cache: HashMap<String, String>,
}
static ST: OnceLock<Mutex<State>> = OnceLock::new();

fn spec_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"%%|%[-+ #0]*\d*(?:\.\d+)?[sdif]").unwrap())
}
fn thai_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new("[\u{0e00}-\u{0e7f}]+").unwrap())
}
fn state() -> &'static Mutex<State> {
    ST.get_or_init(|| {
        let raw: Value = serde_json::from_str(include_str!("../data/en.json")).unwrap_or(Value::Null);
        let mut en = vec![];
        let mut map = HashMap::new();
        if let Some(o) = raw.as_object() {
            for (k, v) in o {
                if let Some(s) = v.as_str() {
                    en.push((k.clone(), s.to_string()));
                    map.insert(k.clone(), s.to_string());
                }
            }
        }
        Mutex::new(State { en, map, tpl: vec![], frag: vec![], built: false, cache: HashMap::new() })
    })
}

fn build(st: &mut State) {
    st.tpl.clear();
    st.frag.clear();
    let sr = spec_rx();
    for (k, v) in &st.en {
        let parts: Vec<&str> = sr.split(k).collect();
        let specs: Vec<&str> = sr.find_iter(k).map(|m| m.as_str()).collect();
        if specs.iter().any(|s| *s != "%%") {
            let mut rx = String::from("(?s)^");
            for (i, p) in parts.iter().enumerate() {
                rx.push_str(&regex::escape(p));
                if let Some(s) = specs.get(i) {
                    if *s == "%s" { rx.push_str("(.*?)"); }
                    else if *s == "%%" { rx.push('%'); }
                    else if s.ends_with('d') || s.ends_with('i') { rx.push_str(r"(-?\d+)"); }
                    else { rx.push_str(r"(-?\d+(?:\.\d+)?)"); }
                }
            }
            rx.push('$');
            if let Ok(re) = Regex::new(&rx) {
                let chunk = parts.iter().max_by_key(|p| p.chars().count()).map(|s| s.to_string()).unwrap_or_default();
                st.tpl.push(Tpl { rx: re, english: v.clone(), chunk, specs: specs.iter().filter(|s| **s != "%%").map(|s| s.to_string()).collect() });
            }
        } else if k.as_str() != k.trim() || k.trim_end().ends_with(':') {
            st.frag.push((k.clone(), v.clone()));
        }
    }
    st.tpl.sort_by_key(|t| std::cmp::Reverse(t.chunk.chars().count()));
    st.frag.sort_by_key(|t| std::cmp::Reverse(t.0.chars().count()));
    st.built = true;
}

fn has_thai(s: &str) -> bool {
    s.chars().any(|c| ('\u{0e00}'..='\u{0e7f}').contains(&c))
}

fn tr_raw(st: &mut State, s: &str) -> String {
    if s.is_empty() || !has_thai(s) {
        return s.to_string();
    }
    if let Some(r) = st.map.get(s) {
        return r.clone();
    }
    let core = s.trim_end_matches(|c| c == ' ' || c == ':' || c == '?' || c == '\n' || c == '\t');
    if core != s {
        if let Some(r) = st.map.get(core) {
            return format!("{}{}", r, &s[core.len()..]);
        }
    }
    if !st.built {
        build(st);
    }
    // placeholder templates
    let mut hit: Option<(String, Vec<String>, Vec<String>)> = None;
    for t in &st.tpl {
        if s.contains(&t.chunk) {
            if let Some(m) = t.rx.captures(s) {
                let groups: Vec<String> = (1..m.len()).map(|i| m.get(i).map_or(String::new(), |g| g.as_str().to_string())).collect();
                hit = Some((t.english.clone(), t.specs.clone(), groups));
                break;
            }
        }
    }
    if let Some((english, specs, groups)) = hit {
        let mut idx = 0usize;
        let mut out = String::new();
        let mut last = 0usize;
        for m in spec_rx().find_iter(&english) {
            out.push_str(&english[last..m.start()]);
            last = m.end();
            if m.as_str() == "%%" {
                out.push('%');
            } else {
                let sp = specs.get(idx).cloned();
                let g = groups.get(idx).cloned().unwrap_or_default();
                idx += 1;
                if sp.as_deref() == Some("%s") { out.push_str(&tr_raw(st, &g)); } else { out.push_str(&g); }
            }
        }
        out.push_str(&english[last..]);
        return out;
    }
    let mut s = s.to_string();
    let frags = st.frag.clone();
    for (k, v) in &frags {
        if s.contains(k.as_str()) {
            s = s.replace(k.as_str(), v);
        }
    }
    thai_rx().replace_all(&s, |m: &regex::Captures| st.map.get(&m[0]).cloned().unwrap_or_else(|| m[0].to_string())).to_string()
}

/// Thai text -> English when the English UI is on (anything without a translation stays as it is).
pub fn tr(s: &str) -> String {
    if !lang_en() {
        return s.to_string();
    }
    let mut st = state().lock().unwrap();
    if let Some(r) = st.cache.get(s) {
        return r.clone();
    }
    let r = tr_raw(&mut st, s);
    if st.cache.len() > 4000 {
        st.cache.clear();
    }
    st.cache.insert(s.to_string(), r.clone());
    r
}

/// Merge BASE/lang_en.json (user-editable {Thai: English}) over the built-in table. Returns the number of entries.
pub fn load_lang_override() -> usize {
    let p = crate::util::paths().base.join("lang_en.json");
    let Ok(txt) = std::fs::read_to_string(&p) else { return 0 };
    let Ok(Value::Object(o)) = serde_json::from_str::<Value>(&txt) else { return 0 };
    let mut st = state().lock().unwrap();
    let mut n = 0;
    for (k, v) in o {
        if let Some(vs) = v.as_str() {
            if let Some(e) = st.en.iter_mut().find(|(ek, _)| *ek == k) { e.1 = vs.to_string(); } else { st.en.push((k.clone(), vs.to_string())); }
            st.map.insert(k, vs.to_string());
            n += 1;
        }
    }
    st.built = false;
    st.cache.clear();
    n
}

/// Write every built-in translation to BASE/lang_en.json.
pub fn export_lang() -> std::io::Result<String> {
    let p = crate::util::paths().base.join("lang_en.json");
    let st = state().lock().unwrap();
    let mut m = serde_json::Map::new();
    for (k, v) in &st.en {
        m.insert(k.clone(), Value::String(v.clone()));
    }
    std::fs::write(&p, serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default())?;
    Ok(p.to_string_lossy().to_string())
}
