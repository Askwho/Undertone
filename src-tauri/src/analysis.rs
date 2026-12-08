//! Listens to each episode ahead of the player.
//!
//! One pass over the audio (decoded here, at many times real speed, on a
//! low-priority thread) finds:
//! - the pauses, so the player can shorten them (silence trimming);
//! - the loudness, so every episode can play at the same level;
//! - chapters stored in the file;
//! - whether an MP3's bitrate varies, in which case seeks in the plain file are
//!   inexact and it is repackaged (see mp4.rs).
//!
//! The pass follows a download while it is still arriving, so pauses can be trimmed
//! from the first minute of an episode that has only just started streaming.

use crate::db::{AnalysisRow, Db};
use crate::media::DlState;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_MP3, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use tokio::sync::watch;

/// Bump when the analysis changes, so stored results are redone.
pub const VERSION: i64 = 1;

/// The shortest pause worth recording. The player decides which ones to shorten.
const MIN_PAUSE: f64 = 0.25;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Chapter {
    pub start: f64,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub url: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub episode_id: i64,
    /// none, running, done, partial (the download was cut short) or failed.
    pub state: &'static str,
    /// Seconds of audio analysed so far.
    pub up_to: f64,
    pub duration: Option<f64>,
    /// Integrated loudness in LUFS (so far, while running).
    pub loudness: Option<f64>,
    /// Seeks in the plain stream land exactly, so pauses can be skipped.
    pub exact: bool,
    /// A repackaged stream (media://id?fmt=mp4) is ready, and seeks exactly.
    pub remux: bool,
    /// Index of the first value in `silences` (the caller asked for the tail).
    pub from: usize,
    /// Flat pairs of seconds: start, end, start, end.
    pub silences: Vec<f32>,
    pub chapters: Vec<Chapter>,
}

pub enum Source {
    File(PathBuf),
    /// A download in progress: `part` until it finishes, then `done`.
    Growing { part: PathBuf, done: PathBuf, rx: watch::Receiver<DlState> },
}

// ---------- reading a file that may still be downloading ----------

struct Reader {
    file: Option<File>,
    paths: [PathBuf; 2],
    rx: Option<watch::Receiver<DlState>>,
    pos: u64,
    cursor: u64,
    cancel: Arc<AtomicBool>,
    /// Set when the download stopped part-way: what was read is incomplete.
    truncated: Arc<AtomicBool>,
}

impl Reader {
    fn open(&mut self) -> io::Result<&mut File> {
        if self.file.is_none() {
            let f = File::open(&self.paths[0]).or_else(|_| File::open(&self.paths[1]))?;
            self.file = Some(f);
            self.cursor = 0;
        }
        Ok(self.file.as_mut().unwrap())
    }

    fn file_len(&mut self) -> u64 {
        self.open().and_then(|f| f.metadata()).map(|m| m.len()).unwrap_or(0)
    }

    /// (bytes that can be read now, whether that is all there will ever be)
    fn available(&mut self) -> (u64, bool) {
        let Some(rx) = &self.rx else { return (self.file_len(), true) };
        let gone = rx.has_changed().is_err();
        let st = rx.borrow().clone();
        if st.done {
            return (self.file_len(), true);
        }
        if st.failed.is_some() || gone {
            self.truncated.store(true, Ordering::Relaxed);
            return (self.file_len(), true);
        }
        (st.downloaded, false)
    }

    fn cancelled(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(io::Error::new(io::ErrorKind::Other, "cancelled"))
        } else {
            Ok(())
        }
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            self.cancelled()?;
            let (avail, last) = self.available();
            if self.pos < avail {
                let want = buf.len().min((avail - self.pos) as usize);
                let (pos, cursor) = (self.pos, self.cursor);
                let f = self.open()?;
                if cursor != pos {
                    f.seek(SeekFrom::Start(pos))?;
                }
                let n = f.read(&mut buf[..want])?;
                self.cursor = pos + n as u64;
                if n > 0 {
                    self.pos += n as u64;
                    return Ok(n);
                }
            }
            if last {
                return Ok(0);
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let new = match to {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => loop {
                self.cancelled()?;
                let (avail, last) = self.available();
                if last {
                    break avail as i64 + d;
                }
                if let Some(t) = self.rx.as_ref().and_then(|r| r.borrow().total) {
                    break t as i64 + d;
                }
                std::thread::sleep(Duration::from_millis(60));
            },
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = new as u64;
        Ok(self.pos)
    }
}

impl MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        match &self.rx {
            Some(rx) => rx.borrow().total,
            None => std::fs::metadata(&self.paths[0]).ok().map(|m| m.len()),
        }
    }
}

