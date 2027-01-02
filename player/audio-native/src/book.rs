//! Opening a long file and going to a second of it with only the bytes needed (`ranged`): an MP4's index is read by
//! itself, wherever it is in the file, and an MP3's frames are found by counting instead of reading.

use crate::{View, open_format, ranged};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use symphonia::core::errors::Result as Symphonia;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::units::{Time, TimeBase};
use symphonia::default::formats::{IsoMp4Reader, MpaReader};

/// Decoded before the place asked for and thrown away: an MP3 frame can use bits of up to nine frames before it.
const MP3_LEAD: f64 = 10.0;
/// The same for AAC, in seconds: a frame is only right after the one before it.
const AAC_LEAD: f64 = 0.1;

pub struct Book {
    pub src: Arc<ranged::Shared>,
    mp3: Option<Mp3>,
}

impl Book {
    /// What the file is, is told by its first bytes. Never put the URL in a message: it carries the token as `?t=`.
    pub fn open(src: Arc<ranged::Shared>) -> Result<(Box<dyn FormatReader>, Self), String> {
        let why = |e: &dyn std::fmt::Display| format!("can't read the stream: {e}");
        let mut r = src.reader();
        let mut head = [0; 12];
        r.read_exact(&mut head).map_err(|e| why(&e))?;
        let (format, mp3) = if is_mp4(&head) {
            match mp4_header(&mut r).map_err(|e| why(&e))? {
                Some(header) => (open_mp4(header, r).map_err(|e| why(&e))?, None),
                None => (open_format(r.again())?, None),
            }
        } else if let Some(mp3) = Mp3::read(&mut r, src.total()).map_err(|e| why(&e))? {
            (open_mp3(r, mp3.first).map_err(|e| why(&e))?, Some(mp3))
        } else {
            (open_format(r.again())?, None)
        };
        src.set_opened();
        Ok((format, Self { src, mp3 }))
    }

    /// The length in seconds where the format reader's own answer is only a guess.
    pub fn duration(&self) -> Option<f64> {
        self.mp3.as_ref().map(Mp3::duration)
    }

    /// Audio bitrate in kbps when known from an MP3 frame header (excluding ID3 tag overhead).
    pub fn kbps(&self) -> Option<u32> {
        self.mp3.as_ref().and_then(Mp3::kbps)
    }

    /// Have `format` go on a little before second `to`. Returns the second its next packet starts at.
    pub fn seek(&self, format: &mut Box<dyn FormatReader>, track: u32, tb: Option<TimeBase>, to: f64) -> Symphonia<f64> {
        if let Some(mp3) = &self.mp3 {
            let (byte, second) = mp3.place(to);
            *format = open_mp3(self.src.reader(), byte)?;
            return Ok(second);
        }
        let from = (to - AAC_LEAD).max(0.0);
        let time = Time { seconds: from.trunc() as u64, frac: from.fract() };
        let at = format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(track) })?.actual_ts;
        Ok(tb.map_or(from, |tb| {
            let t = tb.calc_time(at);
            t.seconds as f64 + t.frac
        }))
    }
}

pub fn is_mp4(head: &[u8; 12]) -> bool {
    matches!(&head[4..8], b"ftyp" | b"moov" | b"mdat" | b"free" | b"wide" | b"skip")
}

fn stream(source: Box<dyn MediaSource>, from: u64) -> io::Result<MediaSourceStream> {
    let mut mss = MediaSourceStream::new(source, MediaSourceStreamOptions { buffer_len: 64 * 1024 });
    mss.seek(SeekFrom::Start(from))?;
    Ok(mss)
}

// ---- MP4 ----

/// Where symphonia finds the header made by `mp4_header`: far past every real byte, so it takes no place in the file.
const HEADER_AT: u64 = 1 << 62;

/// The file with a made-up header (`HEADER_AT`) in front of symphonia's nose.
struct WithHeader<R> {
    header: Vec<u8>,
    file: R,
    pos: u64,
    /// Not while it reads the header: seekable, it would walk the whole file first.
    seekable: Arc<AtomicBool>,
}

