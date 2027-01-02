//! macOS: CoreAudio's own list and its notifications for "a device came or went", "the default changed" and, where the
//! headphone jack and the speakers are one device, "the plug went in or out".
//!
//! Devices and their formats are asked for here and not through cpal, which tries each device as a microphone to learn
//! what it can play: macOS refuses that for anything without one (kAudioUnitErr_InvalidPropertyValue), so AirPods and
//! USB speakers were missing from the speaker menu and could not be opened by name. And the speaker is opened as that one device, also when following the system default: cpal's
//! default device is an audio unit that macOS moves to the speakers by itself the moment headphones go, before the
//! app hears of it.
use super::{Look, Output};
use crate::{CHANNELS, FRONT};
use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};
use coreaudio_sys::{
    AudioObjectAddPropertyListener, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress,
    AudioObjectSetPropertyData, AudioStreamBasicDescription, OSStatus, UInt32, kAudioDevicePropertyDataSource,
    kAudioDevicePropertyDeviceIsAlive, kAudioDevicePropertyDeviceNameCFString, kAudioDevicePropertyDeviceUID,
    kAudioDevicePropertyLatency, kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyPreferredChannelsForStereo,
    kAudioDevicePropertySafetyOffset, kAudioDevicePropertyStreamFormat, kAudioDevicePropertyStreams,
    kAudioDevicePropertyTransportType, kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices, kAudioHardwarePropertyRunLoop,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
};
use cpal::traits::{DeviceTrait, HostTrait};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::Thread;

const UNCACHED_LATENCY: u64 = u64::MAX;
static CACHED_LATENCY_US: AtomicU64 = AtomicU64::new(UNCACHED_LATENCY);
static WARMED: AtomicBool = AtomicBool::new(false);

/// What the notifications reach. Lives as long as the app: CoreAudio may still be calling when a listener is removed.
struct Bell {
    changed: AtomicBool,
    out: Thread,
}

pub(crate) struct Watch {
    bell: &'static Bell,
    /// The device the stream was last opened on.
    opened: Option<Output>,
    /// What it ran at then, and which of its channels were left and right.
    format: Option<(cpal::SupportedStreamConfig, [usize; CHANNELS])>,
}

fn address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: selector, mScope: scope, mElement: 0 }
}

/// How many bytes a property has, or None when the object is gone or has no such property.
fn size(object: AudioObjectID, a: &AudioObjectPropertyAddress) -> Option<u32> {
    let mut n = 0;
    // SAFETY: a size query; both pointers are valid for the call.
    (unsafe { AudioObjectGetPropertyDataSize(object, a, 0, std::ptr::null(), &mut n) } == 0).then_some(n)
}

fn get<T: Copy>(object: AudioObjectID, a: &AudioObjectPropertyAddress, mut v: T) -> Option<T> {
    let mut n = size_of::<T>() as u32;
    // SAFETY: `v` is `n` writable bytes; every caller passes the property's documented type.
    (unsafe { AudioObjectGetPropertyData(object, a, 0, std::ptr::null(), &mut n, (&raw mut v).cast()) } == 0).then_some(v)
}

/// Every device, in the order cpal lists them.
fn devices() -> Vec<AudioObjectID> {
    let a = address(kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal);
    let Some(mut n) = size(kAudioObjectSystemObject, &a) else { return Vec::new() };
    let mut ids = vec![0; n as usize / size_of::<AudioObjectID>()];
    // SAFETY: `ids` has room for `n` bytes.
    if unsafe { AudioObjectGetPropertyData(kAudioObjectSystemObject, &a, 0, std::ptr::null(), &mut n, ids.as_mut_ptr().cast()) } != 0 {
        return Vec::new();
    }
    ids.truncate(n as usize / size_of::<AudioObjectID>());
    ids
}

fn default_id() -> Option<AudioObjectID> {
    get(kAudioObjectSystemObject, &address(kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal), 0).filter(|&id| id != 0)
}

