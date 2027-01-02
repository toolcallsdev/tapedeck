import Foundation

/// Technical stream/file audio format metadata shown in Now Playing (e.g. `"AAC 128 kbps"`, `"FLAC 44.1kHz"`, `"MP3 320/44.1kHz"`).
public struct StreamFormatInfo: Equatable, Sendable {
    public var codec: String
    public var bitrateKbps: Int?
    public var sampleRateHz: Int?
    public var label: String

    public init(codec: String, bitrateKbps: Int? = nil, sampleRateHz: Int? = nil, label: String? = nil) {
        let normalizedCodec = Self.normalizeCodec(codec)
        let safeBitrate = bitrateKbps.flatMap { $0 > 0 ? $0 : nil }
        let safeRate = sampleRateHz.flatMap { $0 > 0 ? $0 : nil }
        self.codec = normalizedCodec
        self.bitrateKbps = safeBitrate
        self.sampleRateHz = safeRate
        self.label = label ?? Self.formatLabel(codec: normalizedCodec, bitrateKbps: safeBitrate, sampleRateHz: safeRate)
    }

    public static func formatLabel(codec: String, bitrateKbps: Int?, sampleRateHz: Int?) -> String {
        let c = normalizeCodec(codec)
        let rateText = sampleRateHz.flatMap { $0 > 0 ? formatSampleRate($0) : nil }
        let br = bitrateKbps.flatMap { $0 > 0 ? $0 : nil }
        switch (br, rateText) {
        case (let b?, let r?):
            return "\(c) \(b)/\(r)"
        case (let b?, nil):
            return "\(c) \(b) kbps"
        case (nil, let r?):
            return "\(c) \(r)"
        case (nil, nil):
            return c
        }
    }

    public static func formatSampleRate(_ hz: Int) -> String {
        let khz = Double(hz) / 1_000.0
        if khz == khz.rounded() {
            return "\(Int(khz))kHz"
        }
        return String(format: "%.1fkHz", khz)
    }

    public static func normalizeCodec(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        switch trimmed {
        case "mp4a", "aac", "aac-lc", "he-aac", "m4a": return "AAC"
        case "alac": return "ALAC"
        case "flac": return "FLAC"
        case ".mp3", "mp3", "mpeg", "audio/mpeg": return "MP3"
        case "opus": return "OPUS"
        case "lpcm", "pcm", "wav", "wave": return "PCM"
        case "ec-3", "eac3": return "EAC3"
        case "ac-3", "ac3": return "AC3"
        case "vorbis", "ogg": return "OGG"
        default: return trimmed.uppercased()
        }
    }

    /// Parses `X-Tapedeck-Codec`, `X-Tapedeck-Bitrate-Kbps`, and `X-Tapedeck-Sample-Rate` HTTP headers.
    public static func fromHeaders(_ headers: [String: String]) -> StreamFormatInfo? {
        var codec: String?
        var bitrate: Int?
        var sampleRate: Int?
        for (k, v) in headers {
            let trimmed = v.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            switch k.lowercased() {
            case "x-tapedeck-codec":
                codec = trimmed
            case "x-tapedeck-bitrate-kbps":
                if let val = Double(trimmed), val.isFinite, val > 0 { bitrate = Int(val.rounded()) }
            case "x-tapedeck-sample-rate":
                if let val = Double(trimmed), val.isFinite, val > 0 { sampleRate = Int(val.rounded()) }
            default:
                break
            }
        }
        guard let codec, !codec.isEmpty else { return nil }
        return StreamFormatInfo(codec: codec, bitrateKbps: bitrate, sampleRateHz: sampleRate)
    }

    /// Maps an Apple CoreAudio FourCC format ID (`AudioFormatID`) to a human-readable codec name.
    public static func codecName(forFourCC formatID: UInt32) -> String? {
        switch formatID {
        case 0x61616320, 0x61616368, 0x61616370, 0x61616365: return "AAC"   // 'aac ', 'aach', 'aacp', 'aace'
        case 0x2E6D7033: return "MP3"                                          // '.mp3'
        case 0x666C6163: return "FLAC"                                         // 'flac'
        case 0x616C6163: return "ALAC"                                         // 'alac'
        case 0x6F707573: return "OPUS"                                         // 'opus'
        case 0x6C70636D: return "PCM"                                          // 'lpcm'
        case 0x65632D33: return "EAC3"                                         // 'ec-3'
        case 0x61632D33: return "AC3"                                          // 'ac-3'
        default: return nil
        }
    }

    /// Fallback codec guess from a local file extension.
    public static func codecName(forExtension ext: String) -> String? {
        switch ext.lowercased() {
        case "m4a", "aac": return "AAC"
        case "mp3": return "MP3"
        case "flac": return "FLAC"
        case "wav": return "PCM"
        case "opus": return "OPUS"
        default: return nil
        }
    }
}
