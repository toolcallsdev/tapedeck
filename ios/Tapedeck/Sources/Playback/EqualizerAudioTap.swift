import AVFoundation
import CoreAudio
import MediaToolbox
import os
import TapeDeckKit

/// Thread-safe, zero-allocation parameter mailbox between the main thread and CoreMedia's real-time audio render thread.
/// Uses inline value storage (zero ARC retains/releases) and `withLockIfAvailable` (wait-free on the audio thread).
final class EqualizerTapState: @unchecked Sendable {
    static let shared = EqualizerTapState()

    struct Bands18 {
        var b0: Float = 0, b1: Float = 0, b2: Float = 0, b3: Float = 0, b4: Float = 0, b5: Float = 0
        var b6: Float = 0, b7: Float = 0, b8: Float = 0, b9: Float = 0, b10: Float = 0, b11: Float = 0
        var b12: Float = 0, b13: Float = 0, b14: Float = 0, b15: Float = 0, b16: Float = 0, b17: Float = 0

        init() {}

        init(from array: [Float]) {
            func at(_ i: Int) -> Float {
                guard i < array.count, array[i].isFinite else { return 0 }
                return min(max(array[i], EqualizerPreset.minGainDb), EqualizerPreset.maxGainDb)
            }
            b0 = at(0); b1 = at(1); b2 = at(2); b3 = at(3); b4 = at(4); b5 = at(5)
            b6 = at(6); b7 = at(7); b8 = at(8); b9 = at(9); b10 = at(10); b11 = at(11)
            b12 = at(12); b13 = at(13); b14 = at(14); b15 = at(15); b16 = at(16); b17 = at(17)
        }
    }

    struct Snapshot {
        var enabled: Bool = false
        var preampDb: Float = 0
        var bands = Bands18()
        var generation: UInt64 = 0
    }

    private let storage = OSAllocatedUnfairLock(initialState: Snapshot())

    func update(enabled: Bool, bands: [Float], preampDb: Float = 0) {
        let packed = Bands18(from: bands)
        let safePreamp = EqualizerPreset.sanitizePreamp(preampDb)
        storage.withLock { s in
            s.enabled = enabled
            s.bands = packed
            s.preampDb = safePreamp
            s.generation &+= 1
        }
    }

    /// Blocking read for setup (`prepare`); never call inside `process`.
    func readSnapshot() -> Snapshot {
        storage.withLock { $0 }
    }

    /// Wait-free try-read for CoreMedia's real-time `process` callback. Returns `nil` instead of blocking if contended.
    @inline(__always)
    func tryReadSnapshot() -> Snapshot? {
        storage.withLockIfAvailable { $0 }
    }
}

/// Wraps `TapeDeckKit.EqualizerProcessor` in an `MTAudioProcessingTap` attached to `AVPlayerItem.audioMix`.
/// When EQ is off, callers set `item.audioMix = nil` so iOS bypasses the tap completely at zero CPU cost.
enum EqualizerAudioTap {
    private final class TapContext {
        let state: EqualizerTapState
        let processor = EqualizerProcessor()
        var lastGeneration: UInt64 = 0
        var enabled = false
        var isFloat = true
        var isInterleaved = false
        var bitsPerChannel: UInt32 = 32
        var channelCount: Int = 2
        var scratchLeft: UnsafeMutablePointer<Float>?
        var scratchRight: UnsafeMutablePointer<Float>?
        var scratchCapacity: Int = 0
        let bandsScratch: UnsafeMutablePointer<Float>

        init(state: EqualizerTapState) {
            self.state = state
            self.bandsScratch = .allocate(capacity: EqualizerPreset.bandCount)
            self.bandsScratch.initialize(repeating: 0, count: EqualizerPreset.bandCount)
        }

        deinit {
            releaseScratch()
            bandsScratch.deinitialize(count: EqualizerPreset.bandCount)
            bandsScratch.deallocate()
        }

        func allocateScratch(capacity: Int) {
            let cap = max(capacity, 0)
            guard cap > scratchCapacity else { return }
            releaseScratch()
            guard cap > 0 else { return }
            scratchLeft = .allocate(capacity: cap)
            scratchRight = .allocate(capacity: cap)
            scratchCapacity = cap
        }

        func releaseScratch() {
            scratchLeft?.deallocate()
            scratchRight?.deallocate()
            scratchLeft = nil
            scratchRight = nil
            scratchCapacity = 0
        }

        @inline(__always)
        func applySnapshot(_ snap: EqualizerTapState.Snapshot) {
            lastGeneration = snap.generation
            enabled = snap.enabled
            let b = snap.bands
            bandsScratch[0] = b.b0; bandsScratch[1] = b.b1; bandsScratch[2] = b.b2
            bandsScratch[3] = b.b3; bandsScratch[4] = b.b4; bandsScratch[5] = b.b5
            bandsScratch[6] = b.b6; bandsScratch[7] = b.b7; bandsScratch[8] = b.b8
            bandsScratch[9] = b.b9; bandsScratch[10] = b.b10; bandsScratch[11] = b.b11
            bandsScratch[12] = b.b12; bandsScratch[13] = b.b13; bandsScratch[14] = b.b14
            bandsScratch[15] = b.b15; bandsScratch[16] = b.b16; bandsScratch[17] = b.b17
            processor.setBands(UnsafeBufferPointer(start: bandsScratch, count: EqualizerPreset.bandCount), preampDb: snap.preampDb)
        }
    }

