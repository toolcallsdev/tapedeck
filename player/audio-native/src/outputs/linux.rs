//! Linux: the app plays into ALSA's "default", which PipeWire or PulseAudio carries to the real speaker. When
//! headphones go, the sound server moves the stream to the speakers by itself and ALSA never hears of it, so this asks
//! the server: `pactl subscribe` reports changes as they happen, and `pactl list` says where our stream goes and what
//! is connected. (`pactl` comes with PulseAudio's client tools, on every PipeWire or PulseAudio desktop we know.)
//!
//! Without `pactl`, or on a speaker picked straight from ALSA, only a device ALSA itself reports as lost is noticed.
use super::{Look, Output};
use crate::{CHANNELS, FRONT};
use cpal::traits::{DeviceTrait, HostTrait};
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::Thread;
use std::time::{Duration, Instant};

const UNCACHED_LATENCY: u64 = u64::MAX;
const MAX_REPORTED_LATENCY_US: u64 = 2_000_000;
static CACHED_LATENCY_US: AtomicU64 = AtomicU64::new(UNCACHED_LATENCY);
static WARMED: AtomicBool = AtomicBool::new(false);

pub(crate) struct Watch {
    changed: Arc<AtomicBool>,
    /// `pactl subscribe` runs: the server can be asked.
    server: Arc<AtomicBool>,
    /// The ALSA device the stream was last opened on.
    opened: Option<Output>,
    /// Fallback buffer latency from the opened ALSA config when `pactl` is unavailable.
    config_latency_us: u64,
}

fn pactl() -> Command {
    let mut c = Command::new("pactl");
    c.env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null());
    c
}

fn list(what: &str) -> Option<Vec<Value>> {
    let out = pactl().args(["-f", "json", "list", what]).output().ok().filter(|o| o.status.success())?;
    serde_json::from_slice(&out.stdout).ok()
}

/// The outputs of one sink: on a laptop the speakers and the headphone jack are two ports of one sink. A port whose
/// plug is out is "not available". So are a laptop's own speakers while headphones are in, and those are still there.
fn outputs(sink: &Value) -> Vec<(Output, bool)> {
    let Some(name) = sink["name"].as_str() else { return Vec::new() };
    let shown = sink["description"].as_str().unwrap_or(name);
    let active = sink["active_port"].as_str().unwrap_or("");
    let output = |port: &str| (Output { key: format!("{name}|{port}"), name: shown.to_owned() }, port == active);
    match sink["ports"].as_array() {
        Some(ports) if !ports.is_empty() => {
            let named = |p: &&Value| p["name"].as_str().unwrap_or("").to_owned();
            let there = |p: &&Value| p["availability"] != "not available" || named(p).contains("speaker");
            ports.iter().filter(there).map(|p| output(&named(&p))).collect()
        }
        _ => vec![output("")],
    }
}

/// Outputs nobody takes away: a computer's own speakers, which leave the list when headphones go in where each of the two
/// is a sink of its own (ALSA's UCM), and the sound server's dummy, which stands in while there is no sink. (A USB
/// headset can call its port a speaker too.)
fn stays(o: &Output) -> bool {
    let Some((sink, port)) = o.key.rsplit_once('|') else { return false };
    let speaker = port == "analog-output-speaker" || port.starts_with("[Out] Speaker");
    sink == "auto_null" || speaker && sink.starts_with("alsa_output.") && !sink.contains("usb-")
}

/// Where the sound server sends our sound (`None` on an output that can't go away), and what is connected. `inputs` and
/// `default` find our sink: the one our own stream plays on, else the default.
fn look_at(sinks: &[Value], inputs: &[Value], default: &str, pid: u32) -> Look {
    let me = pid.to_string();
    let mine = inputs.iter().find(|i| i["properties"]["application.process.id"] == me.as_str()).and_then(|i| i["sink"].as_u64());
    let ours = sinks.iter().find(|s| match mine {
        Some(n) => s["index"].as_u64() == Some(n),
        None => s["name"] == default,
    });
    let ours = ours.map(outputs).unwrap_or_default().into_iter().find(|(_, active)| *active).map(|(o, _)| o).filter(|o| !stays(o));
    Look { ours, here: sinks.iter().flat_map(outputs).map(|(o, _)| o).collect() }
}

