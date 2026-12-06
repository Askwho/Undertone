//! Finds the audiobooks in the library folders and works out what each one is.
//!
//! Nothing is copied or moved: a book is a list of audio files where they already are.
//! Real folders are untidy, so the scanner reads tags and chapters (probe.rs) and then
//! decides, in this order:
//!
//! - what is the same recording twice (two copies of a file under different names);
//! - which files are parts of one book (the same album with track numbers, or names that
//!   differ only in "Book 2", "Part 3 of 4" and the like);
//! - which folders of loose MP3s are a book, one chapter to a file;
//! - which folders are a private podcast feed kept on this PC (`feed.xml` beside `ep/`),
//!   whose episodes are the chapters of a book still being made;
//! - which books share a shelf (a series tag, or one folder holding several books);
//! - and what should stay off the shelf unless asked for: review clips, samples, pilots
//!   of books that are there in full, and older copies. Those are hidden, with the
//!   reason, never dropped.

pub use crate::probe::Probe;
use crate::catalog::{Catalog, Series};
use crate::probe;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering as Atomic};
use std::sync::Mutex;

#[derive(Clone, Debug, Default)]
pub struct ScannedFile {
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub duration: f64,
    pub title: String,
}

#[derive(Clone, Debug, Default)]
pub struct ScannedChapter {
    pub file_idx: usize,
    pub start: f64,
    pub title: String,
}

#[derive(Clone, Debug, Default)]
pub struct ScannedBook {
    /// What makes it the same book next time: its first file, or its folder.
    pub key: String,
    pub source: &'static str,
    pub title: String,
    pub author: String,
    pub narrator: String,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub edition: Option<String>,
    /// The strand of its series it belongs to (Discworld's "The Witches"), when known.
    pub thread: Option<String>,
    /// The year it first came out, when the catalogue knows.
    pub year: Option<i32>,
    /// What it is a recording of, for finding its other editions: its title, normalised.
    pub work: String,
    pub folder: String,
    pub cover: Option<String>,
    pub files: Vec<ScannedFile>,
    pub chapters: Vec<ScannedChapter>,
    pub duration: f64,
    pub mtime: i64,
    /// Set when the book is kept off the shelf, saying why.
    pub hidden_reason: Option<String>,
    /// The folder directly under the library folder that it came from.
    pub(crate) top: Option<String>,
    /// That folder's full path, lower case: books with the same one are neighbours.
    pub(crate) top_key: Option<String>,
    /// A number at the front of its file name, when its neighbours have one too.
    pub(crate) name_index: Option<f64>,
    pub(crate) extras: bool,
    pub(crate) pilot: bool,
    /// How well described it is (tags, cover), for choosing between copies.
    pub(crate) quality: u32,
}

pub struct Scan {
    pub books: Vec<ScannedBook>,
    /// Every audio file read, for the cache: (path, size, mtime, what it said).
    pub seen: Vec<(String, u64, i64, Probe)>,
    pub unreadable: usize,
}

const AUDIO: [&str; 8] = ["m4b", "m4a", "mp3", "flac", "ogg", "oga", "wav", "mp4"];
const IMAGES: [&str; 4] = ["jpg", "jpeg", "png", "webp"];
/// Folders that hold the makings of a book rather than the book.
const EXTRAS: [&str; 24] = [
    "review", "reviews", "store", "sample", "samples", "casting_clips", "casting clips", "clips", "extras", "extra",
    "old", "archive", "archived", "draft", "drafts", "temp", "tmp", "backup", "backups", "wip", "auditions", "v1", "v2", "v3",
];
/// Folder names that say what is inside, not what the book is called.
const GENERIC: [&str; 9] = ["mp3", "mp3s", "audio", "chapters", "ep", "episodes", "files", "public", "feed"];
const KEYWORDS: [&str; 9] = ["book", "books", "vol", "volume", "part", "pt", "disc", "cd", "bk"];

// ---------- words and numbers ----------

fn lower_ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

fn name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

/// Underscores to spaces, runs of spaces to one.
fn tidy(s: &str) -> String {
    s.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn roman(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 7 {
        return None;
    }
    let mut total = 0i32;
    let mut prev = 0i32;
    for c in s.chars().rev() {
        let v = match c.to_ascii_lowercase() {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            _ => return None,
        };
        total += if v < prev { -v } else { v };
        prev = prev.max(v);
    }
    (total > 0).then_some(total as u32)
}

fn number_word(s: &str) -> Option<u32> {
    const WORDS: [&str; 12] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    WORDS.iter().position(|w| w.eq_ignore_ascii_case(s)).map(|i| i as u32 + 1)
}

/// A number as it follows "Book" or "Part": digits, a Roman numeral, or a word.
fn counted(s: &str) -> Option<u32> {
    s.parse().ok().or_else(|| roman(s)).or_else(|| number_word(s))
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

/// Drops anything in brackets: "(Ch 001-090)", "[B00S8FNZGA]".
fn without_brackets(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// A name with its numbering taken out, so "Saga - Book 02 - Part 03" and "Saga_Book_1"
/// come out the same; and the numbers that were taken, in order.
fn family(stem: &str) -> (String, Vec<u32>) {
    let w = words(&without_brackets(stem));
    let mut kept = Vec::new();
    let mut numbers = Vec::new();
    let mut i = 0;
    while i < w.len() {
        if KEYWORDS.contains(&w[i].as_str()) {
            if let Some(n) = w.get(i + 1).and_then(|x| counted(x)) {
                numbers.push(n);
                i += 2;
                // "Part 2 of 4"
                if w.get(i).is_some_and(|x| x == "of") && w.get(i + 1).is_some_and(|x| x.parse::<u32>().is_ok()) {
                    i += 2;
                }
                continue;
            }
        }
        match w[i].parse::<u32>() {
            Ok(n) => numbers.push(n),
            Err(_) => kept.push(w[i].clone()),
        }
        i += 1;
    }
    (kept.join(" "), numbers)
}

/// Lower case, with the accents taken off letters and curly apostrophes made straight,
/// so "Pokémon" is "pokemon" and "Shepherd’s" is "shepherd's".
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
            'ç' | 'č' => 'c',
            'è' | 'é' | 'ê' | 'ë' | 'ē' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
            'ý' | 'ÿ' => 'y',
            '’' | '‘' => '\'',
            c => c,
        })
        .collect()
}

/// For comparing titles: lower case, letters and digits only, no leading "the".
fn norm(title: &str) -> String {
    let w = words(&fold(title));
    let skip = usize::from(w.first().is_some_and(|x| x == "the") && w.len() > 1);
    w[skip..].join(" ")
}

/// Orders names the way a person would: "Book 2" before "Book 10".
fn natural(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = 0u64;
                    while let Some(v) = it.peek().and_then(|c| c.to_digit(10)) {
                        n = n.saturating_mul(10).saturating_add(v as u64);
                        it.next();
                    }
                    n
                };
                match take(&mut x).cmp(&take(&mut y)) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// "Title (Full Cast Edition)" is the title and which edition it is.
fn split_edition(s: &str) -> (String, Option<String>) {
    const MARKS: [&str; 12] =
        ["edition", "cast", "abridged", "pilot", "private", "review", "audio drama", "radio play", "version", "remaster", "partial", "narrat"];
    let t = s.trim();
    if let (true, Some(open)) = (t.ends_with(')'), t.rfind('(')) {
        let inner = t[open + 1..t.len() - 1].trim();
        let before = t[..open].trim();
        if !before.is_empty() && MARKS.iter().any(|m| inner.to_lowercase().contains(m)) {
            return (before.to_string(), Some(inner.to_string()));
        }
    }
    (t.to_string(), None)
}