    /// Creates a new `MTAudioProcessingTap` bound to `state`.
    static func createTap(state: EqualizerTapState = .shared) -> MTAudioProcessingTap? {
        let context = TapContext(state: state)
        let retained = Unmanaged.passRetained(context).toOpaque()
        var callbacks = MTAudioProcessingTapCallbacks(
            version: kMTAudioProcessingTapCallbacksVersion_0,
            clientInfo: retained,
            init: tapInit,
            finalize: tapFinalize,
            prepare: tapPrepare,
            unprepare: tapUnprepare,
            process: tapProcess
        )
        var tap: MTAudioProcessingTap?
        let status = MTAudioProcessingTapCreate(
            kCFAllocatorDefault,
            &callbacks,
            kMTAudioProcessingTapCreationFlag_PreEffects,
            &tap
        )
        guard status == noErr, let created = tap else {
            Unmanaged<TapContext>.fromOpaque(retained).release()
            return nil
        }
        return created
    }

    /// Builds an `AVAudioMix` applying the equalizer tap to `track`.
    static func makeAudioMix(for track: AVAssetTrack, state: EqualizerTapState = .shared) -> AVAudioMix? {
        guard let tap = createTap(state: state) else { return nil }
        let params = AVMutableAudioMixInputParameters(track: track)
        params.audioTapProcessor = tap
        let mix = AVMutableAudioMix()
        mix.inputParameters = [params]
        return mix
    }

    /// Immediately detaches any equalizer audio mix so CoreAudio incurs zero tap overhead.
    @MainActor
    static func detach(from item: AVPlayerItem) {
        if item.audioMix != nil {
            item.audioMix = nil
        }
    }

    /// Attaches the equalizer tap to `item` synchronously if its audio track is already loaded,
    /// otherwise loads tracks asynchronously and attaches once ready (only if `shouldKeep()` still returns true).
    @MainActor
    @discardableResult
    static func attach(
        to item: AVPlayerItem,
        state: EqualizerTapState = .shared,
        shouldKeep: @escaping @MainActor () -> Bool = { true }
    ) -> Task<Void, Never>? {
        guard shouldKeep() else {
            detach(from: item)
            return nil
        }
        if item.audioMix != nil { return nil }
        if let existingTrack = item.tracks.first(where: { $0.assetTrack?.mediaType == .audio })?.assetTrack,
           let mix = makeAudioMix(for: existingTrack, state: state) {
            item.audioMix = mix
            return nil
        }
        let asset = item.asset
        return Task { @MainActor [weak item] in
            guard let tracks = try? await asset.loadTracks(withMediaType: .audio),
                  let track = tracks.first,
                  !Task.isCancelled,
                  let item,
                  shouldKeep(),
                  item.audioMix == nil else { return }
            if let mix = makeAudioMix(for: track, state: state) {
                item.audioMix = mix
            }
        }
    }

    // MARK: CoreMedia C Callbacks

    private static let tapInit: MTAudioProcessingTapInitCallback = { _, clientInfo, tapStorageOut in
        tapStorageOut.pointee = clientInfo
    }

    private static let tapFinalize: MTAudioProcessingTapFinalizeCallback = { tap in
        let storage = MTAudioProcessingTapGetStorage(tap)
        Unmanaged<TapContext>.fromOpaque(storage).release()
    }

    private static let tapPrepare: MTAudioProcessingTapPrepareCallback = { tap, maxFrames, processingFormat in
        let context = Unmanaged<TapContext>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue()
        let asbd = processingFormat.pointee
        context.isFloat = (asbd.mFormatFlags & kAudioFormatFlagIsFloat) != 0
        context.isInterleaved = (asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved) == 0
        context.bitsPerChannel = asbd.mBitsPerChannel
        context.channelCount = Int(asbd.mChannelsPerFrame)
        context.processor.configure(sampleRate: asbd.mSampleRate > 0 ? asbd.mSampleRate : 44_100)
        if context.isInterleaved || !context.isFloat {
            context.allocateScratch(capacity: Int(max(maxFrames, 1)))
        }
        let snap = context.state.readSnapshot()
        context.applySnapshot(snap)
        context.processor.snapParameters()
    }

    private static let tapUnprepare: MTAudioProcessingTapUnprepareCallback = { tap in
        let context = Unmanaged<TapContext>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue()
        context.processor.reset()
        context.releaseScratch()
    }

