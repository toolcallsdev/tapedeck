use super::*;
use crate::{CHANNELS, CallbackState, NativePlayer, RING_SAMPLES, Speakers, store_f32};
use ringbuf::traits::{Observer, Split};
use ringbuf::{HeapCons, HeapRb};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tapedeck_core::AudioBackend;

const FRAGMENTED: &[u8] = include_bytes!("../../tests/fixtures/fragmented.m4a");
const MOOV_AT_END: &[u8] = include_bytes!("../../tests/fixtures/moov-at-end.m4a");
/// 440 Hz, 32 kbit/s, 22 050 Hz mono, every frame on its own (no bit reservoir), no header frame.
const TONE_MP3: &[u8] = include_bytes!("../../tests/fixtures/tone.mp3");
/// The same at 48 000 Hz stereo.
const STEREO_MP3: &[u8] = include_bytes!("../../tests/fixtures/tone-stereo.mp3");
/// 3 s of silence, then 3 s of 440 Hz, as ffmpeg writes them (Apple's encoder): 44 100 Hz in the header, 22 050 Hz
/// mono in the part symphonia decodes. The second one's header also says stereo.
const HE_AAC: &[u8] = include_bytes!("../../tests/fixtures/he-aac.m4a");
const HE_AAC_V2: &[u8] = include_bytes!("../../tests/fixtures/he-aac-v2.m4a");

// ---- A server ----

#[derive(Default)]
struct Server {
    body: Vec<u8>,
    ignores_range: bool,
    /// Break the connection off after this many bytes, for the n-th request (from 0).
    cut: Vec<(usize, usize)>,
    /// Say which part comes, then nothing, for requests from this byte on up to that one.
    silent: Option<(usize, usize)>,
    status: Option<u16>,
    /// (from, bytes handed to the network) of every request.
    log: Mutex<Vec<(usize, usize)>>,
}

impl Server {
    fn of(body: Vec<u8>) -> Self {
        Self { body, ..Default::default() }
    }

    fn start(self) -> (Arc<Self>, String) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/book?t=secret", l.local_addr().unwrap());
        let me = Arc::new(self);
        let server = me.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let (c, server) = (c.unwrap(), server.clone());
                std::thread::spawn(move || server.answer(c));
            }
        });
        (me, url)
    }

    fn answer(&self, mut c: TcpStream) {
        let (mut from, mut to) = (0, self.body.len());
        for line in BufReader::new(c.try_clone().unwrap()).lines() {
            let Ok(line) = line else { return };
            if line.is_empty() {
                break;
            }
            if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=")
                && !self.ignores_range
            {
                let (a, b) = r.split_once('-').unwrap();
                from = a.parse().unwrap();
                to = to.min(b.parse::<usize>().unwrap() + 1);
            }
        }
        let n = {
            let mut log = self.log.lock().unwrap();
            log.push((from, 0));
            log.len() - 1
        };
        let len = to.saturating_sub(from);
        let head = match self.status {
            Some(code) => format!("HTTP/1.1 {code} No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
            None if self.ignores_range => format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"),
            None => format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {len}\r\nContent-Range: bytes {from}-{}/{}\r\nConnection: close\r\n\r\n",
                to - 1,
                self.body.len()
            ),
        };
        if c.write_all(head.as_bytes()).is_err() || self.status.is_some() {
            return;
        }
        if self.silent.is_some_and(|(a, b)| (a..b).contains(&from)) {
            std::thread::sleep(Duration::from_secs(15));
            return;
        }
        let end = self.cut.iter().find(|c| c.0 == n).map_or(to, |c| from + c.1);
        for piece in self.body[from..end].chunks(16 * 1024) {
            if c.write_all(piece).is_err() {
                return;
            }
            self.log.lock().unwrap()[n].1 += piece.len();
        }
    }

    fn requests(&self) -> Vec<(usize, usize)> {
        self.log.lock().unwrap().clone()
    }
}

// ---- Files ----

/// A constant bit rate MP3 as encoders write it: silent, then a tone from second `tone` on.
fn mp3_file(secs: f64, tone: f64) -> Vec<u8> {
    mp3_of(TONE_MP3, secs, tone)
}

