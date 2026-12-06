//! Repackages an MP3 as an MP4 without touching the audio.
//!
//! Chromium finds its place in an MP3 by guessing from the bitrate. That is exact for
//! constant-bitrate files (most podcasts) but lands seconds away in variable-bitrate
//! ones, which breaks resuming, timestamps, chapters and silence trimming. An MP4
//! carries a table of every frame, so seeks are exact. `build` scans the MP3's frames
//! and writes just the MP4 header; the player is then served that header followed by
//! the original file's audio bytes, so nothing is copied or re-encoded.

use anyhow::{anyhow, bail, Result};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

pub struct Remux {
    /// ftyp + moov + the mdat box header.
    pub header: Vec<u8>,
    /// The audio in the original file: [data_start, data_start + data_len).
    pub data_start: u64,
    pub data_len: u64,
}

impl Remux {
    pub fn total(&self) -> u64 {
        self.header.len() as u64 + self.data_len
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    /// 3 = MPEG-1, 2 = MPEG-2, 0 = MPEG-2.5
    version: u8,
    /// 1 = Layer III, 2 = Layer II
    layer: u8,
    bitrate: u32,
    sample_rate: u32,
    channels: u8,
    size: usize,
    samples: u32,
    /// Bytes of side information after the 4-byte header (where a Xing tag sits).
    side: usize,
}

fn parse(h: [u8; 4]) -> Option<Frame> {
    if h[0] != 0xFF || h[1] & 0xE0 != 0xE0 {
        return None;
    }
    let version = (h[1] >> 3) & 3;
    let layer = (h[1] >> 1) & 3;
    let bri = (h[2] >> 4) as usize;
    let sri = ((h[2] >> 2) & 3) as usize;
    let pad = ((h[2] >> 1) & 1) as usize;
    let mono = (h[3] >> 6) == 3;
    if version == 1 || !(layer == 1 || layer == 2) || bri == 0 || bri == 15 || sri == 3 {
        return None;
    }
    let v1 = version == 3;
    const L3_V1: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const L2_V1: [u32; 15] = [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384];
    const V2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let bitrate = 1000 * if !v1 { V2[bri] } else if layer == 1 { L3_V1[bri] } else { L2_V1[bri] };
    let sample_rate = [44100u32, 48000, 32000][sri] >> if v1 { 0 } else if version == 2 { 1 } else { 2 };
    let samples = if layer == 1 && !v1 { 576 } else { 1152 };
    let size = (samples as usize / 8) * bitrate as usize / sample_rate as usize + pad;
    if size < 24 {
        return None;
    }
    let side = match (v1, mono) {
        (true, false) => 32,
        (true, true) | (false, false) => 17,
        (false, true) => 9,
    };
    Some(Frame { version, layer, bitrate, sample_rate, channels: if mono { 1 } else { 2 }, size, samples, side })
}

fn same_stream(a: &Frame, b: &Frame) -> bool {
    a.version == b.version && a.layer == b.layer && a.sample_rate == b.sample_rate && a.channels == b.channels
}

fn syncsafe(b: &[u8]) -> u64 {
    ((b[0] as u64 & 0x7f) << 21) | ((b[1] as u64 & 0x7f) << 14) | ((b[2] as u64 & 0x7f) << 7) | (b[3] as u64 & 0x7f)
}

struct Scan {
    first: Frame,
    /// (offset in the file, size)
    frames: Vec<(u64, u32)>,
    /// Samples the encoder added before and after the audio, when it said so.
    delay: Option<(u32, u32)>,
}

fn scan(path: &Path) -> Result<Scan> {
    let len = std::fs::metadata(path)?.len();
    let mut r = BufReader::with_capacity(1 << 20, File::open(path)?);
    let mut pos: u64 = 0;
    let mut first: Option<Frame> = None;
    let mut frames: Vec<(u64, u32)> = Vec::with_capacity((len / 400) as usize);
    let mut delay = None;
    let mut junk: u64 = 0;
    let mut body = Vec::new();
    let mut seen_tag = false;

    while pos + 4 <= len {
        let mut h = [0u8; 4];
        r.read_exact(&mut h)?;
        if &h[..3] == b"ID3" && pos + 10 <= len {
            let mut rest = [0u8; 6];
            r.read_exact(&mut rest)?;
            let size = syncsafe(&rest[2..6]) + if rest[1] & 0x10 != 0 { 10 } else { 0 };
            if pos + 10 + size > len {
                break;
            }
            r.seek_relative(size as i64)?;
            pos += 10 + size;
            continue;
        }
        if &h[..3] == b"TAG" && len - pos <= 128 {
            break;
        }
        let candidate = parse(h).filter(|f| pos + f.size as u64 <= len && first.as_ref().map_or(true, |a| same_stream(a, f)));
        let Some(f) = candidate else {
            // Not a frame here: slide forward one byte and look again.
            r.seek_relative(-3)?;
            pos += 1;
            junk += 1;
            if junk > 4 << 20 {
                bail!("too much that isn't audio");
            }
            continue;
        };
        if first.is_some() {
            frames.push((pos, f.size as u32));
            r.seek_relative(f.size as i64 - 4)?;
            pos += f.size as u64;
            continue;
        }
        // The first frame: make sure another frame follows it (so this isn't a
        // chance match inside junk), and see whether it is an encoder info frame.
        body.resize(f.size - 4, 0);
        r.read_exact(&mut body)?;
        let mut next = [0u8; 4];
        let follows = pos + f.size as u64 + 4 <= len && r.read_exact(&mut next).is_ok() && {
            r.seek_relative(-4)?;
            parse(next).is_some_and(|n| same_stream(&f, &n))
        };
        if !follows {
            r.seek_relative(-(f.size as i64 - 1))?;
            pos += 1;
            junk += 1;
            continue;
        }
        let tag = body.get(f.side..f.side + 4);
        let is_info = tag == Some(b"Xing") || tag == Some(b"Info") || body.get(32..36) == Some(b"VBRI");
        if is_info && !seen_tag {
            seen_tag = true;
            // LAME writes the encoder delay and padding 141 bytes after the tag starts.
            if let Some(d) = body.get(f.side + 141..f.side + 144) {
                let start = ((d[0] as u32) << 4) | (d[1] as u32 >> 4);
                let end = ((d[1] as u32 & 0x0F) << 8) | d[2] as u32;
                if start > 0 && start < 3000 {
                    delay = Some((start, end));
                }
            }
        } else {
            first = Some(f);
            frames.push((pos, f.size as u32));
        }
        pos += f.size as u64;
    }
    let first = first.ok_or_else(|| anyhow!("no MP3 frames"))?;
    if frames.len() < 20 {
        bail!("too few frames");
    }
    Ok(Scan { first, frames, delay })
}

fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + body.len());
    v.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}

fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(4 + body.len());
    b.push(version);
    b.extend_from_slice(&flags.to_be_bytes()[1..]);
    b.extend_from_slice(body);
    boxed(kind, &b)
}

trait Put {
    fn u16(&mut self, v: u16);
    fn u32(&mut self, v: u32);
    fn zeros(&mut self, n: usize);
}
impl Put for Vec<u8> {
    fn u16(&mut self, v: u16) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    fn zeros(&mut self, n: usize) {
        self.resize(self.len() + n, 0);
    }
}

const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

pub fn build(path: &Path) -> Result<Remux> {
    let s = scan(path)?;
    let f = s.first;
    let n = s.frames.len() as u64;
    let total_samples = n * f.samples as u64;
    let data_start = s.frames[0].0;
    let last = s.frames[s.frames.len() - 1];
    let data_len = last.0 + last.1 as u64 - data_start;
    if data_len > u32::MAX as u64 - (64 << 20) || total_samples > u32::MAX as u64 {
        bail!("too large");
    }
    // The encoder's lead-in (plus the decoder's own 529 samples) is skipped with an
    // edit list, which is what players do for the plain MP3 too.
    let (skip, tail) = match s.delay {
        Some((start, end)) => ((start + 529) as u64, end.saturating_sub(529) as u64),
        None => (0, 0),
    };
    let playable = total_samples.saturating_sub(skip + tail).max(1);
    let movie_ts = 1000u64;
    let movie_dur = (playable * movie_ts / f.sample_rate as u64) as u32;
    let avg_bitrate = (data_len * 8 * f.sample_rate as u64 / total_samples.max(1)) as u32;
    let max_frame = s.frames.iter().map(|x| x.1).max().unwrap_or(0);

    // Chunks: runs of up to 64 frames that sit back to back in the file.
    let mut chunks: Vec<(u64, u32)> = Vec::new(); // (file offset, frames)
    let mut expect = u64::MAX;
    for &(off, size) in &s.frames {
        match chunks.last_mut() {
            Some(c) if off == expect && c.1 < 64 => c.1 += 1,
            _ => chunks.push((off, 1)),
        }
        expect = off + size as u64;
    }

    let moov = |base: u64| -> Vec<u8> {
        let mut mvhd = Vec::new();
        mvhd.u32(0);
        mvhd.u32(0);
        mvhd.u32(movie_ts as u32);
        mvhd.u32(movie_dur);
        mvhd.u32(0x0001_0000);
        mvhd.u16(0x0100);
        mvhd.zeros(10);
        MATRIX.iter().for_each(|m| mvhd.u32(*m));
        mvhd.zeros(24);
        mvhd.u32(2);

        let mut tkhd = Vec::new();
        tkhd.u32(0);
        tkhd.u32(0);
        tkhd.u32(1);
        tkhd.u32(0);
        tkhd.u32(movie_dur);
        tkhd.zeros(8);
        tkhd.u16(0);
        tkhd.u16(1);
        tkhd.u16(0x0100);
        tkhd.u16(0);
        MATRIX.iter().for_each(|m| tkhd.u32(*m));
        tkhd.u32(0);
        tkhd.u32(0);

        let mut elst = Vec::new();
        elst.u32(1);
        elst.u32(movie_dur);
        elst.u32(skip as u32);
        elst.u32(0x0001_0000);
        let edts = boxed(b"edts", &full(b"elst", 0, 0, &elst));

        let mut mdhd = Vec::new();
        mdhd.u32(0);
        mdhd.u32(0);
        mdhd.u32(f.sample_rate);
        mdhd.u32(total_samples as u32);
        mdhd.u16(0x55C4);
        mdhd.u16(0);

        let mut hdlr = Vec::new();
        hdlr.u32(0);
        hdlr.extend_from_slice(b"soun");
        hdlr.zeros(12);
        hdlr.extend_from_slice(b"SoundHandler\0");

        let mut smhd = Vec::new();
        smhd.u16(0);
        smhd.u16(0);
        let mut dref = Vec::new();
        dref.u32(1);
        dref.extend(full(b"url ", 0, 1, &[]));
        let dinf = boxed(b"dinf", &full(b"dref", 0, 0, &dref));

        // MPEG-1 audio is object type 0x6B, MPEG-2 (the half sample rates) 0x69.
        let oti: u8 = if f.version == 3 { 0x6B } else { 0x69 };
        let mut dcd = vec![oti, 0x15];
        dcd.extend_from_slice(&(max_frame.max(1) * 2).to_be_bytes()[1..]);
        dcd.u32(avg_bitrate.max(f.bitrate));
        dcd.u32(avg_bitrate);
        let mut es = vec![0, 0, 0];
        es.push(0x04);
        es.push(dcd.len() as u8);
        es.extend(dcd);
        es.extend_from_slice(&[0x06, 0x01, 0x02]);
        let mut esds = vec![0x03, es.len() as u8];
        esds.extend(es);

        let mut mp4a = Vec::new();
        mp4a.zeros(6);
        mp4a.u16(1);
        mp4a.zeros(8);
        mp4a.u16(f.channels as u16);
        mp4a.u16(16);
        mp4a.u32(0);
        mp4a.u32(f.sample_rate << 16);
        mp4a.extend(full(b"esds", 0, 0, &esds));
        let mut stsd = Vec::new();
        stsd.u32(1);
        stsd.extend(boxed(b"mp4a", &mp4a));

        let mut stts = Vec::new();
        stts.u32(1);
        stts.u32(n as u32);
        stts.u32(f.samples);

        let mut stsc_rows: Vec<(u32, u32)> = Vec::new();
        for (i, c) in chunks.iter().enumerate() {
            if stsc_rows.last().map(|r| r.1) != Some(c.1) {
                stsc_rows.push((i as u32 + 1, c.1));
            }
        }
        let mut stsc = Vec::new();
        stsc.u32(stsc_rows.len() as u32);
        for (first, per) in stsc_rows {
            stsc.u32(first);
            stsc.u32(per);
            stsc.u32(1);
        }

        let mut stsz = Vec::with_capacity(8 + s.frames.len() * 4);
        stsz.u32(0);
        stsz.u32(n as u32);
        s.frames.iter().for_each(|x| stsz.u32(x.1));

        let mut stco = Vec::with_capacity(4 + chunks.len() * 4);
        stco.u32(chunks.len() as u32);
        chunks.iter().for_each(|c| stco.u32((base + c.0 - data_start) as u32));

        let stbl = [
            full(b"stsd", 0, 0, &stsd),
            full(b"stts", 0, 0, &stts),
            full(b"stsc", 0, 0, &stsc),
            full(b"stsz", 0, 0, &stsz),
            full(b"stco", 0, 0, &stco),
        ]
        .concat();
        let minf = [full(b"smhd", 0, 0, &smhd), dinf, boxed(b"stbl", &stbl)].concat();
        let mdia = [full(b"mdhd", 0, 0, &mdhd), full(b"hdlr", 0, 0, &hdlr), boxed(b"minf", &minf)].concat();
        let mut trak = full(b"tkhd", 0, 3, &tkhd);
        if skip > 0 {
            trak.extend(edts);
        }
        trak.extend(boxed(b"mdia", &mdia));
        boxed(b"moov", &[full(b"mvhd", 0, 0, &mvhd), boxed(b"trak", &trak)].concat())
    };

    let mut ftyp = Vec::new();
    ftyp.extend_from_slice(b"isom");
    ftyp.u32(0x200);
    ftyp.extend_from_slice(b"isomiso2mp41");
    let ftyp = boxed(b"ftyp", &ftyp);
    let base = (ftyp.len() + moov(0).len() + 8) as u64;
    let mut header = ftyp;
    header.extend(moov(base));
    header.u32((8 + data_len) as u32);
    header.extend_from_slice(b"mdat");
    debug_assert_eq!(header.len() as u64, base);
    Ok(Remux { header, data_start, data_len })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn be32(b: &[u8]) -> u32 {
        u32::from_be_bytes([b[0], b[1], b[2], b[3]])
    }

    /// Finds a box by path (e.g. moov/trak/mdia/minf/stbl/stsz) and returns its body.
    fn find<'a>(mut data: &'a [u8], path: &[&[u8; 4]]) -> &'a [u8] {
        for (depth, kind) in path.iter().enumerate() {
            loop {
                let size = be32(data) as usize;
                if &data[4..8] == *kind {
                    data = &data[8..size];
                    break;
                }
                data = &data[size..];
            }
            if depth + 1 == path.len() {
                return data;
            }
        }
        data
    }

    /// A made-up variable-bitrate MP3 (tag, info frame, junk between frames): every
    /// frame must come out in the index, pointing at its bytes in the original file.
    #[test]
    fn index_points_at_every_frame() {
        // MPEG-1 Layer III, 44.1 kHz, stereo: bitrate index -> frame size.
        let frame = |bri: u8, fill: u8| -> Vec<u8> {
            let kbps = [0u32, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320][bri as usize];
            let size = (144 * kbps * 1000 / 44100) as usize;
            let mut f = vec![fill; size];
            f[..4].copy_from_slice(&[0xFF, 0xFB, bri << 4, 0x00]);
            f
        };
        let mut file = b"ID3\x04\x00\x00\x00\x00\x00\x10".to_vec();
        file.extend_from_slice(&[0u8; 16]);
        let mut info = frame(9, 0);
        info[36..40].copy_from_slice(b"Xing");
        file.extend_from_slice(&info);
        let mut expect = Vec::new();
        for i in 0..200u32 {
            if i == 120 {
                file.extend_from_slice(b"junk between frames");
            }
            let f = frame(5 + (i % 7) as u8, 0x55);
            expect.push((file.len() as u64, f.len() as u32));
            file.extend_from_slice(&f);
        }
        file.extend_from_slice(b"TAG");
        file.extend_from_slice(&[0u8; 125]);
        let path = std::env::temp_dir().join(format!("undertone-remux-test-{}.mp3", std::process::id()));
        std::fs::write(&path, &file).unwrap();
        let r = build(&path);
        let _ = std::fs::remove_file(&path);
        let r = r.expect("build");

        assert_eq!(r.data_start, expect[0].0);
        assert_eq!(r.data_start + r.data_len, expect[199].0 + expect[199].1 as u64);
        let stbl: [&[u8; 4]; 5] = [b"moov", b"trak", b"mdia", b"minf", b"stbl"];
        let sub = |kind: &'static [u8; 4]| {
            let mut p = stbl.to_vec();
            p.push(kind);
            find(&r.header, &p)
        };
        let stsz = sub(b"stsz");
        assert_eq!(be32(&stsz[8..]), 200);
        let sizes: Vec<u32> = stsz[12..].chunks(4).map(be32).collect();
        assert_eq!(sizes, expect.iter().map(|e| e.1).collect::<Vec<_>>());
        // Walk the chunk tables and check every frame's place in the virtual file.
        let stsc = sub(b"stsc");
        let runs: Vec<(u32, u32)> = stsc[8..].chunks(12).map(|c| (be32(c), be32(&c[4..]))).collect();
        let stco = sub(b"stco");
        let offsets: Vec<u32> = stco[8..].chunks(4).map(be32).collect();
        let head = r.header.len() as u64;
        let mut frame_no = 0;
        for (chunk, &off) in offsets.iter().enumerate() {
            let per = runs.iter().rev().find(|r| r.0 as usize <= chunk + 1).unwrap().1;
            let mut at = off as u64;
            for _ in 0..per {
                assert_eq!(at - head + r.data_start, expect[frame_no].0, "frame {frame_no}");
                at += expect[frame_no].1 as u64;
                frame_no += 1;
            }
        }
        assert_eq!(frame_no, 200);
        let mdat = &r.header[r.header.len() - 8..];
        assert_eq!((be32(mdat) as u64, &mdat[4..]), (8 + r.data_len, &b"mdat"[..]));
    }

    /// `UNDERTONE_TEST_MP3=<file.mp3>` writes `<file>.remux.mp4` for checking with ffprobe.
    #[test]
    fn remux_file() {
        let Ok(p) = std::env::var("UNDERTONE_TEST_MP3") else { return };
        let path = Path::new(&p);
        let r = build(path).expect("build");
        let src = std::fs::read(path).unwrap();
        let mut out = r.header.clone();
        out.extend_from_slice(&src[r.data_start as usize..(r.data_start + r.data_len) as usize]);
        assert_eq!(out.len() as u64, r.total());
        std::fs::write(path.with_extension("remux.mp4"), out).unwrap();
        println!("header {} bytes, audio {} bytes from {}", r.header.len(), r.data_len, r.data_start);
    }
}