// ---------- measuring ----------

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    #[inline(always)]
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    /// ITU-R BS.1770 K-weighting, stage 1: a high shelf for the head's acoustics.
    fn k_shelf(sr: f64) -> Biquad {
        let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
        let k = (std::f64::consts::PI * f0 / sr).tan();
        let vh = 10f64.powf(g / 20.0);
        let vb = vh.powf(0.4996667741545416);
        let a0 = 1.0 + k / q + k * k;
        Biquad {
            b0: (vh + vb * k / q + k * k) / a0,
            b1: 2.0 * (k * k - vh) / a0,
            b2: (vh - vb * k / q + k * k) / a0,
            a1: 2.0 * (k * k - 1.0) / a0,
            a2: (1.0 - k / q + k * k) / a0,
            ..Default::default()
        }
    }

    /// A second-order high-pass (BS.1770 stage 2 uses 38.1 Hz, Q 0.5).
    fn highpass(sr: f64, f0: f64, q: f64) -> Biquad {
        let k = (std::f64::consts::PI * f0 / sr).tan();
        let a0 = 1.0 + k / q + k * k;
        Biquad {
            b0: 1.0 / a0,
            b1: -2.0 / a0,
            b2: 1.0 / a0,
            a1: 2.0 * (k * k - 1.0) / a0,
            a2: (1.0 - k / q + k * k) / a0,
            ..Default::default()
        }
    }
}

/// Level histogram: half-decibel bins from -70 dBFS up to 0.
const BINS: usize = 141;
/// Decisions wait until this much audio has shaped the threshold (20 s).
const WARMUP_HOPS: usize = 2000;

struct Meter {
    sr: f64,
    ch: usize,
    kw: Vec<[Biquad; 2]>,
    det: Biquad,
    frames: u64,
    // Loudness: 400 ms blocks stepping by 100 ms.
    sub_len: usize,
    sub_fill: usize,
    sub_acc: f64,
    subs: [f64; 4],
    sub_count: usize,
    blocks: Vec<f32>,
    // Pauses: the level of every 10 ms.
    hop_len: usize,
    hop_fill: usize,
    hop_acc: f64,
    levels: Vec<f32>,
    hist: [u32; BINS],
    decided: usize,
    thr: f32,
    run: Option<usize>,
    silences: Vec<f32>,
}

impl Meter {
    fn new(sr: u32, ch: usize) -> Meter {
        let s = sr as f64;
        Meter {
            sr: s,
            ch,
            kw: vec![[Biquad::k_shelf(s), Biquad::highpass(s, 38.13547087602444, 0.5003270373238773)]; ch],
            // Pauses are judged on the voice band, so hum and rumble don't hide them.
            det: Biquad::highpass(s, 120.0, 0.707),
            frames: 0,
            sub_len: (sr as usize / 10).max(1),
            sub_fill: 0,
            sub_acc: 0.0,
            subs: [0.0; 4],
            sub_count: 0,
            blocks: Vec::new(),
            hop_len: (sr as usize / 100).max(1),
            hop_fill: 0,
            hop_acc: 0.0,
            levels: Vec::new(),
            hist: [0; BINS],
            decided: 0,
            thr: -50.0,
            run: None,
            silences: Vec::new(),
        }
    }

    fn seconds(&self) -> f64 {
        self.frames as f64 / self.sr
    }

    fn hop_time(&self, hop: usize) -> f32 {
        ((hop * self.hop_len) as f64 / self.sr) as f32
    }

    fn push(&mut self, interleaved: &[f32]) {
        let ch = self.ch;
        let inv = 1.0 / ch as f64;
        // A mono file plays from both speakers, so it counts twice.
        let weight = if ch == 1 { 2.0 } else { 1.0 };
        for frame in interleaved.chunks_exact(ch) {
            let mut mono = 0.0;
            let mut k = 0.0;
            for (c, &x) in frame.iter().enumerate() {
                let x = x as f64;
                mono += x;
                let f = &mut self.kw[c];
                let shelved = f[0].run(x);
                let y = f[1].run(shelved);
                k += y * y;
            }
            self.sample(mono * inv, k * weight);
        }
    }

    fn push_silence(&mut self, frames: u64) {
        for _ in 0..frames.min(self.sr as u64 * 30) {
            self.sample(0.0, 0.0);
        }
    }

    #[inline(always)]
    fn sample(&mut self, mono: f64, k: f64) {
        self.frames += 1;
        self.sub_acc += k;
        self.sub_fill += 1;
        if self.sub_fill == self.sub_len {
            self.subs[self.sub_count % 4] = self.sub_acc / self.sub_len as f64;
            self.sub_count += 1;
            self.sub_acc = 0.0;
            self.sub_fill = 0;
            if self.sub_count >= 4 {
                self.blocks.push((self.subs.iter().sum::<f64>() / 4.0) as f32);
            }
        }
        let d = self.det.run(mono);
        self.hop_acc += d * d;
        self.hop_fill += 1;
        if self.hop_fill == self.hop_len {
            let db = (10.0 * (self.hop_acc / self.hop_len as f64 + 1e-12).log10()) as f32;
            self.hop_acc = 0.0;
            self.hop_fill = 0;
            self.hop(db);
        }
    }