fn mp3_of(file: &[u8], secs: f64, tone: f64) -> Vec<u8> {
    let first = frame(file).unwrap();
    let mut tones = Vec::new();
    let mut at = 0;
    while let Some(f) = file.get(at..).and_then(frame) {
        tones.push(&file[at..(at + f.len).min(file.len())]);
        at += f.len;
    }
    // The first ones fade in, the last one may be cut short.
    let tones = &tones[4..tones.len() - 2];
    let frame_secs = first.samples / first.rate;
    let mut out = Vec::new();
    for n in 0..(secs / frame_secs) as usize {
        let end = ((n + 1) as f64 * first.exact) as usize;
        let start = out.len();
        let from = if n as f64 * frame_secs < tone { &file[..4] } else { tones[n % tones.len()] };
        out.extend_from_slice(from);
        out.resize(end, 0);
        let pad = u8::from(end - start > first.exact as usize);
        out[start + 2] = out[start + 2] & !2 | pad << 1;
    }
    out
}

fn a_box(kind: &[u8; 4], inside: &[u8]) -> Vec<u8> {
    let mut b = (inside.len() as u32 + 8).to_be_bytes().to_vec();
    b.extend_from_slice(kind);
    b.extend_from_slice(inside);
    b
}

fn table(rows: &[u32]) -> Vec<u8> {
    rows.iter().flat_map(|n| n.to_be_bytes()).collect()
}

/// The 2 s fixture made into a long book: silent, then a tone from second `tone` on. With a chapter track first, whose
/// only sample is at the very start of the file and shorter than the book, as real M4Bs have them.
fn m4b_file(secs: f64, tone: f64, index_at_end: bool) -> Vec<u8> {
    let f = MOOV_AT_END;
    let find = |from: usize, to: usize, kind: &[u8; 4]| boxes(f, from, to).into_iter().find(|b| &b.0 == kind).unwrap();
    let mut path = (0, f.len());
    for kind in [b"moov", b"trak", b"mdia", b"minf", b"stbl"] {
        let b = find(path.0, path.1, kind);
        path = (b.2, b.3);
    }
    let word = |at: usize| u32::from_be_bytes(f[at..at + 4].try_into().unwrap()) as usize;
    let (stsz, stco) = (find(path.0, path.1, b"stsz").2, find(path.0, path.1, b"stco").2);
    let mut at = word(stco + 8);
    let mut tones = Vec::new();
    for i in 0..word(stsz + 8) {
        let len = word(stsz + 12 + i * 4);
        tones.push(&f[at..at + len]);
        at += len;
    }
    let tones = &tones[4..tones.len() - 4];
    let count = (secs * 44_100.0 / 1024.0) as usize;
    let quiet = [&[0x21u8, 0x10, 0x04, 0x60, 0x8c, 0x1c][..], &[0; 150]].concat();
    let samples: Vec<&[u8]> = (0..count)
        .map(|n| if (n as f64) * 1024.0 / 44_100.0 < tone { &quiet[..] } else { tones[n % tones.len()] })
        .collect();
    let sizes: Vec<u32> = samples.iter().map(|s| s.len() as u32).collect();

    let index = |audio_at: u32| {
        // Copies the fixture's index with new tables, once as the chapters and once as the audio.
        fn copy(f: &[u8], from: usize, to: usize, audio: bool, audio_at: u32, sizes: &[u32]) -> Vec<u8> {
            boxes(f, from, to)
                .into_iter()
                .flat_map(|(kind, start, inside, end)| {
                    let count = if audio { sizes.len() as u32 } else { 1 };
                    match &kind {
                        b"moov" | b"mdia" | b"minf" | b"stbl" => a_box(&kind, &copy(f, inside, end, audio, audio_at, sizes)),
                        b"trak" => [false, true]
                            .into_iter()
                            .flat_map(|audio| a_box(b"trak", &copy(f, inside, end, audio, audio_at, sizes)))
                            .collect(),
                        b"mdhd" => {
                            let mut b = f[start..end].to_vec();
                            b[24..28].copy_from_slice(&(count * 1024).to_be_bytes());
                            b
                        }
                        b"hdlr" if !audio => {
                            let mut b = f[start..end].to_vec();
                            b[16..20].copy_from_slice(b"text");
                            b
                        }
                        b"stts" => a_box(&kind, &table(&[0, 1, count, 1024])),
                        b"stsc" => a_box(&kind, &table(&[0, 1, 1, count, 1])),
                        b"stsz" => a_box(&kind, &[table(&[0, 0, count]), table(&sizes[..count as usize])].concat()),
                        b"stco" => a_box(&kind, &table(&[0, 1, if audio { audio_at } else { 40 }])),
                        _ => f[start..end].to_vec(),
                    }
                })
                .collect()
        }
        let moov = find(0, f.len(), b"moov");
        copy(f, moov.1, moov.3, true, audio_at, &sizes)
    };
    let ftyp = find(0, f.len(), b"ftyp");
    let mut out = f[ftyp.1..ftyp.3].to_vec();
    let audio = a_box(b"mdat", &samples.concat());
    if index_at_end {
        let at = out.len() as u32 + 8;
        out.extend(audio);
        out.extend(index(at));
    } else {
        let at = (out.len() + index(0).len()) as u32 + 8;
        out.extend(index(at));
        out.extend(audio);
    }
    out
}

