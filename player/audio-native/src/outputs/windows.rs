//! Windows: WASAPI ends the stream with an error the moment its device goes, and that error wakes the output thread
//! (`open_stream`). Then the list of connected outputs says whether the device is gone or only changed its format.
use super::{Look, Output};
use crate::{CHANNELS, FRONT};
use cpal::traits::{DeviceTrait, HostTrait};
use std::thread::Thread;

pub(crate) struct Watch {
    /// The device the stream was last opened on.
    opened: Option<Output>,
    changed: bool,
}

fn named(name: String) -> Output {
    Output { key: name.clone(), name }
}

/// The names a person can pick from.
pub(crate) fn names(_: Option<&str>) -> Vec<String> {
    let all = cpal::default_host().output_devices();
    all.map(|ds| ds.filter_map(|d| d.name().ok()).collect()).unwrap_or_default()
}

impl Watch {
    pub fn start(_: Thread) -> Self {
        Self { opened: None, changed: false }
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
        self.changed = true;
        Some((device, config, FRONT))
    }
}