/// Takes "- Volume 3", ", Book Two", "Part 1 of 2" and the like off the end of a title.
fn strip_part(s: &str) -> String {
    let mut t = s.trim().to_string();
    loop {
        let before = t.len();
        t = t.trim_end_matches(|c: char| c.is_whitespace() || "-–—:,._·|".contains(c)).to_string();
        let mut w: Vec<&str> = t.split_whitespace().collect();
        // "... 1 of 2"
        if w.len() >= 3 && w[w.len() - 2].eq_ignore_ascii_case("of") && w[w.len() - 1].parse::<u32>().is_ok() && w[w.len() - 3].parse::<u32>().is_ok() {
            w.truncate(w.len() - 2);
        }
        if let Some(last) = w.last() {
            let key = |x: &str| KEYWORDS.contains(&x.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().as_str());
            if w.len() >= 2 && key(w[w.len() - 2]) && counted(last.trim_matches(|c: char| !c.is_alphanumeric())).is_some() {
                w.truncate(w.len() - 2);
            } else if key(last) && w.len() >= 2 {
                w.truncate(w.len() - 1);
            }
        }
        t = w.join(" ");
        if t.len() == before {
            return t;
        }
    }
}

/// What a set of titles all begin with, cut back to a whole word.
fn common_prefix(titles: &[String]) -> String {
    let Some(first) = titles.first() else { return String::new() };
    let mut n = first.chars().count();
    for t in &titles[1..] {
        n = n.min(first.chars().zip(t.chars()).take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase())).count());
    }
    let prefix: String = first.chars().take(n).collect();
    if titles.iter().all(|t| t.chars().nth(n).map_or(true, |c| !c.is_alphanumeric())) {
        return prefix;
    }
    match prefix.rfind(|c: char| !c.is_alphanumeric() && c != '\'') {
        Some(i) => prefix[..i].to_string(),
        None => String::new(),
    }
}

/// A file name as a chapter title: "012 - The Cellar_combined" is "The Cellar".
fn chapter_from_stem(stem: &str) -> String {
    let mut t = tidy(stem);
    for tail in [" combined", " final", " master"] {
        if t.to_lowercase().ends_with(tail) {
            t.truncate(t.len() - tail.len());
        }
    }
    let rest = t.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || "-–—._".contains(c));
    if rest.is_empty() || rest.len() == t.len() {
        t
    } else {
        rest.to_string()
    }
}

fn most_common<'a>(values: impl Iterator<Item = &'a str>) -> String {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for v in values.filter(|v| !v.is_empty()) {
        *counts.entry(v).or_default() += 1;
    }
    counts.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0))).map(|(v, _)| v.to_string()).unwrap_or_default()
}

fn narrator_of(composer: &str, author: &str) -> String {
    let c = composer.trim();
    let c = ["narrated by ", "read by "]
        .iter()
        .find(|p| c.to_lowercase().starts_with(**p))
        .map(|p| &c[p.len()..])
        .unwrap_or(c)
        .trim();
    if c.eq_ignore_ascii_case(author.trim()) {
        String::new()
    } else {
        c.to_string()
    }
}

// ---------- reading the folders ----------

#[derive(Clone)]
struct Unit {
    path: PathBuf,
    size: u64,
    mtime: i64,
    probe: Probe,
}

impl Unit {
    fn stem(&self) -> String {
        stem(&self.path)
    }
    fn dir(&self) -> PathBuf {
        self.path.parent().map(Path::to_path_buf).unwrap_or_default()
    }
    /// The title its tags give it, or its file name made presentable.
    fn title(&self) -> String {
        if self.probe.title.is_empty() {
            tidy(&self.stem())
        } else {
            tidy(&self.probe.title)
        }
    }
    fn quality(&self) -> u32 {
        let p = &self.probe;
        u32::from(p.cover) * 4
            + u32::from(!p.title.is_empty())
            + u32::from(!p.album.is_empty())
            + u32::from(!p.artist.is_empty())
            + u32::from(p.track.is_some() || p.disc.is_some())
    }
    /// Its number among the parts of one album, when it has one.
    fn part_number(&self) -> Option<u32> {
        match (self.probe.track, self.probe.disc) {
            (Some((n, of)), _) if of >= 2 => Some(n),
            (_, Some((n, of))) if of >= 2 => Some(n),
            _ => None,
        }
    }
    fn file(&self, title: String) -> ScannedFile {
        ScannedFile { path: self.path.to_string_lossy().to_string(), size: self.size, mtime: self.mtime, duration: self.probe.duration, title }
    }
}

struct Found {
    path: PathBuf,
    size: u64,
    mtime: i64,
}

fn mtime_of(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn walk(dir: &Path, depth: usize, audio: &mut Vec<Found>, feeds: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let entries: Vec<_> = rd.flatten().collect();
    let has = |n: &str| entries.iter().any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(n));
    if has("feed.xml") && dir.join("ep").is_dir() {
        // A feed's episodes are in `ep`; nothing else under it is looked at.
        feeds.push(dir.to_path_buf());
        walk_files(&dir.join("ep"), audio);
        return;
    }
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        let path = e.path();
        let n = name(&path);
        if ft.is_symlink() || n.starts_with('.') || n.starts_with('$') {
            continue;
        }
        if ft.is_dir() {
            if depth < 8 {
                walk(&path, depth + 1, audio, feeds);
            }
        } else {
            take_file(&e, audio);
        }
    }
}

fn take_file(e: &std::fs::DirEntry, audio: &mut Vec<Found>) {
    let path = e.path();
    if !AUDIO.contains(&lower_ext(&path).as_str()) {
        return;
    }
    // Leftovers of a render that was interrupted are not books.
    let lower = name(&path).to_lowercase();
    if lower.contains(".tmp.") || lower.contains(".part.") || lower.starts_with("._") {
        return;
    }
    let Ok(m) = e.metadata() else { return };
    if m.is_file() && m.len() > 4096 {
        audio.push(Found { path, size: m.len(), mtime: mtime_of(&m) });
    }
}

/// The audio files directly in one folder.
fn walk_files(dir: &Path, audio: &mut Vec<Found>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if e.file_type().is_ok_and(|t| t.is_file()) {
            take_file(&e, audio);
        }
    }
}

/// A picture for a book: one in its folder, else the art inside one of its files.
fn find_cover(dir: &Path, units: &[&Unit], prefer_embedded: bool) -> Option<String> {
    let embedded = || units.iter().find(|u| u.probe.cover).map(|u| u.path.to_string_lossy().to_string());
    if prefer_embedded {
        if let Some(c) = embedded() {
            return Some(c);
        }
    }
    let in_dir = |d: &Path| -> Option<String> {
        let images: Vec<PathBuf> = std::fs::read_dir(d)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && IMAGES.contains(&lower_ext(p).as_str()))
            .collect();
        let named = |want: &str| images.iter().find(|p| stem(p).eq_ignore_ascii_case(want));
        ["cover", "folder", "art", "front", "artwork"]
            .iter()
            .find_map(|w| named(w))
            .or(if images.len() == 1 { images.first() } else { None })
            .map(|p| p.to_string_lossy().to_string())
    };
    let mut found = in_dir(dir);
    if found.is_none() && GENERIC.contains(&name(dir).to_lowercase().as_str()) {
        found = dir.parent().and_then(in_dir);
    }
    found.or_else(embedded)
}

fn rel_parts(root: &Path, dir: &Path) -> Vec<String> {
    dir.strip_prefix(root)
        .map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect())
        .unwrap_or_default()
}

// ---------- making books ----------

