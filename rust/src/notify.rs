//! Telegram alerts and e-mail, both sent through the system `curl`. Secrets are read from a local
//! file and passed on stdin, so they never appear in the process list, in logs or in error messages.
use crate::http::{encode, quote, run_curl};
use crate::{date, json, Res};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Default)]
pub struct Notify { kv: BTreeMap<String, String> }

pub fn base64(b: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 { o.push(if i <= c.len() { A[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' }); }
    }
    o
}

/// Subject as one or more encoded words; each must stay short and must not split a character.
fn subject(s: &str) -> String {
    let mut words = vec![String::new()];
    for c in s.chars() {
        if words.last().unwrap().len() + c.len_utf8() > 42 { words.push(String::new()); }
        words.last_mut().unwrap().push(c);
    }
    words.iter().map(|w| format!("=?UTF-8?B?{}?=", base64(w.as_bytes()))).collect::<Vec<_>>().join("\r\n ")
}

impl Notify {
    /// `name = value` lines; see `notify.example.txt`. A missing file simply means nothing is sent.
    pub fn open(path: &Path) -> Res<Notify> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Notify::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let kv = text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).filter(|x| !x.1.is_empty()).collect();
        Ok(Notify { kv })
    }
    fn need(&self, k: &str) -> Res<&str> { self.kv.get(k).map(String::as_str).ok_or(format!("{k} is not set in the notify file")) }
    pub fn has_telegram(&self) -> bool { self.kv.contains_key("telegram_token") }
    pub fn has_mail(&self) -> bool { self.kv.contains_key("mail_password") }

    pub fn telegram(&self, text: &str) -> Res<()> {
        let server = self.kv.get("telegram_server").map_or("https://api.telegram.org", String::as_str);
        crate::http::check_url(server)?;
        let cfg = format!("url = {}\ndata = {}\nsilent\nmax-time = 10\n", quote(&format!("{server}/bot{}/sendMessage", self.need("telegram_token")?))?,
            quote(&format!("chat_id={}&text={}", encode(self.need("telegram_chat")?), encode(text)))?);
        let out = run_curl(&cfg).map_err(|_| "Telegram could not be reached")?;
        let j = json::parse(&out).map_err(|_| "Telegram gave an unreadable answer")?;
        if *j.get("ok") == json::Json::Bool(true) { Ok(()) } else { Err(format!("Telegram refused the message: {}", j.get("description").text().unwrap_or("no reason given"))) }
    }

    /// Send an alert if Telegram is set up. A failed alert is printed and never stops trading.
    pub fn alert(&self, text: &str) {
        if self.has_telegram() { if let Err(e) = self.telegram(text) { println!("(alert not sent: {e})"); } }
    }

    pub fn mail(&self, title: &str, html: &str, scratch: &Path) -> Res<()> {
        let server = self.kv.get("mail_server").map_or("smtps://smtp.gmail.com:465", String::as_str);
        if !server.starts_with("smtps://") && !server.starts_with("smtp://127.0.0.1:") { return Err("mail_server must start with smtps://".into()); }
        let (user, to) = (self.need("mail_user")?, self.need("mail_to")?);
        // Google shows app passwords in groups of four; the spaces are not part of it.
        let pass = self.need("mail_password")?.replace(' ', "");
        for a in [user, to] { if !a.contains('@') || a.contains(|c: char| c.is_whitespace() || "<>,\"".contains(c)) { return Err("mail_user and mail_to must each be one plain address".into()); } }
        let body = base64(html.as_bytes());
        let lines: Vec<&str> = body.as_bytes().chunks(76).map(|c| std::str::from_utf8(c).unwrap()).collect();
        let msg = format!("From: <{user}>\r\nTo: <{to}>\r\nSubject: {}\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n", subject(title), rfc2822(), lines.join("\r\n"));
        if let Some(d) = scratch.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
        std::fs::write(scratch, msg).map_err(|e| e.to_string())?;
        let cfg = format!("url = {}\nuser = {}\nmail-from = {}\nmail-rcpt = {}\nupload-file = {}\nsilent\nshow-error\nmax-time = 60\n", quote(server)?, quote(&format!("{user}:{pass}"))?,
            quote(&format!("<{user}>"))?, quote(&format!("<{to}>"))?, quote(&scratch.to_string_lossy())?);
        let r = run_curl(&cfg);
        let _ = std::fs::remove_file(scratch);
        r.map(|_| ()).map_err(|e| if e.contains("(67)") { "the mail server refused the login. Use a Google app password, not your normal password.".into() } else { format!("mail not sent: {e}") })
    }
}

fn rfc2822() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let day = s.div_euclid(86400);
    let (d, t) = (date::from_days(day), s.rem_euclid(86400));
    let w = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][day.rem_euclid(7) as usize];
    let m = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(d / 100 % 100) as usize - 1];
    format!("{w}, {:02} {m} {} {:02}:{:02}:{:02} +0000", d % 100, d / 10000, t / 3600, t / 60 % 60, t % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encodings() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("한글", "7ZWc6riA")] { assert_eq!(base64(a.as_bytes()), b); }
        assert!(subject(&"가".repeat(40)).split("\r\n ").all(|w| w.len() <= 75));
    }
}