fn ask() -> Option<Look> {
    let default = pactl().arg("get-default-sink").output().ok().filter(|o| o.status.success())?;
    let default = String::from_utf8_lossy(&default.stdout);
    Some(look_at(&list("sinks")?, &list("sink-inputs")?, default.trim(), std::process::id()))
}

fn parse_sink_latency_us(sinks: &[Value], inputs: &[Value], default: &str, pid: u32) -> Option<u64> {
    let me = pid.to_string();
    let input = inputs.iter().find(|i| i["properties"]["application.process.id"] == me.as_str());
    let mine = input.and_then(|i| i["sink"].as_u64());
    let sink = sinks.iter().find(|s| match mine {
        Some(n) => s["index"].as_u64() == Some(n),
        None => s["name"] == default,
    });
    let from_input = input.and_then(|i| {
        let sink_lat = i["sink_latency_usec"].as_u64().or_else(|| i["sink_latency"].as_u64());
        let buf_lat = i["buffer_latency_usec"].as_u64().or_else(|| i["buffer_latency"].as_u64());
        match (sink_lat, buf_lat) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    });
    let from_sink = sink.and_then(|s| {
        s["latency"]["actual"]
            .as_u64()
            .filter(|&v| v > 0)
            .or_else(|| s["latency"]["configured"].as_u64().filter(|&v| v > 0))
            .or_else(|| s["latency_usec"].as_u64().filter(|&v| v > 0))
            .or_else(|| s["configured_latency_usec"].as_u64().filter(|&v| v > 0))
    });
    from_input.or(from_sink).map(|us| us.min(MAX_REPORTED_LATENCY_US))
}

fn ask_latency_us() -> Option<u64> {
    let default = pactl().arg("get-default-sink").output().ok().filter(|o| o.status.success())?;
    let default = String::from_utf8_lossy(&default.stdout);
    parse_sink_latency_us(&list("sinks")?, &list("sink-inputs")?, default.trim(), std::process::id())
}

fn config_latency_us(config: &cpal::SupportedStreamConfig) -> u64 {
    let rate = u64::from(config.sample_rate().0);
    if rate == 0 {
        return 0;
    }
    match *config.buffer_size() {
        cpal::SupportedBufferSize::Range { min, .. } if min > 0 => {
            ((u64::from(min) * 1_000_000 + rate / 2) / rate).min(MAX_REPORTED_LATENCY_US)
        }
        _ => 0,
    }
}

/// Pre-warm PipeWire / PulseAudio sink latency off the UI and audio callback threads.
pub(crate) fn warm_device_latency() {
    if WARMED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new().name("tapedeck-latency-warm".into()).spawn(|| {
        let us = ask_latency_us().unwrap_or(0);
        CACHED_LATENCY_US.store(us, Ordering::Release);
    });
}

/// Rings for every change of an output until the sound server goes away. An error means `pactl` can't be started.
fn subscribe(up: &AtomicBool, ring: &dyn Fn()) -> std::io::Result<()> {
    let mut c = pactl();
    c.arg("subscribe").stdout(Stdio::piped());
    // Ends with this thread, which lives as long as the app.
    // SAFETY: one async-signal-safe call between fork and exec.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut c, || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let mut child = c.spawn()?;
    up.store(true, Ordering::Release);
    ring();
    for line in BufReader::new(child.stdout.take().expect("piped")).lines().map_while(Result::ok) {
        // "Event 'remove' on sink #45". Clients and sources come and go for other reasons, and asking makes a client
        // of its own.
        if [" on sink #", " on sink-input #", " on server", " on card #"].iter().any(|w| line.contains(w)) {
            ring();
        }
    }
    child.wait().map(|_| ())
}

/// A device that is only ALSA's name for the sound server.
fn is_server(alsa: &str) -> bool {
    matches!(alsa, "default" | "pipewire" | "pulse")
}

/// An output by ALSA's name for it.
fn named(name: String) -> Output {
    Output { key: name.clone(), name }
}

/// The names a person can pick from: every device that takes the float samples we send. A card itself (`hw:`, `hdmi:`)
/// mostly doesn't; the sound server and ALSA's `plughw:` play on the same card and convert. `open` is the one we play
/// on: a device of ALSA's own can't be opened a second time, so it is missing from cpal's list while it works.
pub(crate) fn names(open: Option<&str>) -> Vec<String> {
    let all = cpal::default_host().output_devices();
    let floats = |d: &cpal::Device| crate::output_config(d).is_ok_and(|c| c.sample_format() == cpal::SampleFormat::F32);
    let mut names: Vec<String> = all.map(|ds| ds.filter(floats).filter_map(|d| d.name().ok()).collect()).unwrap_or_default();
    if let Some(open) = open.filter(|o| !is_server(o) && !names.iter().any(|n| n == o)) {
        names.push(open.to_owned());
    }
    names
}