struct Maker<'a> {
    root: &'a Path,
}

impl Maker<'_> {
    /// What every kind of book has in common, from the folder it is in.
    fn base(&self, dir: &Path, stems: &[String]) -> ScannedBook {
        let rel = rel_parts(self.root, dir);
        let lower: Vec<String> = rel.iter().map(|s| s.to_lowercase()).collect();
        let stem_has = |w: &str| stems.iter().any(|s| s.to_lowercase().contains(w));
        ScannedBook {
            folder: dir.to_string_lossy().to_string(),
            top_key: rel.first().map(|t| self.root.join(t).to_string_lossy().to_lowercase()),
            top: rel.first().cloned(),
            extras: lower.iter().any(|s| EXTRAS.contains(&s.as_str())) || stem_has("casting reel") || stems.iter().any(|s| s.eq_ignore_ascii_case("sample")),
            pilot: lower.iter().any(|s| s == "pilot" || s == "pilots") || stem_has("pilot"),
            ..Default::default()
        }
    }

    fn finish(&self, mut b: ScannedBook) -> ScannedBook {
        b.duration = b.files.iter().map(|f| f.duration).sum();
        b.mtime = b.files.iter().map(|f| f.mtime).max().unwrap_or(0);
        let (title, edition) = split_edition(&b.title);
        // "The Hundred Reigns [Timeloop LitRPG]": a label in square brackets isn't the title.
        b.title = match title.rfind('[') {
            Some(i) if title.ends_with(']') && !title[..i].trim().is_empty() => title[..i].trim().to_string(),
            _ => title,
        };
        b.edition = edition.or(b.edition);
        if b.edition.is_none() {
            // "To the Stars (2026-09 ElevenLabs Edition)" as a folder says which edition is inside.
            b.edition = b.top.as_deref().and_then(|t| split_edition(&tidy(t)).1);
        }
        if b.edition.as_deref().is_some_and(|e| e.to_lowercase().contains("pilot")) {
            b.pilot = true;
        }
        for ch in b.chapters.iter_mut() {
            if ch.title.is_empty() {
                ch.title = "Untitled".into();
            }
        }
        b
    }

    /// One file that is a whole book, or several that are its parts in order.
    fn from_parts(&self, units: &[&Unit], title: Option<String>) -> ScannedBook {
        let first = units[0];
        let dir = first.dir();
        let stems: Vec<String> = units.iter().map(|u| u.stem()).collect();
        let mut b = self.base(&dir, &stems);
        b.source = "files";
        b.key = format!("f:{}", first.path.to_string_lossy().to_lowercase());
        let titles: Vec<String> = units.iter().map(|u| u.title()).collect();
        b.title = match title {
            Some(t) => t,
            None if units.len() == 1 => titles[0].clone(),
            None => {
                let t = strip_part(&common_prefix(&titles));
                if t.chars().count() >= 3 {
                    t
                } else {
                    strip_part(&tidy(&name(&dir)))
                }
            }
        };
        b.author = [&first.probe.artist, &first.probe.album_artist].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
        b.narrator = narrator_of(&first.probe.composer, &b.author);
        // "Mort" from the album "Mort (private full-cast edition)" is that edition.
        let (album, album_edition) = split_edition(&tidy(&first.probe.album));
        if album_edition.is_some() && norm(&album) == norm(&split_edition(&b.title).0) {
            b.edition = album_edition;
        }
        b.cover = find_cover(&dir, units, true);
        b.quality = first.quality();
        if !first.probe.series.is_empty() {
            b.series = Some(first.probe.series.clone());
            b.series_index = first.probe.part;
        }
        let book_title = split_edition(&b.title).0;
        for (i, u) in units.iter().enumerate() {
            // "Saga — Book II: Part 1" inside the book "Saga" is "Book II: Part 1".
            let mut part = titles[i].clone();
            if units.len() > 1 {
                if part.to_lowercase().starts_with(&book_title.to_lowercase()) {
                    let rest: String = part.chars().skip(book_title.chars().count()).collect();
                    part = rest.trim_start_matches(|c: char| c.is_whitespace() || "-–—:,._".contains(c)).to_string();
                }
                if part.is_empty() {
                    part = format!("Part {}", i + 1);
                }
            }
            b.files.push(u.file(part.clone()));
            if u.probe.chapters.is_empty() {
                b.chapters.push(ScannedChapter { file_idx: i, start: 0.0, title: part });
            } else {
                for (n, (start, t)) in u.probe.chapters.iter().enumerate() {
                    // Nothing is left unreachable before the first chapter mark.
                    let start = if n == 0 { 0.0 } else { *start };
                    let title = if t.is_empty() { format!("Chapter {}", n + 1) } else { t.clone() };
                    b.chapters.push(ScannedChapter { file_idx: i, start, title });
                }
            }
        }
        self.finish(b)
    }

    /// A folder of files, each a chapter (or a few).
    fn from_folder(&self, dir: &Path, units: &[&Unit]) -> ScannedBook {
        let stems: Vec<String> = units.iter().map(|u| u.stem()).collect();
        let mut b = self.base(dir, &stems);
        b.source = "files";
        b.key = format!("d:{}", dir.to_string_lossy().to_lowercase());
        let album = most_common(units.iter().map(|u| u.probe.album.as_str()));
        b.title = if !album.is_empty() {
            tidy(&album)
        } else {
            let mut d = dir;
            while GENERIC.contains(&name(d).to_lowercase().as_str()) && d.parent().is_some_and(|p| p.starts_with(self.root)) {
                d = d.parent().unwrap();
            }
            let t = tidy(&name(d));
            // "Pokemon The Origin of Species_TTS"
            t.strip_suffix(" TTS").map(str::to_string).unwrap_or(t)
        };
        b.author = most_common(units.iter().map(|u| if u.probe.artist.is_empty() { u.probe.album_artist.as_str() } else { u.probe.artist.as_str() }));
        b.narrator = narrator_of(&most_common(units.iter().map(|u| u.probe.composer.as_str())), &b.author);
        b.cover = find_cover(dir, units, false);
        b.quality = units[0].quality();
        for (i, u) in units.iter().enumerate() {
            let title = if u.probe.title.is_empty() { chapter_from_stem(&u.stem()) } else { tidy(&u.probe.title) };
            b.files.push(u.file(title.clone()));
            if u.probe.chapters.len() >= 2 {
                for (n, (start, t)) in u.probe.chapters.iter().enumerate() {
                    b.chapters.push(ScannedChapter { file_idx: i, start: if n == 0 { 0.0 } else { *start }, title: t.clone() });
                }
            } else {
                b.chapters.push(ScannedChapter { file_idx: i, start: 0.0, title });
            }
        }
        self.finish(b)
    }
}