// ---- A player whose speaker is this test ----

struct Rig {
    p: NativePlayer,
    /// The left channel, as it would be heard.
    heard: Arc<Mutex<Vec<f32>>>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.p.stop();
    }
}

const RATE: u32 = 44_100;

impl Rig {
    /// In real time, or as fast as the decoder gives it.
    fn new(real_time: bool) -> Self {
        let (producer, mut cons) = HeapRb::<f32>::new(RING_SAMPLES).split();
        let shared = Arc::new(crate::Shared::new(RATE));
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (s, h) = (Arc::downgrade(&shared), heard.clone());
        std::thread::spawn(move || {
            let mut state = CallbackState::new();
            let mut block = [0.0; 441 * CHANNELS];
            let mut next = Instant::now();
            while let Some(s) = s.upgrade() {
                let starved = |c: &HeapCons<f32>| {
                    c.occupied_len() < block.len() && !s.flush.load(Ordering::Acquire) && !s.eof.load(Ordering::Acquire)
                };
                if real_time {
                    next += Duration::from_millis(10);
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                } else if starved(&cons) || s.finished() {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let before = s.played.load(Ordering::Relaxed);
                state.render(&mut block, CHANNELS, &mut cons, &s);
                if s.played.load(Ordering::Relaxed) != before {
                    h.lock().unwrap().extend(block.iter().step_by(CHANNELS));
                } else if !real_time {
                    std::thread::sleep(Duration::from_micros(200));
                }
            }
        });
        let p = NativePlayer {
            shared,
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            preloaded: None,
            speakers: Arc::new(Speakers::new()),
        };
        Self { p, heard }
    }

    fn wait(&self, what: &str, secs: f64, mut ok: impl FnMut(&Self) -> bool) -> Duration {
        let t = Instant::now();
        while !ok(self) {
            if let Some(e) = self.p.error() {
                panic!("{what}: {e}");
            }
            assert!(t.elapsed().as_secs_f64() < secs, "waited {secs} s for: {what} (at {})", self.p.position());
            std::thread::sleep(Duration::from_millis(2));
        }
        t.elapsed()
    }

    fn heard_secs(&self) -> f64 {
        self.heard.lock().unwrap().len() as f64 / f64::from(RATE)
    }

    /// How many seconds of silence were heard before the tone.
    fn tone_after(&self) -> Option<f64> {
        let h = self.heard.lock().unwrap();
        Some(h.iter().position(|x| x.abs() > 0.005)? as f64 / f64::from(RATE))
    }
}

/// `load_at` half a second before the tone: heard is half a second of silence, then the tone, whatever was before.
fn starts_at_its_place(server: Server, place: f64) -> (Arc<Server>, Rig) {
    let (server, url) = server.start();
    let mut rig = Rig::new(false);
    rig.p.load_at(&url, place - 0.5);
    assert_eq!(rig.p.position(), place - 0.5, "the position is right before anything arrived");
    rig.wait("the tone", 20.0, |r| {
        assert!(r.p.position() >= place - 0.5);
        r.tone_after().is_some()
    });
    let after = rig.tone_after().unwrap();
    assert!((after - 0.5).abs() < 0.06, "the tone came after {after} s, not 0.5");
    (server, rig)
}

/// Only headers and the index were read besides what is at the place itself.
fn only_what_is_needed(server: &Server, index: std::ops::Range<usize>, place: usize) {
    for (from, sent) in server.requests() {
        let header = from == 0 && sent <= 400 * 1024;
        assert!(
            header || index.contains(&from) || from + 100 * 1024 > place,
            "read {sent} bytes from {from}; the place is at {place}"
        );
    }
}

#[test]
fn a_long_mp3_starts_at_its_place_without_reading_up_to_it() {
    // A cover of 3 MB in front.
    let mut body = b"ID3\x04\0\0\x01\x40\0\0".to_vec();
    body.resize(10 + (1 << 21) + (0x40 << 14), 0);
    let tag = body.len();
    let audio = mp3_file(3600.0, 3000.0);
    let place = tag + (audio.len() as f64 * 3000.0 / 3600.0) as usize;
    body.extend(audio);
    let (server, rig) = starts_at_its_place(Server::of(body), 3000.0);
    only_what_is_needed(&server, tag..tag + 1, place);
    assert!((rig.p.duration().unwrap() - 3600.0).abs() < 0.1, "{:?}", rig.p.duration());
}

#[test]
fn a_long_m4b_starts_at_its_place_with_its_index_at_either_end() {
    for index_at_end in [true, false] {
        let body = m4b_file(3600.0, 3000.0, index_at_end);
        let moov = boxes(&body, 0, body.len()).into_iter().find(|b| &b.0 == b"moov").unwrap();
        let mdat = boxes(&body, 0, body.len()).into_iter().find(|b| &b.0 == b"mdat").unwrap();
        // Silent frames are 156 bytes.
        let place = mdat.2 + (3000.0 * 44_100.0 / 1024.0) as usize * 156;
        let (server, rig) = starts_at_its_place(Server::of(body), 3000.0);
        only_what_is_needed(&server, moov.1..moov.3 + 1, place);
        assert!(server.requests().len() < 8, "{:?}", server.requests());
        assert!((rig.p.duration().unwrap() - 3600.0).abs() < 0.1);
    }
}

#[test]
fn seeks_land_where_asked_both_ways() {
    for body in [mp3_file(1800.0, 900.0), m4b_file(1800.0, 900.0, true)] {
        let (_server, url) = Server::of(body).start();
        let mut rig = Rig::new(false);
        rig.p.load_at(&url, 0.0);
        rig.wait("sound", 10.0, |r| r.p.position() > 1.0);
        for from in [899.0, 1700.0, 899.5] {
            rig.p.pause();
            std::thread::sleep(Duration::from_millis(30));
            rig.heard.lock().unwrap().clear();
            rig.p.seek(from);
            rig.wait("the seek", 10.0, |r| (r.p.position() - from).abs() < 0.001);
            rig.p.play();
            rig.wait("the tone", 10.0, |r| r.tone_after().is_some());
            let after = rig.tone_after().unwrap();
            assert!((after - (900.0 - from).max(0.0)).abs() < 0.06, "seek to {from}: the tone came after {after}");
        }
    }
}

#[test]
fn a_server_that_ignores_range_still_plays_from_the_place() {
    for body in [mp3_file(900.0, 600.0), m4b_file(900.0, 600.0, true)] {
        starts_at_its_place(Server { ignores_range: true, ..Server::of(body) }, 600.0);
    }
}

#[test]
fn a_connection_dropped_in_the_middle_goes_on_and_memory_stays_small() {
    let body: Vec<u8> = (0..9_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    for ignores_range in [false, true] {
        let cut = vec![(1, 100_000), (3, 0), (4, 700_001)];
        let (server, url) = Server { cut, ignores_range, ..Server::of(body.clone()) }.start();
        let src = ranged::Shared::new(&url);
        let mut r = src.reader();
        r.seek(SeekFrom::Start(1_000_000)).unwrap();
        let (mut got, mut buf) = (Vec::new(), vec![0; 50_000]);
        loop {
            let n = r.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
            assert!(src.held() <= 4 << 20, "{} bytes kept", src.held());
        }
        assert!(got == body[1_000_000..], "ignores_range {ignores_range}: {} bytes", got.len());
        // A little back is still here; asking for it is no request.
        let asked = server.requests().len();
        r.seek(SeekFrom::Current(-500_000)).unwrap();
        r.read_exact(&mut buf).unwrap();
        assert!(buf == body[8_500_000..8_550_000]);
        assert_eq!(server.requests().len(), asked);
    }
}

/// The download stands still with enough ahead; a read just past that has to set it going again.
#[test]
fn a_read_just_past_what_is_here_goes_on() {
    let (_server, url) = Server::of(vec![7; 9_000_000]).start();
    let src = ranged::Shared::new(&url);
    src.set_opened();
    let mut r = src.reader();
    r.read_exact(&mut [0; 10]).unwrap();
    let mut held = 0;
    while held == 0 || src.held() > held {
        held = src.held();
        std::thread::sleep(Duration::from_millis(300));
    }
    r.seek(SeekFrom::Start(held as u64 + 10_000)).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(r.read_exact(&mut [0; 10]).is_ok()));
    assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(true));
}

