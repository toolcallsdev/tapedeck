import AVFoundation
import CoreMedia
import Foundation
import TapeDeckKit

/// Off-main audio analyzer for silence-trimmed crossfade cueing (`AVAudioFile` RMS scan),
/// ReplayGain/R128 loudness metadata extraction, and `StreamFormatInfo` inspection.
actor AudioFileAnalyzer {
    static let shared = AudioFileAnalyzer()

    private struct FileStamp: Hashable {
        let path: String
        let size: Int64
        let mtime: TimeInterval
    }

    private struct SilenceKey: Hashable {
        let stamp: FileStamp
        let levelDb: Float
    }

    private struct CachedSilence {
        var duration: Double
        var trailing: Double?
        var leading: Double?
    }

    private struct ProbeResult {
        var format: StreamFormatInfo?
        var loudness: LoudnessMeta?
    }

    private var silenceCache: [SilenceKey: CachedSilence] = [:]
    private var loudnessCache: [String: LoudnessMeta] = [:]
    private var formatCache: [String: StreamFormatInfo] = [:]
    private var probedStreams: [String: ProbeResult] = [:]

    private static let tailWindowSeconds: Double = 20.0
    private static let headWindowSeconds: Double = 5.0
    private static let rmsWindowSeconds: Double = 0.02
    private static let maxCacheEntries = 64

    private static let probeSession: URLSession = {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.timeoutIntervalForRequest = 8
        cfg.timeoutIntervalForResource = 10
        return URLSession(configuration: cfg)
    }()

    // MARK: Cached lookups

    func cachedLoudness(for id: String) -> LoudnessMeta? { loudnessCache[id] }
    func cachedFormat(for id: String) -> StreamFormatInfo? { formatCache[id] }

    func cacheLoudness(_ meta: LoudnessMeta, for id: String) {
        trimIfNeeded(&loudnessCache)
        loudnessCache[id] = meta
    }

    func cacheFormat(_ format: StreamFormatInfo, for id: String) {
        trimIfNeeded(&formatCache)
        formatCache[id] = format
    }

    // MARK: Crossfade silence-trimmed cueing (local/cached files only)

    /// Computes a silence-trimmed `CrossfadeCue` for local/cached files using `AVAudioFile` RMS window scanning.
    /// Returns `nil` when neither track is a local file (pure network streams fall back cleanly to standard crossfade).
    func crossfadeCue(
        outgoingURL: URL?,
        outgoingDuration: Double,
        incomingURL: URL?,
        incomingDuration: Double,
        silenceLevelDb: Float
    ) -> CrossfadeCue? {
        let outIsLocal = outgoingURL?.isFileURL == true
        let inIsLocal = incomingURL?.isFileURL == true
        guard outIsLocal || inIsLocal else { return nil }

        let sanitizedDb = CrossfadeSilencePolicy.sanitizeLevelDb(silenceLevelDb)
        let threshold = CrossfadeSilencePolicy.amplitudeThreshold(forDb: sanitizedDb)

        var resolvedOutDuration = outgoingDuration
        var trailingSilence: Double = 0
        if let url = outgoingURL, outIsLocal, let scan = scanLocalFile(url, needTail: true, needHead: false, levelDb: sanitizedDb, threshold: threshold) {
            if resolvedOutDuration <= 0 { resolvedOutDuration = scan.duration }
            let raw = scan.trailing ?? 0
            if raw >= CrossfadeSilencePolicy.minimumSilenceSeconds {
                trailingSilence = min(raw, max(0, resolvedOutDuration * 0.5))
            }
        }

        var leadingSilence: Double = 0
        if let url = incomingURL, inIsLocal, let scan = scanLocalFile(url, needTail: false, needHead: true, levelDb: sanitizedDb, threshold: threshold) {
            let inDur = incomingDuration > 0 ? incomingDuration : scan.duration
            let raw = scan.leading ?? 0
            if raw >= CrossfadeSilencePolicy.minimumSilenceSeconds {
                leadingSilence = min(raw, max(0, inDur * 0.5))
            }
        }

        guard trailingSilence > 0 || leadingSilence > 0 else { return nil }
        let mixOut = max(0, resolvedOutDuration - trailingSilence)
        return CrossfadeCue(
            outgoingMixOut: mixOut,
            incomingMixIn: leadingSilence,
            outgoingTrailingSilence: trailingSilence,
            incomingLeadingSilence: leadingSilence
        )
    }

    private func scanLocalFile(
        _ url: URL,
        needTail: Bool,
        needHead: Bool,
        levelDb: Float,
        threshold: Float
    ) -> CachedSilence? {
        guard let stamp = Self.fileStamp(url) else { return nil }
        let key = SilenceKey(stamp: stamp, levelDb: levelDb)
        var entry = silenceCache[key]
        if let entry, (!needTail || entry.trailing != nil), (!needHead || entry.leading != nil) {
            return entry
        }
        guard let file = try? AVAudioFile(forReading: url) else { return nil }
        let sampleRate = file.processingFormat.sampleRate
        let totalFrames = file.length
        guard sampleRate > 0, totalFrames > 0 else { return nil }
        let duration = Double(totalFrames) / sampleRate
        if entry == nil { entry = CachedSilence(duration: duration) }

        if needTail && entry?.trailing == nil {
            let tailFrames = AVAudioFramePosition(min(Double(totalFrames), Self.tailWindowSeconds * sampleRate))
            let startFrame = max(0, totalFrames - tailFrames)
            let peaks = Self.rmsWindows(in: file, startFrame: startFrame, frameCount: totalFrames - startFrame)
            entry?.trailing = CrossfadeSilencePolicy.detectTrailingSilence(
                windowPeaks: peaks,
                windowSec: Self.rmsWindowSeconds,
                threshold: threshold
            )
        }
        if needHead && entry?.leading == nil {
            let headFrames = AVAudioFramePosition(min(Double(totalFrames), Self.headWindowSeconds * sampleRate))
            let peaks = Self.rmsWindows(in: file, startFrame: 0, frameCount: headFrames)
            entry?.leading = CrossfadeSilencePolicy.detectLeadingSilence(
                windowPeaks: peaks,
                windowSec: Self.rmsWindowSeconds,
                threshold: threshold
            )
        }
        if let entry {
            trimIfNeeded(&silenceCache)
            silenceCache[key] = entry
        }
        return entry
    }

    /// Reads PCM float frames from `file` and computes max-channel RMS over 20 ms windows.
    private static func rmsWindows(
        in file: AVAudioFile,
        startFrame: AVAudioFramePosition,
        frameCount: AVAudioFramePosition
    ) -> [Float] {
        guard frameCount > 0 else { return [] }
        let format = file.processingFormat
        let sampleRate = format.sampleRate
        let channels = Int(format.channelCount)
        guard sampleRate > 0, channels > 0 else { return [] }

        let windowFrames = max(1, Int((rmsWindowSeconds * sampleRate).rounded()))
        let readChunk: AVAudioFrameCount = 8_192
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: readChunk) else { return [] }

        file.framePosition = startFrame
        var remaining = frameCount
        var channelSumSq = Array(repeating: Double(0), count: channels)
        var framesInWindow = 0
        var peaks: [Float] = []
        peaks.reserveCapacity(Int(frameCount) / windowFrames + 1)

        while remaining > 0 {
            let toRead = AVAudioFrameCount(min(AVAudioFramePosition(readChunk), remaining))
            buffer.frameLength = 0
            do {
                try file.read(into: buffer, frameCount: toRead)
            } catch {
                break
            }
            let got = Int(buffer.frameLength)
            guard got > 0, let floatChannels = buffer.floatChannelData else { break }
            remaining -= AVAudioFramePosition(got)

            for f in 0..<got {
                for ch in 0..<channels {
                    let s = Double(floatChannels[ch][f])
                    channelSumSq[ch] += s * s
                }
                framesInWindow += 1
                if framesInWindow == windowFrames {
                    var maxRms: Float = 0
                    let inv = 1.0 / Double(windowFrames)
                    for ch in 0..<channels {
                        let rms = Float(sqrt(channelSumSq[ch] * inv))
                        if rms > maxRms { maxRms = rms }
                        channelSumSq[ch] = 0
                    }
                    peaks.append(maxRms)
                    framesInWindow = 0
                }
            }
        }
        if framesInWindow > 0 {
            var maxRms: Float = 0
            let inv = 1.0 / Double(framesInWindow)
            for ch in 0..<channels {
                let rms = Float(sqrt(channelSumSq[ch] * inv))
                if rms > maxRms { maxRms = rms }
            }
            peaks.append(maxRms)
        }
        return peaks
    }

    // MARK: Loudness & Stream Format Metadata

    /// Extracts ReplayGain / R128 metadata from a local file's container tags.
    func loudnessMeta(forLocalFile url: URL, trackID: String) async -> LoudnessMeta? {
        if let cached = loudnessCache[trackID] { return cached }
        guard url.isFileURL else { return nil }
        let asset = AVURLAsset(url: url)
        guard let items = try? await asset.load(.metadata) else { return nil }

        var rgTrackGain: Float?
        var rgAlbumGain: Float?
        var rgTrackPeak: Float?
        var rgAlbumPeak: Float?
        var r128TrackGain: Float?
        var r128AlbumGain: Float?

        for item in items {
            let keyName = await Self.normalizedMetadataKey(item)
            guard !keyName.isEmpty else { continue }
            guard let value = try? await item.load(.stringValue), !value.isEmpty else { continue }
            switch keyName {
            case "replaygain_track_gain":
                rgTrackGain = rgTrackGain ?? VolumeNormalizationPolicy.parseGain(value)
            case "replaygain_album_gain":
                rgAlbumGain = rgAlbumGain ?? VolumeNormalizationPolicy.parseGain(value)
            case "replaygain_track_peak":
                rgTrackPeak = rgTrackPeak ?? VolumeNormalizationPolicy.parsePeak(value)
            case "replaygain_album_peak":
                rgAlbumPeak = rgAlbumPeak ?? VolumeNormalizationPolicy.parsePeak(value)
            case "r128_track_gain":
                r128TrackGain = r128TrackGain ?? VolumeNormalizationPolicy.parseGain(value, r128: true)
            case "r128_album_gain":
                r128AlbumGain = r128AlbumGain ?? VolumeNormalizationPolicy.parseGain(value, r128: true)
            default:
                break
            }
        }

        let trackGain = rgTrackGain ?? r128TrackGain
        let albumGain = rgAlbumGain ?? r128AlbumGain
        guard trackGain != nil || albumGain != nil || rgTrackPeak != nil || rgAlbumPeak != nil else { return nil }
        let meta = LoudnessMeta(
            trackGainDb: trackGain,
            albumGainDb: albumGain,
            trackPeak: rgTrackPeak,
            albumPeak: rgAlbumPeak
        )
        cacheLoudness(meta, for: trackID)
        return meta
    }

    /// Inspects a local file's audio codec, sample rate, and bitrate via `AVAudioFile` + `AVURLAsset`.
    func formatInfo(forLocalFile url: URL, trackID: String) async -> StreamFormatInfo? {
        if let cached = formatCache[trackID] { return cached }
        guard url.isFileURL else { return nil }

        var codec: String?
        var sampleRateHz: Int?
        var bitrateKbps: Int?

        let asset = AVURLAsset(url: url)
        if let tracks = try? await asset.loadTracks(withMediaType: .audio), let track = tracks.first {
            if let descriptions = try? await track.load(.formatDescriptions) {
                for desc in descriptions {
                    if let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(desc)?.pointee {
                        codec = codec ?? StreamFormatInfo.codecName(forFourCC: asbd.mFormatID)
                        if asbd.mSampleRate > 0 { sampleRateHz = Int(asbd.mSampleRate.rounded()) }
                    }
                }
            }
            if let rate = try? await track.load(.estimatedDataRate), rate.isFinite, rate > 0 {
                bitrateKbps = Int((Double(rate) / 1_000.0).rounded())
            }
        }

        if let audioFile = try? AVAudioFile(forReading: url) {
            let fileFormat = audioFile.fileFormat
            if sampleRateHz == nil && fileFormat.sampleRate > 0 {
                sampleRateHz = Int(fileFormat.sampleRate.rounded())
            }
            if codec == nil, let fmtID = fileFormat.settings[AVFormatIDKey] as? NSNumber {
                codec = StreamFormatInfo.codecName(forFourCC: fmtID.uint32Value)
            }
            // For lossless files (FLAC/ALAC/PCM), prefer clean `"FLAC 44.1kHz"` over variable container bitrate.
            if let c = codec, ["FLAC", "ALAC", "PCM"].contains(c) {
                bitrateKbps = nil
            } else if bitrateKbps == nil,
                      audioFile.length > 0, fileFormat.sampleRate > 0,
                      let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size > 0 {
                let dur = Double(audioFile.length) / fileFormat.sampleRate
                if dur > 0 {
                    bitrateKbps = Int((Double(size) * 8.0 / dur / 1_000.0).rounded())
                }
            }
        }

        codec = codec ?? StreamFormatInfo.codecName(forExtension: url.pathExtension)
        guard let resolvedCodec = codec else { return nil }
        let info = StreamFormatInfo(codec: resolvedCodec, bitrateKbps: bitrateKbps, sampleRateHz: sampleRateHz)
        cacheFormat(info, for: trackID)
        return info
    }

    /// Inspects a live `AVPlayerItem`'s `accessLog` and audio track `CMAudioFormatDescription`.
    func formatInfo(fromAccessLogBitrate indicatedBps: Double?, observedBps: Double?, asset: AVAsset) async -> StreamFormatInfo? {
        var codec: String?
        var sampleRateHz: Int?
        var bitrateKbps: Int?

        if let tracks = try? await asset.loadTracks(withMediaType: .audio), let track = tracks.first {
            if let descriptions = try? await track.load(.formatDescriptions) {
                for desc in descriptions {
                    if let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(desc)?.pointee {
                        codec = codec ?? StreamFormatInfo.codecName(forFourCC: asbd.mFormatID)
                        if asbd.mSampleRate > 0 { sampleRateHz = Int(asbd.mSampleRate.rounded()) }
                    }
                }
            }
            if let rate = try? await track.load(.estimatedDataRate), rate.isFinite, rate > 0 {
                bitrateKbps = Int((Double(rate) / 1_000.0).rounded())
            }
        }

        if bitrateKbps == nil {
            if let ind = indicatedBps, ind.isFinite, ind > 0 {
                bitrateKbps = Int((ind / 1_000.0).rounded())
            } else if let obs = observedBps, obs.isFinite, obs > 0 {
                bitrateKbps = Int((obs / 1_000.0).rounded())
            }
        }

        if let c = codec, ["FLAC", "ALAC", "PCM"].contains(c) {
            bitrateKbps = nil
        }

        guard let resolvedCodec = codec ?? (bitrateKbps != nil ? "AAC" : nil) else { return nil }
        return StreamFormatInfo(codec: resolvedCodec, bitrateKbps: bitrateKbps, sampleRateHz: sampleRateHz)
    }

    /// Lightweight `HEAD` probe on a Tapedeck stream URL to read optional `X-Tapedeck-*` format & loudness headers.
    func probeStreamHeaders(url: URL, trackID: String) async -> (format: StreamFormatInfo?, loudness: LoudnessMeta?) {
        if let cached = probedStreams[trackID] {
            return (cached.format, cached.loudness)
        }
        guard !url.isFileURL else { return (nil, nil) }
        var req = URLRequest(url: url, timeoutInterval: 8)
        req.httpMethod = "HEAD"
        req.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
        guard let (_, response) = try? await Self.probeSession.data(for: req),
              let http = response as? HTTPURLResponse,
              (200..<300).contains(http.statusCode) else {
            return (nil, nil)
        }
        var headers: [String: String] = [:]
        for (k, v) in http.allHeaderFields {
            if let ks = k as? String, let vs = v as? String {
                headers[ks] = vs
            }
        }
        let format = StreamFormatInfo.fromHeaders(headers)
        let loudness = VolumeNormalizationPolicy.fromHeaders(headers)
        trimIfNeeded(&probedStreams)
        probedStreams[trackID] = ProbeResult(format: format, loudness: loudness)
        if let format { cacheFormat(format, for: trackID) }
        if let loudness { cacheLoudness(loudness, for: trackID) }
        return (format, loudness)
    }

    /// Clears cached per-stream probes (e.g. on sign-out).
    func clear() {
        probedStreams.removeAll()
        formatCache.removeAll()
        loudnessCache.removeAll()
    }

    // MARK: Helpers

    private static func fileStamp(_ url: URL) -> FileStamp? {
        guard let vals = try? url.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey]),
              let size = vals.fileSize else { return nil }
        return FileStamp(path: url.path, size: Int64(size), mtime: vals.contentModificationDate?.timeIntervalSince1970 ?? 0)
    }

    private static func normalizedMetadataKey(_ item: AVMetadataItem) async -> String {
        // ID3 TXXX frames carry the tag name in extraAttributes[.info] (e.g. "REPLAYGAIN_TRACK_GAIN").
        if let attrs = try? await item.load(.extraAttributes),
           let info = attrs[.info] as? String, !info.isEmpty {
            return info.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        }
        if let keyStr = item.key as? String, !keyStr.isEmpty {
            let lowered = keyStr.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if let last = lowered.split(separator: ":").last { return String(last) }
            return lowered
        }
        if let id = item.identifier?.rawValue.lowercased(), let last = id.split(separator: "/").last {
            return String(last)
        }
        return ""
    }

    private func trimIfNeeded<K: Hashable, V>(_ dict: inout [K: V]) {
        if dict.count >= Self.maxCacheEntries {
            dict.removeAll(keepingCapacity: true)
        }
    }
}