    fn hop(&mut self, db: f32) {
        self.levels.push(db);
        let bin = (((db + 70.0) * 2.0).round().max(0.0) as usize).min(BINS - 1);
        self.hist[bin] += 1;
        let n = self.levels.len();
        if n % 250 == 0 {
            self.thr = threshold(&self.hist);
        }
        if n >= WARMUP_HOPS {
            self.decide(n);
        }
    }

    fn decide(&mut self, upto: usize) {
        let min_hops = (MIN_PAUSE * 100.0) as usize;
        while self.decided < upto {
            let i = self.decided;
            if self.levels[i] < self.thr {
                self.run.get_or_insert(i);
            } else if let Some(start) = self.run.take() {
                if i - start >= min_hops {
                    let (a, b) = (self.hop_time(start), self.hop_time(i));
                    self.silences.push(a);
                    self.silences.push(b);
                }
            }
            self.decided += 1;
        }
    }

    fn finish(&mut self) {
        self.thr = threshold(&self.hist);
        let n = self.levels.len();
        self.decide(n);
        if let Some(start) = self.run.take() {
            if n - start >= (MIN_PAUSE * 100.0) as usize {
                let (a, b) = (self.hop_time(start), self.hop_time(n));
                self.silences.push(a);
                self.silences.push(b);
            }
        }
    }

    /// BS.1770 integrated loudness of what has been heard so far.
    fn loudness(&self) -> Option<f64> {
        let lufs = |z: f64| -0.691 + 10.0 * z.log10();
        let (mut sum, mut n) = (0.0, 0usize);
        for &z in &self.blocks {
            let z = z as f64;
            if z > 0.0 && lufs(z) > -70.0 {
                sum += z;
                n += 1;
            }
        }
        if n == 0 {
            return None;
        }
        let gate = lufs(sum / n as f64) - 10.0;
        let (mut sum, mut n) = (0.0, 0usize);
        for &z in &self.blocks {
            let z = z as f64;
            if z > 0.0 && lufs(z) > gate {
                sum += z;
                n += 1;
            }
        }
        (n > 0).then(|| lufs(sum / n as f64))
    }
}

fn percentile(hist: &[u32], from: usize, p: f64) -> Option<f32> {
    let total: u64 = hist[from..].iter().map(|&c| c as u64).sum();
    if total == 0 {
        return None;
    }
    let target = (total as f64 * p) as u64;
    let mut acc = 0u64;
    for (i, &c) in hist.iter().enumerate().skip(from) {
        acc += c as u64;
        if acc > target {
            return Some(i as f32 / 2.0 - 70.0);
        }
    }
    Some(0.0)
}

/// The level below which a moment counts as a pause. It sits well under the level
/// of speech; in a recording with a steady noise floor it rises to just above that
/// floor, so pauses filled with hiss still count.
fn threshold(hist: &[u32; BINS]) -> f32 {
    // Speech level: the upper part of everything louder than -60 dBFS.
    let Some(speech) = percentile(hist, 20, 0.8) else { return -50.0 };
    let mut thr = (speech - 26.0).clamp(-60.0, -30.0);
    if let Some(floor) = percentile(hist, 0, 0.02) {
        if floor + 5.0 > thr {
            thr = (floor + 5.0).min(speech - 20.0);
        }
    }
    thr
}

// ---------- chapters stored in the file (ID3v2 CHAP frames) ----------

fn syncsafe(b: &[u8]) -> usize {
    ((b[0] as usize & 0x7f) << 21) | ((b[1] as usize & 0x7f) << 14) | ((b[2] as usize & 0x7f) << 7) | (b[3] as usize & 0x7f)
}

fn be32(b: &[u8]) -> usize {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize
}

fn unsync(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        out.push(data[i]);
        if data[i] == 0xFF && data.get(i + 1) == Some(&0) {
            i += 1;
        }
        i += 1;
    }
    out
}

fn id3_frames(mut data: &[u8], ver: u8) -> Vec<([u8; 4], Cow<'_, [u8]>)> {
    let mut out = Vec::new();
    while data.len() >= 10 && data[0] != 0 {
        let id = [data[0], data[1], data[2], data[3]];
        let size = if ver == 4 { syncsafe(&data[4..8]) } else { be32(&data[4..8]) };
        let flags = data[9];
        let Some(body) = data.get(10..10 + size) else { break };
        data = &data[10 + size..];
        if ver == 4 && flags & 0x0C != 0 {
            continue; // compressed or encrypted
        }
        let mut body = Cow::Borrowed(body);
        if ver == 4 && flags & 0x01 != 0 && body.len() >= 4 {
            body = Cow::Owned(body[4..].to_vec());
        }
        if ver == 4 && flags & 0x02 != 0 {
            body = Cow::Owned(unsync(&body));
        }
        out.push((id, body));
    }
    out
}

