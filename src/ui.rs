//! Terminal UI: styles, tables, panels, prompts, raw keyboard input and the live panel loop
//! (replacement for Python's rich + termios code).
use crate::tr::tr;
use crate::util::*;
use std::io::Write;
use unicode_width::UnicodeWidthChar;
use std::time::Instant;

// ---------------------------------------------------------------- styles
pub fn is_tty() -> bool {
    unsafe { libc::isatty(1) == 1 }
}
fn ansi(style: &str) -> String {
    let mut codes = vec![];
    for t in style.split_whitespace() {
        match t {
            "bold" => codes.push("1"), "dim" => codes.push("2"), "blink" => codes.push("5"),
            "red" => codes.push("31"), "green" => codes.push("32"), "yellow" => codes.push("33"),
            "blue" => codes.push("34"), "magenta" => codes.push("35"), "cyan" => codes.push("36"),
            "white" => codes.push("37"), _ => {}
        }
    }
    if codes.is_empty() { String::new() } else { format!("\x1b[{}m", codes.join(";")) }
}
pub fn paint(text: &str, style: &str) -> String {
    let a = ansi(style);
    if a.is_empty() || !is_tty() { text.to_string() } else { format!("{}{}\x1b[0m", a, text) }
}
pub fn cw(c: char) -> usize {
    c.width().unwrap_or(0)
}
pub fn width(s: &str) -> usize {
    s.chars().map(cw).sum()
}
pub fn term_size() -> (usize, usize) {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
            return (ws.ws_col as usize, ws.ws_row as usize);
        }
    }
    let c = std::env::var("COLUMNS").ok().and_then(|v| v.parse().ok()).unwrap_or(80);
    let l = std::env::var("LINES").ok().and_then(|v| v.parse().ok()).unwrap_or(24);
    (c, l)
}
pub fn out(s: &str) {
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(s.as_bytes());
    let _ = o.flush();
}
pub fn print_lines(lines: &[String]) {
    let mut s = String::new();
    for l in lines {
        s.push_str(l);
        s.push('\n');
    }
    out(&s);
}

// ---------------------------------------------------------------- cells / wrapping
#[derive(Clone, Debug)]
pub struct Cell {
    pub text: String,
    pub style: String,
}
impl From<&str> for Cell { fn from(s: &str) -> Cell { Cell { text: s.to_string(), style: String::new() } } }
impl From<String> for Cell { fn from(s: String) -> Cell { Cell { text: s, style: String::new() } } }
impl From<&String> for Cell { fn from(s: &String) -> Cell { Cell { text: s.clone(), style: String::new() } } }
pub fn cs(text: &str, style: &str) -> Cell {
    Cell { text: text.to_string(), style: style.to_string() }
}
pub fn onoff(v: bool) -> Cell {
    if v { cs("เปิด", "bold green") } else { cs("ปิด", "bold red") }
}
#[macro_export]
macro_rules! cells { ($($x:expr),* $(,)?) => { vec![$($crate::ui::Cell::from($x)),*] } }