/// A private podcast feed kept on this PC: `feed.xml` names the episodes in `ep/`, which
/// are the chapters of a book that may still be growing. Only episodes whose files are
/// here are taken; the feed's own addresses are never fetched.
fn from_feed(root: &Path, dir: &Path, probes: &HashMap<&Path, &Unit>) -> Option<ScannedBook> {
    let xml = std::fs::read_to_string(dir.join("feed.xml")).ok()?;
    let doc = roxmltree::Document::parse(&xml).ok()?;
    let channel = doc.descendants().find(|n| n.has_tag_name("channel"))?;
    let text = |n: roxmltree::Node, tag: &str| {
        n.children().find(|c| c.tag_name().name() == tag).and_then(|c| c.text()).map(|t| t.trim().to_string()).unwrap_or_default()
    };
    struct Item<'a> {
        order: f64,
        title: String,
        unit: &'a Unit,
    }
    let mut items: Vec<Item> = Vec::new();
    for (n, item) in channel.children().filter(|c| c.has_tag_name("item")).enumerate() {
        let Some(url) = item.children().find(|c| c.has_tag_name("enclosure")).and_then(|e| e.attribute("url")) else { continue };
        let file = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("");
        if file.is_empty() || file.contains(['\\', ':']) || file.contains("..") {
            continue;
        }
        let Some(unit) = probes.get(dir.join("ep").join(file).as_path()).copied() else { continue };
        // Serials number their episodes; otherwise go by date, oldest first.
        let episode = item.children().find(|c| c.tag_name().name() == "episode").and_then(|c| c.text()).and_then(|t| t.trim().parse::<f64>().ok());
        let date = chrono::DateTime::parse_from_rfc2822(&text(item, "pubDate")).map(|d| d.timestamp() as f64).ok();
        let order = episode.or(date.map(|d| d / 1e6)).unwrap_or(-(n as f64));
        items.push(Item { order, title: text(item, "title"), unit });
    }
    if items.is_empty() {
        return None;
    }
    items.sort_by(|a, b| a.order.total_cmp(&b.order));
    let maker = Maker { root };
    let mut b = maker.base(dir, &[]);
    b.source = "feed";
    b.key = format!("d:{}", dir.to_string_lossy().to_lowercase());
    b.title = text(channel, "title");
    b.author = text(channel, "author");
    b.quality = 6;
    let units: Vec<&Unit> = items.iter().map(|i| i.unit).collect();
    b.cover = find_cover(dir, &units, false);
    for (i, it) in items.iter().enumerate() {
        let title = if it.title.is_empty() { chapter_from_stem(&it.unit.stem()) } else { it.title.clone() };
        b.files.push(it.unit.file(title.clone()));
        b.chapters.push(ScannedChapter { file_idx: i, start: 0.0, title });
    }
    Some(maker.finish(b))
}

fn books_in_root(root: &Path, units: &[Unit], feeds: &[PathBuf]) -> Vec<ScannedBook> {
    let maker = Maker { root };
    let mut books: Vec<ScannedBook> = Vec::new();

    // Local feeds first; their files take no further part.
    if !feeds.is_empty() {
        let by_path: HashMap<&Path, &Unit> = units.iter().map(|u| (u.path.as_path(), u)).collect();
        for dir in feeds {
            books.extend(from_feed(root, dir, &by_path));
        }
    }
    let in_feed = |p: &Path| feeds.iter().any(|f| p.starts_with(f));

    let mut dirs: BTreeMap<PathBuf, Vec<&Unit>> = BTreeMap::new();
    for u in units.iter().filter(|u| !in_feed(&u.path)) {
        dirs.entry(u.dir()).or_default().push(u);
    }

    // A file is a book by itself if it is an M4B, has chapters, or is long.
    let alone = |u: &Unit| {
        let ext = lower_ext(&u.path);
        ext == "m4b" || u.probe.chapters.len() >= 2 || (probe::is_mp4(&ext) && u.probe.duration >= 3600.0)
    };
    let mut whole: BTreeMap<PathBuf, Vec<&Unit>> = BTreeMap::new();
    let mut loose: BTreeMap<PathBuf, Vec<&Unit>> = BTreeMap::new();
    for (dir, us) in &dirs {
        for u in us {
            if alone(u) { whole.entry(dir.clone()).or_default().push(u) } else { loose.entry(dir.clone()).or_default().push(u) }
        }
    }

    // Folders that each hold one loose file, side by side: one chapter to a folder.
    let mut lone_by_parent: BTreeMap<PathBuf, Vec<(PathBuf, &Unit)>> = BTreeMap::new();
    for (dir, us) in &loose {
        if us.len() == 1 && !whole.contains_key(dir) && dir != root {
            if let Some(parent) = dir.parent() {
                lone_by_parent.entry(parent.to_path_buf()).or_default().push((dir.clone(), us[0]));
            }
        }
    }
    for (parent, mut kids) in lone_by_parent {
        if kids.len() < 3 {
            continue;
        }
        kids.sort_by(|a, b| natural(&name(&a.0), &name(&b.0)));
        for (dir, _) in &kids {
            loose.remove(dir);
        }
        let us: Vec<&Unit> = kids.iter().map(|k| k.1).collect();
        books.push(maker.from_folder(&parent, &us));
    }

    for (dir, mut us) in loose {
        if us.len() == 1 {
            // A single loose file is a short book of its own.
            books.push(maker.from_parts(&us, None));
            continue;
        }
        let numbered: HashSet<u32> = us.iter().filter_map(|u| u.probe.track.map(|t| t.0)).collect();
        if numbered.len() == us.len() {
            us.sort_by_key(|u| u.probe.track.map(|t| t.0));
        } else {
            us.sort_by(|a, b| natural(&name(&a.path), &name(&b.path)));
        }
        books.push(maker.from_folder(&dir, &us));
    }

    for (_dir, us) in whole {
        let mut left: Vec<&Unit> = us;
        // Parts of one album, numbered by their tags.
        let mut albums: BTreeMap<String, Vec<&Unit>> = BTreeMap::new();
        for u in &left {
            if !u.probe.album.is_empty() && u.part_number().is_some() {
                albums.entry(u.probe.album.to_lowercase()).or_default().push(*u);
            }
        }
        for (_, mut all) in albums {
            // Two files claiming the same part number are two copies of that part
            // (when they are the same length): the better described one is used.
            all.sort_by(|a, b| a.part_number().cmp(&b.part_number()).then(b.quality().cmp(&a.quality())).then(b.mtime.cmp(&a.mtime)));
            let mut parts: Vec<&Unit> = Vec::new();
            let mut clash = false;
            for u in &all {
                match parts.last() {
                    Some(p) if p.part_number() == u.part_number() => {
                        clash |= (p.probe.duration - u.probe.duration).abs() > p.probe.duration * 0.01;
                    }
                    _ => parts.push(*u),
                }
            }
            if parts.len() < 2 || clash {
                continue;
            }
            left.retain(|u| !all.iter().any(|p| std::ptr::eq(*p, *u)));
            let title = tidy(&parts[0].probe.album);
            books.push(maker.from_parts(&parts, Some(title)));
        }
        // Parts by name: the same words, different numbers.
        let mut families: BTreeMap<String, Vec<&Unit>> = BTreeMap::new();
        for u in &left {
            let (key, numbers) = family(&u.stem());
            if !key.is_empty() && !numbers.is_empty() {
                families.entry(key).or_default().push(*u);
            }
        }
        for (_, mut parts) in families {
            let distinct: HashSet<Vec<u32>> = parts.iter().map(|u| family(&u.stem()).1).collect();
            if parts.len() < 2 || distinct.len() != parts.len() {
                continue;
            }
            parts.sort_by(|a, b| natural(&a.stem(), &b.stem()));
            left.retain(|u| !parts.iter().any(|p| std::ptr::eq(*p, *u)));
            books.push(maker.from_parts(&parts, None));
        }
        // The rest are books in their own right. If their names all open with the same
        // label ("ASFTV_01_...", "ASFTV_02_...") or a number, that is their order.
        let stems: Vec<String> = left.iter().map(|u| tidy(&u.stem())).collect();
        let prefix = if left.len() >= 2 { common_prefix(&stems) } else { String::new() };
        let mut singles: Vec<(ScannedBook, Option<f64>, Option<String>)> = Vec::new();
        for (u, st) in left.iter().zip(&stems) {
            let seps = |c: char| c.is_whitespace() || "-–—._".contains(c);
            let rest = st.get(prefix.len()..).unwrap_or(st).trim_start_matches(seps);
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            let index = digits.parse::<f64>().ok().filter(|_| digits.len() <= 3);
            let after = rest[digits.len()..].trim_start_matches(seps);
            // A title that is only the file name loses its label and number too.
            let plain = u.probe.title.is_empty() || tidy(&u.probe.title) == *st;
            singles.push((maker.from_parts(&[*u], None), index, (plain && !after.is_empty()).then(|| after.to_string())));
        }
        let indexed: HashSet<u64> = singles.iter().filter_map(|s| s.1.map(|i| i as u64)).collect();
        let ordered = singles.len() >= 2 && indexed.len() == singles.len();
        for (mut b, index, renamed) in singles {
            if ordered {
                b.name_index = index;
                if let Some(after) = renamed {
                    let (t, e) = split_edition(&after);
                    b.title = t;
                    b.edition = e.or(b.edition);
                }
            }
            books.push(b);
        }
    }
    books
}