fn id3_text(b: &[u8]) -> String {
    let Some((&enc, rest)) = b.split_first() else { return String::new() };
    let s = match enc {
        1 | 2 => {
            let (rest, le) = match rest {
                [0xFF, 0xFE, r @ ..] => (r, true),
                [0xFE, 0xFF, r @ ..] => (r, false),
                r => (r, enc == 1),
            };
            let units: Vec<u16> = rest
                .chunks_exact(2)
                .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
                .collect();
            String::from_utf16_lossy(&units)
        }
        3 => String::from_utf8_lossy(rest).to_string(),
        _ => rest.iter().map(|&c| c as char).collect(),
    };
    s.split('\0').next().unwrap_or("").trim().to_string()
}

/// Reads CHAP frames from an ID3v2 tag at the start of `r`.
pub fn id3_chapters(r: &mut impl Read) -> Vec<Chapter> {
    let mut head = [0u8; 10];
    if r.read_exact(&mut head).is_err() || &head[..3] != b"ID3" {
        return Vec::new();
    }
    let (ver, flags, size) = (head[3], head[5], syncsafe(&head[6..10]));
    if !(3..=4).contains(&ver) || size > 64 << 20 {
        return Vec::new();
    }
    let mut tag = vec![0u8; size];
    if r.read_exact(&mut tag).is_err() {
        return Vec::new();
    }
    if ver == 3 && flags & 0x80 != 0 {
        tag = unsync(&tag);
    }
    let mut start = 0;
    if flags & 0x40 != 0 && tag.len() >= 4 {
        start = if ver == 3 { 4 + be32(&tag[..4]) } else { syncsafe(&tag[..4]) };
    }
    let mut out = Vec::new();
    for (id, body) in id3_frames(tag.get(start..).unwrap_or(&[]), ver) {
        if &id != b"CHAP" {
            continue;
        }
        let Some(nul) = body.iter().position(|&b| b == 0) else { continue };
        let Some(times) = body.get(nul + 1..nul + 17) else { continue };
        let ms = be32(&times[..4]);
        if ms == 0xFFFF_FFFF {
            continue;
        }
        let mut ch = Chapter { start: ms as f64 / 1000.0, ..Default::default() };
        for (sub, b) in id3_frames(&body[nul + 17..], ver) {
            match &sub {
                b"TIT2" => ch.title = id3_text(&b),
                b"WXXX" => {
                    // encoding, description (terminated), then the address
                    let wide = matches!(b.first(), Some(1) | Some(2));
                    let rest = b.get(1..).unwrap_or(&[]);
                    let skip = if wide {
                        rest.chunks_exact(2).position(|c| c == [0, 0]).map(|i| (i + 1) * 2)
                    } else {
                        rest.iter().position(|&c| c == 0).map(|i| i + 1)
                    };
                    let url: String = rest.get(skip.unwrap_or(0)..).unwrap_or(&[]).iter().map(|&c| c as char).collect();
                    let url = url.trim_matches('\0').trim().to_string();
                    if url.starts_with("http") {
                        ch.url = Some(url);
                    }
                }
                _ => {}
            }
        }
        if !ch.title.is_empty() {
            out.push(ch);
        }
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

/// Podcasting 2.0 chapters (the JSON a feed's `podcast:chapters` tag points to).
pub fn json_chapters(text: &str) -> Vec<Chapter> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return Vec::new() };
    let mut out: Vec<Chapter> = v["chapters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["toc"].as_bool() != Some(false))
        .filter_map(|c| {
            let start = c["startTime"].as_f64()?;
            let title = c["title"].as_str().unwrap_or("").trim().to_string();
            (!title.is_empty() && start >= 0.0).then(|| Chapter {
                start,
                title,
                url: c["url"].as_str().filter(|u| u.starts_with("http")).map(String::from),
            })
        })
        .collect();
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

// ---------- the pass ----------

#[derive(Default)]
struct Progress {
    state: &'static str,
    up_to: f64,
    duration: Option<f64>,
    loudness: Option<f64>,
    /// Enough of the stream has been seen to judge its bitrate.
    judged: bool,
    vbr: bool,
    remux: bool,
    silences: Vec<f32>,
    chapters: Vec<Chapter>,
}

struct Job {
    progress: Mutex<Progress>,
    cancel: Arc<AtomicBool>,
}

/// Tracks whether an MP3's frames are all one size (constant bitrate).
#[derive(Default)]
struct Sizes {
    counts: HashMap<usize, u32>,
    total: u32,
}

impl Sizes {
    fn add(&mut self, len: usize) {
        *self.counts.entry(len).or_default() += 1;
        self.total += 1;
    }
    fn varies(&self) -> bool {
        let Some((&mode, _)) = self.counts.iter().max_by_key(|(_, &c)| c) else { return false };
        // Padding makes constant-bitrate frames differ by a byte.
        let near: u32 = self.counts.iter().filter(|(&l, _)| l.abs_diff(mode) <= 1).map(|(_, &c)| c).sum();
        self.total - near > 8.max(self.total / 300)
    }
}

struct Outcome {
    duration: f64,
    loudness: Option<f64>,
    vbr: bool,
    silences: Vec<f32>,
    chapters: Vec<Chapter>,
    /// (pause threshold, speech level, share of time under the threshold)
    #[cfg(test)]
    debug: (f32, f32, f32),
}

fn analyse(mut reader: Reader, ext: &str, job: &Job, tick: &dyn Fn()) -> Result<Outcome, String> {
    let chapters = id3_chapters(&mut reader);
    reader.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    if !chapters.is_empty() {
        job.progress.lock().unwrap().chapters = chapters.clone();
    }

    let mss = MediaSourceStream::new(Box::new(reader), MediaSourceStreamOptions { buffer_len: 256 * 1024 });
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions { enable_gapless: true, ..Default::default() }, &MetadataOptions::default())
        .map_err(|e| format!("unreadable: {e}"))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some())
        .ok_or("no audio track")?;
    let track_id = track.id;
    let is_mp3 = track.codec_params.codec == CODEC_TYPE_MP3;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("no decoder: {e}"))?;

    let mut meter: Option<Meter> = None;
    let mut buf: Option<SampleBuffer<f32>> = None;
    let mut sizes = Sizes::default();
    // Raw AAC has no index either, so seeks in it are guesses too.
    let unindexed = ext == "aac";
    let mut bad = 0u32;
    let mut sent = 0usize;
    let mut last_tick = Instant::now();
    let mut last_pub = 0.0f64;
    // The loudness so far is worked out from everything heard so far, so it is asked for
    // less and less often as a long file goes on (every ten seconds of a twenty-hour
    // book would go over its whole history seven thousand times).
    let mut loud: Option<f64> = None;
    let mut loud_due = 30.0f64;

    loop {
        if job.cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => {
                if job.cancel.load(Ordering::Relaxed) {
                    return Err("cancelled".into());
                }
                if meter.is_some() {
                    break; // keep what we have
                }
                return Err(format!("unreadable: {e}"));
            }
        };
        if packet.track_id() != track_id {
            continue;
        }
        if is_mp3 {
            sizes.add(packet.buf().len());
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                bad = 0;
                let spec = *decoded.spec();
                let ch = spec.channels.count();
                if ch == 0 || decoded.frames() == 0 {
                    continue;
                }
                let m = meter.get_or_insert_with(|| Meter::new(spec.rate, ch));
                if m.ch != ch || m.sr as u32 != spec.rate {
                    break; // the stream changed shape; stop where the timeline is still sure
                }
                if buf.as_ref().map_or(true, |b| b.capacity() < decoded.capacity() * ch) {
                    buf = Some(SampleBuffer::new(decoded.capacity() as u64, spec));
                }
                let sb = buf.as_mut().unwrap();
                sb.copy_interleaved_ref(decoded);
                m.push(sb.samples());
            }
            Err(SymError::DecodeError(_)) => {
                bad += 1;
                if bad > 400 {
                    break;
                }
                if let Some(m) = meter.as_mut() {
                    m.push_silence(packet.dur());
                }
            }
            Err(e) => {
                if meter.is_some() {
                    break;
                }
                return Err(format!("undecodable: {e}"));
            }
        }

        // Share progress every ten seconds of audio.
        if let Some(m) = meter.as_ref() {
            let t = m.seconds();
            if t - last_pub >= 10.0 {
                last_pub = t;
                if t >= loud_due {
                    loud = m.loudness();
                    loud_due = (t * 1.1).max(t + 10.0);
                }
                let mut p = job.progress.lock().unwrap();
                p.up_to = m.hop_time(m.decided) as f64;
                p.silences.extend_from_slice(&m.silences[sent..]);
                sent = m.silences.len();
                p.loudness = loud;
                p.judged = !is_mp3 || sizes.total >= 400;
                p.vbr = unindexed || (is_mp3 && sizes.varies());
                drop(p);
                if last_tick.elapsed() >= Duration::from_millis(400) {
                    last_tick = Instant::now();
                    tick();
                }
            }
        }
    }

    let mut m = meter.ok_or("no audio decoded")?;
    m.finish();
    Ok(Outcome {
        #[cfg(test)]
        debug: (
            m.thr,
            percentile(&m.hist, 20, 0.8).unwrap_or(0.0),
            m.levels.iter().filter(|&&l| l < m.thr).count() as f32 / m.levels.len().max(1) as f32,
        ),
        duration: m.seconds(),
        loudness: m.loudness(),
        vbr: unindexed || (is_mp3 && sizes.varies()),
        silences: std::mem::take(&mut m.silences),
        chapters,
    })
}