impl Watch {
    /// Start listening; each change wakes `out`.
    pub fn start(out: Thread) -> Self {
        let changed = Arc::new(AtomicBool::new(true));
        let server = Arc::new(AtomicBool::new(false));
        let (bell, up) = (changed.clone(), server.clone());
        let _ = std::thread::Builder::new().name("tapedeck-outputs".into()).spawn(move || {
            let ring = || {
                bell.store(true, Ordering::Release);
                out.unpark();
            };
            let mut wait = Duration::from_secs(1);
            loop {
                let since = Instant::now();
                if let Err(e) = subscribe(&up, &ring) {
                    return eprintln!("headphones going away can't be noticed without pactl ({e})");
                }
                // The sound server restarted, or is not up yet at login: try again, less often while it stays away.
                up.store(false, Ordering::Release);
                wait = if since.elapsed() > Duration::from_secs(60) { Duration::from_secs(1) } else { (wait * 2).min(Duration::from_secs(60)) };
                std::thread::sleep(wait);
            }
        });
        Self { changed, server, opened: None, config_latency_us: 0 }
    }

    pub fn look(&mut self, anyway: bool) -> Option<Look> {
        let changed = self.changed.swap(false, Ordering::AcqRel);
        if !changed && !anyway {
            return None;
        }
        // The server knows its outputs by other names than ALSA: until it answers there is nothing to say, or "default"
        // would look gone the moment it does.
        if self.opened.as_ref().is_none_or(|o| is_server(&o.name)) {
            return self.server.load(Ordering::Acquire).then(ask).flatten();
        }
        // Only ask after the stream failed and was closed (see `names`). Just opened, it is there.
        let here = if anyway { names(None).into_iter().map(named).collect() } else { self.opened.clone().into_iter().collect() };
        Some(Look { ours: self.opened.clone(), here })
    }

    pub fn default(&self, host: &cpal::Host) -> Option<Output> {
        host.default_output_device()?.name().ok().map(named)
    }

    pub fn opened(&self) -> Option<&Output> {
        self.opened.as_ref()
    }

    /// Output latency for the active PipeWire / PulseAudio sink (or ALSA device), in microseconds.
    pub fn device_latency_us(&self) -> u64 {
        if self.opened.as_ref().is_none_or(|o| is_server(&o.name)) && self.server.load(Ordering::Acquire) {
            if let Some(us) = ask_latency_us() {
                CACHED_LATENCY_US.store(us, Ordering::Release);
                return us;
            }
            let cached = CACHED_LATENCY_US.load(Ordering::Acquire);
            if cached != UNCACHED_LATENCY {
                return cached;
            }
        }
        self.config_latency_us
    }

    /// The sound server takes what we send and converts it for the headphones, whatever they run at.
    pub fn outgrown(&self) -> bool {
        false
    }

