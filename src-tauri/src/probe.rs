//! Reads what an audio file says about itself, without decoding it: its length, its
//! tags, its chapters and whether it carries a cover.
//!
//! M4B/M4A files are read here directly (the tags, and chapters in both the forms in
//! use: a chapter track, and the older `chpl` list). Everything else goes through
//! Symphonia, plus the ID3 chapter reader the analyser already has.

use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, MetadataRevision, StandardTagKey};
use symphonia::core::probe::Hint;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Probe {
    pub duration: f64,
    pub title: String,
    pub album: String,
    pub artist: String,
    pub album_artist: String,
    /// By convention the narrator of an audiobook.
    pub composer: String,
    pub series: String,
    /// The book's number in its series.
    pub part: Option<f64>,
    /// (number, of how many); the total is 0 when the file doesn't say.
    pub track: Option<(u32, u32)>,
    pub disc: Option<(u32, u32)>,
    /// (seconds from the start, title)
    pub chapters: Vec<(f64, String)>,
    pub cover: bool,
}

pub fn is_mp4(ext: &str) -> bool {
    matches!(ext, "m4b" | "m4a" | "mp4")
}

pub fn probe(path: &Path) -> Result<Probe, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut p = if is_mp4(&ext) { probe_mp4(path)? } else { probe_other(path, &ext)? };
    for s in [&mut p.title, &mut p.album, &mut p.artist, &mut p.album_artist, &mut p.composer, &mut p.series] {
        *s = s.trim().trim_matches('\0').to_string();
    }
    for (_, t) in p.chapters.iter_mut() {
        *t = t.trim().trim_matches('\0').to_string();
    }
    p.chapters.retain(|(at, _)| at.is_finite() && *at >= 0.0 && (p.duration <= 0.0 || *at < p.duration));
    p.chapters.sort_by(|a, b| a.0.total_cmp(&b.0));
    p.chapters.dedup_by(|b, a| (b.0 - a.0).abs() < 0.05);
    Ok(p)
}

/// The cover picture inside an audio file, if it has one.
pub fn embedded_cover(path: &Path) -> Option<Vec<u8>> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if is_mp4(&ext) {
        let mut f = File::open(path).ok()?;
        let moov = read_moov(&mut f).ok()??;
        let mut cover = None;
        each_tag(&moov, &mut |key, _, data| {
            if key == "covr" && cover.is_none() && data.len() > 64 {
                cover = Some(data.to_vec());
            }
        });
        return cover;
    }
    let file = File::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(&ext);
    let mut probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .ok()?;
    let pick = |rev: &MetadataRevision| rev.visuals().iter().max_by_key(|v| v.data.len()).map(|v| v.data.to_vec());
    if let Some(found) = probed.metadata.get().and_then(|m| m.current().and_then(pick)) {
        return Some(found);
    }
    let found = probed.format.metadata().current().and_then(pick);
    found
}

// ---------- everything that isn't MP4 ----------

fn number_of(s: &str) -> Option<(u32, u32)> {
    let mut it = s.split('/');
    let n: u32 = it.next()?.trim().parse().ok()?;
    let of: u32 = it.next().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
    Some((n, of))
}

fn take_tags(rev: &MetadataRevision, p: &mut Probe) {
    for tag in rev.tags() {
        let v = tag.value.to_string();
        let v = v.trim();
        if v.is_empty() {
            continue;
        }
        let set = |slot: &mut String| {
            if slot.is_empty() {
                *slot = v.to_string();
            }
        };
        match tag.std_key {
            Some(StandardTagKey::TrackTitle) => set(&mut p.title),
            Some(StandardTagKey::Album) => set(&mut p.album),
            Some(StandardTagKey::Artist) => set(&mut p.artist),
            Some(StandardTagKey::AlbumArtist) => set(&mut p.album_artist),
            Some(StandardTagKey::Composer) => set(&mut p.composer),
            Some(StandardTagKey::TrackNumber) => p.track = p.track.or_else(|| number_of(v)),
            Some(StandardTagKey::DiscNumber) => p.disc = p.disc.or_else(|| number_of(v)),
            _ => {
                let key = tag.key.to_ascii_lowercase();
                if key.ends_with("series") {
                    set(&mut p.series);
                } else if key.ends_with("series-part") || key.ends_with("series_index") {
                    p.part = p.part.or_else(|| v.parse().ok());
                }
            }
        }
    }
    if !rev.visuals().is_empty() {
        p.cover = true;
    }
}