impl<R: MediaSource> Read for WithHeader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = match self.pos.checked_sub(HEADER_AT) {
            Some(at) => self.header.get(at as usize..).unwrap_or_default().read(out)?,
            None => self.file.read(out)?,
        };
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: MediaSource> Seek for WithHeader<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = match to {
            SeekFrom::Start(n) => n,
            SeekFrom::Current(d) => self.pos.saturating_add_signed(d),
            SeekFrom::End(_) => return Err(io::ErrorKind::Unsupported.into()),
        };
        if self.pos < HEADER_AT {
            // The audio starts: symphonia has its own copy of the index by now (6 MB for 10 hours).
            self.header = Vec::new();
            self.file.seek(SeekFrom::Start(self.pos))?;
        }
        Ok(self.pos)
    }
}

impl<R: MediaSource> MediaSource for WithHeader<R> {
    fn is_seekable(&self) -> bool {
        self.seekable.load(Ordering::Acquire)
    }
    fn byte_len(&self) -> Option<u64> {
        None
    }
}

fn open_mp4(header: Vec<u8>, file: ranged::Reader) -> Symphonia<Box<dyn FormatReader>> {
    let seekable = Arc::new(AtomicBool::new(false));
    let mut mss = stream(Box::new(WithHeader { header, file, pos: 0, seekable: seekable.clone() }), HEADER_AT)?;
    // Where symphonia's own search for the format leaves it: past the first box's length.
    mss.read_exact(&mut [0; 4])?;
    let format = IsoMp4Reader::try_new(mss, &FormatOptions::default())?;
    seekable.store(true, Ordering::Release);
    Ok(Box::new(format))
}

/// The start of a box: its kind, the length of its head, and its whole length (0: to the end of the file).
fn mp4_box(b: &[u8]) -> Option<([u8; 4], u64, u64)> {
    let len = u32::from_be_bytes(b.get(..4)?.try_into().ok()?);
    let kind = b.get(4..8)?.try_into().ok()?;
    match len {
        1 => Some((kind, 16, u64::from_be_bytes(b.get(8..16)?.try_into().ok()?).max(16))),
        0 => Some((kind, 8, 0)),
        n => Some((kind, 8, u64::from(n).max(8))),
    }
}

/// The boxes inside `b[from..to]`: kind, start, where its contents start, end.
fn boxes(b: &[u8], from: usize, to: usize) -> Vec<([u8; 4], usize, usize, usize)> {
    let (mut at, mut all) = (from, Vec::new());
    while let Some((kind, head, len)) = b.get(at..to).and_then(mp4_box) {
        let end = if len == 0 { to } else { at.saturating_add(len as usize).min(to) };
        all.push((kind, at, (at + head as usize).min(end), end));
        at = end;
    }
    all
}