/// Hard-wrap by display width (a '\n' always breaks).
pub fn wrap(text: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let mut out = vec![];
    for line in text.split('\n') {
        let mut cur = String::new();
        let mut cwid = 0;
        for ch in line.chars() {
            let x = cw(ch);
            if cwid + x > w && cwid > 0 {
                out.push(std::mem::take(&mut cur));
                cwid = 0;
            }
            cur.push(ch);
            cwid += x;
        }
        out.push(cur);
    }
    out
}
fn pad_to(s: &str, w: usize) -> String {
    let sw = width(s);
    format!("{}{}", s, " ".repeat(w.saturating_sub(sw)))
}
fn truncate_ellipsis(s: &str, w: usize) -> String {
    if width(s) <= w { return s.to_string(); }
    let mut o = String::new();
    let mut c = 0;
    for ch in s.chars() {
        if c + cw(ch) + 1 > w { break; }
        o.push(ch);
        c += cw(ch);
    }
    o.push('…');
    o
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind { Rounded, Simple, Heavy }

pub struct Table {
    pub title: String,
    pub cols: Vec<(String, String)>, // header, column style
    pub rows: Vec<Vec<Cell>>,
    pub kind: Kind,
    pub expand: bool,
}
impl Table {
    pub fn new(title: &str, kind: Kind) -> Table {
        Table { title: title.to_string(), cols: vec![], rows: vec![], kind, expand: false }
    }
    pub fn expand(mut self) -> Table { self.expand = true; self }
    pub fn cols(mut self, hs: &[&str]) -> Table {
        for h in hs { self.cols.push((h.to_string(), String::new())); }
        self
    }
    pub fn col_style(mut self, h: &str, style: &str) -> Table { self.cols.push((h.to_string(), style.to_string())); self }
    pub fn row(&mut self, cells: Vec<Cell>) { self.rows.push(cells); }
    pub fn print(&self) { print_lines(&self.render()); }
    pub fn render(&self) -> Vec<String> {
        let (tw, _) = term_size();
        let n = self.cols.len().max(1);
        let headers: Vec<String> = self.cols.iter().map(|(h, _)| tr(h)).collect();
        let overhead = match self.kind { Kind::Rounded => 3 * n + 1, _ => 2 * n };
        let mut w: Vec<usize> = headers.iter().map(|h| h.split('\n').map(width).max().unwrap_or(0)).collect();
        w.resize(n, 0);
        for r in &self.rows {
            for (i, c) in r.iter().enumerate().take(n) {
                let t = tr(&c.text);
                w[i] = w[i].max(t.split('\n').map(width).max().unwrap_or(0));
            }
        }
        let avail = tw.saturating_sub(overhead).max(n * 3);
        let mut tot: usize = w.iter().sum();
        while tot > avail {
            let (mi, _) = w.iter().enumerate().max_by_key(|(_, x)| **x).unwrap();
            if w[mi] <= 3 { break; }
            w[mi] -= 1;
            tot -= 1;
        }
        if self.expand && tot < avail && tot > 0 {
            let extra = avail - tot;
            let mut given = 0;
            for i in 0..n {
                let add = extra * w[i] / tot;
                w[i] += add;
                given += add;
            }
            w[n - 1] += extra - given;
        }
        let mut lines: Vec<String> = vec![];
        let total_w: usize = w.iter().sum::<usize>() + overhead;
        if !self.title.is_empty() {
            let t = tr(&self.title);
            let tl = width(&t);
            let left = total_w.saturating_sub(tl) / 2;
            lines.push(format!("{}{}", " ".repeat(left), paint(&t, "italic")));
        }
        let hl = |ch: &str| -> String { w.iter().map(|x| ch.repeat(x + 2)).collect::<Vec<_>>().join("") };
        let mk_row = |cells: Vec<(Vec<String>, String)>, hstyle: &str| -> Vec<String> {
            let h = cells.iter().map(|c| c.0.len()).max().unwrap_or(1).max(1);
            let mut res = vec![];
            for li in 0..h {
                let mut s = String::new();
                if self.kind == Kind::Rounded { s.push_str("│"); }
                for (i, (cl, st)) in cells.iter().enumerate() {
                    let txt = cl.get(li).cloned().unwrap_or_default();
                    let st2 = if !hstyle.is_empty() { hstyle.to_string() } else { st.clone() };
                    let padded = pad_to(&txt, w[i]);
                    s.push(' ');
                    s.push_str(&paint(&padded, &st2));
                    s.push(' ');
                    if self.kind == Kind::Rounded { s.push_str("│"); }
                }
                res.push(s);
            }
            res
        };
        match self.kind {
            Kind::Rounded => {
                let seg = |l: &str, m: &str, r: &str| -> String {
                    format!("{}{}{}", l, w.iter().map(|x| "─".repeat(x + 2)).collect::<Vec<_>>().join(m), r)
                };
                lines.push(seg("╭", "┬", "╮"));
                if !self.cols.is_empty() {
                    let hc: Vec<(Vec<String>, String)> = (0..n).map(|i| (wrap(&headers[i], w[i]), String::new())).collect();
                    lines.extend(mk_row(hc, "bold cyan"));
                    lines.push(seg("├", "┼", "┤"));
                }
                for r in &self.rows {
                    let rc: Vec<(Vec<String>, String)> = (0..n).map(|i| {
                        let c = r.get(i).cloned().unwrap_or(Cell { text: String::new(), style: String::new() });
                        let st = if c.style.is_empty() { self.cols.get(i).map(|x| x.1.clone()).unwrap_or_default() } else { c.style.clone() };
                        (wrap(&tr(&c.text), w[i]), st)
                    }).collect();
                    lines.extend(mk_row(rc, ""));
                }
                lines.push(seg("╰", "┴", "╯"));
            }
            _ => {
                if !self.cols.is_empty() {
                    let hc: Vec<(Vec<String>, String)> = (0..n).map(|i| (wrap(&headers[i], w[i]), String::new())).collect();
                    lines.extend(mk_row(hc, "bold cyan"));
                    lines.push(hl(if self.kind == Kind::Heavy { "━" } else { "─" }));
                }
                for r in &self.rows {
                    let rc: Vec<(Vec<String>, String)> = (0..n).map(|i| {
                        let c = r.get(i).cloned().unwrap_or(Cell { text: String::new(), style: String::new() });
                        let st = if c.style.is_empty() { self.cols.get(i).map(|x| x.1.clone()).unwrap_or_default() } else { c.style.clone() };
                        (wrap(&tr(&c.text), w[i]), st)
                    }).collect();
                    lines.extend(mk_row(rc, ""));
                }
            }
        }
        lines
    }
}

/// A span line: Vec<(text, style)>.
pub type Spans = Vec<(String, String)>;
fn render_spans(spans: &Spans, w: usize, do_wrap: bool) -> Vec<String> {
    // split into logical lines on '\n'
    let mut logical: Vec<Spans> = vec![vec![]];
    for (t, st) in spans {
        let mut first = true;
        for part in t.split('\n') {
            if !first { logical.push(vec![]); }
            first = false;
            if !part.is_empty() { logical.last_mut().unwrap().push((part.to_string(), st.clone())); }
        }
    }
    let mut res = vec![];
    for line in logical {
        let mut cur = String::new();
        let mut cwid = 0usize;
        let mut done = false;
        for (t, st) in &line {
            let mut chunk = String::new();
            for ch in t.chars() {
                let x = cw(ch);
                if cwid + x > w {
                    if do_wrap {
                        if !chunk.is_empty() { cur.push_str(&paint(&chunk, st)); chunk.clear(); }
                        res.push(format!("{}{}", cur, " ".repeat(w.saturating_sub(cwid))));
                        cur = String::new();
                        cwid = 0;
                    } else {
                        // no-wrap: ellipsis
                        let mut keep = chunk.clone();
                        while cwid + 1 > w && !keep.is_empty() { let l = keep.pop().unwrap(); cwid -= cw(l); }
                        cur.push_str(&paint(&keep, st));
                        cur.push('…');
                        cwid += 1;
                        chunk.clear();
                        done = true;
                        break;
                    }
                }
                chunk.push(ch);
                cwid += x;
            }
            if !chunk.is_empty() { cur.push_str(&paint(&chunk, st)); }
            if done { break; }
        }
        res.push(format!("{}{}", cur, " ".repeat(w.saturating_sub(cwid))));
    }
    res
}
pub fn panel(content: &Spans, title: &str, border: &str, do_wrap: bool) -> Vec<String> {
    let (tw, _) = term_size();
    let inner = tw.saturating_sub(4).max(10);
    let body = render_spans(&content.iter().map(|(t, s)| (tr(t), s.clone())).collect(), inner, do_wrap);
    let mut lines = vec![];
    let t = tr(title);
    let top = if t.is_empty() {
        format!("╭{}╮", "─".repeat(tw.saturating_sub(2)))
    } else {
        let tl = width(&t) + 2;
        let rest = tw.saturating_sub(2 + tl);
        let l = rest / 2;
        format!("╭{} {} {}╮", "─".repeat(l), t, "─".repeat(rest - l))
    };
    lines.push(paint(&top, border));
    for b in body {
        lines.push(format!("{} {} {}", paint("│", border), b, paint("│", border)));
    }
    lines.push(paint(&format!("╰{}╯", "─".repeat(tw.saturating_sub(2))), border));
    lines
}

// ---------------------------------------------------------------- printing / prompts
pub fn say(s: &str, style: &str) {
    print_lines(&[paint(&scrub(&tr(s)), style)]);
}
pub fn sayn(s: &str) {
    say(s, "");
}
/// Read one line from fd 0 (cooked mode). None = EOF. Err(Intr) on Ctrl+C.
pub fn read_line_fd() -> R<Option<String>> {
    let mut buf: Vec<u8> = vec![];
    loop {
        let mut b = [0u8; 1];
        let n = unsafe { libc::read(0, b.as_mut_ptr() as *mut libc::c_void, 1) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                check_intr()?;
                continue;
            }
            return Ok(None);
        }
        if n == 0 {
            if buf.is_empty() { return Ok(None); }
            break;
        }
        if b[0] == b'\n' { break; }
        buf.push(b[0]);
    }
    check_intr()?;
    Ok(Some(String::from_utf8_lossy(&buf).trim_end_matches('\r').to_string()))
}
pub fn ask_d(prompt: &str, default: &str) -> R<String> {
    out(&format!("{} ", paint(&tr(prompt), "bold yellow")));
    match read_line_fd()? {
        None => Ok(if default.is_empty() { "0".to_string() } else { default.to_string() }),
        Some(v) => {
            let v = v.trim().to_string();
            Ok(if v.is_empty() { default.to_string() } else { v })
        }
    }
}
pub fn ask(prompt: &str) -> R<String> {
    ask_d(prompt, "")
}
pub fn confirm(prompt: &str) -> R<bool> {
    let v = ask(&format!("{} (y/N)", tr(prompt)))?.to_lowercase();
    Ok(["y", "yes", "ใช่"].contains(&v.as_str()))
}
pub fn pause() -> R<()> {
    ask("กด Enter เพื่อกลับเมนู")?;
    Ok(())
}
pub fn clear_screen() {
    if is_tty() {
        out("\x1b[3J\x1b[2J\x1b[H");
    }
}

