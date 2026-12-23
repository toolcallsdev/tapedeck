//! Spatial Audio on macOS. Sound written straight to a device (cpal) reaches AirPods as plain stereo; macOS only places
//! sound around the listener when it plays it itself. So for Bluetooth headphones, with the switch on, the same finished
//! samples go to an `AVSampleBufferAudioRenderer`, with stereo allowed (Apple allows only multichannel by default).
//! Whether it is on, fixed or follows the head is then the listener's choice in Control Center.
use crate::{CHANNELS, CallbackState, Shared};
use coreaudio_sys::{
    AudioChannelLayout, AudioStreamBasicDescription, kAudioChannelLayoutTag_Stereo, kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM,
};
use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use ringbuf::HeapCons;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Handed over this long before it is heard: enough for Bluetooth, and short enough that Pause still feels immediate.
const LEAD: f64 = 0.15;
const PIECE: usize = 480;
const STUCK: Duration = Duration::from_secs(2);
/// AVAudioSpatializationFormatMonoStereoAndMultichannel
const EVERYTHING: usize = 7;
/// AVQueuedSampleBufferRenderingStatusFailed
const FAILED: isize = 2;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}
// SAFETY: CoreMedia's own struct, in its order.
unsafe impl Encode for CMTime {
    const ENCODING: Encoding = Encoding::Struct("?", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
}
#[repr(C)]
struct SampleBuffer(c_void);
// SAFETY: an opaque CoreMedia object, only ever used behind a pointer.
unsafe impl RefEncode for SampleBuffer {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("opaqueCMSampleBuffer", &[]));
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(o: *const c_void);
}
#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMAudioFormatDescriptionCreate(
        allocator: *const c_void, asbd: *const AudioStreamBasicDescription, layout_size: usize, layout: *const AudioChannelLayout, cookie_size: usize,
        cookie: *const c_void, extensions: *const c_void, out: *mut *const c_void,
    ) -> i32;
    fn CMBlockBufferCreateWithMemoryBlock(
        allocator: *const c_void, memory: *mut c_void, length: usize, block_allocator: *const c_void, source: *const c_void, offset: usize, data_length: usize,
        flags: u32, out: *mut *mut c_void,
    ) -> i32;
    fn CMBlockBufferReplaceDataBytes(from: *const c_void, block: *mut c_void, offset: usize, length: usize) -> i32;
    fn CMAudioSampleBufferCreateReadyWithPacketDescriptions(
        allocator: *const c_void, data: *mut c_void, format: *const c_void, samples: isize, at: CMTime, packets: *const c_void, out: *mut *mut SampleBuffer,
    ) -> i32;
}

/// Something CoreMedia gave us to keep; released when done with.
struct Owned(*const c_void);
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: made by a CoreMedia "Create" call that gave us this reference.
        unsafe { CFRelease(self.0) }
    }
}

struct Orders {
    playing: AtomicBool,
    stop: AtomicBool,
}

/// An open output. Its renderer lives on the thread that feeds it.
pub(crate) struct Spatial {
    orders: Arc<Orders>,
    feeder: Option<JoinHandle<()>>,
}

