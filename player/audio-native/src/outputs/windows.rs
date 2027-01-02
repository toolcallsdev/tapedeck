//! Windows: WASAPI ends the stream with an error the moment its device goes, and that error wakes the output thread
//! (`open_stream`). Then the list of connected outputs says whether the device is gone or only changed its format.
use super::{Look, Output};
use crate::{CHANNELS, FRONT};
use cpal::traits::{DeviceTrait, HostTrait};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::Thread;

/// WASAPI shared-mode default device period when the driver does not report a buffer frame range (10 ms).
const WASAPI_DEFAULT_PERIOD_US: u64 = 10_000;
const MAX_REPORTED_LATENCY_US: u64 = 2_000_000;
const UNCACHED_LATENCY: u64 = u64::MAX;
static CACHED_LATENCY_US: AtomicU64 = AtomicU64::new(UNCACHED_LATENCY);
static WARMED: AtomicBool = AtomicBool::new(false);

pub(crate) struct Watch {
    /// The device the stream was last opened on.
    opened: Option<Output>,
    changed: bool,
    latency_us: u64,
}

fn named(name: String) -> Output {
    Output { key: name.clone(), name }
}

/// The names a person can pick from.
pub(crate) fn names(_: Option<&str>) -> Vec<String> {
    let all = cpal::default_host().output_devices();
    all.map(|ds| ds.filter_map(|d| d.name().ok()).collect()).unwrap_or_default()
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
        _ => WASAPI_DEFAULT_PERIOD_US,
    }
}

/// Pre-warm default WASAPI device buffer latency off the UI and audio callback threads.
pub(crate) fn warm_device_latency() {
    if WARMED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new().name("tapedeck-latency-warm".into()).spawn(|| {
        let us = cpal::default_host()
            .default_output_device()
            .and_then(|d| crate::output_config(&d).ok())
            .map(|c| config_latency_us(&c))
            .unwrap_or(0);
        CACHED_LATENCY_US.store(us, Ordering::Release);
    });
}

impl Watch {
    pub fn start(_: Thread) -> Self {
        Self { opened: None, changed: false, latency_us: 0 }
    }

    /// The outputs now, after a new device was opened or when asked `anyway` (the stream failed): listing them asks
    /// every device for its formats, too much to do on every check.
    pub fn look(&mut self, anyway: bool) -> Option<Look> {
        let changed = std::mem::take(&mut self.changed);
        (changed || anyway).then(|| Look { ours: self.opened.clone(), here: names(None).into_iter().map(named).collect() })
    }

    pub fn default(&self, host: &cpal::Host) -> Option<Output> {
        host.default_output_device()?.name().ok().map(named)
    }

    pub fn opened(&self) -> Option<&Output> {
        self.opened.as_ref()
    }

    /// Output latency for the opened WASAPI device, in microseconds.
    pub fn device_latency_us(&self) -> u64 {
        if self.latency_us > 0 {
            return self.latency_us;
        }
        let cached = CACHED_LATENCY_US.load(Ordering::Acquire);
        if cached == UNCACHED_LATENCY { 0 } else { cached }
    }

    /// WASAPI ends the stream itself when the device changes its format.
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
        self.latency_us = config_latency_us(&config);
        CACHED_LATENCY_US.store(self.latency_us, Ordering::Release);
        self.changed = true;
        Some((device, config, FRONT))
    }
}