// ---------- the service ----------

pub struct Analyzer {
    db: Arc<Db>,
    jobs: Mutex<HashMap<i64, Arc<Job>>>,
    notify: Box<dyn Fn(i64) + Send + Sync>,
}

fn snapshot_of(id: i64, p: &Progress, from: usize) -> Snapshot {
    let from = from.min(p.silences.len()) & !1;
    Snapshot {
        episode_id: id,
        state: p.state,
        up_to: p.up_to,
        duration: p.duration,
        loudness: p.loudness,
        exact: p.judged && !p.vbr,
        remux: p.remux,
        from,
        silences: p.silences[from..].to_vec(),
        chapters: p.chapters.clone(),
    }
}

impl Analyzer {
    pub fn new(db: Arc<Db>, notify: impl Fn(i64) + Send + Sync + 'static) -> Arc<Analyzer> {
        Arc::new(Analyzer { db, jobs: Mutex::new(HashMap::new()), notify: Box::new(notify) })
    }

    /// Starts listening to an episode, replacing anything known about it.
    pub fn start(self: &Arc<Self>, id: i64, source: Source, ext: &str) {
        let job = Arc::new(Job {
            progress: Mutex::new(Progress { state: "running", ..Default::default() }),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        if let Some(old) = self.jobs.lock().unwrap().insert(id, job.clone()) {
            old.cancel.store(true, Ordering::Relaxed);
        }
        let _ = self.db.delete_analysis(id);
        let me = self.clone();
        let ext = ext.to_string();
        let spawned = std::thread::Builder::new().name("analysis".into()).spawn(move || {
            lower_priority();
            me.run(id, source, &ext, &job);
        });
        if spawned.is_err() {
            self.jobs.lock().unwrap().remove(&id);
        }
    }

    fn run(self: &Arc<Self>, id: i64, source: Source, ext: &str, job: &Arc<Job>) {
        let truncated = Arc::new(AtomicBool::new(false));
        let (paths, rx, final_path) = match source {
            Source::File(p) => ([p.clone(), p.clone()], None, p),
            Source::Growing { part, done, rx } => ([part, done.clone()], Some(rx), done),
        };
        let reader = Reader { file: None, paths, rx, pos: 0, cursor: 0, cancel: job.cancel.clone(), truncated: truncated.clone() };
        let started = Instant::now();
        // A decoder tripping over a damaged file must not leave the job hanging.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| analyse(reader, ext, job, &|| (self.notify)(id))))
            .unwrap_or_else(|_| Err("the decoder gave up on this file".into()));
        let cancelled = job.cancel.load(Ordering::Relaxed);
        let partial = truncated.load(Ordering::Relaxed);

        let row = match &result {
            Ok(o) => {
                // A varying bitrate means the plain file can't be seeked exactly;
                // see whether it can be repackaged.
                let remux = o.vbr && !partial && ext == "mp3" && crate::mp4::build(&final_path).is_ok();
                log::info!(
                    "analysed {}: {:.0} s of audio in {:.1} s, {} pauses, {:.1} LUFS{}{}",
                    if id < 0 { format!("audiobook file {}", -id) } else { format!("episode {id}") },
                    o.duration,
                    started.elapsed().as_secs_f64(),
                    o.silences.len() / 2,
                    o.loudness.unwrap_or(f64::NAN),
                    if o.vbr { ", variable bitrate" } else { "" },
                    if partial { ", download incomplete" } else { "" },
                );
                AnalysisRow {
                    ok: true,
                    duration: Some(o.duration),
                    loudness: o.loudness,
                    vbr: o.vbr,
                    remux,
                    silences: o.silences.clone(),
                    chapters_json: serde_json::to_string(&o.chapters).unwrap_or_default(),
                }
            }
            Err(e) => {
                if !cancelled {
                    log::info!("couldn't analyse episode {id}: {e}");
                }
                AnalysisRow::default()
            }
        };

        {
            let mut p = job.progress.lock().unwrap_or_else(|e| e.into_inner());
            if let Ok(o) = result {
                p.state = if partial { "partial" } else { "done" };
                p.up_to = o.duration;
                p.duration = (!partial).then_some(o.duration);
                p.loudness = o.loudness;
                p.judged = true;
                p.vbr = o.vbr;
                p.remux = row.remux;
                p.silences = o.silences;
                p.chapters = o.chapters;
            } else {
                p.state = "failed";
            }
        }
        if cancelled {
            return; // whoever cancelled has taken our place in the map
        }
        // A complete result is kept in the library; an incomplete one lives only
        // as long as this run of the app.
        if !partial {
            let _ = self.db.save_analysis(id, VERSION, &row);
            let mut jobs = self.jobs.lock().unwrap();
            if jobs.get(&id).is_some_and(|j| Arc::ptr_eq(j, job)) {
                jobs.remove(&id);
            }
        }
        (self.notify)(id);
    }

    /// Forgets an episode (its download was removed or is being replaced).
    pub fn forget(&self, id: i64) {
        if let Some(j) = self.jobs.lock().unwrap().remove(&id) {
            j.cancel.store(true, Ordering::Relaxed);
        }
        let _ = self.db.delete_analysis(id);
    }

    /// What is known about an episode, with the pauses from index `from` on.
    pub fn get(&self, id: i64, from: usize) -> Snapshot {
        if let Some(j) = self.jobs.lock().unwrap().get(&id).cloned() {
            return snapshot_of(id, &j.progress.lock().unwrap(), from);
        }
        match self.db.load_analysis(id, VERSION) {
            Ok(Some(row)) => {
                let p = Progress {
                    state: if row.ok { "done" } else { "failed" },
                    up_to: row.duration.unwrap_or(0.0),
                    duration: row.duration,
                    loudness: row.loudness,
                    judged: true,
                    vbr: row.vbr,
                    remux: row.remux,
                    silences: row.silences,
                    chapters: serde_json::from_str(&row.chapters_json).unwrap_or_default(),
                };
                snapshot_of(id, &p, from)
            }
            _ => Snapshot {
                episode_id: id,
                state: "none",
                loudness: self.db.loudness(id).ok().flatten(),
                ..Default::default()
            },
        }
    }
}

#[cfg(windows)]
fn lower_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
}

#[cfg(not(windows))]
fn lower_priority() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_file(path: &str) -> Outcome {
        let p = PathBuf::from(path);
        let ext = p.extension().unwrap().to_string_lossy().to_string();
        let job = Job { progress: Mutex::new(Progress::default()), cancel: Arc::new(AtomicBool::new(false)) };
        let reader = Reader {
            file: None,
            paths: [p.clone(), p],
            rx: None,
            pos: 0,
            cursor: 0,
            cancel: job.cancel.clone(),
            truncated: Arc::new(AtomicBool::new(false)),
        };
        analyse(reader, &ext, &job, &|| {}).expect("analysis")
    }

