//! A tiny file logger: %LOCALAPPDATA%\com.undertone.player\undertone.log (kept small).

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

struct FileLog(Mutex<Option<std::fs::File>>);

impl log::Log for FileLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        // Our own messages down to debug; libraries only when something is wrong.
        if m.target().starts_with("undertone") {
            true
        } else {
            m.level() <= log::Level::Warn
        }
    }
    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let line = format!(
            "{} {:<5} {}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            r.level(),
            sites_only(&r.args().to_string())
        );
        if cfg!(debug_assertions) {
            eprint!("{line}");
        }
        if let Some(f) = self.0.lock().unwrap().as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }
    fn flush(&self) {}
}

/// Cuts every web address in a message down to its site. A private feed's address, and
/// the address of each of its episodes, carries the subscriber's key; the log is what
/// people are asked to attach to a bug report, and an error can end up on screen over a
/// game that is being streamed. "https://example.com/feed/SECRET?x=1" becomes
/// "https://example.com/…".
pub fn sites_only(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    // (Lower case only to find them by; it has the same length, letter for letter.)
    let lower = s.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = ["https://", "http://"].iter().filter_map(|p| lower[at..].find(p)).min() {
        let start = at + i;
        let scheme = if lower[start..].starts_with("https://") { 8 } else { 7 };
        out.push_str(&s[at..start + scheme]);
        let rest = &s[start + scheme..];
        // The address is taken to run to the next space or double quote. A bracket or
        // an apostrophe can be part of one, and whatever came after it would be kept.
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>')).unwrap_or(rest.len());
        // Punctuation at its very end belongs to the sentence around it: "(https://a.example/b)."
        let address = rest[..end].trim_end_matches([')', ']', '}', '\'', ',', '.', ';', ':', '!', '?']);
        let site_end = address.find(['/', '?', '#']).unwrap_or(address.len());
        // A name and password before the site go too.
        let site = &address[..site_end];
        out.push_str(site.rsplit('@').next().unwrap_or(site));
        if site_end < address.len() {
            out.push_str("/…");
        }
        out.push_str(&rest[address.len()..end]);
        at = start + scheme + end;
    }
    out.push_str(&s[at..]);
    out
}

/// Logs written before addresses were cut down are cut down where they lie, once.
fn tidy_old(path: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let tidy = sites_only(&text);
    if tidy != text {
        let _ = std::fs::write(path, tidy);
    }
}

pub fn init(dir: PathBuf) {
    let path = dir.join("undertone.log");
    if std::fs::metadata(&path).map(|m| m.len() > 2_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join("undertone.old.log"));
    }
    tidy_old(&path);
    tidy_old(&dir.join("undertone.old.log"));
    let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok();
    let logger = Box::leak(Box::new(FileLog(Mutex::new(file))));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
    }
}

#[cfg(test)]
mod tests {
    use super::sites_only;

    #[test]
    fn addresses_are_cut_down_to_their_site() {
        assert_eq!(sites_only("feed https://example.com/private/abc123?token=xyz failed: timed out"), "feed https://example.com/… failed: timed out");
        assert_eq!(
            sites_only("error sending request for url (https://cdn.example.org/e/1.mp3?auth=K): connection reset"),
            "error sending request for url (https://cdn.example.org/…): connection reset"
        );
        assert_eq!(sites_only("http://user:secret@host.example:8080/a/b and https://b.example"), "http://host.example:8080/… and https://b.example");
        assert_eq!(sites_only("nothing to cut: 3 of 4 feeds, 12:30"), "nothing to cut: 3 of 4 feeds, 12:30");
        assert_eq!(sites_only("Señor https://é.example/ñ/secret done"), "Señor https://é.example/… done");
        assert_eq!(sites_only("ends with https://"), "ends with https://");
        // Brackets and apostrophes inside an address don't end it.
        assert_eq!(sites_only("at http://[::1]:8080/feed?token=PRIVATE now"), "at http://[::1]:8080/… now");
        assert_eq!(sites_only("see https://example.test/show(1)/PRIVATE."), "see https://example.test/….");
        assert_eq!(sites_only("it's https://example.test/o'neil/PRIVATE, then"), "it's https://example.test/…, then");
        assert_eq!(sites_only("HTTPS://Example.test/PRIVATE and (http://b.example)"), "HTTPS://Example.test/… and (http://b.example)");
        assert_eq!(sites_only("{\"url\":\"https://a.example/k/PRIVATE\"}"), "{\"url\":\"https://a.example/…\"}");
    }
}