// ---------------------------------------------------------------- raw keyboard input
pub struct RawInput {
    fd: i32,
    old: Option<libc::termios>,
    pub buf: String,
    pub dirty: bool,
    cr: bool,
    pend: Vec<u8>,
}
impl RawInput {
    pub fn new() -> RawInput {
        let mut ri = RawInput { fd: -1, old: None, buf: String::new(), dirty: false, cr: false, pend: vec![] };
        unsafe {
            if libc::isatty(0) == 1 {
                let mut t: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(0, &mut t) == 0 {
                    let old = t;
                    t.c_lflag &= !(libc::ICANON | libc::ECHO);
                    t.c_cc[libc::VMIN] = 1;
                    t.c_cc[libc::VTIME] = 0;
                    if libc::tcsetattr(0, libc::TCSAFLUSH, &t) == 0 {
                        ri.fd = 0;
                        ri.old = Some(old);
                    }
                }
            }
        }
        ri
    }
    pub fn has_tty(&self) -> bool { self.fd >= 0 }
    pub fn feed(&mut self, txt: &str) -> Vec<String> {
        let chars: Vec<char> = txt.chars().collect();
        let mut lines = vec![];
        let mut i = 0;
        self.cr = false;
        while i < chars.len() {
            let ch = chars[i];
            if ch == '\x1b' {
                // skip CSI / SS3 sequences
                let mut j = i + 1;
                if j < chars.len() && chars[j] == '[' {
                    j += 1;
                    while j < chars.len() && ((chars[j] >= '0' && chars[j] <= '9') || chars[j] == ';' || chars[j] == '?') { j += 1; }
                    while j < chars.len() && (' '..='/').contains(&chars[j]) { j += 1; }
                    if j < chars.len() { j += 1; }
                    i = j;
                } else if j < chars.len() && chars[j] == 'O' {
                    i = (j + 2).min(chars.len());
                } else {
                    i += 1;
                }
                continue;
            }
            if ch == '\r' || ch == '\n' {
                if !(ch == '\n' && self.cr) {
                    lines.push(std::mem::take(&mut self.buf));
                }
                self.cr = ch == '\r';
            } else {
                self.cr = false;
                if ch == '\x7f' || ch == '\x08' { self.buf.pop(); }
                else if ch == '\x15' { self.buf.clear(); }
                else if !ch.is_control() && self.buf.chars().count() < 120 { self.buf.push(ch); }
            }
            self.dirty = true;
            i += 1;
        }
        lines
    }
    pub fn poll(&mut self, timeout: f64) -> R<Vec<String>> {
        if self.fd < 0 {
            sleep_i(timeout)?;
            return Ok(vec![]);
        }
        let mut pfd = libc::pollfd { fd: self.fd, events: libc::POLLIN, revents: 0 };
        let r = unsafe { libc::poll(&mut pfd, 1, (timeout * 1000.0) as i32) };
        check_intr()?;
        if r <= 0 { return Ok(vec![]); }
        let mut b = [0u8; 256];
        let n = unsafe { libc::read(self.fd, b.as_mut_ptr() as *mut libc::c_void, 256) };
        if n <= 0 { return Ok(vec![]); }
        self.pend.extend_from_slice(&b[..n as usize]);
        let valid = match std::str::from_utf8(&self.pend) {
            Ok(_) => self.pend.len(),
            Err(e) => e.valid_up_to(),
        };
        let s = String::from_utf8_lossy(&self.pend[..valid]).to_string();
        self.pend.drain(..valid);
        if self.pend.len() > 4 { self.pend.clear(); }
        Ok(self.feed(&s))
    }
}
impl Drop for RawInput {
    fn drop(&mut self) {
        if let Some(old) = self.old {
            unsafe { libc::tcsetattr(self.fd, libc::TCSADRAIN, &old); }
        }
    }
}