/// How long each chapter of a book is.
fn chapter_lengths(b: &ScannedBook) -> Vec<f64> {
    (0..b.chapters.len())
        .map(|i| {
            let c = &b.chapters[i];
            let end = match b.chapters.get(i + 1) {
                Some(n) if n.file_idx == c.file_idx => n.start,
                _ => b.files.get(c.file_idx).map(|f| f.duration).unwrap_or(c.start),
            };
            (end - c.start).max(0.0)
        })
        .collect()
}

/// True when nearly every chapter of `a` is in `b` too, at the same length: the same
/// recording (give or take a re-rendered chapter, or one added at the front).
fn same_recording(a: &ScannedBook, b: &ScannedBook) -> bool {
    let (la, lb) = (chapter_lengths(a), chapter_lengths(b));
    if la.len() < 2 || lb.len() < la.len() {
        return false;
    }
    // A serial whose chapters have been re-rendered since the copy was made: the lengths
    // have drifted, but it is the same chapters by name, and about as long in all.
    let named = |t: &str| words(t).into_iter().filter(|w| w.parse::<u32>().is_err()).collect::<Vec<_>>().join(" ");
    let in_b: HashSet<String> = b.chapters.iter().map(|c| named(&c.title)).filter(|t| !t.is_empty()).collect();
    let shared = a.chapters.iter().filter(|c| in_b.contains(&named(&c.title))).count();
    if shared as f64 >= la.len() as f64 * 0.9
        && (lb.len() as f64) <= la.len() as f64 * 1.03 + 1.0
        && (a.duration - b.duration).abs() <= a.duration * 0.03
        && in_b.len() as f64 >= lb.len() as f64 * 0.5
    {
        return true;
    }
    (-3i64..=3).any(|shift| {
        let same = la
            .iter()
            .enumerate()
            .filter(|(i, x)| {
                usize::try_from(*i as i64 + shift).ok().and_then(|j| lb.get(j)).is_some_and(|y| (*x - y).abs() <= (*x * 0.005).max(1.5))
            })
            .count();
        same as f64 >= la.len() as f64 * 0.9
    })
}

/// Puts books that belong together on one shelf, and decides what stays off the shelves.
fn shelve(books: &mut [ScannedBook]) {
    // What clearly isn't a book to listen to.
    for b in books.iter_mut() {
        if b.extras {
            b.hidden_reason = Some("Review or sample material, not the book itself".into());
        } else if b.files.len() > 1 && b.duration < 600.0 && b.source == "files" {
            b.hidden_reason = Some("Only a few minutes of clips".into());
        }
    }

    let mut tops: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, b) in books.iter().enumerate() {
        if let Some(t) = &b.top_key {
            tops.entry(t.clone()).or_default().push(i);
        }
    }

    for idx in tops.values() {
        // Two books with one title in one folder ("Saga" in four parts beside an older
        // "Saga - Book 01"): keep the better, hide the other.
        let mut by_title: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for &i in idx {
            if books[i].hidden_reason.is_none() && !books[i].pilot {
                by_title.entry(norm(&strip_part(&books[i].title))).or_default().push(i);
            }
        }
        for (_, mut same) in by_title {
            if same.len() < 2 {
                continue;
            }
            // The same recording both as one file and as loose chapters: the one file wins.
            // Otherwise the better described, then the newer, then the longer.
            same.sort_by(|&a, &b| {
                let (x, y) = (&books[a], &books[b]);
                let alike = (x.duration - y.duration).abs() <= x.duration.max(y.duration) * 0.01;
                let by_files = if alike { x.files.len().cmp(&y.files.len()) } else { Ordering::Equal };
                by_files.then(y.quality.cmp(&x.quality)).then(y.mtime.cmp(&x.mtime)).then(y.duration.total_cmp(&x.duration))
            });
            let keep = &books[same[0]];
            let (kd, kt) = (keep.duration, keep.title.clone());
            for &i in &same[1..] {
                let alike = (books[i].duration - kd).abs() <= kd.max(books[i].duration) * 0.01;
                books[i].hidden_reason = Some(if alike {
                    format!("The same recording as {kt}, kept here in another form")
                } else {
                    format!("Another edition of {kt} in the same folder")
                });
            }
        }
        // A pilot is worth showing only while the book itself isn't here.
        let full = idx.iter().any(|&i| books[i].hidden_reason.is_none() && !books[i].pilot);
        for &i in idx {
            if books[i].pilot && books[i].hidden_reason.is_none() && full {
                books[i].hidden_reason = Some("A pilot of a book that is here in full".into());
            }
        }
    }

    // The same recording in two places, one of them newer and at least as complete (a
    // finished copy beside the feed it is still being added to). Different editions of
    // a book are different recordings, and both stay.
    let visible: Vec<usize> = (0..books.len()).filter(|&i| books[i].hidden_reason.is_none()).collect();
    for &i in &visible {
        let newer = visible.iter().find(|&&j| {
            let (a, b) = (&books[i], &books[j]);
            j != i && norm(&a.title) == norm(&b.title) && b.mtime > a.mtime && same_recording(a, b)
        });
        if let Some(&j) = newer {
            if books[j].hidden_reason.is_none() {
                books[i].hidden_reason = Some(format!("An older copy of {}", books[j].title));
            }
        }
    }

    // Shelves: a folder holding more than one book is a series or a collection.
    for (_, idx) in tops {
        let shown: Vec<usize> = idx.iter().copied().filter(|&i| books[i].hidden_reason.is_none()).collect();
        let top = books[idx[0]].top.clone().unwrap_or_default();
        let shelf = split_edition(&tidy(&top)).0;
        let tagged = most_common(shown.iter().filter_map(|&i| books[i].series.as_deref()));
        let all_tagged = !tagged.is_empty() && shown.iter().all(|&i| books[i].series.as_deref() == Some(tagged.as_str()));
        let numbered: HashSet<u64> = shown.iter().filter_map(|&i| books[i].name_index.map(|n| n as u64)).collect();
        let ordered = shown.len() >= 2 && numbered.len() == shown.len();
        for &i in &idx {
            let b = &mut books[i];
            if b.series.is_some() && (all_tagged || shown.len() < 2) {
                continue; // its own tags say where it belongs
            }
            if shown.len() >= 2 || b.hidden_reason.is_some() {
                b.series = Some(shelf.clone());
                b.series_index = if ordered { b.name_index } else { None };
            }
        }
    }
}

// ---------- the curator ----------

/// What a book is a recording of: its title without the edition, normalised. Two books
/// with the same one (by the same author) are two editions of one book.
fn work_of(title: &str) -> String {
    norm(&split_edition(title).0)
}