#[test]
fn a_seek_does_not_wait_for_a_place_that_never_arrives() {
    let body = mp3_file(1800.0, 900.0);
    let half = body.len() / 2;
    let (_server, url) = Server { silent: Some((half + 100_000, half + 3_000_000)), ..Server::of(body) }.start();
    let mut rig = Rig::new(false);
    rig.p.load_at(&url, 1000.0);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.p.position(), 1000.0);
    rig.p.seek(100.0);
    let took = rig.wait("sound at the new place", 5.0, |r| (100.1..900.0).contains(&r.p.position()));
    assert!(took < Duration::from_secs(2), "{took:?}");
    // The other way round: a load over it.
    rig.p.load_at(&url, 1000.0);
    std::thread::sleep(Duration::from_millis(100));
    rig.p.load_at(&url, 200.0);
    let took = rig.wait("sound of the new load", 5.0, |r| r.p.position() > 200.1);
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[test]
fn a_refusal_is_said_without_the_token() {
    let (_server, url) = Server { status: Some(404), ..Server::of(vec![0; 100]) }.start();
    let mut rig = Rig::new(false);
    rig.p.load_at(&url, 10.0);
    let t = Instant::now();
    while rig.p.error().is_none() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rig.p.error().as_deref(), Some("can't read the stream: server said 404"));
}