    /// `UNDERTONE_TEST_AUDIO=a.mp3;b.m4a cargo test analyse_files -- --nocapture`
    /// prints what the analyser hears in each file.
    #[test]
    fn analyse_files() {
        let Ok(list) = std::env::var("UNDERTONE_TEST_AUDIO") else { return };
        for path in list.split(';').filter(|p| !p.is_empty()) {
            let t = Instant::now();
            let o = run_file(path);
            let total: f32 = o.silences.chunks(2).map(|c| c[1] - c[0]).sum();
            println!(
                "{path}\n  {:.2} s in {:.2} s, loudness {:?}, vbr {}, {} pauses totalling {:.1} s, {} chapters",
                o.duration,
                t.elapsed().as_secs_f64(),
                o.loudness.map(|l| (l * 100.0).round() / 100.0),
                o.vbr,
                o.silences.len() / 2,
                total,
                o.chapters.len()
            );
            let lens: Vec<f32> = o.silences.chunks(2).map(|c| c[1] - c[0]).collect();
            let bucket = |lo: f32, hi: f32| {
                let v: Vec<f32> = lens.iter().copied().filter(|&l| l >= lo && l < hi).collect();
                format!("{}x/{:.0}s", v.len(), v.iter().sum::<f32>())
            };
            println!(
                "  threshold {:.1} dB, speech {:.1} dB, {:.1}% of time under it; pauses .25-.4: {}, .4-.6: {}, .6-1: {}, 1-2: {}, 2+: {}",
                o.debug.0,
                o.debug.1,
                o.debug.2 * 100.0,
                bucket(0.25, 0.4),
                bucket(0.4, 0.6),
                bucket(0.6, 1.0),
                bucket(1.0, 2.0),
                bucket(2.0, 1e9)
            );
            let show: Vec<String> = o.silences.chunks(2).take(12).map(|c| format!("{:.2}-{:.2}", c[0], c[1])).collect();
            println!("  first pauses: {}", show.join(" "));
            let mid: Vec<String> =
                o.silences.chunks(2).filter(|c| c[0] > 1200.0).take(6).map(|c| format!("{:.2}-{:.2}", c[0], c[1])).collect();
            println!("  around 1200 s: {}", mid.join(" "));
            for c in o.chapters.iter().take(5) {
                println!("  chapter {:.1} {}", c.start, c.title);
            }
        }
    }

