//! Headless latency check for the native player (no window; set VOLUME=0 to keep it silent).
//! cargo run -p tapedeck-audio-native --example latency -- <video_id> <next_video_id>
//! Env: TAPEDECK_URL (default http://127.0.0.1:4540), TAPEDECK_TOKEN, VOLUME (default 0).
//! Prints: load → first audio, seek → landed for a few targets, and a preloaded song change.
use std::time::{Duration, Instant};
use tapedeck_audio_native::NativePlayer;
use tapedeck_core::{AudioBackend, Client};

fn first_audio(p: &NativePlayer, t0: Instant) -> Duration {
    while p.position() <= 0.0 {
        if let Some(e) = p.error() {
            panic!("{e}");
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "no audio after 60 s");
        std::thread::sleep(Duration::from_millis(1));
    }
    t0.elapsed()
}

fn seek_ms(p: &mut NativePlayer, to: f64) -> f64 {
    let t = Instant::now();
    p.seek(to);
    // Landed: the position restarted near the target, then moves on from there (sound is playing again).
    let near = |x: f64| x > to - 1.0 && x < to + 2.0;
    while !near(p.position()) {
        assert!(t.elapsed() < Duration::from_secs(60), "seek to {to} never landed (pos {})", p.position());
        std::thread::sleep(Duration::from_millis(1));
    }
    let landed = p.position();
    while p.position() == landed {
        assert!(t.elapsed() < Duration::from_secs(60), "no sound after the seek to {to}");
        std::thread::sleep(Duration::from_millis(1));
    }
    t.elapsed().as_secs_f64() * 1e3
}

fn main() {
    let mut args = std::env::args().skip(1);
    let vid = args.next().expect("usage: latency <video_id> <next_video_id>");
    let next = args.next().expect("usage: latency <video_id> <next_video_id>");
    let base = std::env::var("TAPEDECK_URL").unwrap_or_else(|_| "http://127.0.0.1:4540".into());
    let client = Client::new(&base, std::env::var("TAPEDECK_TOKEN").ok()).unwrap();
    let mut p = NativePlayer::new().expect("audio output");
    p.set_volume(std::env::var("VOLUME").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0));
    std::thread::sleep(Duration::from_millis(500)); // let the output device open first
    println!("output rate {} Hz", p.output_rate());

    let t0 = Instant::now();
    p.load(&client.stream_url(&vid));
    println!("first_audio_ms {:.0}", first_audio(&p, t0).as_secs_f64() * 1e3);
    std::thread::sleep(Duration::from_millis(1500));
    let dur = p.duration().unwrap_or(180.0);
    for to in [30.0, (dur * 0.6).floor(), (dur - 15.0).floor()] {
        println!("seek_ms to={to:.0} {:.0}", seek_ms(&mut p, to));
        std::thread::sleep(Duration::from_millis(500));
    }

    p.preload(&client.stream_url(&next));
    std::thread::sleep(Duration::from_secs(3));
    let t1 = Instant::now();
    p.load(&client.stream_url(&next));
    println!("preloaded_change_ms {:.0}", first_audio(&p, t1).as_secs_f64() * 1e3);
    let play_for = std::env::var("PLAY_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
    std::thread::sleep(Duration::from_secs(play_for));
    println!("pos {:.2} error {:?}", p.position(), p.error());

    // Song end, the way the app moves on: it polls "finished" once per tick (GAP_TICK_MS), then loads the next
    // song, which it preloaded earlier. The gap is the silence from the last sample to the next song's first.
    let tick = Duration::from_millis(std::env::var("GAP_TICK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(250));
    let dur = p.duration().unwrap_or(180.0);
    p.seek(dur - 2.0);
    p.preload(&client.stream_url(&vid));
    let (ended, noticed) = std::thread::scope(|s| {
        let p = &p;
        let watch = s.spawn(move || {
            while !p.is_finished() {
                std::thread::sleep(Duration::from_micros(200));
            }
            Instant::now()
        });
        while !p.is_finished() {
            std::thread::sleep(tick);
        }
        (watch.join().unwrap(), Instant::now())
    });
    p.load(&client.stream_url(&vid));
    let sound = first_audio(&p, noticed);
    println!(
        "end_gap_ms tick={} noticed_after={:.0} load_to_sound={:.0} total={:.0}",
        tick.as_millis(),
        (noticed - ended).as_secs_f64() * 1e3,
        sound.as_secs_f64() * 1e3,
        ((noticed - ended) + sound).as_secs_f64() * 1e3
    );
}