/// A header that says only what is needed to play: the index of the first audio track. The chapter titles and the
/// cover are tracks and boxes of their own in many M4Bs, and symphonia would fetch them from all over the file while
/// it plays, or fail to go to a place past their end. `None`: no such index (a file in fragments).
fn mp4_header(file: &mut ranged::Reader) -> io::Result<Option<Vec<u8>>> {
    let mut at = 0;
    loop {
        file.seek(SeekFrom::Start(at))?;
        let mut head = Vec::new();
        file.take(16).read_to_end(&mut head)?;
        let Some((kind, _, len)) = mp4_box(&head) else { return Ok(None) };
        match &kind {
            b"moov" if (8..1 << 28).contains(&len) => {
                let mut out = b"\0\0\0\x10ftypM4A \0\0\0\0".to_vec();
                let from = out.len();
                file.seek(SeekFrom::Start(at))?;
                file.take(len).read_to_end(&mut out)?;
                if out.len() - from < len as usize {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                let Some(&(_, _, inside, end)) = boxes(&out, from, out.len()).first() else { return Ok(None) };
                let mut has_audio = false;
                for (kind, start, inside, end) in boxes(&out, inside, end) {
                    let keep = match &kind {
                        b"mvex" => return Ok(None),
                        b"trak" if !has_audio => {
                            has_audio = is_audio(&out, inside, end);
                            has_audio
                        }
                        b"trak" | b"udta" | b"meta" => false,
                        _ => true,
                    };
                    if !keep {
                        out[start + 4..start + 8].copy_from_slice(b"free");
                    }
                }
                // Symphonia stops reading where the audio starts.
                out.extend_from_slice(b"\0\0\0\x08mdat");
                return Ok(has_audio.then_some(out));
            }
            b"moof" | b"moov" => return Ok(None),
            _ if len == 0 => return Ok(None),
            _ => at = at.saturating_add(len),
        }
    }
}

fn is_audio(b: &[u8], from: usize, to: usize) -> bool {
    let inside = |from, to, kind: &[u8; 4]| boxes(b, from, to).into_iter().find(|x| &x.0 == kind);
    inside(from, to, b"mdia")
        .and_then(|(_, _, from, to)| inside(from, to, b"hdlr"))
        .is_some_and(|(_, _, from, _)| b.get(from + 8..from + 12) == Some(b"soun"))
}

// ---- MP3 ----

fn open_mp3(file: ranged::Reader, from: u64) -> Symphonia<Box<dyn FormatReader>> {
    let options = FormatOptions { enable_gapless: false, ..Default::default() };
    Ok(Box::new(MpaReader::try_new(stream(Box::new(file), from)?, &options)?))
}

/// Where the frames of an MP3 are. At a constant bit rate (nearly every audiobook) this is exact; at a variable one
/// it is as good as the table in the file's header, as in a browser.
#[derive(Debug, Clone)]
struct Mp3 {
    /// The first frame with sound.
    first: u64,
    frames: f64,
    frame_bytes: f64,
    frame_secs: f64,
    /// Silence the encoder put before the recording, and after it.
    delay: f64,
    padding: f64,
    /// For each percent of the time, how much of the file comes before it (of 256).
    table: Option<[u8; 100]>,
}

struct Frame {
    len: usize,
    /// The length before it is rounded to whole bytes: what a frame takes on average.
    exact: f64,
    samples: f64,
    rate: f64,
    kbits: u32,
    mono: bool,
    /// Where the encoder's own header is, in a frame that has one.
    info: usize,
}

fn frame(b: &[u8]) -> Option<Frame> {
    const MPEG1: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const MPEG2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let &[0xff, b1, b2, b3, ..] = b else { return None };
    // Layer 3 only.
    if b1 & 0xe6 != 0xe2 {
        return None;
    }
    let version = (b1 >> 3) & 3;
    let one = version == 3;
    let kbits = *(if one { &MPEG1 } else { &MPEG2 }).get(usize::from(b2 >> 4))?;
    let rate = [44_100, 48_000, 32_000].get(usize::from((b2 >> 2) & 3))? / [4, 0, 2, 1][usize::from(version)].max(1);
    if kbits == 0 || version == 1 {
        return None;
    }
    let bytes = if one { 144_000 } else { 72_000 } * kbits;
    let mono = b3 >> 6 == 3;
    Some(Frame {
        len: (bytes / rate) as usize + usize::from(b2 >> 1 & 1),
        exact: f64::from(bytes) / f64::from(rate),
        samples: if one { 1152.0 } else { 576.0 },
        rate: f64::from(rate),
        kbits,
        mono,
        info: 4 + match (one, mono) {
            (true, false) => 32,
            (true, true) | (false, false) => 17,
            (false, true) => 9,
        },
    })
}

/// The rate and the number of channels an MP3 packet says it has.
pub fn mp3_spec(packet: &[u8]) -> Option<(u32, usize)> {
    frame(packet).map(|f| (f.rate as u32, if f.mono { 1 } else { 2 }))
}

/// Bitrate in kbps from an MP3 frame header.
pub fn mp3_kbps(packet: &[u8]) -> Option<u32> {
    frame(packet).map(|f| f.kbits).filter(|&k| k > 0)
}

impl Mp3 {
    /// `None`: not an MP3.
    fn read(file: &mut (impl Read + Seek), total: Option<u64>) -> io::Result<Option<Self>> {
        // Past the tags: a cover in there can be megabytes.
        let mut at = 0;
        loop {
            let mut tag = Vec::new();
            file.seek(SeekFrom::Start(at))?;
            file.take(10).read_to_end(&mut tag)?;
            let [b'I', b'D', b'3', _, _, flags, a, b, c, d] = tag[..] else { break };
            let size = [a, b, c, d].iter().fold(0, |n, &x| n << 7 | u64::from(x & 0x7f));
            at += 10 + size + if flags & 0x10 != 0 { 10 } else { 0 };
        }
        // Two frames in a row are no accident. Some files have padding or junk before them.
        for look in [8 * 1024, 256 * 1024] {
            let mut b = Vec::new();
            file.seek(SeekFrom::Start(at))?;
            file.take(look).read_to_end(&mut b)?;
            let found = (0..b.len()).find_map(|i| {
                let f = frame(&b[i..])?;
                let next = frame(b.get(i + f.len..)?)?;
                (f.rate == next.rate && f.samples == next.samples).then_some((i, f))
            });
            if let Some((i, f)) = found {
                return Ok(Some(Self::from_frame(at + i as u64, &f, &b[i..i + f.len], total)));
            }
        }
        Ok(None)
    }

    fn from_frame(at: u64, f: &Frame, b: &[u8], total: Option<u64>) -> Self {
        let number = |from: usize| Some(f64::from(u32::from_be_bytes(b.get(from..from + 4)?.try_into().ok()?)));
        let secs = f.samples / f.rate;
        let after = |first: u64| total.map_or(0.0, |t| t.saturating_sub(first) as f64);
        let mut mp3 = Self {
            first: at,
            frames: after(at) / f.exact,
            frame_bytes: f.exact,
            frame_secs: secs,
            delay: 0.0,
            padding: 0.0,
            table: None,
        };
        let (frames, bytes);
        let is = |from: usize, id: &[u8]| b.get(from..from + 4) == Some(id);
        if is(f.info, b"Xing") || is(f.info, b"Info") {
            let flags = b.get(f.info + 7).copied().unwrap_or(0);
            let mut p = f.info + 8;
            let mut field = |flag: u8, len: usize| {
                let here = p;
                (flags & flag != 0).then(|| {
                    p += len;
                    here
                })
            };
            frames = field(1, 4).and_then(number);
            bytes = field(2, 4).and_then(number);
            mp3.table = field(4, 100).and_then(|i| b.get(i..i + 100)?.try_into().ok());
            field(8, 4);
            let lame = p;
            if b.get(lame..lame + 3).is_some_and(|id| id == b"LAM" || id == b"Lav")
                && let Some(&[x, y, z]) = b.get(lame + 21..lame + 24)
            {
                // Plus what a decoder adds itself.
                let own = 529.0;
                mp3.delay = (f64::from(u16::from(x) << 4 | u16::from(y) >> 4) + own) / f.rate;
                mp3.padding = (f64::from(u16::from(y & 15) << 8 | u16::from(z)) - own).max(0.0) / f.rate;
            }
        } else if is(36, b"VBRI") {
            bytes = number(46);
            frames = number(50);
        } else {
            return mp3;
        }
        // The encoder's own frame has no sound in it.
        mp3.first = at + f.len as u64;
        let bytes = bytes.unwrap_or(after(mp3.first));
        mp3.frames = frames.filter(|&n| n > 0.0).unwrap_or(bytes / f.exact);
        // Within a percent the bit rate is constant, and the first frame says it exactly.
        if (bytes / mp3.frames / f.exact - 1.0).abs() < 0.01 {
            mp3.table = None;
        } else {
            mp3.frame_bytes = bytes / mp3.frames;
        }
        mp3
    }

    fn duration(&self) -> f64 {
        (self.frames * self.frame_secs - self.delay - self.padding).max(0.0)
    }

    fn kbps(&self) -> Option<u32> {
        if self.frame_secs <= 0.0 || self.frame_bytes <= 0.0 {
            return None;
        }
        let k = (self.frame_bytes * 8.0 / (self.frame_secs * 1000.0)).round() as u32;
        (k > 0).then_some(k)
    }

    /// The byte to read from to hear second `to`, and the second of the first frame found from there.
    fn place(&self, to: f64) -> (u64, f64) {
        let n = ((to + self.delay) / self.frame_secs).floor() - MP3_LEAD;
        if n < 1.0 {
            return (self.first, -self.delay);
        }
        let bytes = match &self.table {
            Some(table) => {
                let percent = (n / self.frames * 100.0).min(99.99);
                let i = percent as usize;
                let (a, b) = (f64::from(table[i]), table.get(i + 1).map_or(256.0, |&b| f64::from(b)));
                (a + (b - a) * percent.fract()) / 256.0 * self.frames * self.frame_bytes
            }
            // From the middle of the frame before it, the next one found is number `n`.
            None => (n - 0.5) * self.frame_bytes,
        };
        (self.first + bytes as u64, n * self.frame_secs - self.delay)
    }
}

#[cfg(test)]
mod tests;