impl Spatial {
    /// Open the device with this CoreAudio UID, not started yet. `lost` is called when macOS gives up on it.
    pub fn open(uid: String, rate: u32, cons: Arc<Mutex<HeapCons<f32>>>, shared: Arc<Shared>, lost: impl Fn() + Send + 'static) -> Result<Self, String> {
        let orders = Arc::new(Orders { playing: AtomicBool::new(false), stop: AtomicBool::new(false) });
        let (told, opened) = mpsc::channel();
        let o = orders.clone();
        let feeder = std::thread::Builder::new()
            .name("tapedeck-spatial".into())
            .spawn(move || match Renderer::new(&uid, rate) {
                Ok(r) => {
                    let _ = told.send(Ok(()));
                    r.feed(&o, &cons, &shared, lost);
                }
                Err(e) => {
                    let _ = told.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        let this = Self { orders, feeder: Some(feeder) };
        opened.recv().map_err(|_| "Spatial Audio did not start".to_owned())??;
        Ok(this)
    }

    pub fn set_playing(&self, on: bool) {
        self.orders.playing.store(on, Ordering::Release);
        if let Some(f) = &self.feeder {
            f.thread().unpark();
        }
    }
}

impl Drop for Spatial {
    /// Waits for the feeder: the next output needs the ring to itself.
    fn drop(&mut self) {
        self.orders.stop.store(true, Ordering::Release);
        if let Some(f) = self.feeder.take() {
            f.thread().unpark();
            let _ = f.join();
        }
    }
}

struct Renderer {
    sound: Retained<AnyObject>,
    clock: Retained<AnyObject>,
    format: Owned,
    rate: u32,
}

impl Renderer {
    fn new(uid: &str, rate: u32) -> Result<Self, String> {
        let bytes = (CHANNELS * size_of::<f32>()) as u32;
        let asbd = AudioStreamBasicDescription {
            mSampleRate: f64::from(rate),
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: bytes,
            mFramesPerPacket: 1,
            mBytesPerFrame: bytes,
            mChannelsPerFrame: CHANNELS as u32,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let layout = AudioChannelLayout { mChannelLayoutTag: kAudioChannelLayoutTag_Stereo, ..Default::default() };
        let mut format = null();
        // SAFETY: both structs live through the call; the created description is ours to release.
        let st = unsafe { CMAudioFormatDescriptionCreate(null(), &asbd, size_of_val(&layout), &layout, 0, null(), null(), &mut format) };
        if st != 0 {
            return Err(format!("Spatial Audio can't take this sound ({st})"));
        }
        let format = Owned(format);
        // SAFETY: AVFoundation classes and selectors as documented by Apple (macOS 12 for the spatialization formats; the
        // app needs 13). `uid` is copied by the renderer.
        autoreleasepool(|_| unsafe {
            let sound: Retained<AnyObject> = msg_send![class!(AVSampleBufferAudioRenderer), new];
            let clock: Retained<AnyObject> = msg_send![class!(AVSampleBufferRenderSynchronizer), new];
            let text = std::ffi::CString::new(uid).map_err(|e| e.to_string())?;
            let device: Retained<AnyObject> = msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()];
            let _: () = msg_send![&sound, setAllowedAudioSpatializationFormats: EVERYTHING];
            let _: () = msg_send![&sound, setAudioOutputDeviceUniqueID: &*device];
            // We hand over little at a time, always in time: waiting for "enough" would only delay the start.
            let _: () = msg_send![&clock, setDelaysRateChangeUntilHasSufficientMediaData: false];
            let _: () = msg_send![&clock, addRenderer: &*sound];
            Ok(Self { sound, clock, format, rate })
        })
    }

    fn now(&self) -> f64 {
        // SAFETY: returns a CMTime by value.
        let t: CMTime = unsafe { msg_send![&self.clock, currentTime] };
        if t.timescale > 0 { t.value as f64 / f64::from(t.timescale) } else { 0.0 }
    }

    fn feed(&self, orders: &Orders, cons: &Mutex<HeapCons<f32>>, shared: &Shared, lost: impl Fn()) {
        let mut state = CallbackState::new();
        let mut piece = [0f32; PIECE * CHANNELS];
        let (mut at, mut running, mut ok) = (0i64, false, true);
        // The clock's last step forward: a player that stands still while it should play has given up, whatever it says.
        let mut moved = (0.0, Instant::now());
        let rate = f64::from(self.rate);
        while ok && !orders.stop.load(Ordering::Acquire) {
            let play = orders.playing.load(Ordering::Acquire);
            // A pool for each round: this thread has no run loop to empty one.
            ok = autoreleasepool(|_| {
                if play != running {
                    running = play;
                    moved.1 = Instant::now();
                    // SAFETY: a documented setter.
                    let _: () = unsafe { msg_send![&self.clock, setRate: if play { 1f32 } else { 0.0 }] };
                }
                if !play {
                    return true;
                }
                // SAFETY: a documented getter.
                let status: isize = unsafe { msg_send![&self.sound, status] };
                let now = self.now();
                if now > moved.0 {
                    moved = (now, Instant::now());
                }
                if status == FAILED || moved.1.elapsed() > STUCK {
                    return false;
                }
                at = at.max((now * rate) as i64); // fell behind (the Mac slept): go on from here, never catch up
                while at as f64 / rate < now + LEAD {
                    match cons.lock() {
                        Ok(mut cons) => state.render(&mut piece, CHANNELS, &mut cons, shared),
                        Err(_) => piece.fill(0.0),
                    }
                    if !self.hand_over(&piece, at) {
                        return false;
                    }
                    at += PIECE as i64;
                }
                shared.ahead.store((at - (now * rate) as i64).max(0) as u64, Ordering::Relaxed);
                true
            });
            match play {
                true => std::thread::park_timeout(Duration::from_millis(10)),
                false => std::thread::park(),
            }
        }
        // SAFETY: documented calls; nothing is handed over after this.
        autoreleasepool(|_| unsafe {
            let _: () = msg_send![&self.clock, setRate: 0f32];
            let _: () = msg_send![&self.sound, flush];
        });
        shared.ahead.store(0, Ordering::Relaxed);
        if !ok {
            eprintln!("Spatial Audio stopped");
            lost();
        }
    }

    fn hand_over(&self, piece: &[f32], at: i64) -> bool {
        let bytes = size_of_val(piece);
        // SAFETY: the block is made with `bytes` of its own memory and filled from `piece`; each "Create" reference is
        // released by `Owned`, and the renderer keeps what it needs.
        unsafe {
            let mut block = null_mut();
            if CMBlockBufferCreateWithMemoryBlock(null(), null_mut(), bytes, null(), null(), 0, bytes, 0, &mut block) != 0 {
                return false;
            }
            let _block = Owned(block);
            if CMBlockBufferReplaceDataBytes(piece.as_ptr().cast(), block, 0, bytes) != 0 {
                return false;
            }
            let (mut sample, time) = (null_mut(), CMTime { value: at, timescale: self.rate as i32, flags: 1, epoch: 0 });
            if CMAudioSampleBufferCreateReadyWithPacketDescriptions(null(), block, self.format.0, PIECE as isize, time, null(), &mut sample) != 0 {
                return false;
            }
            let _sample = Owned(sample.cast());
            let _: () = msg_send![&self.sound, enqueueSampleBuffer: sample];
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HeapRb;
    use ringbuf::traits::{Observer, Producer, Split};

    /// Silent (volume 0), on this Mac's own output through macOS's player. A Mac without one has nothing to test.
    #[test]
    fn it_plays_in_time_holds_still_on_pause_and_lets_go_of_the_ring() {
        let Some(uid) = crate::outputs::any_uid() else { return };
        let rate = 48_000u32;
        let (mut ring, cons) = HeapRb::<f32>::new(rate as usize * CHANNELS * 8).split();
        ring.push_slice(&vec![0.1; rate as usize * CHANNELS * 7]);
        let (cons, shared) = (Arc::new(Mutex::new(cons)), Arc::new(Shared::new(rate)));
        crate::store_f32(&shared.volume, 0.0);
        shared.playing.store(true, Ordering::Relaxed);
        shared.buffering.store(false, Ordering::Relaxed);
        let out = Spatial::open(uid, rate, cons.clone(), shared.clone(), || {}).unwrap();
        assert_eq!(shared.position(), 0.0, "nothing plays before it is told to");
        out.set_playing(true);
        let (t0, wait) = (Instant::now(), |s: f64| std::thread::sleep(Duration::from_secs_f64(s)));
        while shared.position() == 0.0 {
            assert!(t0.elapsed() < Duration::from_secs(5), "macOS never played it");
            wait(0.005);
        }
        let (t1, p1) = (Instant::now(), shared.position());
        wait(4.0);
        let off = (shared.position() - p1) - t1.elapsed().as_secs_f64();
        // Over four seconds a wrong rate (44.1 for 48 kHz) is 0.33 s off; a busy Mac reads the clock up to 0.1 s late.
        assert!(off.abs() < 0.2, "four seconds of music take four seconds: {off:+.3} s off");
        out.set_playing(false);
        wait(0.1);
        let held = shared.position();
        wait(0.3);
        assert_eq!(shared.position(), held, "it holds still while the output rests");
        out.set_playing(true);
        wait(0.4);
        assert!(shared.position() > held + 0.2, "and goes on from there");
        drop(out);
        let left = cons.try_lock().expect("the ring is free for the next output").occupied_len();
        wait(0.1);
        assert_eq!(cons.lock().unwrap().occupied_len(), left, "a closed output takes nothing more");
    }
}
