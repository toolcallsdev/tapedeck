//! Headless latency check for the native player (no window; set VOLUME=0 to keep it silent).
//!
//! Offline mock fixture mode (used by `scripts/perf-desktop`):
//!   cargo run --release -p tapedeck-audio-native --example latency -- --mock [--json]
//!
//! Live server mode:
//!   cargo run -p tapedeck-audio-native --example latency -- <video_id> <next_video_id>
//!   Env: TAPEDECK_URL (default http://127.0.0.1:4540), TAPEDECK_TOKEN, VOLUME (default 0).

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};
use tapedeck_audio_native::NativePlayer;
use tapedeck_core::{AudioBackend, Client};

const TRACK_A: &[u8] = include_bytes!("../tests/fixtures/fragmented.m4a");
const TRACK_B: &[u8] = include_bytes!("../tests/fixtures/moov-at-end.m4a");

fn first_audio(p: &NativePlayer, t0: Instant, limit: Duration) -> Duration {
    while p.position() <= 0.0 {
        if let Some(e) = p.error() {
            panic!("{e}");
        }
        assert!(t0.elapsed() < limit, "no audio after {:.1} s", limit.as_secs_f64());
        std::thread::sleep(Duration::from_millis(1));
    }
    t0.elapsed()
}

fn seek_ms(p: &mut NativePlayer, to: f64, limit: Duration) -> f64 {
    let t = Instant::now();
    p.seek(to);
    // Landed: the position restarted near the target, then moves on from there (sound is playing again).
    let near = |x: f64| x > to - 1.0 && x < to + 2.0;
    while !near(p.position()) {
        if let Some(e) = p.error() {
            panic!("{e}");
        }
        assert!(t.elapsed() < limit, "seek to {to} never landed (pos {})", p.position());
        std::thread::sleep(Duration::from_millis(1));
    }
    let landed = p.position();
    while p.position() == landed {
        if let Some(e) = p.error() {
            panic!("{e}");
        }
        assert!(t.elapsed() < limit, "no sound after the seek to {to}");
        std::thread::sleep(Duration::from_millis(1));
    }
    t.elapsed().as_secs_f64() * 1e3
}

fn serve_mock_fixtures() -> (String, String) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock fixture server");
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || handle_mock_conn(stream));
        }
    });
    let url_a = format!("http://{addr}/track-a.m4a?clen={}", TRACK_A.len());
    let url_b = format!("http://{addr}/track-b.m4a?clen={}", TRACK_B.len());
    (url_a, url_b)
}