    /// Bursts of tone with gaps between them: the gaps come back as pauses, at the
    /// right times, and the loudness matches the standard's reference point.
    #[test]
    fn meter_finds_pauses_and_loudness() {
        let sr = 48_000u32;
        let mut m = Meter::new(sr, 1);
        // 60 s: each 2 s is 1.3 s of 997 Hz at -20 dBFS, then 0.7 s of faint noise.
        let mut seed = 12345u32;
        let samples: Vec<f32> = (0..sr as usize * 60)
            .map(|i| {
                let t = i as f64 / sr as f64;
                if t % 2.0 < 1.3 {
                    (0.1 * (2.0 * std::f64::consts::PI * 997.0 * t).sin()) as f32
                } else {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    ((seed >> 8) as f32 / 16_777_216.0 - 0.5) * 0.0004
                }
            })
            .collect();
        for chunk in samples.chunks(1152) {
            m.push(chunk);
        }
        m.finish();
        assert_eq!(m.silences.len() / 2, 30, "{:?}", &m.silences[..8.min(m.silences.len())]);
        for (i, p) in m.silences.chunks(2).enumerate() {
            let start = i as f32 * 2.0 + 1.3;
            assert!((p[0] - start).abs() < 0.03 && (p[1] - (start + 0.7)).abs() < 0.03, "pause {i}: {p:?}");
        }
    }

