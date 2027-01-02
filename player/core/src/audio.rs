/// Decoded stream codec and bitrate for display (e.g. `AAC 128 kbps`, `MP3 192 kbps`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    pub codec: String,
    pub kbps: Option<u32>,
}

impl StreamInfo {
    pub fn label(&self) -> String {
        match self.kbps {
            Some(k) if k > 0 => format!("{} {} kbps", self.codec, k),
            _ => self.codec.clone(),
        }
    }
}

/// The only seam that differs between desktop (symphonia + cpal) and web (`<audio>`).
/// Every call returns at once; the work happens on the backend's own thread or in the browser.
pub trait AudioBackend {
    /// Start loading `stream_url` (already carrying `?t=<token>`) and play it when ready.
    fn load(&mut self, stream_url: &str);
    /// Pre-warm the next track's HTTP stream in the background so track transitions start without waiting.
    fn preload(&mut self, _stream_url: &str) {}
    /// Cancel any background preloaded next track (used when the queue, mode, or End-of-song sleep changes).
    fn clear_preload(&mut self) {}
    fn play(&mut self);
    fn pause(&mut self);
    /// Stop playback and cancel any active or preloaded network stream (used on sign-out).
    fn stop(&mut self) {
        self.pause();
    }
    fn seek(&mut self, seconds: f64);
    /// Load and play from this second: a book goes on where it was left. Nothing before that is heard or waited for.
    fn load_at(&mut self, stream_url: &str, seconds: f64) {
        self.load(stream_url);
        self.seek(seconds);
    }
    /// Play this many times as fast with the voice's pitch kept (1.0: as recorded). It stays set for what is loaded next.
    /// `position` and `duration` keep counting in seconds of the recording.
    fn set_speed(&mut self, _speed: f32) {}
    /// 0.0..=1.0
    fn set_volume(&mut self, volume: f32);
    fn position(&self) -> f64;
    fn duration(&self) -> Option<f64>;
    fn is_playing(&self) -> bool;
    /// True once the decoder has reached EOF and only the last buffered samples remain to play.
    fn is_draining(&self) -> bool {
        false
    }
    /// True once the current track has played to its end.
    fn is_finished(&self) -> bool;
    /// Last load or decode error, if any.
    fn error(&self) -> Option<String>;
    /// Speakers this backend can play on, by name (empty when it can't choose, like the browser).
    fn output_devices(&self) -> Vec<String> {
        Vec::new()
    }
    /// The speaker picked, or `None` to follow the system default.
    fn output_device(&self) -> Option<String> {
        None
    }
    /// Play on this speaker from now on (`None`: follow the system default, also when it changes).
    fn set_output_device(&mut self, _name: Option<String>) {}
    /// Whether Spatial Audio can be switched on here.
    fn has_spatial(&self) -> bool {
        false
    }
    /// Let the system place the music around the listener, on headphones that can do it.
    fn set_spatial(&mut self, _on: bool) {}
    /// The headphones or speaker that went away while a song played; the backend paused it. Asked once per loss.
    fn take_lost_output(&mut self) -> Option<String> {
        None
    }
    /// Decoded codec and bitrate of the currently loaded track, if known.
    fn stream_info(&self) -> Option<StreamInfo> {
        None
    }
    /// Latency-aligned instantaneous playback energy (0.0..=1.0) from the audio tap, when active.
    fn beat_level(&self) -> f32 {
        0.0
    }
    /// Enable or disable the real-time PCM audio tap (disable in low-memory / reduced-motion / hidden modes).
    fn set_tap_enabled(&mut self, _on: bool) {}
    /// If the backend seamlessly transitioned into the preloaded next track at EOF without stopping,
    /// returns its stream URL once so the UI advances queue metadata in sync.
    fn take_gapless_advance(&mut self) -> Option<String> {
        None
    }
}