fn probe_other(path: &Path, ext: &str) -> Result<Probe, String> {
    let mut p = Probe::default();
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let mut probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| format!("unreadable: {e}"))?;
    if let Some(m) = probed.metadata.get() {
        if let Some(rev) = m.current() {
            take_tags(rev, &mut p);
        }
    }
    let mut format = probed.format;
    if let Some(rev) = format.metadata().current() {
        take_tags(rev, &mut p);
    }
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.sample_rate.is_some())
        .ok_or("no audio track")?;
    let id = track.id;
    let rate = track.codec_params.sample_rate.unwrap_or(44_100) as f64;
    let time_base = track.codec_params.time_base;
    let to_secs = |ts: u64| match time_base {
        Some(tb) => {
            let t = tb.calc_time(ts);
            t.seconds as f64 + t.frac
        }
        None => ts as f64 / rate,
    };
    match track.codec_params.n_frames {
        Some(n) if n > 0 => p.duration = to_secs(n),
        _ => {
            // No frame count in the header: walk the packets (their lengths, not their audio).
            let mut total = 0u64;
            while let Ok(packet) = format.next_packet() {
                if packet.track_id() == id {
                    total = total.max(packet.ts() + packet.dur());
                }
            }
            p.duration = to_secs(total);
        }
    }
    if ext == "mp3" {
        if let Ok(mut f) = File::open(path) {
            p.chapters = crate::analysis::id3_chapters(&mut f).into_iter().map(|c| (c.start, c.title)).collect();
        }
    }
    Ok(p)
}

// ---------- MP4 ----------

fn be16(b: &[u8]) -> u32 {
    u16::from_be_bytes([b[0], b[1]]) as u32
}
fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// The boxes inside a box: (type, contents).
fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        if data.len() < 8 {
            return None;
        }
        let mut size = be32(data) as usize;
        let typ = [data[4], data[5], data[6], data[7]];
        let mut head = 8;
        if size == 1 {
            if data.len() < 16 {
                return None;
            }
            size = be64(&data[8..]) as usize;
            head = 16;
        } else if size == 0 {
            size = data.len();
        }
        if size < head || size > data.len() {
            return None;
        }
        let body = &data[head..size];
        data = &data[size..];
        Some((typ, body))
    })
}

fn child<'a>(data: &'a [u8], typ: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(t, _)| t == typ).map(|(_, b)| b)
}

/// Finds the `moov` box (it may sit after gigabytes of audio) and reads it whole.
fn read_moov(f: &mut File) -> std::io::Result<Option<Vec<u8>>> {
    let len = f.metadata()?.len();
    let mut pos = 0u64;
    let mut head = [0u8; 16];
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos))?;
        f.read_exact(&mut head[..8])?;
        let mut size = be32(&head) as u64;
        let mut header = 8u64;
        if size == 1 {
            f.read_exact(&mut head[8..16])?;
            size = be64(&head[8..]);
            header = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < header || pos + size > len {
            return Ok(None);
        }
        if &head[4..8] == b"moov" {
            if size - header > 512 << 20 {
                return Ok(None);
            }
            let mut buf = vec![0u8; (size - header) as usize];
            f.read_exact(&mut buf)?;
            return Ok(Some(buf));
        }
        pos += size;
    }
    Ok(None)
}

/// (timescale, duration) from an `mvhd` or `mdhd` box.
fn times(b: &[u8]) -> Option<(u32, u64)> {
    match *b.first()? {
        1 if b.len() >= 32 => Some((be32(&b[20..]), be64(&b[24..]))),
        0 if b.len() >= 20 => Some((be32(&b[12..]), be32(&b[16..]) as u64)),
        _ => None,
    }
}

struct Trak<'a> {
    id: u32,
    handler: [u8; 4],
    timescale: u32,
    duration: u64,
    /// Tracks this one names as holding its chapters.
    chapters_in: Vec<u32>,
    stbl: Option<&'a [u8]>,
}