fn handle_mock_conn(mut stream: TcpStream) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
        return;
    }
    let path = req_line.split_whitespace().nth(1).unwrap_or("/");
    let body: &'static [u8] = if path.starts_with("/track-b") { TRACK_B } else { TRACK_A };
    let mut range: Option<(usize, Option<usize>)> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
            if let Some((lo_s, hi_s)) = v.trim().split_once('-') {
                if let Ok(lo) = lo_s.parse::<usize>() {
                    let hi = if hi_s.is_empty() { None } else { hi_s.parse::<usize>().ok() };
                    range = Some((lo, hi));
                }
            }
        }
    }
    match range {
        Some((lo, hi_opt)) if lo < body.len() => {
            let hi = hi_opt.unwrap_or(body.len() - 1).min(body.len() - 1);
            let slice = &body[lo..=hi];
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {lo}-{hi}/{}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                slice.len(),
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(slice);
        }
        Some(_) => {
            let head = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
        }
        None => {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        }
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn run_mock(t_main: Instant, as_json: bool) {
    let (url_a, url_b) = serve_mock_fixtures();
    let mut p = NativePlayer::new().expect("audio output");
    p.set_volume(std::env::var("VOLUME").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0));
    let limit = Duration::from_secs(15);

    // 1. Cold start: process start -> output open + load Track A -> first audible audio.
    p.load(&url_a);
    let cold_start_ms = first_audio(&p, t_main, limit).as_secs_f64() * 1e3;
    std::thread::sleep(Duration::from_millis(120));
    let stream_info = p.stream_info().map(|s| s.label()).unwrap_or_default();

    // 2. Warm first audio on an already-open output device.
    let t_first = Instant::now();
    p.load(&url_a);
    let first_audio_ms = first_audio(&p, t_first, limit).as_secs_f64() * 1e3;
    std::thread::sleep(Duration::from_millis(120));

    // 3. Seeks within Track A (8 s fragmented AAC).
    let mut seek_samples = Vec::new();
    for to in [3.0, 5.5] {
        seek_samples.push((seek_ms(&mut p, to, limit) * 100.0).round() / 100.0);
        std::thread::sleep(Duration::from_millis(80));
    }
    let mut sorted_seeks = seek_samples.clone();
    sorted_seeks.sort_by(|a, b| a.total_cmp(b));
    let seek_median = sorted_seeks[sorted_seeks.len() / 2];

    // 4. Preloaded manual switch: preload Track B (2 s moov-at-end AAC), then load it.
    p.preload(&url_b);
    std::thread::sleep(Duration::from_millis(250));
    let t_pre = Instant::now();
    p.load(&url_b);
    let preloaded_switch_ms = first_audio(&p, t_pre, limit).as_secs_f64() * 1e3;
    std::thread::sleep(Duration::from_millis(100));

    // 5. True gapless switch at Track B EOF -> Track A without stopping or setting is_finished().
    p.preload(&url_a);
    let dur_b = p.duration().unwrap_or(2.0);
    p.seek((dur_b - 0.5).max(0.0));
    let t_gap_wait = Instant::now();
    let mut gapless_advanced = false;
    let mut gapless_was_finished = false;
    let mut gapless_switch_ms = -1.0;
    while t_gap_wait.elapsed() < limit {
        if p.is_finished() {
            gapless_was_finished = true;
            break;
        }
        if let Some(next_url) = p.take_gapless_advance() {
            let t_after = Instant::now();
            gapless_advanced = next_url == url_a;
            // Verify Track A is actively advancing with no flush/stall.
            let pos0 = p.position();
            while p.position() == pos0 && t_after.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(1));
            }
            gapless_switch_ms = t_after.elapsed().as_secs_f64() * 1e3;
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let gapless_next_info = p.stream_info().map(|s| s.label()).unwrap_or_default();
    let output_rate_hz = p.output_rate();
    let device_latency_ms = p.device_latency_ms();
    p.stop();

    if as_json {
        let samples_str = seek_samples.iter().map(|v| format!("{v:.2}")).collect::<Vec<_>>().join(", ");
        println!(
            "{{\"cold_start_ms\": {:.2}, \"first_audio_ms\": {:.2}, \"seek_ms\": {:.2}, \"seek_samples_ms\": [{}], \"preloaded_switch_ms\": {:.2}, \"gapless_switch_ms\": {:.2}, \"gapless_advanced\": {}, \"gapless_was_finished\": {}, \"output_rate_hz\": {}, \"device_latency_ms\": {:.2}, \"stream_info\": \"{}\", \"gapless_next_stream_info\": \"{}\"}}",
            cold_start_ms,
            first_audio_ms,
            seek_median,
            samples_str,
            preloaded_switch_ms,
            gapless_switch_ms,
            gapless_advanced,
            gapless_was_finished,
            output_rate_hz,
            device_latency_ms,
            json_escape(&stream_info),
            json_escape(&gapless_next_info),
        );
    } else {
        println!("output_rate_hz {output_rate_hz} device_latency_ms {device_latency_ms:.2}");
        println!("cold_start_ms {cold_start_ms:.2} stream_info {stream_info}");
        println!("first_audio_ms {first_audio_ms:.2}");
        println!("seek_ms {seek_median:.2} samples={seek_samples:?}");
        println!("preloaded_switch_ms {preloaded_switch_ms:.2}");
        println!(
            "gapless_switch_ms {gapless_switch_ms:.2} advanced={gapless_advanced} was_finished={gapless_was_finished} next={gapless_next_info}"
        );
    }
}