    private static let tapProcess: MTAudioProcessingTapProcessCallback = {
        tap, numberFrames, _, bufferListInOut, numberFramesOut, flagsOut in

        var sourceFrames: CMItemCount = 0
        let status = MTAudioProcessingTapGetSourceAudio(
            tap,
            numberFrames,
            bufferListInOut,
            flagsOut,
            nil,
            &sourceFrames
        )
        numberFramesOut.pointee = sourceFrames
        guard status == noErr, sourceFrames > 0 else { return }

        let context = Unmanaged<TapContext>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue()
        if let snap = context.state.tryReadSnapshot(), snap.generation != context.lastGeneration {
            context.applySnapshot(snap)
        }
        guard context.enabled, !context.processor.isBypassed else { return }

        let count = Int(sourceFrames)
        let abl = UnsafeMutableAudioBufferListPointer(bufferListInOut)

        // Fast path: non-interleaved 32-bit float (CoreAudio standard on iOS AVPlayer). In-place, zero copies, zero allocs.
        if context.isFloat && !context.isInterleaved && context.bitsPerChannel == 32 {
            guard abl.count >= 1, abl.count <= 2 else { return }
            guard let leftRaw = abl[0].mData else { return }
            let leftPtr = leftRaw.assumingMemoryBound(to: Float.self)
            let rightPtr: UnsafeMutablePointer<Float>? = (abl.count == 2)
                ? abl[1].mData?.assumingMemoryBound(to: Float.self)
                : nil
            context.processor.process(left: leftPtr, right: rightPtr, count: count)
            return
        }

        // Interleaved 32-bit float fallback using pre-allocated scratch buffers (zero allocs).
        if context.isFloat && context.isInterleaved && context.bitsPerChannel == 32,
           abl.count == 1,
           (context.channelCount == 1 || context.channelCount == 2),
           let raw = abl[0].mData,
           let scratchL = context.scratchLeft,
           let scratchR = context.scratchRight,
           context.scratchCapacity > 0 {
            let interleaved = raw.assumingMemoryBound(to: Float.self)
            if context.channelCount == 1 {
                context.processor.process(left: interleaved, right: nil, count: count)
            } else {
                var offset = 0
                while offset < count {
                    let chunk = min(count - offset, context.scratchCapacity)
                    let base = offset * 2
                    for i in 0..<chunk {
                        scratchL[i] = interleaved[base + i * 2]
                        scratchR[i] = interleaved[base + i * 2 + 1]
                    }
                    context.processor.process(left: scratchL, right: scratchR, count: chunk)
                    for i in 0..<chunk {
                        interleaved[base + i * 2] = scratchL[i]
                        interleaved[base + i * 2 + 1] = scratchR[i]
                    }
                    offset += chunk
                }
            }
            return
        }

        // Signed 16-bit PCM fallback using pre-allocated scratch buffers (zero allocs).
        if !context.isFloat && context.bitsPerChannel == 16,
           let scratchL = context.scratchLeft,
           let scratchR = context.scratchRight,
           context.scratchCapacity > 0 {
            let scale: Float = 1.0 / 32768.0
            if !context.isInterleaved && abl.count >= 1 && abl.count <= 2, let rawL = abl[0].mData {
                let inL = rawL.assumingMemoryBound(to: Int16.self)
                let inR = (abl.count == 2) ? abl[1].mData?.assumingMemoryBound(to: Int16.self) : nil
                var offset = 0
                while offset < count {
                    let chunk = min(count - offset, context.scratchCapacity)
                    for i in 0..<chunk {
                        scratchL[i] = Float(inL[offset + i]) * scale
                        if let inR { scratchR[i] = Float(inR[offset + i]) * scale }
                    }
                    context.processor.process(left: scratchL, right: inR != nil ? scratchR : nil, count: chunk)
                    for i in 0..<chunk {
                        inL[offset + i] = Int16(max(-32768, min(32767, Int((scratchL[i] * 32767).rounded()))))
                        if let inR {
                            inR[offset + i] = Int16(max(-32768, min(32767, Int((scratchR[i] * 32767).rounded()))))
                        }
                    }
                    offset += chunk
                }
            } else if context.isInterleaved && abl.count == 1 && (context.channelCount == 1 || context.channelCount == 2),
                      let raw = abl[0].mData {
                let inBuf = raw.assumingMemoryBound(to: Int16.self)
                let ch = context.channelCount
                var offset = 0
                while offset < count {
                    let chunk = min(count - offset, context.scratchCapacity)
                    let base = offset * ch
                    for i in 0..<chunk {
                        scratchL[i] = Float(inBuf[base + i * ch]) * scale
                        if ch == 2 { scratchR[i] = Float(inBuf[base + i * ch + 1]) * scale }
                    }
                    context.processor.process(left: scratchL, right: ch == 2 ? scratchR : nil, count: chunk)
                    for i in 0..<chunk {
                        inBuf[base + i * ch] = Int16(max(-32768, min(32767, Int((scratchL[i] * 32767).rounded()))))
                        if ch == 2 {
                            inBuf[base + i * ch + 1] = Int16(max(-32768, min(32767, Int((scratchR[i] * 32767).rounded()))))
                        }
                    }
                    offset += chunk
                }
            }
        }
    }
}
