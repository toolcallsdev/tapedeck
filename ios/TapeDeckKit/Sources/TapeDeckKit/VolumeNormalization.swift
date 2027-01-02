import Foundation

/// ReplayGain / R128 loudness metadata for a song or album.
public struct LoudnessMeta: Codable, Equatable, Sendable {
    public var trackGainDb: Float?
    public var albumGainDb: Float?
    public var trackPeak: Float?
    public var albumPeak: Float?

    public init(
        trackGainDb: Float? = nil,
        albumGainDb: Float? = nil,
        trackPeak: Float? = nil,
        albumPeak: Float? = nil
    ) {
        self.trackGainDb = trackGainDb
        self.albumGainDb = albumGainDb
        self.trackPeak = trackPeak
        self.albumPeak = albumPeak
    }

    public var hasUsableGain: Bool {
        VolumeNormalizationPolicy.validGain(trackGainDb) != nil
            || VolumeNormalizationPolicy.validGain(albumGainDb) != nil
    }
}

/// Pure ReplayGain & R128 parsing and peak-limited gain math, matching Elovaire's `VolumeNormalizationPolicy`.
public enum VolumeNormalizationPolicy {
    public static let maxNumericTagChars = 4096
    public static let minGainDb: Float = -60
    public static let maxGainDb: Float = 24
    public static let maxPeak: Float = 8
    public static let minMultiplier: Float = 0.25
    public static let maxMultiplier: Float = 1.5
    public static let playerVolumeMax: Float = 1.0
    public static let r128FixedPointScale: Float = 256
    private static let neutralGainEpsilon: Float = 0.001

    public static func validGain(_ value: Float?) -> Float? {
        guard let value, value.isFinite, value >= minGainDb, value <= maxGainDb else { return nil }
        return value
    }

    public static func validPeak(_ value: Float?) -> Float? {
        guard let value, value.isFinite, value > 0, value <= maxPeak else { return nil }
        return value
    }

    /// Parses a ReplayGain dB string (e.g. `"-7.42 dB"`, `"+1.5"`) or an R128 Q7.8 fixed-point integer string (`/ 256.0`).
    /// Rejects strings longer than 4096 characters or values outside `-60...24 dB`.
    public static func parseGain(_ raw: String?, r128: Bool = false) -> Float? {
        guard let raw, raw.count <= maxNumericTagChars else { return nil }
        if !r128 {
            return validGain(parseFirstNumber(raw))
        }
        // R128 is a signed fixed-point integer; partial numbers must not override ReplayGain.
        let scalars = Array(raw.unicodeScalars)
        var start = 0
        var end = scalars.count
        while start < end && CharacterSet.whitespacesAndNewlines.contains(scalars[start]) { start += 1 }
        while end > start && CharacterSet.whitespacesAndNewlines.contains(scalars[end - 1]) { end -= 1 }
        guard start < end else { return nil }
        let negative = scalars[start] == "-"
        if negative || scalars[start] == "+" { start += 1 }
        guard start < end else { return nil }
        var units = 0
        while start < end {
            let v = scalars[start].value
            guard v >= 0x30 && v <= 0x39 else { return nil }
            units = units * 10 + Int(v - 0x30)
            if units > 32_768 { return nil }
            start += 1
        }
        let signed = negative ? -units : units
        return validGain(Float(signed) / r128FixedPointScale)
    }

    /// Parses a linear peak value in `(0, 8]`. Rejects strings longer than 4096 characters.
    public static func parsePeak(_ raw: String?) -> Float? {
        guard let peak = parseFirstNumber(raw) else { return nil }
        return validPeak(peak)
    }

    /// Linear gain multiplier for `meta`, clamped to `0.25...1.5` and peak-capped at `1.0 / peak`.
    public static func multiplier(for meta: LoudnessMeta?) -> Float {
        guard let meta else { return 1 }
        guard let gainDb = validGain(meta.trackGainDb) ?? validGain(meta.albumGainDb) else { return 1 }
        let linear = powf(10, gainDb / 20)
        let clamped = min(max(linear, minMultiplier), maxMultiplier)
        if let peak = validPeak(meta.trackPeak) ?? validPeak(meta.albumPeak) {
            return min(clamped, 1 / peak)
        }
        return clamped
    }

    /// Final linear player volume in `0...1` combining `base` volume with optional volume normalization.
    public static func effectiveGain(base: Float, meta: LoudnessMeta?, enabled: Bool) -> Float {
        let normalizedBase: Float = base.isFinite ? min(max(base, 0), 1) : 1
        let normGain: Float = enabled ? multiplier(for: meta) : 1
        return min(max(normalizedBase * normGain, 0), playerVolumeMax)
    }

    public static func isSignalAltering(meta: LoudnessMeta?, enabled: Bool) -> Bool {
        enabled && abs(multiplier(for: meta) - 1) > neutralGainEpsilon
    }

    /// Builds `LoudnessMeta` from HTTP response headers (`X-Tapedeck-Gain-Db`, `X-Tapedeck-Peak`).
    public static func fromHeaders(_ headers: [String: String]) -> LoudnessMeta? {
        var gainRaw: String?
        var peakRaw: String?
        for (k, v) in headers {
            switch k.lowercased() {
            case "x-tapedeck-gain-db": gainRaw = v
            case "x-tapedeck-peak": peakRaw = v
            default: break
            }
        }
        let gain = parseGain(gainRaw)
        let peak = parsePeak(peakRaw)
        guard gain != nil || peak != nil else { return nil }
        return LoudnessMeta(trackGainDb: gain, trackPeak: peak)
    }

    private static func isNumericSign(_ scalar: UnicodeScalar) -> Bool {
        scalar == "+" || scalar == "-" || scalar == "\u{2212}"
    }

    private static func isAsciiDigit(_ scalar: UnicodeScalar) -> Bool {
        scalar.value >= 0x30 && scalar.value <= 0x39
    }

    private static func parseFirstNumber(_ raw: String?) -> Float? {
        guard let raw, raw.count <= maxNumericTagChars else { return nil }
        let scalars = Array(raw.unicodeScalars)
        let count = scalars.count
        var start = 0
        while start < count {
            var index = start
            if isNumericSign(scalars[index]) { index += 1 }
            let digits = index
            while index < count && isAsciiDigit(scalars[index]) { index += 1 }
            if index + 1 < count && (scalars[index] == "." || scalars[index] == ",") && isAsciiDigit(scalars[index + 1]) {
                index += 1
                while index < count && isAsciiDigit(scalars[index]) { index += 1 }
            }
            if index == digits {
                start += 1
                continue
            }
            if index < count && (scalars[index] == "e" || scalars[index] == "E") {
                index += 1
                if index < count && isNumericSign(scalars[index]) { index += 1 }
                let exponent = index
                while index < count && isAsciiDigit(scalars[index]) { index += 1 }
                if index == exponent { return nil }
            }
            var token = String(String.UnicodeScalarView(scalars[start..<index]))
            if token.contains("\u{2212}") { token = token.replacingOccurrences(of: "\u{2212}", with: "-") }
            if token.contains(",") { token = token.replacingOccurrences(of: ",", with: ".") }
            guard let parsed = Float(token), parsed.isFinite else { return nil }
            return parsed
        }
        return nil
    }
}