fn worst_step(s: &[f32]) -> f32 {
    s.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

#[test]
fn a_new_speed_is_heard_soon_without_a_click_and_the_position_follows() {
    // Eight seconds of a steady tone, rough from its low bit rate (in fragments: also the plain way in).
    let (_server, url) = Server::of(FRAGMENTED.to_vec()).start();
    let mut rig = Rig::new(true);
    rig.p.load_at(&url, 0.0);
    rig.wait("sound", 5.0, |r| r.p.position() > 0.5);
    let pace = |rig: &Rig| {
        let (at, t) = (rig.p.position(), rig.heard_secs());
        std::thread::sleep(Duration::from_millis(500));
        (rig.p.position() - at) / (rig.heard_secs() - t)
    };
    assert!((pace(&rig) - 1.0).abs() < 0.06);
    for speed in [2.0, 0.8, 1.0] {
        rig.p.set_speed(speed);
        std::thread::sleep(Duration::from_millis(500));
        let now = pace(&rig);
        assert!((now - f64::from(speed)).abs() < 0.12, "half a second after {speed}x: {now}");
    }
    let heard = rig.heard.lock().unwrap();
    let steady = worst_step(&heard[10_000..20_000]);
    let all = &heard[2_000..];
    assert!(worst_step(all) < steady * 1.4, "a click: {} against {steady}", worst_step(all));
    let loud = |s: &[f32]| s.iter().fold(0.0f32, |a, x| a.max(x.abs()));
    let quiet: Vec<_> = all.chunks(441).map(|c| loud(c) / loud(all)).enumerate().filter(|c| c.1 < 0.3).collect();
    assert!(quiet.is_empty(), "holes in the sound (10 ms each): {quiet:?}");
}

#[test]
fn a_song_follows_a_new_speed_too() {
    let (_server, url) = Server { ignores_range: true, ..Server::of(FRAGMENTED.to_vec()) }.start();
    let mut rig = Rig::new(true);
    rig.p.load(&url);
    rig.wait("sound", 5.0, |r| r.p.position() > 1.0);
    rig.p.set_speed(2.0);
    std::thread::sleep(Duration::from_millis(400));
    let at = rig.p.position();
    assert!((1.2..2.4).contains(&at), "{at}");
    let heard = rig.heard_secs();
    std::thread::sleep(Duration::from_millis(500));
    let pace = (rig.p.position() - at) / (rig.heard_secs() - heard);
    assert!((pace - 2.0).abs() < 0.15, "{pace}");
}

#[test]
fn at_double_speed_the_end_comes_at_the_end() {
    for body in [mp3_file(60.0, 0.0), m4b_file(60.0, 0.0, false)] {
        let (_server, url) = Server::of(body).start();
        let mut rig = Rig::new(false);
        rig.p.set_speed(2.0);
        // The speed stays for the second load.
        for _ in 0..2 {
            rig.heard.lock().unwrap().clear();
            rig.p.load_at(&url, 50.0);
            rig.wait("the end", 10.0, |r| r.p.is_finished());
            let (at, all, heard) = (rig.p.position(), rig.p.duration().unwrap(), rig.heard_secs());
            assert!((all - 60.0).abs() < 0.05, "{all}");
            assert!((at - all).abs() < 0.05, "ended at {at} of {all}");
            assert!((heard - 5.0).abs() < 0.1, "10 s took {heard}");
        }
        // Past the end is the end, and a seek back plays again.
        rig.p.seek(500.0);
        rig.wait("the end again", 5.0, |r| r.p.is_finished());
        rig.p.seek(30.0);
        rig.wait("sound", 5.0, |r| (30.2..59.0).contains(&r.p.position()));
    }
}

/// At normal speed nothing touches the samples: a song sounds bit for bit as decoded, also after another speed.
#[test]
fn normal_speed_changes_no_sample() {
    let (_server, url) = Server { ignores_range: true, ..Server::of(FRAGMENTED.to_vec()) }.start();
    let mut format = open_format(crate::source::HttpSource::open(&url, None)).unwrap();
    let params = format.default_track().unwrap().codec_params.clone();
    let mut dec = symphonia::default::get_codecs().make(&params, &Default::default()).unwrap();
    let mut want: Vec<f32> = Vec::new();
    while let Ok(p) = format.next_packet() {
        let d = dec.decode(&p).unwrap();
        let channels = d.spec().channels.count();
        let mut b = symphonia::core::audio::SampleBuffer::<f32>::new(d.capacity() as u64, *d.spec());
        b.copy_interleaved_ref(d);
        want.extend(b.samples().iter().step_by(channels));
    }
    let mut rig = Rig::new(false);
    rig.p.set_speed(1.5);
    rig.p.set_speed(1.0);
    store_f32(&rig.p.shared.volume, 1.0);
    rig.p.load(&url);
    rig.wait("the end", 10.0, |r| r.p.is_finished());
    let heard = rig.heard.lock().unwrap();
    assert!(heard.len() >= want.len());
    // After the fade in of the start.
    assert!(heard[1000..want.len()] == want[1000..]);
}

#[test]
fn an_mp3_song_says_its_length_and_seeks() {
    let (_server, url) = Server { ignores_range: true, ..Server::of(mp3_file(60.0, 30.0)) }.start();
    let mut rig = Rig::new(false);
    rig.p.load(&url);
    rig.wait("sound", 5.0, |r| r.p.position() > 0.1);
    assert!((rig.p.duration().unwrap() - 60.0).abs() < 1.0);
    rig.p.seek(29.0);
    rig.wait("the tone", 5.0, |r| r.p.position() > 30.1 && r.tone_after().is_some());
}

/// A jump in the moment the first bytes of an MP3 song come in: it was taken for an MP4, and had no length.
#[test]
fn a_jump_while_an_mp3_song_opens_leaves_it_its_length() {
    let (_server, url) = Server::of(mp3_file(10.0, 5.0)).start();
    let mut rig = Rig::new(false);
    let mut without = Vec::new();
    for n in 0..300 {
        rig.p.load(&url);
        std::thread::sleep(Duration::from_micros(n * 10));
        rig.p.seek(2.0);
        rig.wait("sound from 2 s", 5.0, |r| r.p.position() > 2.0);
        if rig.p.duration().is_none_or(|d| (d - 10.0).abs() > 0.1) {
            without.push((n, rig.p.duration()));
        }
    }
    assert!(without.is_empty(), "{} of 300 have the wrong length: {:?}", without.len(), &without[..without.len().min(5)]);
}

// ---- The container says one thing, the decoder gives another ----

/// `file` with the one place that has `from` changed to `to`.
fn patched(file: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let at: Vec<_> = (0..file.len()).filter(|&i| file[i..].starts_with(from)).collect();
    assert_eq!((at.len(), from.len()), (1, to.len()));
    [&file[..at[0]], to, &file[at[0] + from.len()..]].concat()
}

/// Play the whole of `body` from `at` at `speed`, as a song or as a book. What is heard has to last from there to
/// `end`, with nothing before second `tone` of the file and 440 Hz from then on.
fn plays_right(what: &str, body: &[u8], song: bool, (at, speed): (f64, f32), (tone, end): (f64, f64)) {
    let what = format!("{what}, song {song}, from {at} at {speed}x");
    let (_server, url) = Server::of(body.to_vec()).start();
    let mut rig = Rig::new(false);
    rig.p.set_speed(speed);
    if song {
        rig.p.load(&url);
        if at > 0.0 {
            rig.p.seek(at);
        }
    } else {
        rig.p.load_at(&url, at);
    }
    rig.wait(&what, 20.0, |r| r.p.is_finished());
    let (all, place, heard) = (rig.p.duration().unwrap(), rig.p.position(), rig.heard_secs() * f64::from(speed));
    assert!((all - end).abs() < 0.1, "{what}: says it lasts {all}");
    assert!((heard - (end - at)).abs() < 0.15, "{what}: {heard} s of it were heard");
    assert!((place - end).abs() < 0.1, "{what}: ended at {place}");
    let after = rig.tone_after().unwrap() * f64::from(speed);
    assert!((after - (tone - at).max(0.0)).abs() < 0.1, "{what}: the tone came after {after}");
    let h = rig.heard.lock().unwrap();
    let last = &h[h.len() - 35_280..h.len() - 13_230];
    let hz = last.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() * 2;
    assert!((432..=448).contains(&hz), "{what}: 440 Hz is heard as {hz}");
}

/// The header has the rate of the whole sound, the decoder gives half of it; a file can say so in each of these ways.
#[test]
fn he_aac_has_its_own_speed_pitch_place_and_length() {
    let (one, two): ([u8; 5], [u8; 7]) = ([0x13, 0x88, 0x56, 0xe5, 0xa0], [0x13, 0x88, 0x56, 0xe5, 0xa5, 0x48, 0x80]);
    let files = [
        ("HE-AAC, implicit", HE_AAC.to_vec()),
        ("HE-AAC, explicit", patched(HE_AAC, &one, &[0x2b, 0x8a, 0x08, 0, 0])),
        ("HE-AAC, not said", patched(HE_AAC, &one, &[0x13, 0x88, 0, 0, 0])),
        ("HE-AAC v2, implicit", HE_AAC_V2.to_vec()),
        ("HE-AAC v2, explicit", patched(HE_AAC_V2, &two, &[0xeb, 0x8a, 0x08, 0, 0, 0, 0])),
    ];
    for (what, body) in &files {
        for song in [false, true] {
            for from in [(0.0, 1.0), (2.0, 2.0)] {
                plays_right(what, body, song, from, (3.07, 6.17));
            }
        }
    }
}

/// Parts from different recordings, one after the other in one file.
#[test]
fn an_mp3_goes_on_when_its_rate_and_channels_change() {
    for (what, a, b) in [("mono, stereo", TONE_MP3, STEREO_MP3), ("stereo, mono", STEREO_MP3, TONE_MP3)] {
        let body = [mp3_of(a, 5.0, 5.0), mp3_of(b, 5.0, 0.0)].concat();
        for song in [false, true] {
            plays_right(what, &body, song, (0.0, 1.0), (5.0, 10.0));
            plays_right(what, &body, song, (2.0, 2.0), (5.0, 10.0));
        }
        plays_right(what, &body, false, (7.0, 1.0), (5.0, 10.0));
    }
}

#[test]
fn what_cannot_be_decoded_is_an_error_and_not_a_sound() {
    let files: [(&str, Vec<u8>); 5] = [
        ("Opus", include_bytes!("../../tests/fixtures/opus.m4a").to_vec()),
        ("ALAC", include_bytes!("../../tests/fixtures/alac.m4a").to_vec()),
        ("FLAC", include_bytes!("../../tests/fixtures/flac.m4a").to_vec()),
        ("E-AC-3", include_bytes!("../../tests/fixtures/eac3.m4a").to_vec()),
        // Every packet is refused.
        ("AAC that says mono and is stereo", patched(MOOV_AT_END, &[0x12, 0x10, 0x56, 0xe5, 0], &[0x12, 0x08, 0, 0, 0])),
    ];
    for (what, body) in files {
        for song in [false, true] {
            let (_server, url) = Server::of(body.clone()).start();
            let mut rig = Rig::new(false);
            if song { rig.p.load(&url) } else { rig.p.load_at(&url, 0.0) }
            let t = Instant::now();
            while !rig.p.is_finished() && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let said = rig.p.error().unwrap_or_default();
            assert!(said.starts_with("can't decode: "), "{what}, song {song}: {said:?}");
            assert!(rig.heard.lock().unwrap().is_empty(), "{what}, song {song}: something was heard");
        }
    }
}

// ---- Counting frames ----

/// Every frame of ten hours is found by counting, at a rate whose frames are not whole bytes long.
#[test]
fn ten_hours_of_mp3_are_counted_to_the_frame() {
    let head = [0xffu8, 0xfb, 0x50, 0xc0]; // 44.1 kHz, 64 kbit/s, mono: 208.98 bytes a frame
    let f = frame(&head).unwrap();
    assert_eq!((f.len, f.samples, f.rate), (208, 1152.0, 44_100.0));
    let mp3 = Mp3::from_frame(0, &f, &head, Some((36_000.0 * 8000.0) as u64));
    assert!((mp3.duration() - 36_000.0).abs() < 0.1, "{}", mp3.duration());
    let start = |n: u64| (n as f64 * f.exact) as u64;
    for n in (12..1_378_000).step_by(997) {
        let (byte, second) = mp3.place((n as f64 + 0.5) * mp3.frame_secs);
        assert!(start(n - 11) < byte && byte <= start(n - 10), "frame {n}");
        assert!((second - (n - 10) as f64 * mp3.frame_secs).abs() < 1e-6);
    }
}

#[test]
fn a_variable_bit_rate_goes_by_the_table_in_the_header() {
    let mut b = vec![0u8; 417];
    b[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
    b[36..40].copy_from_slice(b"Xing");
    b[43] = 7;
    b[44..48].copy_from_slice(&1_000_000u32.to_be_bytes());
    b[48..52].copy_from_slice(&256_000_000u32.to_be_bytes());
    // The first half of the time is a quarter of the file.
    for i in 0..100 {
        b[52 + i] = if i < 50 { i as f64 * 1.28 } else { 64.0 + (i - 50) as f64 * 3.84 } as u8;
    }
    b[152..155].copy_from_slice(b"LAM");
    let mp3 = Mp3::from_frame(0, &frame(&b).unwrap(), &b, None);
    let all = 1_000_000.0 * 1152.0 / 44_100.0;
    assert!((mp3.duration() - all).abs() < 0.1);
    let (byte, _) = mp3.place(all / 2.0);
    assert!((byte as f64 / 256e6 - 0.25).abs() < 0.01, "{byte}");
    assert_eq!(mp3.place(0.0).0, 417, "the encoder's own frame is left out");
}
