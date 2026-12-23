//! A book played from a place, silently: how soon it sounds, there and after a seek and at another speed.
//! cargo run -p tapedeck-audio-native --example book -- <book_id> <file> <second> [speed]
//! Env: TAPEDECK_URL (default http://127.0.0.1:4540), TAPEDECK_TOKEN. The volume is always 0.
use std::time::{Duration, Instant};
use tapedeck_audio_native::NativePlayer;
use tapedeck_core::AudioBackend;

/// Until the position has moved on from `from`: sound comes out.
fn sound(p: &NativePlayer, from: f64) -> f64 {
    let t = Instant::now();
    while !(from + 0.001..from + 5.0).contains(&p.position()) {
        if let Some(e) = p.error() {
            panic!("{e}");
        }
        assert!(t.elapsed() < Duration::from_secs(60), "no sound after 60 s (at {})", p.position());
        std::thread::sleep(Duration::from_millis(1));
    }
    t.elapsed().as_secs_f64() * 1e3
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [id, file, second, ..] = &args[..] else { panic!("usage: book <book_id> <file> <second> [speed]") };
    let second: f64 = second.parse().expect("a second");
    let base = std::env::var("TAPEDECK_URL").unwrap_or_else(|_| "http://127.0.0.1:4540".into());
    let token = std::env::var("TAPEDECK_TOKEN").unwrap_or_default();
    let mut p = NativePlayer::new().expect("audio output");
    p.set_volume(0.0);
    std::thread::sleep(Duration::from_millis(1000)); // let the output device open first
    p.load_at(&format!("{base}/api/books/{id}/audio/{file}?t={token}"), second);
    println!("position at once {:.2}", p.position());
    println!("first_sound_ms {:.0}", sound(&p, second));
    let all = p.duration().unwrap_or(0.0);
    println!("duration {all:.2}");
    std::thread::sleep(Duration::from_secs(2));
    for to in [second - 15.0, all * 0.25, all * 0.9] {
        let to = to.max(0.0);
        p.seek(to);
        println!("seek_ms to={to:.0} {:.0}", sound(&p, to));
        std::thread::sleep(Duration::from_millis(700));
    }
    if let Some(speed) = args.get(3) {
        p.set_speed(speed.parse().expect("a speed"));
        std::thread::sleep(Duration::from_millis(600));
        let (at, t) = (p.position(), Instant::now());
        std::thread::sleep(Duration::from_secs(4));
        println!("speed {speed}: the position goes {:.2} times as fast", (p.position() - at) / t.elapsed().as_secs_f64());
    }
    p.seek((all - 2.0).max(0.0));
    let t = Instant::now();
    while !p.is_finished() {
        assert!(t.elapsed() < Duration::from_secs(15), "no end (at {})", p.position());
        std::thread::sleep(Duration::from_millis(5));
    }
    println!("ended at {:.2} of {all:.2}, error {:?}", p.position(), p.error());
}
