//! HTTPS through the system `curl` (shipped with Windows 10+, macOS and Linux).
//! Everything, including secrets, goes in on stdin, so nothing shows up in the process list.
use crate::Res;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Http { gap: Duration, last: Option<Instant> }

pub(crate) fn quote(s: &str) -> Res<String> {
    if s.chars().any(|c| c.is_control()) { return Err("control character in request".into()); }
    Ok(format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// Secrets may only travel over TLS, or to this machine for tests.
pub fn check_url(u: &str) -> Res<()> {
    if u.starts_with("https://") || u.starts_with("http://127.0.0.1:") { Ok(()) } else { Err(format!("refusing non-HTTPS url {u}")) }
}

pub fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Run curl with its whole configuration on stdin and return what it printed.
pub(crate) fn run_curl(cfg: &str) -> Res<String> {
    // `-q` first: ignore any personal curl config.
    let mut ch = Command::new("curl").args(["-q", "-K", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
        .map_err(|e| format!("cannot start curl: {e}"))?;
    ch.stdin.take().unwrap().write_all(cfg.as_bytes()).map_err(|e| e.to_string())?;
    let o = ch.wait_with_output().map_err(|e| e.to_string())?;
    if !o.status.success() { return Err(format!("curl: {}", String::from_utf8_lossy(&o.stderr).trim())); }
    String::from_utf8(o.stdout).map_err(|_| "response is not UTF-8".into())
}

impl Http {
    pub fn new(per_second: f64) -> Http { Http { gap: Duration::from_secs_f64(1.0 / per_second), last: None } }

    fn once(&mut self, url: &str, headers: &[(&str, &str)], form: Option<&str>) -> Res<(u32, String)> {
        check_url(url)?;
        if let Some(l) = self.last { std::thread::sleep(self.gap.saturating_sub(l.elapsed())); }
        self.last = Some(Instant::now());
        let mut cfg = format!("url = {}\n", quote(url)?);
        for (k, v) in headers { cfg += &format!("header = {}\n", quote(&format!("{k}: {v}"))?); }
        if let Some(f) = form { cfg += &format!("data = {}\n", quote(f)?); }
        cfg += "silent\nshow-error\nmax-time = 60\nwrite-out = \"\\n%{http_code}\"\n";
        let s = run_curl(&cfg)?;
        let (body, code) = s.rsplit_once('\n').ok_or("no status from curl")?;
        Ok((code.trim().parse().map_err(|_| "bad status")?, body.to_string()))
    }

    /// Read-only request with retries for throttling, server errors and dropped connections.
    pub fn get(&mut self, url: &str, headers: &[(&str, &str)]) -> Res<(u32, String)> { self.retry(url, headers, None) }
    /// Used only to obtain an access token.
    pub fn post_form(&mut self, url: &str, form: &str) -> Res<(u32, String)> { self.retry(url, &[], Some(form)) }

    fn retry(&mut self, url: &str, headers: &[(&str, &str)], form: Option<&str>) -> Res<(u32, String)> {
        let mut wait = 1;
        loop {
            let r = self.once(url, headers, form);
            let again = matches!(&r, Err(e) if e.starts_with("curl:")) || matches!(&r, Ok((c, _)) if *c == 429 || *c >= 500);
            if !again || wait > 8 { return r; }
            std::thread::sleep(Duration::from_secs(wait));
            wait *= 2;
        }
    }
}