    pub fn device(&mut self, host: &cpal::Host, name: &str, follow: bool) -> Option<(cpal::Device, cpal::SupportedStreamConfig, [usize; CHANNELS])> {
        let is = |d: &cpal::Device| d.name().is_ok_and(|n| n == name);
        let default = || host.default_output_device().filter(is);
        let listed = || host.output_devices().ok()?.find(is);
        let device = if follow { default().or_else(listed) } else { listed() }?;
        let config = crate::output_config(&device).inspect_err(|e| eprintln!("can't open the speaker {name}: {e}")).ok()?;
        self.opened = Some(named(name.to_owned()));
        self.config_latency_us = config_latency_us(&config);
        self.changed.store(true, Ordering::Release);
        Some((device, config, FRONT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_our_sink_by_our_stream_else_the_default() {
        let sinks = [
            json!({"index": 1, "name": "alsa_output.pci", "description": "Built-in Audio", "active_port": "speaker",
                   "ports": [{"name": "speaker", "availability": "availability unknown"}, {"name": "headphones", "availability": "not available"}]}),
            json!({"index": 45, "name": "bluez_output.AirPods", "description": "AirPods Pro", "active_port": "headset-output",
                   "ports": [{"name": "headset-output", "availability": "available"}]}),
        ];
        let inputs = [json!({"sink": 45, "properties": {"application.process.id": "77"}})];
        let l = look_at(&sinks, &inputs, "alsa_output.pci", 77);
        assert_eq!(l.ours.unwrap().name, "AirPods Pro");
        assert_eq!(l.here.iter().map(|o| o.key.as_str()).collect::<Vec<_>>(), ["alsa_output.pci|speaker", "bluez_output.AirPods|headset-output"]);
        assert_eq!(look_at(&sinks, &inputs, "alsa_output.pci", 78).ours.unwrap().name, "Built-in Audio");
    }

    /// Headphones picked straight from ALSA and then unplugged: the first look after opening them has to count.
    #[test]
    fn a_device_of_alsas_own_is_missed_when_it_goes() {
        let gone = named("hw:CARD=Unplugged".into());
        let mut w = Watch { changed: Arc::new(AtomicBool::new(true)), server: Arc::default(), opened: Some(gone.clone()), config_latency_us: 0 };
        let (mut t, now) = (super::super::Tracker::default(), Instant::now());
        assert_eq!(w.look(false).and_then(|l| t.step(l, now)), None);
        assert_eq!(w.look(true).and_then(|l| t.step(l, now)), Some(gone));
        // Not the sound server's own output while the server isn't up yet.
        w.opened = Some(named("default".into()));
        w.changed.store(true, Ordering::Release);
        assert_eq!((w.look(false), w.look(true)), (None, None));
    }

    /// A sound card picked by ALSA's name is plugged in again while the sound server's headphones play: the song moves to it and
    /// goes on. That the card goes away is still noticed.
    #[test]
    fn a_picked_card_that_comes_back_does_not_pause_the_song() {
        use crate::{Speakers, back_on_picked, speaker_check};
        let card = "plughw:CARD=Unplugged,DEV=0".to_owned();
        let headphones = [json!({"index": 45, "name": "bluez_output.AirPods", "description": "AirPods Pro", "active_port": "headset-output",
                                 "ports": [{"name": "headset-output", "availability": "available"}]})];
        let (mut t, now) = (super::super::Tracker::default(), Instant::now());
        assert_eq!(t.step(look_at(&headphones, &[], "bluez_output.AirPods", 1), now), None);
        // As the output thread does it.
        let sp = Speakers { want: Some(card.clone()).into(), open: Some("default".to_owned()).into(), ..Speakers::new() };
        assert!(speaker_check(&sp, std::slice::from_ref(&card), Some("default"), &mut Some(()), |_| Some(()), Ok));
        if back_on_picked(&sp, Some("default")) {
            t.picked();
        }
        let mut w = Watch { changed: Arc::new(AtomicBool::new(true)), server: Arc::default(), opened: Some(named(card.clone())), config_latency_us: 0 };
        assert_eq!(w.look(false).and_then(|l| t.step(l, now)).map(|o| o.name), None);
        // Opened again after a dropout it is the same speaker, not one that came back.
        assert!(!back_on_picked(&sp, Some(&card)));
        assert_eq!(w.look(true).and_then(|l| t.step(l, now)).map(|o| o.name), Some(card));
    }

    /// ALSA's own names for a sound card (`hw:`, `hdmi:`) mostly take whole-number samples only, and we send floats: what
    /// the menu offers has to open. The cards here are ALSA's plugins with nothing behind them, set up by a file that
    /// only this test's own process reads.
    #[test]
    fn a_card_that_takes_no_float_samples_is_not_offered() {
        if std::env::var_os("TAPEDECK_TEST_CARDS").is_none() {
            let card = |name: &str, what: &str| format!("pcm.{name} {{ {what} hint {{ show on description \"A test card\" }} }}\n");
            let cards = card("td_float", "type null") + &card("td_whole", "type linear slave { pcm { type null } format S16_LE }");
            let conf = std::env::temp_dir().join(format!("tapedeck-test-cards-{}.conf", std::process::id()));
            std::fs::write(&conf, format!("<confdir:alsa.conf>\n{cards}")).unwrap();
            let ran = Command::new(std::env::current_exe().unwrap())
                .args(["a_card_that_takes_no_float_samples_is_not_offered", "--nocapture"])
                .env("ALSA_CONFIG_PATH", &conf)
                .env("TAPEDECK_TEST_CARDS", "1")
                .output()
                .unwrap();
            let _ = std::fs::remove_file(&conf);
            assert!(ran.status.success(), "{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr));
            return;
        }
        let has = |list: &[String], name: &str| list.iter().any(|n| n == name);
        let all: Vec<String> = cpal::default_host().output_devices().unwrap().filter_map(|d| d.name().ok()).collect();
        assert!(has(&all, "td_float") && has(&all, "td_whole"), "ALSA lists the test cards: {all:?}");
        let offered = names(None);
        assert!(has(&offered, "td_float") && !has(&offered, "td_whole"), "offered: {offered:?}");
    }

    /// Wired headphones pulled out of a laptop: the same sink, another port.
    #[test]
    fn a_jack_is_an_output_of_its_own() {
        let sink = |port: &str, speaker: &str, jack: &str| {
            [json!({"index": 1, "name": "pci", "description": "Built-in Audio", "active_port": port,
                    "ports": [{"name": "analog-output-speaker", "availability": speaker}, {"name": "analog-output-headphones", "availability": jack}]})]
        };
        let (plugged, unplugged) = (
            sink("analog-output-headphones", "not available", "available"),
            sink("analog-output-speaker", "availability unknown", "not available"),
        );
        let now = std::time::Instant::now();
        let mut t = super::super::Tracker::default();
        assert_eq!(t.step(look_at(&plugged, &[], "pci", 1), now), None);
        assert!(t.step(look_at(&unplugged, &[], "pci", 1), now).is_some());
        // The plug going in keeps playing.
        let mut t = super::super::Tracker::default();
        t.step(look_at(&unplugged, &[], "pci", 1), now);
        assert_eq!(t.step(look_at(&plugged, &[], "pci", 1), now), None);
    }

    /// The same jack on a laptop whose card ALSA's UCM describes, with PipeWire 1.2 or newer: the speakers and the
    /// headphones are a sink each, only one of them exists at a time, and a dummy fills the gap between the two.
    #[test]
    fn a_plug_going_in_keeps_playing_where_it_swaps_the_whole_sink() {
        let sink = |device: &str| {
            [json!({"index": 1, "name": format!("alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__{device}__sink"),
                    "description": format!("Tiger Lake {device}"), "active_port": format!("[Out] {device}"),
                    "ports": [{"name": format!("[Out] {device}"), "availability": "availability unknown"}]})]
        };
        let dummy = [json!({"index": 2, "name": "auto_null", "description": "Dummy Output", "active_port": null, "ports": []})];
        let look = |sinks: &[Value]| look_at(sinks, &[], sinks[0]["name"].as_str().unwrap(), 1);
        let now = Instant::now();
        let mut t = super::super::Tracker::default();
        for sinks in [&sink("Speaker"), &dummy, &sink("Headphones")] {
            assert_eq!(t.step(look(sinks), now), None);
        }
        // Pulled out again: pauses.
        assert_eq!(t.step(look(&dummy), now).map(|o| o.name).as_deref(), Some("Tiger Lake Headphones"));
        // A USB headset calls its port a speaker too, and does go away.
        let usb = [json!({"index": 3, "name": "alsa_output.usb-Maker_Headset-00.analog-stereo", "description": "USB Headset",
                          "active_port": "analog-output-speaker", "ports": [{"name": "analog-output-speaker", "availability": "availability unknown"}]})];
        let mut t = super::super::Tracker::default();
        t.step(look(&usb), now);
        assert_eq!(t.step(look(&sink("Speaker")), now).map(|o| o.name).as_deref(), Some("USB Headset"));
    }

    #[test]
    fn parses_sink_and_stream_latency_from_pactl_json() {
        let sinks = [
            json!({"index": 1, "name": "alsa_output.pci", "latency": {"actual": 21333, "configured": 20000}}),
            json!({"index": 2, "name": "bluez_output.airpods", "latency": {"actual": 145000, "configured": 120000}}),
        ];
        let inputs = [json!({"sink": 2, "sink_latency_usec": 140000, "buffer_latency_usec": 15000, "properties": {"application.process.id": "77"}})];
        assert_eq!(parse_sink_latency_us(&sinks, &inputs, "alsa_output.pci", 77), Some(155_000));
        assert_eq!(parse_sink_latency_us(&sinks, &inputs, "alsa_output.pci", 99), Some(21_333));
    }
}