/// True when `author` is (or includes) `who`. An unknown author matches nobody.
fn by(author: &str, who: &str) -> bool {
    let (a, w) = (norm(author), norm(who));
    !a.is_empty() && !w.is_empty() && a.contains(&w)
}

fn names(s: &Series) -> impl Iterator<Item = &String> {
    std::iter::once(&s.name).chain(&s.aliases)
}

/// Puts what the catalogue knows onto the books: which series each is in (a shelf it
/// knows by another name takes its name), its place there, its thread and its year.
fn apply_catalog(books: &mut [ScannedBook], cat: &Catalog) {
    for b in books.iter_mut() {
        let on = b.series.as_deref().and_then(|name| cat.series.iter().find(|s| names(s).any(|n| norm(n) == norm(name))));
        if let Some(s) = on {
            b.series = Some(s.name.clone());
        }
        let work = work_of(&b.title);
        fn listed<'a>(s: &'a Series, work: &str) -> Option<&'a crate::catalog::Entry> {
            s.books.iter().find(|e| std::iter::once(&e.title).chain(&e.aka).any(|t| work_of(t) == work))
        }
        // Its entry in the series it is on; else in a series by its author.
        let found = on
            .and_then(|s| listed(s, &work).map(|e| (s, e)))
            .or_else(|| cat.series.iter().filter(|s| by(&b.author, &s.author)).find_map(|s| listed(s, &work).map(|e| (s, e))));
        if let Some((s, e)) = found {
            b.series = Some(s.name.clone());
            if e.n.is_some() {
                b.series_index = e.n;
            }
            b.year = e.year;
            b.thread = e.thread.clone();
        }
    }
}

/// How much of an edition's worth shows in its name: a full-cast production counts for
/// more; a pilot, a sample or part of a book for less.
fn edition_score(b: &ScannedBook) -> i32 {
    let text = fold(&format!("{} {}", b.edition.as_deref().unwrap_or(""), b.title));
    let full_cast = ["full cast", "full-cast", "radio play", "audio drama", "multicast", "multi-cast", "dramatized", "dramatised"];
    let lesser = ["partial", "pilot", "sample", "abridged", "draft", "excerpt", "preview", "unfinished"];
    let w = words(&text);
    i32::from(full_cast.iter().any(|m| text.contains(m))) * 2 - i32::from(b.pilot || w.iter().any(|x| lesser.contains(&x.as_str()))) * 3
}

/// Where the library holds one book more than once (in different folders, made at
/// different times), keeps the best edition on the shelf and the rest off it, saying
/// which is better and why. Best means: the whole book, then a full-cast production,
/// then the newest, then the best described.
fn choose_editions(books: &mut [ScannedBook]) {
    let mut works: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, b) in books.iter().enumerate() {
        if b.hidden_reason.is_none() && !b.work.is_empty() {
            works.entry(b.work.clone()).or_default().push(i);
        }
    }
    for same in works.into_values() {
        if same.len() < 2 {
            continue;
        }
        // Two books by different people that share a title are different books; so are
        // two places in one series.
        let authors: HashSet<String> = same.iter().map(|&i| norm(&books[i].author)).filter(|a| !a.is_empty()).collect();
        let places: HashSet<u64> = same.iter().filter_map(|&i| books[i].series_index.map(|n| (n * 100.0) as u64)).collect();
        if authors.len() > 1 || places.len() > 1 {
            continue;
        }
        let longest = same.iter().map(|&i| books[i].duration).fold(0.0, f64::max);
        let whole = |b: &ScannedBook| b.duration >= longest * 0.85;
        let mut ranked = same;
        ranked.sort_by(|&a, &b| {
            let (x, y) = (&books[a], &books[b]);
            whole(y)
                .cmp(&whole(x))
                .then(edition_score(y).cmp(&edition_score(x)))
                .then(y.mtime.cmp(&x.mtime))
                .then(y.quality.cmp(&x.quality))
                .then(y.duration.total_cmp(&x.duration))
                .then(x.key.cmp(&y.key))
        });
        let best = &books[ranked[0]];
        let label = match &best.edition {
            Some(e) => format!("{} ({e})", best.title),
            None => best.title.clone(),
        };
        let (best_whole, best_score, best_full_cast) = (whole(best), edition_score(best), edition_score(best) >= 2);
        for &i in &ranked[1..] {
            let b = &books[i];
            let why = if best_whole && !whole(b) {
                "which has the whole book"
            } else if best_score > edition_score(b) && best_full_cast {
                "the full-cast production"
            } else if best_score > edition_score(b) {
                "as this is only a pilot or a part"
            } else {
                "a newer production"
            };
            books[i].hidden_reason = Some(format!("Superseded by {label}, {why}"));
        }
    }
}

/// Where a title runs "Story - Episode" or "Story: Episode", the "Story".
fn title_stem(title: &str) -> &str {
    [" - ", ": ", " – ", " — "].iter().filter_map(|sep| title.find(sep)).min().map_or(title, |i| &title[..i]).trim()
}

/// A shelf's threads by author, each spelled as most of their books spell it. Authors
/// with only one book on show share a thread, "Other authors", rather than each having
/// a heading over a single book.
fn by_author(books: &mut [ScannedBook], idx: &[usize], shown: &[usize]) {
    let mut count: HashMap<String, usize> = HashMap::new();
    for &i in shown {
        *count.entry(norm(&books[i].author)).or_default() += 1;
    }
    for &i in idx {
        let who = norm(&books[i].author);
        books[i].thread = Some(if who.is_empty() || count.get(&who).copied().unwrap_or(0) < 2 {
            "Other authors".into()
        } else {
            most_common(idx.iter().filter(|&&j| norm(&books[j].author) == who).map(|&j| books[j].author.as_str()))
        });
    }
}

/// Divides each shelf into threads. The catalogue's threads come first; otherwise a
/// shelf of several people's books is divided by author, and one whose titles run
/// "Story - Episode" is divided by story, the rest being standalones.
fn find_threads(books: &mut [ScannedBook], cat: &Catalog) {
    let mut shelves: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, b) in books.iter().enumerate() {
        if let Some(s) = &b.series {
            shelves.entry(s.clone()).or_default().push(i);
        }
    }
    for (name, idx) in shelves {
        let known = cat.series.iter().find(|s| s.name == name);
        let others = known.and_then(|s| s.others.clone()).unwrap_or_else(|| "Others".into());
        let shown: Vec<usize> = idx.iter().copied().filter(|&i| books[i].hidden_reason.is_none()).collect();
        if let Some(s) = known {
            if s.threads_by.as_deref() == Some("author") {
                by_author(books, &idx, &shown);
                continue;
            }
            if s.books.iter().any(|e| e.thread.is_some()) {
                for &i in &idx {
                    books[i].thread.get_or_insert_with(|| others.clone());
                }
                continue;
            }
        }
        if shown.len() < 3 {
            continue;
        }
        // Several people's books, some with more than one.
        let authors: HashSet<String> = shown.iter().map(|&i| norm(&books[i].author)).collect();
        if !authors.contains("") && authors.len() >= 2 && authors.len() < shown.len() {
            by_author(books, &idx, &shown);
            continue;
        }
        // Stories in several episodes.
        let mut stories: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for &i in &shown {
            stories.entry(norm(title_stem(&books[i].title))).or_default().push(i);
        }
        stories.retain(|_, v| v.len() >= 2);
        if stories.is_empty() || stories.values().any(|v| v.len() == shown.len()) {
            continue;
        }
        let named: HashMap<String, String> = stories
            .iter()
            .map(|(k, v)| {
                let shortest = v.iter().map(|&i| books[i].title.as_str()).min_by_key(|t| t.chars().count()).unwrap_or_default();
                (k.clone(), title_stem(shortest).to_string())
            })
            .collect();
        for &i in &idx {
            let k = norm(title_stem(&books[i].title));
            books[i].thread = Some(named.get(&k).cloned().unwrap_or_else(|| "Standalones".into()));
        }
    }
}

