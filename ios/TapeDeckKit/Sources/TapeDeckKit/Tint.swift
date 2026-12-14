import Foundation

/// The window tint from a cover, ported from the Mac app's `player/ui/src/tint.rs`: sample 16 x 16, drop near-black
/// and near-white pixels, bin by hue weighted by saturation, clamp, then darken `tint-a` until secondary text keeps
/// 4.5:1. Pure: the app decodes the cover and hands over its pixels.
public enum Tint {
    /// One cover pixel.
    public struct Pixel: Equatable, Sendable {
        public var r: UInt8, g: UInt8, b: UInt8
        public init(_ r: UInt8, _ g: UInt8, _ b: UInt8) { self.r = r; self.g = g; self.b = b }
    }

    /// A colour, each part 0...1.
    public struct RGB: Equatable, Sendable {
        public var r: Float, g: Float, b: Float
        public init(r: Float, g: Float, b: Float) { self.r = r; self.g = g; self.b = b }
    }

    struct HSL: Equatable {
        var h: Float   // degrees 0..<360
        var s: Float   // 0...1
        var l: Float   // 0...1
    }

    static let bins = 12
    /// `tint-a` is never brighter than this, so secondary text (#F5F6F6 at 66 %) stays at 4.5:1 or better on it.
    public static let maxLuminanceA: Float = 0.050

    /// The remainder that is never negative (Rust's `rem_euclid`).
    private static func wrap(_ value: Float, _ by: Float) -> Float {
        let r = value.truncatingRemainder(dividingBy: by)
        return r < 0 ? r + by : r
    }

    static func hsl(_ p: Pixel) -> HSL {
        let r = Float(p.r) / 255, g = Float(p.g) / 255, b = Float(p.b) / 255
        let high = max(r, g, b), low = min(r, g, b)
        let l = (high + low) / 2
        let d = high - low
        if d == 0 { return HSL(h: 0, s: 0, l: l) }
        let s = d / (1 - abs(2 * l - 1))
        let h: Float
        if high == r {
            h = 60 * wrap((g - b) / d, 6)
        } else if high == g {
            h = 60 * ((b - r) / d + 2)
        } else {
            h = 60 * ((r - g) / d + 4)
        }
        return HSL(h: h, s: s, l: l)
    }

    static func rgb(_ c: HSL) -> RGB {
        let a = c.s * min(c.l, 1 - c.l)
        func part(_ n: Float) -> Float {
            let k = wrap(n + c.h / 30, 12)
            return c.l - a * min(max(min(k - 3, 9 - k), -1), 1)
        }
        return RGB(r: part(0), g: part(8), b: part(4))
    }

    /// WCAG relative luminance.
    public static func luminance(_ c: RGB) -> Float {
        func lin(_ v: Float) -> Float { v <= 0.04045 ? v / 12.92 : Float(pow(Double((v + 0.055) / 1.055), 2.4)) }
        return 0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    /// `(tint-a, tint-b)` for the cover's pixels (any count; the app passes 16 x 16), or nil when the cover is
    /// greyscale and the fallback tint applies.
    public static func extract(_ pixels: [Pixel]) -> (a: RGB, b: RGB)? {
        if pixels.isEmpty { return nil }
        let all = pixels.map(hsl)
        let mid = all.filter { (0.08...0.92).contains($0.l) }
        // Keep all pixels when more than 80 % are near-black or near-white.
        let keepAll = Float(all.count - mid.count) > 0.8 * Float(all.count)
        let kept = keepAll ? all : mid
        let meanS = kept.reduce(Float(0)) { $0 + $1.s } / Float(kept.count)
        if meanS < 0.06 { return nil }
        // Per bin: weight (sum of saturation), and sums for a circular mean hue and mean saturation.
        var weight = [Float](repeating: 0, count: bins)
        var sx = [Float](repeating: 0, count: bins)
        var sy = [Float](repeating: 0, count: bins)
        var ss = [Float](repeating: 0, count: bins)
        var n = [Int](repeating: 0, count: bins)
        for c in kept {
            let b = min(Int(c.h / 30), bins - 1)
            weight[b] += c.s
            let rad = c.h * .pi / 180
            sx[b] += cos(rad) * c.s
            sy[b] += sin(rad) * c.s
            ss[b] += c.s
            n[b] += 1
        }
        func mean(_ b: Int) -> (h: Float, s: Float) {
            (wrap(atan2(sy[b], sx[b]) * 180 / .pi, 360), ss[b] / Float(max(n[b], 1)))
        }
        /// The heaviest of `candidates`; of two equally heavy bins the later one, as Rust's `max_by` picks.
        func heaviest(_ candidates: [Int]) -> Int? {
            var best: Int?
            for b in candidates where best.map({ weight[b] >= weight[$0] }) ?? true { best = b }
            return best
        }
        guard let first = heaviest(Array(0..<bins)) else { return nil }
        let (ah, aS) = mean(first)
        func hueGap(_ h: Float) -> Float {
            let d = abs(h - ah).truncatingRemainder(dividingBy: 360)
            return min(d, 360 - d)
        }
        let second = heaviest((0..<bins).filter { $0 != first && n[$0] > 0 && hueGap(mean($0).h) >= 60 })
        let (bh, bS) = second.map { mean($0) } ?? (h: ah, s: aS)

        var a = HSL(h: ah, s: min(aS, 0.45), l: 0.20)
        let b = HSL(h: bh, s: min(bS, 0.35), l: 0.08)
        while luminance(rgb(a)) > maxLuminanceA && a.l > 0 {
            a.l = max(a.l - 0.01, 0)
        }
        return (rgb(a), rgb(b))
    }
}