/// The device as an output, unless it is only a microphone or is already gone.
fn output(id: AudioObjectID) -> Option<Output> {
    let plays = size(id, &address(kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput)).is_some_and(|n| n > 0);
    let alive = get(id, &address(kAudioDevicePropertyDeviceIsAlive, kAudioObjectPropertyScopeGlobal), 0u32) == Some(1);
    if !plays || !alive {
        return None;
    }
    let s: CFStringRef = get(id, &address(kAudioDevicePropertyDeviceNameCFString, kAudioObjectPropertyScopeOutput), std::ptr::null())?;
    if s.is_null() {
        return None;
    }
    // SAFETY: CoreAudio gives the caller its own reference to the name.
    let name = unsafe { CFString::wrap_under_create_rule(s) }.to_string();
    Some(Output { key: id.to_string(), name })
}

/// Where a built-in device plays: on Macs without a T2 chip the headphone jack and the speakers are two sources of one
/// device, and a plug that goes in or out changes only this.
fn source() -> AudioObjectPropertyAddress {
    address(kAudioDevicePropertyDataSource, kAudioObjectPropertyScopeOutput)
}

fn on_jack(id: AudioObjectID) -> bool {
    get(id, &source(), 0u32) == Some(u32::from_be_bytes(*b"hdpn"))
}

/// `devices` are all that are connected, each with whether it plays on its headphone jack. Such a jack is an output of
/// its own, and the device's speakers are still there.
fn look_at(opened: Option<&Output>, devices: Vec<(Output, bool)>) -> Look {
    let jack = |o: &Output| Output { key: format!("{}|jack", o.key), name: o.name.clone() };
    let mut here: Vec<Output> = devices.iter().filter(|(_, on_jack)| *on_jack).map(|(o, _)| jack(o)).collect();
    here.extend(devices.into_iter().map(|(o, _)| o));
    let ours = opened.map(|o| here.iter().find(|h| h.key == jack(o).key).unwrap_or(o).clone());
    Look { ours, here }
}

/// The device's own id for the rest of macOS, when it is Bluetooth headphones: the ones Spatial Audio is for.
pub(crate) fn headphones_uid(o: &Output) -> Option<String> {
    let id: AudioObjectID = o.key.parse().ok()?;
    let transport = get(id, &address(kAudioDevicePropertyTransportType, kAudioObjectPropertyScopeGlobal), 0u32)?;
    if transport != kAudioDeviceTransportTypeBluetooth && transport != kAudioDeviceTransportTypeBluetoothLE {
        return None;
    }
    uid(id)
}

fn uid(id: AudioObjectID) -> Option<String> {
    let s: CFStringRef = get(id, &address(kAudioDevicePropertyDeviceUID, kAudioObjectPropertyScopeGlobal), std::ptr::null())?;
    // SAFETY: CoreAudio gives the caller its own reference to the id.
    (!s.is_null()).then(|| unsafe { CFString::wrap_under_create_rule(s) }.to_string())
}

/// This Mac's default output, whatever it is.
#[cfg(test)]
pub(crate) fn any_uid() -> Option<String> {
    uid(default_id()?)
}

/// What the device runs at now, as float samples (its audio unit converts those to what the hardware takes). Asking for
/// another rate fights the hardware: 44.1 kHz on 48 kHz speakers or AirPods stalled them (`StartIO` error 35).
/// With it the channels that are left and right.
fn format(id: AudioObjectID) -> Option<(cpal::SupportedStreamConfig, [usize; CHANNELS])> {
    let a = address(kAudioDevicePropertyStreamFormat, kAudioObjectPropertyScopeOutput);
    let f = get(id, &a, AudioStreamBasicDescription::default()).filter(|f| f.mSampleRate > 0.0 && f.mChannelsPerFrame > 0)?;
    let rate = cpal::SampleRate(f.mSampleRate as u32);
    let config = cpal::SupportedStreamConfig::new(f.mChannelsPerFrame as u16, rate, cpal::SupportedBufferSize::Unknown, cpal::SampleFormat::F32);
    let set = get(id, &address(kAudioDevicePropertyPreferredChannelsForStereo, kAudioObjectPropertyScopeOutput), [0; CHANNELS]);
    Some((config, pair(set, f.mChannelsPerFrame)))
}

/// The two channels an interface with many plays stereo on (Audio MIDI Setup, "Configure Speakers"). macOS counts them from 1.
/// The first two when it does not say, or names one that is not there. A device with only two is left as it is: whether macOS
/// swaps those by itself was not tried.
fn pair(set: Option<[u32; CHANNELS]>, channels: u32) -> [usize; CHANNELS] {
    let there = |c: u32| (1..=channels).contains(&c);
    match set {
        Some([l, r]) if channels > 2 && l != r && there(l) && there(r) => [l as usize - 1, r as usize - 1],
        _ => FRONT,
    }
}

