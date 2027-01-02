import Foundation

/// Page colours from cover art that text stays readable on, ported from Aurral's Immersive mode
/// (`frontend/src/utils/themeColor.ts`): colours are judged in OKLCH, where equal lightness looks equally light in every
/// hue, and then darkened until every ink drawn on them keeps its WCAG contrast. Pure: the app decodes the cover and
/// hands over its pixels.
public enum ArtworkTint {
    public struct Oklch: Equatable, Sendable {
        /// Lightness 0...1, chroma 0...about 0.4, hue in degrees 0..<360.
        public var l: Double, c: Double, h: Double
        public init(l: Double, c: Double, h: Double) { self.l = l; self.c = c; self.h = h }
    }

    /// Something drawn on the wash: its colour and opacity, a white veil under it (a soft button fill), and the
    /// contrast it must keep.
    public struct Ink: Sendable {
        public var color: Tint.RGB
        public var opacity: Double
        public var veil: Double
        public var target: Double
        public init(_ color: Tint.RGB, opacity: Double = 1, veil: Double = 0, target: Double) {
            self.color = color; self.opacity = opacity; self.veil = veil; self.target = target
        }
    }

    public static let white = Tint.RGB(r: 1, g: 1, b: 1)
    /// The app's accent (`#5FD4A8`) and its grey second line (`#A7A7A7`).
    public static let mint = Tint.RGB(r: 95 / 255, g: 212 / 255, b: 168 / 255)
    public static let grey = Tint.RGB(r: 167 / 255, g: 167 / 255, b: 167 / 255)

    /// An album, playlist or Flow page: white titles, mint artist, grey facts, and mint labels on soft white pills.
    public static let detailInks = [
        Ink(white, target: 7), Ink(grey, target: 4.5), Ink(mint, target: 4.5), Ink(mint, veil: 0.10, target: 4.5),
    ]
    /// Now Playing: white titles, the 60 % artist line, the 50 % times, and the mint heart on its round button.
    public static let nowPlayingInks = [
        Ink(white, target: 7), Ink(white, opacity: 0.6, target: 4.5), Ink(white, opacity: 0.5, target: 4.5),
        Ink(mint, veil: 0.16, target: 3),
    ]

    /// How light a wash may be before the contrast check, which only ever darkens it.
    public static let detailTone = 0.26...0.42
    public static let nowPlayingTone = 0.24...0.42
    /// The bottom row of Now Playing's mesh, under the controls.
    public static let nowPlayingFloorTone = 0.20...0.34
    static let maxChroma = 0.12
    /// Chroma a cover without a colour of its own may keep.
    static let neutralChroma = 0.015

    // MARK: OKLCH