fn main() {
    let t_main = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("tapedeck-audio-latency 1.0.0");
        return;
    }
    let mock = args.iter().any(|a| a == "--mock");
    let as_json = args.iter().any(|a| a == "--json");
    if mock {
        run_mock(t_main, as_json);
        return;
    }

    let mut pos = args.into_iter().filter(|a| !a.starts_with("--"));
    let vid = pos.next().expect("usage: latency --mock [--json] | latency <video_id> <next_video_id>");
    let next = pos.next().expect("usage: latency --mock [--json] | latency <video_id> <next_video_id>");
    let base = std::env::var("TAPEDECK_URL").unwrap_or_else(|_| "http://127.0.0.1:4540".into());
    let client = Client::new(&base, std::env::var("TAPEDECK_TOKEN").ok()).unwrap();
    let mut p = NativePlayer::new().expect("audio output");
    p.set_volume(std::env::var("VOLUME").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0));
    std::thread::sleep(Duration::from_millis(500)); // let the output device open first
    println!("output rate {} Hz (hw latency {:.1} ms)", p.output_rate(), p.device_latency_ms());
    let limit = Duration::from_secs(60);

    let t0 = Instant::now();
    p.load(&client.stream_url(&vid));
    println!("first_audio_ms {:.0}", first_audio(&p, t0, limit).as_secs_f64() * 1e3);
    std::thread::sleep(Duration::from_millis(1500));
    let dur = p.duration().unwrap_or(180.0);
    for to in [30.0, (dur * 0.6).floor(), (dur - 15.0).floor()] {
        println!("seek_ms to={to:.0} {:.0}", seek_ms(&mut p, to, limit));
        std::thread::sleep(Duration::from_millis(500));
    }

    p.preload(&client.stream_url(&next));
    std::thread::sleep(Duration::from_secs(3));
    let t1 = Instant::now();
    p.load(&client.stream_url(&next));
    println!("preloaded_change_ms {:.0}", first_audio(&p, t1, limit).as_secs_f64() * 1e3);
    let play_for = std::env::var("PLAY_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
    std::thread::sleep(Duration::from_secs(play_for));
    println!("pos {:.2} error {:?}", p.position(), p.error());

    // Song end, the way the app moves on: check gapless advance or poll `is_finished`.
    let tick = Duration::from_millis(std::env::var("GAP_TICK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(250));
    let dur = p.duration().unwrap_or(180.0);
    p.seek(dur - 2.0);
    p.preload(&client.stream_url(&vid));
    let (ended, noticed, gapless) = std::thread::scope(|s| {
        let p = &p;
        let watch = s.spawn(move || {
            while !p.is_finished() && p.position() > 1.0 {
                std::thread::sleep(Duration::from_micros(200));
            }
            Instant::now()
        });
        while !p.is_finished() && p.position() > 1.0 {
            std::thread::sleep(tick);
        }
        (watch.join().unwrap(), Instant::now(), !p.is_finished())
    });
    if gapless && let Some(url) = p.take_gapless_advance() {
        println!("gapless_advance url_matched={}", url == client.stream_url(&vid));
    } else {
        p.load(&client.stream_url(&vid));
        let sound = first_audio(&p, noticed, limit);
        println!(
            "end_gap_ms tick={} noticed_after={:.0} load_to_sound={:.0} total={:.0}",
            tick.as_millis(),
            (noticed - ended).as_secs_f64() * 1e3,
            sound.as_secs_f64() * 1e3,
            ((noticed - ended) + sound).as_secs_f64() * 1e3
        );
    }
}