fn trak(data: &[u8]) -> Trak<'_> {
    let mut t = Trak { id: 0, handler: [0; 4], timescale: 0, duration: 0, chapters_in: Vec::new(), stbl: None };
    for (typ, body) in boxes(data) {
        match &typ {
            b"tkhd" => {
                let at = if body.first() == Some(&1) { 20 } else { 12 };
                if body.len() >= at + 4 {
                    t.id = be32(&body[at..]);
                }
            }
            b"tref" => {
                if let Some(chap) = child(body, b"chap") {
                    t.chapters_in = chap.chunks_exact(4).map(be32).collect();
                }
            }
            b"mdia" => {
                for (typ, body) in boxes(body) {
                    match &typ {
                        b"mdhd" => {
                            if let Some((ts, d)) = times(body) {
                                t.timescale = ts;
                                t.duration = d;
                            }
                        }
                        b"hdlr" if body.len() >= 12 => t.handler = [body[8], body[9], body[10], body[11]],
                        b"minf" => t.stbl = child(body, b"stbl"),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    t
}

fn text_of(b: &[u8]) -> String {
    match b {
        [0xFE, 0xFF, rest @ ..] => {
            let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&units)
        }
        [0xFF, 0xFE, rest @ ..] => {
            let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(b).to_string(),
    }
}

/// Chapters kept as a text track: each sample is a title, its time the chapter's start.
fn track_chapters(f: &mut File, t: &Trak) -> Vec<(f64, String)> {
    const MOST: usize = 5000;
    let Some(stbl) = t.stbl else { return Vec::new() };
    if t.timescale == 0 {
        return Vec::new();
    }
    let table = |typ: &[u8; 4]| child(stbl, typ).filter(|b| b.len() >= 8);
    // When each sample starts.
    let mut starts: Vec<u64> = Vec::new();
    if let Some(stts) = table(b"stts") {
        let mut at = 0u64;
        'outer: for e in stts[8..].chunks_exact(8).take(be32(&stts[4..]) as usize) {
            for _ in 0..be32(e) {
                if starts.len() >= MOST {
                    break 'outer;
                }
                starts.push(at);
                at += be32(&e[4..]) as u64;
            }
        }
    }
    // How big each is.
    let sizes: Vec<u32> = match table(b"stsz") {
        Some(stsz) if stsz.len() >= 12 => {
            let (fixed, count) = (be32(&stsz[4..]), be32(&stsz[8..]) as usize);
            if fixed != 0 {
                vec![fixed; count.min(MOST)]
            } else {
                stsz[12..].chunks_exact(4).take(count.min(MOST)).map(be32).collect()
            }
        }
        _ => Vec::new(),
    };
    // Where each chunk of samples is, and how many samples a chunk holds.
    let chunk_offsets: Vec<u64> = if let Some(stco) = table(b"stco") {
        stco[8..].chunks_exact(4).take(be32(&stco[4..]) as usize).map(|c| be32(c) as u64).collect()
    } else if let Some(co64) = table(b"co64") {
        co64[8..].chunks_exact(8).take(be32(&co64[4..]) as usize).map(be64).collect()
    } else {
        Vec::new()
    };
    let per_chunk: Vec<(u32, u32)> = table(b"stsc")
        .map(|stsc| stsc[8..].chunks_exact(12).take(be32(&stsc[4..]) as usize).map(|e| (be32(e), be32(&e[4..]))).collect())
        .unwrap_or_default();
    let mut offsets: Vec<u64> = Vec::with_capacity(sizes.len());
    'chunks: for (i, base) in chunk_offsets.iter().enumerate() {
        let chunk_no = i as u32 + 1;
        let n = per_chunk.iter().rev().find(|(first, _)| *first <= chunk_no).map(|e| e.1).unwrap_or(1);
        let mut at = *base;
        for _ in 0..n {
            let Some(size) = sizes.get(offsets.len()) else { break 'chunks };
            offsets.push(at);
            at += *size as u64;
        }
    }
    let mut out = Vec::new();
    for (i, (&offset, &size)) in offsets.iter().zip(&sizes).enumerate() {
        let Some(&start) = starts.get(i) else { break };
        if size < 2 {
            continue;
        }
        let mut buf = vec![0u8; size.min(4096) as usize];
        if f.seek(SeekFrom::Start(offset)).is_err() || f.read_exact(&mut buf).is_err() {
            continue;
        }
        let len = (be16(&buf) as usize).min(buf.len() - 2);
        out.push((start as f64 / t.timescale as f64, text_of(&buf[2..2 + len])));
    }
    out
}

/// The older chapter list (`chpl`, from Nero): starts in units of 100 ns.
fn list_chapters(chpl: &[u8]) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    let Some(&version) = chpl.first() else { return out };
    let mut at = if version == 0 { 4 } else { 8 };
    let Some(&count) = chpl.get(at) else { return out };
    at += 1;
    for _ in 0..count {
        let Some(head) = chpl.get(at..at + 9) else { break };
        let len = head[8] as usize;
        let Some(title) = chpl.get(at + 9..at + 9 + len) else { break };
        out.push((be64(head) as f64 / 10_000_000.0, text_of(title)));
        at += 9 + len;
    }
    out
}

/// Calls `f(key, type, value)` for each tag in a `moov` box. Keys are the four letters
/// of the classic iTunes tags ("©nam", "trkn", "covr"), or the lowercased name of a
/// free-form or QuickTime-keyed one ("series").
fn each_tag(moov: &[u8], f: &mut dyn FnMut(&str, u32, &[u8])) {
    let mut metas: Vec<&[u8]> = Vec::new();
    for (typ, body) in boxes(moov) {
        match &typ {
            b"meta" => metas.push(body),
            b"udta" => metas.extend(boxes(body).filter(|(t, _)| t == b"meta").map(|(_, b)| b)),
            _ => {}
        }
    }
    for meta in metas {
        // Usually a version word comes first; QuickTime's own files leave it out.
        let inner = if meta.len() >= 8 && &meta[4..8] == b"hdlr" { meta } else { meta.get(4..).unwrap_or(&[]) };
        let names: Vec<String> = child(inner, b"keys")
            .filter(|k| k.len() >= 8)
            .map(|k| {
                boxes(&k[8..])
                    .map(|(_, name)| {
                        let s = String::from_utf8_lossy(name).to_lowercase();
                        s.rsplit('.').next().unwrap_or("").to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let Some(ilst) = child(inner, b"ilst") else { continue };
        for (typ, item) in boxes(ilst) {
            let Some(data) = child(item, b"data").filter(|d| d.len() >= 8) else { continue };
            let (kind, value) = (be32(data) & 0x00FF_FFFF, &data[8..]);
            let key: String = if &typ == b"----" {
                child(item, b"name").and_then(|n| n.get(4..)).map(|n| String::from_utf8_lossy(n).to_lowercase()).unwrap_or_default()
            } else if !names.is_empty() && typ[0] == 0 {
                names.get((be32(&typ) as usize).wrapping_sub(1)).cloned().unwrap_or_default()
            } else {
                typ.iter().map(|&c| if c == 0xA9 { '©' } else { c as char }).collect()
            };
            f(&key, kind, value);
        }
    }
}

fn probe_mp4(path: &Path) -> Result<Probe, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let moov = read_moov(&mut f).map_err(|e| e.to_string())?.ok_or("not an MP4 file with an index")?;
    let mut p = Probe::default();

    let traks: Vec<Trak> = boxes(&moov).filter(|(t, _)| t == b"trak").map(|(_, b)| trak(b)).collect();
    if let Some((ts, d)) = child(&moov, b"mvhd").and_then(times).filter(|(ts, d)| *ts > 0 && *d > 0) {
        p.duration = d as f64 / ts as f64;
    }
    if let Some(audio) = traks.iter().find(|t| &t.handler == b"soun" && t.timescale > 0) {
        let d = audio.duration as f64 / audio.timescale as f64;
        // Trust the sound track's own length where the two disagree (a long chapter track).
        if d > 0.0 && (p.duration <= 0.0 || d < p.duration) {
            p.duration = d;
        }
    }
    if p.duration <= 0.0 {
        return Err("no length".into());
    }

    each_tag(&moov, &mut |key, kind, v| {
        let text = || text_of(v).trim().to_string();
        let pair = || (v.len() >= 6).then(|| (be16(&v[2..]), be16(&v[4..]))).filter(|n| n.0 > 0);
        match key {
            "©nam" | "title" if p.title.is_empty() => p.title = text(),
            "©alb" | "album" if p.album.is_empty() => p.album = text(),
            "©ART" | "artist" if p.artist.is_empty() => p.artist = text(),
            "aART" | "album_artist" if p.album_artist.is_empty() => p.album_artist = text(),
            "©wrt" | "©nrt" | "composer" | "narrator" | "narratedby" if p.composer.is_empty() => p.composer = text(),
            "trkn" => p.track = p.track.or_else(pair),
            "disk" => p.disc = p.disc.or_else(pair),
            "track" => p.track = p.track.or_else(|| number_of(&text())),
            "covr" => p.cover |= v.len() > 64,
            "series" | "mvnm" | "©mvn" if p.series.is_empty() && kind == 1 => p.series = text(),
            "part" | "series-part" | "series_index" | "series-sequence" => p.part = p.part.or_else(|| text().parse().ok()),
            _ => {}
        }
    });

    // Chapters: the text track the sound track points to, else any text track, else the list.
    let named: Vec<u32> = traks.iter().flat_map(|t| t.chapters_in.iter().copied()).collect();
    let chapter_track = traks
        .iter()
        .find(|t| named.contains(&t.id) && (&t.handler == b"text" || &t.handler == b"sbtl"))
        .or_else(|| if named.is_empty() { traks.iter().find(|t| &t.handler == b"text") } else { None });
    if let Some(t) = chapter_track {
        p.chapters = track_chapters(&mut f, t);
    }
    if p.chapters.is_empty() {
        if let Some(chpl) = child(&moov, b"udta").and_then(|u| child(u, b"chpl")) {
            p.chapters = list_chapters(chpl);
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(typ: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(typ);
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn chapter_list_and_tags_parse() {
        // chpl: version 1, a reserved word, two chapters.
        let mut chpl = vec![1, 0, 0, 0, 0, 0, 0, 0, 2];
        for (start, title) in [(0u64, "Prologue"), (90 * 10_000_000, "Chapter One")] {
            chpl.extend_from_slice(&start.to_be_bytes());
            chpl.push(title.len() as u8);
            chpl.extend_from_slice(title.as_bytes());
        }
        assert_eq!(list_chapters(&chpl), vec![(0.0, "Prologue".to_string()), (90.0, "Chapter One".to_string())]);

        let data = |kind: u32, v: &[u8]| {
            let mut d = kind.to_be_bytes().to_vec();
            d.extend_from_slice(&[0; 4]);
            d.extend_from_slice(v);
            bx(b"data", &d)
        };
        let mut free = bx(b"mean", b"\0\0\0\0com.apple.iTunes");
        free.extend(bx(b"name", b"\0\0\0\0SERIES"));
        free.extend(data(1, b"The Saga"));
        let mut ilst = bx(b"\xa9nam", &data(1, "Mort".as_bytes()));
        ilst.extend(bx(b"trkn", &data(0, &[0, 0, 0, 3, 0, 20, 0, 0])));
        ilst.extend(bx(b"----", &free));
        let mut meta = vec![0u8; 4];
        meta.extend(bx(b"hdlr", &[0; 24]));
        meta.extend(bx(b"ilst", &ilst));
        let moov = bx(b"udta", &bx(b"meta", &meta));
        let mut seen = Vec::new();
        each_tag(&moov, &mut |k, _, v| seen.push((k.to_string(), v.to_vec())));
        assert_eq!(seen[0], ("©nam".to_string(), b"Mort".to_vec()));
        assert_eq!(seen[1].0, "trkn");
        assert_eq!(seen[2], ("series".to_string(), b"The Saga".to_vec()));
    }

    /// Set UNDERTONE_TEST_BOOKS to a `;`-separated list of audio files to see what is read from each.
    #[test]
    fn probe_files() {
        let Ok(list) = std::env::var("UNDERTONE_TEST_BOOKS") else { return };
        for path in list.split(';').filter(|p| !p.is_empty()) {
            match probe(Path::new(path)) {
                Ok(p) => println!(
                    "{path}\n  {:.1} s, {} chapters, cover {}, title {:?}, album {:?}, artist {:?}, track {:?}, series {:?} {:?}\n  {:?}",
                    p.duration,
                    p.chapters.len(),
                    p.cover,
                    p.title,
                    p.album,
                    p.artist,
                    p.track,
                    p.series,
                    p.part,
                    p.chapters.iter().take(3).collect::<Vec<_>>()
                ),
                Err(e) => println!("{path}\n  failed: {e}"),
            }
        }
    }
}