    private static func linear(_ v: Double) -> Double { v <= 0.04045 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4) }
    private static func encoded(_ v: Double) -> Double { v <= 0.0031308 ? v * 12.92 : 1.055 * pow(v, 1 / 2.4) - 0.055 }

    public static func oklch(_ rgb: Tint.RGB) -> Oklch {
        let r = linear(Double(rgb.r)), g = linear(Double(rgb.g)), b = linear(Double(rgb.b))
        let l = cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b)
        let m = cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b)
        let s = cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b)
        let lightness = 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s
        let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s
        let bb = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s
        let c = hypot(a, bb)
        let degrees = atan2(bb, a) * 180 / .pi
        return Oklch(l: lightness, c: c, h: c < 1e-4 ? 0 : (degrees < 0 ? degrees + 360 : degrees))
    }

    private static func linearRGB(_ color: Oklch) -> (Double, Double, Double) {
        let radians = color.h * .pi / 180
        let a = color.c * cos(radians), b = color.c * sin(radians)
        let l = pow(color.l + 0.3963377774 * a + 0.2158037573 * b, 3)
        let m = pow(color.l - 0.1055613458 * a - 0.0638541728 * b, 3)
        let s = pow(color.l - 0.0894841775 * a - 1.291485548 * b, 3)
        return (4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
                -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
                -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s)
    }

    private static func inGamut(_ v: (Double, Double, Double)) -> Bool {
        [v.0, v.1, v.2].allSatisfy { $0 >= -1e-4 && $0 <= 1 + 1e-4 }
    }

    /// The colour on screen. One that sRGB can't show keeps its lightness and hue and loses chroma until it can.
    public static func rgb(_ color: Oklch) -> Tint.RGB {
        let at = Oklch(l: min(max(color.l, 0), 1), c: max(color.c, 0), h: color.h)
        var out = linearRGB(at)
        if !inGamut(out) {
            var low = 0.0, high = at.c
            for _ in 0..<20 {
                let mid = (low + high) / 2
                if inGamut(linearRGB(Oklch(l: at.l, c: mid, h: at.h))) { low = mid } else { high = mid }
            }
            out = linearRGB(Oklch(l: at.l, c: low, h: at.h))
        }
        func part(_ v: Double) -> Float { Float(encoded(min(max(v, 0), 1))) }
        return Tint.RGB(r: part(out.0), g: part(out.1), b: part(out.2))
    }

    // MARK: contrast

    private static func luminance(_ c: Tint.RGB) -> Double {
        0.2126 * linear(Double(c.r)) + 0.7152 * linear(Double(c.g)) + 0.0722 * linear(Double(c.b))
    }

    /// The WCAG contrast ratio, 1...21.
    public static func contrast(_ a: Tint.RGB, _ b: Tint.RGB) -> Double {
        let x = luminance(a), y = luminance(b)
        return (max(x, y) + 0.05) / (min(x, y) + 0.05)
    }

    /// `top` at `opacity` over `under`, blended as the screen does it.
    private static func over(_ top: Tint.RGB, _ opacity: Double, _ under: Tint.RGB) -> Tint.RGB {
        let o = Float(opacity)
        return Tint.RGB(r: top.r * o + under.r * (1 - o), g: top.g * o + under.g * (1 - o), b: top.b * o + under.b * (1 - o))
    }

    /// The contrast of an ink as it is drawn: with its veil under it and its own opacity.
    public static func contrast(of ink: Ink, on wash: Tint.RGB) -> Double {
        let under = over(white, ink.veil, wash)
        return contrast(over(ink.color, ink.opacity, under), under)
    }

    private static func passes(_ wash: Tint.RGB, _ inks: [Ink]) -> Bool {
        // A hair over the target, so rounding to 8 bits can't take it back under.
        inks.allSatisfy { contrast(of: $0, on: wash) >= $0.target + 0.03 }
    }

    // MARK: washes

    /// `color` as a page colour: its lightness held in `tone`, neon chroma tamed, then darkened (never lightened)
    /// until every ink keeps its contrast. `relative`: a light colour sits high in the tone and a dark one low, so the
    /// parts of a mesh keep their differences; otherwise the lightness is only clamped.
    public static func wash(_ color: Tint.RGB, tone: ClosedRange<Double>, inks: [Ink], relative: Bool = false) -> Tint.RGB {
        var c = oklch(color)
        c.l = relative ? tone.lowerBound + (tone.upperBound - tone.lowerBound) * min(max(c.l, 0), 1)
                       : min(max(c.l, tone.lowerBound), tone.upperBound)
        c.c = min(c.c, maxChroma)
        let first = rgb(c)
        if passes(first, inks) { return first }
        var near = c.l, far = 0.0
        for _ in 0..<24 {
            let mid = (near + far) / 2
            if passes(rgb(Oklch(l: mid, c: c.c, h: c.h)), inks) { far = mid } else { near = mid }
        }
        return rgb(Oklch(l: far, c: c.c, h: c.h))
    }

    /// The cover's own colour: the heaviest of 24 hue bins, weighted by chroma and by how near the middle its lightness
    /// is. nil for a black, white or grey cover.
    public static func vivid(_ pixels: [Tint.Pixel]) -> Tint.RGB? {
        struct Bin { var weight = 0.0, l = 0.0, c = 0.0, x = 0.0, y = 0.0 }
        var bins = [Bin](repeating: Bin(), count: 24)
        for p in pixels {
            let color = oklch(rgb(p))
            if color.c < 0.04 || color.l < 0.2 || color.l > 0.97 { continue }
            let weight = color.c * (1 - abs(color.l - 0.65))
            let k = Int(color.h / 15) % 24, radians = color.h * .pi / 180
            bins[k].weight += weight
            bins[k].l += color.l * weight
            bins[k].c += color.c * weight
            bins[k].x += cos(radians) * weight
            bins[k].y += sin(radians) * weight
        }
        guard !pixels.isEmpty, bins.reduce(0, { $0 + $1.weight }) / Double(pixels.count) >= 0.004 else { return nil }
        func score(_ k: Int) -> Double { bins[k].weight + 0.5 * (bins[(k + 23) % 24].weight + bins[(k + 1) % 24].weight) }
        // A bin can win on its neighbours' weight alone; its own colour is then undefined, so only filled bins count.
        guard let k = bins.indices.filter({ bins[$0].weight > 0 }).max(by: { score($0) < score($1) }) else { return nil }
        let best = bins[k]
        let degrees = atan2(best.y, best.x) * 180 / .pi
        return rgb(Oklch(l: best.l / best.weight, c: best.c / best.weight, h: degrees < 0 ? degrees + 360 : degrees))
    }

    /// The top of a detail page for a cover: its vivid colour, or a near-neutral one from its average.
    public static func detailWash(_ pixels: [Tint.Pixel]) -> Tint.RGB? {
        if let color = vivid(pixels) { return wash(color, tone: detailTone, inks: detailInks) }
        guard let mean = average(pixels) else { return nil }
        var c = oklch(mean)
        c.c = min(c.c, neutralChroma)
        return wash(rgb(c), tone: detailTone, inks: detailInks)
    }

    /// Now Playing's mesh for a square cover sample of `side` x `side` pixels (a multiple of 3), row by row from the
    /// top left: 3 x 3 colours that stay where they sit on the cover. nil when the pixel count is wrong.
    public static func nowPlayingMesh(_ pixels: [Tint.Pixel], side: Int) -> [Tint.RGB]? {
        guard side >= 3, side % 3 == 0, pixels.count == side * side else { return nil }
        let block = side / 3
        return (0..<9).compactMap { k in
            let row = k / 3, column = k % 3
            let part = (row * block..<(row + 1) * block).flatMap { y in
                (column * block..<(column + 1) * block).map { pixels[y * side + $0] }
            }
            return average(part).map {
                wash($0, tone: row == 2 ? nowPlayingFloorTone : nowPlayingTone, inks: nowPlayingInks, relative: true)
            }
        }
    }

    private static func rgb(_ p: Tint.Pixel) -> Tint.RGB {
        Tint.RGB(r: Float(p.r) / 255, g: Float(p.g) / 255, b: Float(p.b) / 255)
    }

    private static func average(_ pixels: [Tint.Pixel]) -> Tint.RGB? {
        guard !pixels.isEmpty else { return nil }
        let n = Float(pixels.count) * 255
        return Tint.RGB(r: pixels.reduce(0) { $0 + Float($1.r) } / n, g: pixels.reduce(0) { $0 + Float($1.g) } / n,
                        b: pixels.reduce(0) { $0 + Float($1.b) } / n)
    }
}
