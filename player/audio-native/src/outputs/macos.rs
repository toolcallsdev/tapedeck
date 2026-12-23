//! macOS: CoreAudio's own list and its notifications for "a device came or went" and "the default changed".
//!
//! Devices and their formats are asked for here and not through cpal, which tries each device as a microphone to learn
//! what it can play: macOS refuses that for anything without one (kAudioUnitErr_InvalidPropertyValue), so AirPods and
//! USB speakers were missing from the speaker menu and could not be opened by name. And the speaker is opened as that one device, also when following the system default: cpal's
//! default device is an audio unit that macOS moves to the speakers by itself the moment headphones go, before the
//! app hears of it.
use super::{Look, Output};
use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};
use coreaudio_sys::{
    AudioObjectAddPropertyListener, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress,
    AudioObjectSetPropertyData, AudioStreamBasicDescription, OSStatus, UInt32, kAudioDevicePropertyDeviceIsAlive, kAudioDevicePropertyDeviceNameCFString, kAudioDevicePropertyDeviceUID,
    kAudioDevicePropertyTransportType, kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE,
    kAudioDevicePropertyStreamFormat, kAudioDevicePropertyStreams, kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices, kAudioHardwarePropertyRunLoop,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
};
use cpal::traits::{DeviceTrait, HostTrait};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::Thread;

/// What the notifications reach. Lives as long as the app: CoreAudio may still be calling when a listener is removed.
struct Bell {
    changed: AtomicBool,
    out: Thread,
}

pub(crate) struct Watch {
    bell: &'static Bell,
    /// The device the stream was last opened on.
    opened: Option<Output>,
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
fn format(id: AudioObjectID) -> Option<cpal::SupportedStreamConfig> {
    let a = address(kAudioDevicePropertyStreamFormat, kAudioObjectPropertyScopeOutput);
    let f = get(id, &a, AudioStreamBasicDescription::default()).filter(|f| f.mSampleRate > 0.0 && f.mChannelsPerFrame > 0)?;
    let rate = cpal::SampleRate(f.mSampleRate as u32);
    Some(cpal::SupportedStreamConfig::new(f.mChannelsPerFrame as u16, rate, cpal::SupportedBufferSize::Unknown, cpal::SampleFormat::F32))
}

unsafe extern "C" fn changed(_: AudioObjectID, _: UInt32, _: *const AudioObjectPropertyAddress, bell: *mut c_void) -> OSStatus {
    // SAFETY: the pointer given at registration, a `Bell` that is never freed.
    let bell = unsafe { &*bell.cast::<Bell>() };
    bell.changed.store(true, Ordering::Release);
    bell.out.unpark();
    0
}

/// The names a person can pick from.
pub(crate) fn names() -> Vec<String> {
    devices().into_iter().filter_map(output).map(|o| o.name).collect()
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
            for s in [kAudioHardwarePropertyDevices, kAudioHardwarePropertyDefaultOutputDevice] {
                let a = address(s, kAudioObjectPropertyScopeGlobal);
                let st = AudioObjectAddPropertyListener(kAudioObjectSystemObject, &a, Some(changed), std::ptr::from_ref(bell).cast_mut().cast());
                if st != 0 {
                    eprintln!("no notification when speakers change ({st}): checking every 0.7 s only");
                }
            }
        }
        Self { bell, opened: None }
    }

    /// The outputs now, when something may have changed since the last look (or `anyway`).
    pub fn look(&mut self, anyway: bool) -> Option<Look> {
        let changed = self.bell.changed.swap(false, Ordering::AcqRel);
        (changed || anyway).then(|| Look { ours: self.opened.clone(), here: devices().into_iter().filter_map(output).collect() })
    }

    /// The system's default output.
    pub fn default(&self, _: &cpal::Host) -> Option<Output> {
        output(default_id()?)
    }

    /// The device the stream was last opened on.
    pub fn opened(&self) -> Option<&Output> {
        self.opened.as_ref()
    }

    /// The device to open for `name`; the default itself when `follow` (two outputs can have the same name).
    pub fn device(&mut self, host: &cpal::Host, name: &str, follow: bool) -> Option<(cpal::Device, cpal::SupportedStreamConfig)> {
        let ids = devices();
        let (at, found) = ids
            .iter()
            .enumerate()
            .filter(|(_, id)| !follow || default_id() == Some(**id))
            .find_map(|(i, id)| Some((i, output(*id).filter(|o| o.name == name)?)))?;
        // The same list again through cpal; the name check catches a device that came or went in between.
        let device = host.devices().ok()?.nth(at).filter(|d| d.name().is_ok_and(|n| n == name))?;
        let config = format(ids[at])?;
        self.opened = Some(found);
        self.bell.changed.store(true, Ordering::Release);
        Some((device, config))
    }
}