/// Reads every library folder. `cache` is what the last scan learned, so unchanged files
/// aren't opened again; `progress(done, total)` is called as files are read. `catalog`
/// is what is known about series before any file is read.
pub fn scan(roots: &[PathBuf], cache: &HashMap<String, (u64, i64, Probe)>, catalog: &Catalog, progress: &(dyn Fn(usize, usize) + Sync)) -> Scan {
    let mut per_root: Vec<(PathBuf, Vec<Found>, Vec<PathBuf>)> = Vec::new();
    for (n, root) in roots.iter().enumerate() {
        // A library folder inside another (or listed twice) is read once.
        if roots.iter().enumerate().any(|(m, r)| (r != root && root.starts_with(r)) || (r == root && m < n)) {
            continue;
        }
        let (mut audio, mut feeds) = (Vec::new(), Vec::new());
        walk(root, 0, &mut audio, &mut feeds);
        per_root.push((root.clone(), audio, feeds));
    }

    // Read what is new or changed, a few files at a time.
    let all: Vec<&Found> = per_root.iter().flat_map(|r| r.1.iter()).collect();
    let results: Mutex<Vec<Option<Probe>>> = Mutex::new(vec![None; all.len()]);
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Atomic::Relaxed);
                let Some(f) = all.get(i) else { break };
                let key = f.path.to_string_lossy();
                let known = cache.get(key.as_ref()).filter(|c| c.0 == f.size && c.1 == f.mtime).map(|c| c.2.clone());
                // A reader tripping over a damaged file must not take the scan down with it.
                let p = known.or_else(|| {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| probe::probe(&f.path)))
                        .unwrap_or_else(|_| Err("the reader gave up".into()))
                        .ok()
                });
                results.lock().unwrap()[i] = p;
                progress(done.fetch_add(1, Atomic::Relaxed) + 1, all.len());
            });
        }
    });
    let results = results.into_inner().unwrap();

    let mut scan = Scan { books: Vec::new(), seen: Vec::new(), unreadable: 0 };
    let mut at = 0;
    let mut roots_units: Vec<(PathBuf, Vec<Unit>, Vec<PathBuf>)> = Vec::new();
    for (root, audio, feeds) in per_root {
        let mut units = Vec::new();
        for f in audio {
            match &results[at] {
                Some(p) if p.duration > 1.0 => {
                    scan.seen.push((f.path.to_string_lossy().to_string(), f.size, f.mtime, p.clone()));
                    units.push(Unit { path: f.path, size: f.size, mtime: f.mtime, probe: p.clone() });
                }
                _ => scan.unreadable += 1,
            }
            at += 1;
        }
        roots_units.push((root, units, feeds));
    }

    // The same recording under two names (anywhere in the library) counts once: the
    // better tagged copy, else the newer. Two files are the same recording when their
    // chapters have the same names and fall at the same times.
    let mut kept: HashMap<(usize, String), Vec<&Unit>> = HashMap::new();
    let mut dropped: HashSet<PathBuf> = HashSet::new();
    let mut candidates: Vec<&Unit> = roots_units.iter().flat_map(|r| r.1.iter()).filter(|u| u.probe.chapters.len() >= 2).collect();
    candidates.sort_by(|a, b| b.quality().cmp(&a.quality()).then(b.mtime.cmp(&a.mtime)).then(a.path.cmp(&b.path)));
    for u in candidates {
        let c = &u.probe.chapters;
        let bucket = kept.entry((c.len(), c[1].1.to_lowercase())).or_default();
        let twin = bucket.iter().any(|k| {
            (k.probe.duration - u.probe.duration).abs() < 3.0
                && k.probe.chapters.iter().zip(c).all(|(x, y)| (x.0 - y.0).abs() < 3.0)
        });
        if twin {
            dropped.insert(u.path.clone());
        } else {
            bucket.push(u);
        }
    }
    for (root, units, feeds) in &roots_units {
        let units: Vec<Unit> = units.iter().filter(|u| !dropped.contains(&u.path)).cloned().collect();
        scan.books.extend(books_in_root(root, &units, feeds));
    }
    shelve(&mut scan.books);
    for b in scan.books.iter_mut() {
        b.work = work_of(&b.title);
    }
    apply_catalog(&mut scan.books, catalog);
    choose_editions(&mut scan.books);
    find_threads(&mut scan.books, catalog);
    scan.books.sort_by(|a, b| natural(&a.title, &b.title).then(a.key.cmp(&b.key)));
    scan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_read_the_way_a_person_would() {
        assert_eq!(family("Pale Lights - Book 02 - Part 03"), ("pale lights".into(), vec![2, 3]));
        assert_eq!(family("A_Practical_Guide_to_Evil_Vol_03_Book_II_Part_2_of_2"), ("a practical guide to evil".into(), vec![3, 2, 2]));
        assert_eq!(family("New_Life_as_a_Max_Level_Archmage_-_Part_1_(Ch_001-090)").0, "new life as a max level archmage");
        assert_eq!(family("I never watch the stars"), ("i never watch the stars".into(), vec![]));
        assert_eq!(family("Guards! Guards!").1, Vec::<u32>::new());
        assert_eq!(roman("VII"), Some(7));
        assert_eq!(roman("XIV"), Some(14));
        assert_eq!(roman("mix"), None);

        assert_eq!(strip_part("Plato: Complete Works - Volume 1"), "Plato: Complete Works");
        assert_eq!(strip_part("The Years of Apocalypse, Book One"), "The Years of Apocalypse");
        assert_eq!(strip_part("A Practical Guide to Evil — Book II: Part 1 of 2"), "A Practical Guide to Evil");
        assert_eq!(strip_part("Sky Pride - Book"), "Sky Pride");
        assert_eq!(strip_part("Night Watch"), "Night Watch");

        assert_eq!(split_edition("Oliver Twist (Full Cast Edition)"), ("Oliver Twist".into(), Some("Full Cast Edition".into())));
        assert_eq!(split_edition("Sublight Drive (Star Wars)"), ("Sublight Drive (Star Wars)".into(), None));
        assert_eq!(split_edition("Super Supportive (private)").0, "Super Supportive");

        assert_eq!(common_prefix(&["The Colour of Magic".into(), "The Light Fantastic".into()]), "The");
        assert_eq!(common_prefix(&["Saga - Book 1".into(), "Saga - Book 2".into()]), "Saga - Book");
        assert_eq!(chapter_from_stem("001_132 Interlude XXVII - Implicit Knowledge_combined"), "132 Interlude XXVII - Implicit Knowledge");
        assert_eq!(chapter_from_stem("1984"), "1984");

        let mut v = vec!["Book 10", "book 2", "Book 1"];
        v.sort_by(|a, b| natural(a, b));
        assert_eq!(v, vec!["Book 1", "book 2", "Book 10"]);
        assert_eq!(norm("The Knot"), norm("the  knot!"));
        assert_eq!(narrator_of("Narrated by Daphne Reed", "Jane Austen"), "Daphne Reed");
        assert_eq!(narrator_of("Hieronym", "hieronym"), "");
    }

    fn shelf_book(title: &str, author: &str, series: Option<&str>, hours: f64, mtime: i64, edition: Option<&str>) -> ScannedBook {
        ScannedBook {
            key: format!("f:{title}:{mtime}"),
            title: title.into(),
            author: author.into(),
            series: series.map(str::to_string),
            edition: edition.map(str::to_string),
            duration: hours * 3600.0,
            mtime,
            work: work_of(title),
            ..Default::default()
        }
    }

    #[test]
    fn the_catalogue_orders_a_series_and_divides_it_into_threads() {
        let cat = Catalog::built_in();
        let mut books = vec![
            shelf_book("Mort", "Terry Pratchett", Some("discworld"), 8.0, 1, None),
            shelf_book("Guards! Guards!", "Terry Pratchett", Some("Discworld"), 10.0, 1, None),
            shelf_book("The Shepherd’s Crown", "Terry Pratchett", None, 9.0, 1, None),
            shelf_book("Good Omens", "Terry Pratchett, Neil Gaiman", None, 12.0, 1, None),
            shelf_book("Some Fan Book", "Someone", Some("Discworld"), 5.0, 1, None),
            // A Mort by someone else, on no shelf, isn't the Discworld one.
            shelf_book("Mort", "Another Writer", None, 5.0, 1, None),
        ];
        apply_catalog(&mut books, &cat);
        find_threads(&mut books, &cat);
        let at = |i: usize| (books[i].series.as_deref(), books[i].series_index, books[i].thread.as_deref(), books[i].year);
        assert_eq!(at(0), (Some("Discworld"), Some(4.0), Some("Death"), Some(1987)));
        assert_eq!(at(1), (Some("Discworld"), Some(8.0), Some("The City Watch"), Some(1989)));
        // Found by its author, though it was on no shelf.
        assert_eq!(at(2), (Some("Discworld"), Some(41.0), Some("Tiffany Aching"), Some(2015)));
        assert_eq!(at(3), (None, None, None, None));
        assert_eq!(at(4), (Some("Discworld"), None, Some("Others"), None));
        assert_eq!(at(5), (None, None, None, None));
    }

    #[test]
    fn the_best_edition_goes_on_the_shelf() {
        let mut books = vec![
            shelf_book("Pokemon The Origin of Species", "", None, 11.0, 300, Some("Fish edition, partial")),
            shelf_book("Pokémon: The Origin of Species", "DaystarEld", None, 129.8, 200, Some("full cast, review copy")),
            shelf_book("To the Stars", "", None, 94.0, 100, None),
            shelf_book("To the Stars", "Hieronym", None, 112.7, 300, Some("2026-09 ElevenLabs Edition")),
            shelf_book("To the Stars", "Hieronym", None, 112.9, 200, Some("Full Cast Edition")),
            shelf_book("Unsong", "Scott Alexander", None, 24.3, 100, None),
            shelf_book("Unsong", "Scott Alexander", None, 24.0, 200, None),
            // Same title, different writers: both stay.
            shelf_book("Persuasion", "Jane Austen", None, 7.5, 1, None),
            shelf_book("Persuasion", "Someone Else", None, 7.0, 2, None),
            // Two places in one series that share a name: both stay.
            shelf_book("Saga", "A", Some("Saga"), 7.0, 1, None),
            shelf_book("Saga", "A", Some("Saga"), 7.0, 2, None),
        ];
        books[9].series_index = Some(1.0);
        books[10].series_index = Some(2.0);
        choose_editions(&mut books);
        let shown: Vec<usize> = (0..books.len()).filter(|&i| books[i].hidden_reason.is_none()).collect();
        assert_eq!(shown, vec![1, 4, 6, 7, 8, 9, 10]);
        assert_eq!(
            books[0].hidden_reason.as_deref(),
            Some("Superseded by Pokémon: The Origin of Species (full cast, review copy), which has the whole book")
        );
        assert!(books[3].hidden_reason.as_deref().unwrap().ends_with("(Full Cast Edition), the full-cast production"));
        assert!(books[5].hidden_reason.as_deref().unwrap().ends_with("a newer production"));
    }

    #[test]
    fn shelves_the_catalogue_doesnt_know_are_divided_by_author_or_story() {
        let cat = Catalog::default();
        let mut books = vec![
            shelf_book("Emma", "Jane Austen", Some("Classics"), 1.0, 1, None),
            shelf_book("Persuasion", "Jane Austen", Some("Classics"), 1.0, 1, None),
            shelf_book("Oliver Twist", "Charles Dickens", Some("Classics"), 1.0, 1, None),
            shelf_book("A Tale - Part One", "", Some("Threads"), 1.0, 1, None),
            shelf_book("A Tale - The Sequel", "", Some("Threads"), 1.0, 1, None),
            shelf_book("Something Else", "", Some("Threads"), 1.0, 1, None),
            shelf_book("Saga", "", Some("One story"), 1.0, 1, None),
            shelf_book("Saga - Patreon Chapters", "", Some("One story"), 1.0, 1, None),
            shelf_book("Saga: More", "", Some("One story"), 1.0, 1, None),
        ];
        find_threads(&mut books, &cat);
        let t: Vec<Option<&str>> = books.iter().map(|b| b.thread.as_deref()).collect();
        assert_eq!(t[..3], [Some("Jane Austen"), Some("Jane Austen"), Some("Other authors")]);
        assert_eq!(t[3..6], [Some("A Tale"), Some("A Tale"), Some("Standalones")]);
        // One story throughout is not worth dividing.
        assert_eq!(t[6..], [None, None, None]);
    }

    /// Set UNDERTONE_TEST_LIBRARY to a `;`-separated list of folders to see the books found in them.
    #[test]
    fn scan_library() {
        let Ok(list) = std::env::var("UNDERTONE_TEST_LIBRARY") else { return };
        let roots: Vec<PathBuf> = list.split(';').filter(|p| !p.is_empty()).map(PathBuf::from).collect();
        let started = std::time::Instant::now();
        let scan = scan(&roots, &HashMap::new(), &Catalog::built_in(), &|_, _| {});
        println!("{} files read in {:.1} s, {} unreadable", scan.seen.len(), started.elapsed().as_secs_f64(), scan.unreadable);
        for hidden in [false, true] {
            println!("\n==== {} ====", if hidden { "KEPT OFF THE SHELF" } else { "ON THE SHELF" });
            for b in scan.books.iter().filter(|b| b.hidden_reason.is_some() == hidden) {
                println!(
                    "{:<52} | {:<22} | {:>6.1} h {:>3} files {:>4} ch | shelf {:?} #{:?} thread {:?} {:?} | ed {:?} | narr {:?} | cover {} | {}{}",
                    b.title.chars().take(52).collect::<String>(),
                    b.author.chars().take(22).collect::<String>(),
                    b.duration / 3600.0,
                    b.files.len(),
                    b.chapters.len(),
                    b.series.as_deref().unwrap_or("-"),
                    b.series_index,
                    b.thread.as_deref().unwrap_or("-"),
                    b.year,
                    b.edition.as_deref().unwrap_or("-"),
                    b.narrator,
                    b.cover.as_deref().map(|c| if IMAGES.contains(&lower_ext(Path::new(c)).as_str()) { "file" } else { "inside" }).unwrap_or("none"),
                    b.source,
                    b.hidden_reason.as_deref().map(|r| format!(" | HIDDEN: {r}")).unwrap_or_default(),
                );
                if std::env::var("UNDERTONE_TEST_VERBOSE").is_ok() {
                    for f in b.files.iter().take(4) {
                        println!("      file: {:?}  <- {}", f.title, f.path);
                    }
                    for c in b.chapters.iter().take(3) {
                        println!("      chapter: {:?} @ file {} + {:.0}s", c.title, c.file_idx, c.start);
                    }
                }
            }
        }
    }
}