unsafe extern "C" fn changed(_: AudioObjectID, _: UInt32, _: *const AudioObjectPropertyAddress, bell: *mut c_void) -> OSStatus {
    // SAFETY: the pointer given at registration, a `Bell` that is never freed.
    let bell = unsafe { &*bell.cast::<Bell>() };
    bell.changed.store(true, Ordering::Release);
    bell.out.unpark();
    0
}

/// The names a person can pick from.
pub(crate) fn names(_: Option<&str>) -> Vec<String> {
    devices().into_iter().filter_map(output).map(|o| o.name).collect()
}

fn latency_us_from_parts(latency_frames: u32, safety_frames: u32, rate: f64) -> u64 {
    if rate > 0.0 && rate.is_finite() {
        (((f64::from(latency_frames) + f64::from(safety_frames)) * 1_000_000.0) / rate).round() as u64
    } else {
        0
    }
}

/// CoreAudio hardware latency + safety offset for `id`, in microseconds (queried off the callback thread).
fn device_latency_us_for(id: AudioObjectID) -> u64 {
    let latency = get(id, &address(kAudioDevicePropertyLatency, kAudioObjectPropertyScopeOutput), 0u32).unwrap_or(0);
    let safety = get(id, &address(kAudioDevicePropertySafetyOffset, kAudioObjectPropertyScopeOutput), 0u32).unwrap_or(0);
    let rate = get(id, &address(kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeOutput), 0f64)
        .filter(|&r| r > 0.0)
        .or_else(|| get(id, &address(kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal), 0f64).filter(|&r| r > 0.0))
        .unwrap_or(0.0);
    latency_us_from_parts(latency, safety, rate)
}

/// Pre-warm default device hardware latency off the UI and audio callback threads.
pub(crate) fn warm_device_latency() {
    if WARMED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new().name("tapedeck-latency-warm".into()).spawn(|| {
        let us = default_id().map(device_latency_us_for).unwrap_or(0);
        CACHED_LATENCY_US.store(us, Ordering::Release);
    });
}

impl Watch {
    /// Start listening; each change wakes `out`.
    pub fn start(out: Thread) -> Self {
        let bell: &'static Bell = Box::leak(Box::new(Bell { changed: AtomicBool::new(true), out }));
        // SAFETY: documented property calls on the system object; `bell` lives forever.
        unsafe {
            // Notifications on CoreAudio's own thread, so they come whatever the main thread is doing.
            let none: *const c_void = std::ptr::null();
            let a = address(kAudioHardwarePropertyRunLoop, kAudioObjectPropertyScopeGlobal);
            AudioObjectSetPropertyData(kAudioObjectSystemObject, &a, 0, std::ptr::null(), size_of_val(&none) as u32, (&raw const none).cast());
            let system = [kAudioHardwarePropertyDevices, kAudioHardwarePropertyDefaultOutputDevice];
            let system = system.map(|s| (kAudioObjectSystemObject, address(s, kAudioObjectPropertyScopeGlobal)));
            // A jack that is no device of its own belongs to a built-in one, which is here from the start.
            let jacks = devices().into_iter().map(|id| (id, source())).filter(|(id, a)| size(*id, a).is_some());
            for (object, a) in system.into_iter().chain(jacks) {
                let st = AudioObjectAddPropertyListener(object, &a, Some(changed), std::ptr::from_ref(bell).cast_mut().cast());
                if st != 0 {
                    eprintln!("no notification when speakers change ({st}): checking every 0.7 s only");
                }
            }
        }
        Self { bell, opened: None, format: None }
    }

    /// The outputs now, when something may have changed since the last look (or `anyway`).
    pub fn look(&mut self, anyway: bool) -> Option<Look> {
        let changed = self.bell.changed.swap(false, Ordering::AcqRel);
        (changed || anyway).then(|| {
            let all = devices().into_iter().filter_map(|id| Some((output(id)?, on_jack(id))));
            look_at(self.opened.as_ref(), all.collect())
        })
    }