struct AltScreen(bool);
impl AltScreen {
    fn enter() -> AltScreen {
        let on = is_tty();
        if on { out("\x1b[?1049h\x1b[?25l"); }
        AltScreen(on)
    }
}
impl Drop for AltScreen {
    fn drop(&mut self) {
        if self.0 { out("\x1b[?25h\x1b[?1049l"); }
    }
}
fn draw(lines: &[String]) {
    let (_, h) = term_size();
    let take = lines.len().min(h.max(1));
    let mut s = String::from("\x1b[H");
    for (i, l) in lines.iter().take(take).enumerate() {
        s.push_str(l);
        s.push_str("\x1b[K");
        if i + 1 < take { s.push_str("\n"); }
    }
    s.push_str("\x1b[J");
    out(&s);
}
/// Live panel + typed commands. render(buf) -> lines; handler(line) returns true to quit.
pub fn run_live(render: &mut dyn FnMut(&str) -> Vec<String>, handler: &mut dyn FnMut(&str) -> bool, refresh: f64, once: bool) -> R<()> {
    let refresh = refresh.max(0.5);
    let mut ri = RawInput::new();
    if once && !ri.has_tty() {
        print_lines(&render(&ri.buf));
        return Ok(());
    }
    let _alt = AltScreen::enter();
    draw(&render(&ri.buf));
    let mut last = Instant::now();
    loop {
        let lines = ri.poll(refresh)?;
        for ln in &lines {
            if handler(ln) {
                draw(&render(&ri.buf));
                return Ok(());
            }
        }
        if !lines.is_empty() || ri.dirty || last.elapsed().as_secs_f64() >= refresh {
            ri.dirty = false;
            draw(&render(&ri.buf));
            last = Instant::now();
        }
    }
}