    /// The standard's reference point: a 997 Hz sine at -20 dBFS in one channel reads
    /// -23 LUFS, so a mono file (heard from both speakers) reads -20.
    #[test]
    fn loudness_matches_bs1770() {
        let sr = 44_100u32;
        let tone = |i: usize| (0.1 * (2.0 * std::f64::consts::PI * 997.0 * i as f64 / sr as f64).sin()) as f32;
        let mut mono = Meter::new(sr, 1);
        let mut stereo = Meter::new(sr, 2);
        for i in 0..sr as usize * 20 {
            mono.push(&[tone(i)]);
            stereo.push(&[tone(i), 0.0]);
        }
        let (m, s) = (mono.loudness().unwrap(), stereo.loudness().unwrap());
        assert!((m + 20.0).abs() < 0.1, "{m}");
        assert!((s + 23.0).abs() < 0.1, "{s}");
    }

    #[test]
    fn threshold_sits_under_speech() {
        let mut hist = [0u32; BINS];
        // Speech around -20 dBFS, pauses at -75 (clamped into the lowest bin).
        hist[100] = 700;
        hist[90] = 200;
        hist[0] = 100;
        let thr = threshold(&hist);
        assert!((-48.0..=-44.0).contains(&thr), "{thr}");
        // A hissy recording: floor at -42 dBFS.
        let mut hist = [0u32; BINS];
        hist[100] = 700;
        hist[56] = 300;
        let thr = threshold(&hist);
        assert!((-40.0..=-36.0).contains(&thr), "{thr}");
    }

    #[test]
    fn json_chapters_parse() {
        let c = json_chapters(r#"{"version":"1.2.0","chapters":[{"startTime":0,"title":"Intro"},{"startTime":95.5,"title":"Main","url":"https://x.example/a"},{"startTime":3,"title":"Hidden","toc":false}]}"#);
        assert_eq!(c.len(), 2);
        assert_eq!(c[1].start, 95.5);
        assert_eq!(c[1].url.as_deref(), Some("https://x.example/a"));
    }

    #[test]
    fn id3_chapters_parse() {
        // A v2.3 tag holding one CHAP frame with a TIT2 title.
        let title = b"\x00Hello";
        let mut sub = b"TIT2".to_vec();
        sub.extend_from_slice(&(title.len() as u32).to_be_bytes());
        sub.extend_from_slice(&[0, 0]);
        sub.extend_from_slice(title);
        let mut body = b"ch0\0".to_vec();
        body.extend_from_slice(&61_500u32.to_be_bytes());
        body.extend_from_slice(&90_000u32.to_be_bytes());
        body.extend_from_slice(&[0xFF; 8]);
        body.extend_from_slice(&sub);
        let mut frame = b"CHAP".to_vec();
        frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(&body);
        let mut tag = b"ID3\x03\x00\x00".to_vec();
        let n = frame.len();
        tag.extend_from_slice(&[(n >> 21) as u8 & 0x7f, (n >> 14) as u8 & 0x7f, (n >> 7) as u8 & 0x7f, n as u8 & 0x7f]);
        tag.extend_from_slice(&frame);
        let c = id3_chapters(&mut &tag[..]);
        assert_eq!(c, vec![Chapter { start: 61.5, title: "Hello".into(), url: None }]);
    }
}