    /// The system's default output.
    pub fn default(&self, _: &cpal::Host) -> Option<Output> {
        output(default_id()?)
    }

    /// The device the stream was last opened on.
    pub fn opened(&self) -> Option<&Output> {
        self.opened.as_ref()
    }

    /// Output hardware latency + safety offset for the opened device, in microseconds.
    pub fn device_latency_us(&self) -> u64 {
        let id = self.opened.as_ref().and_then(|o| o.key.parse::<AudioObjectID>().ok()).or_else(default_id);
        let Some(id) = id else {
            let cached = CACHED_LATENCY_US.load(Ordering::Acquire);
            return if cached == UNCACHED_LATENCY { 0 } else { cached };
        };
        let us = device_latency_us_for(id);
        CACHED_LATENCY_US.store(us, Ordering::Release);
        us
    }

    /// The device takes more than the stream was made for: headphones run in telephone quality while a call uses their
    /// microphone, and in full again after it, as the same device. (Less needs nothing: macOS converts for it.) Or it plays
    /// stereo on two other channels now.
    pub fn outgrown(&self) -> bool {
        let now = self.opened.as_ref().and_then(|o| format(o.key.parse().ok()?));
        let Some(((then, was), (now, pair))) = self.format.as_ref().zip(now) else { return false };
        now.sample_rate() > then.sample_rate() || now.channels() > then.channels() || pair != *was
    }

    /// The device to open for `name`; the default itself when `follow` (two outputs can have the same name).
    pub fn device(&mut self, host: &cpal::Host, name: &str, follow: bool) -> Option<(cpal::Device, cpal::SupportedStreamConfig, [usize; CHANNELS])> {
        let ids = devices();
        let (at, found) = ids
            .iter()
            .enumerate()
            .filter(|(_, id)| !follow || default_id() == Some(**id))
            .find_map(|(i, id)| Some((i, output(*id).filter(|o| o.name == name)?)))?;
        // The same list again through cpal; the name check catches a device that came or went in between.
        let device = host.devices().ok()?.nth(at).filter(|d| d.name().is_ok_and(|n| n == name))?;
        let (config, pair) = format(ids[at])?;
        self.opened = Some(found);
        self.format = Some((config.clone(), pair));
        self.bell.changed.store(true, Ordering::Release);
        Some((device, config, pair))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Wired headphones pulled out of a Mac without a T2 chip: the same device, now playing on its speakers.
    #[test]
    fn a_jack_is_an_output_of_its_own() {
        let out = |key: &str, name: &str| Output { key: key.into(), name: name.into() };
        let (mac, airpods) = (out("42", "Built-in Output"), out("57", "AirPods"));
        let look = |on_jack: bool| look_at(Some(&mac), vec![(mac.clone(), on_jack), (airpods.clone(), false)]);
        let (mut t, now) = (super::super::Tracker::default(), Instant::now());
        assert_eq!(t.step(look(true), now), None);
        assert_eq!(t.step(look(false), now).map(|o| o.name).as_deref(), Some("Built-in Output"));
        // The plug going in keeps playing, and so does another output chosen while it is in.
        assert_eq!(t.step(look(true), now), None);
        assert_eq!(t.step(look_at(Some(&airpods), vec![(mac.clone(), true), (airpods.clone(), false)]), now), None);
    }

    /// Studio speakers on outputs 3 and 4 of an interface with 8. An answer that can't be used leaves the first two.
    #[test]
    fn stereo_goes_where_the_mac_is_set_to_play_it() {
        assert_eq!(pair(Some([3, 4]), 8), [2, 3]);
        for (unusable, channels) in [(None, 8), (Some([0, 0]), 8), (Some([3, 3]), 8), (Some([3, 4]), 2)] {
            assert_eq!(pair(unusable, channels), FRONT, "{unusable:?}");
        }
    }

    #[test]
    fn latency_conversion_and_warm_are_sane() {
        assert_eq!(latency_us_from_parts(480, 480, 48_000.0), 20_000);
        assert_eq!(latency_us_from_parts(0, 0, 48_000.0), 0);
        assert_eq!(latency_us_from_parts(480, 480, 0.0), 0);
        warm_device_latency();
        if let Some(id) = default_id() {
            let us = device_latency_us_for(id);
            assert!(us < 2_000_000, "unexpected hardware latency {us} us");
        }
    }
}
