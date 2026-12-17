#if DEBUG
import TapeDeckKit

extension Lyrics {
    /// Demo mode has no server: timed lyrics written for the screenshots (our own words). The demo clock stands at 2 s,
    /// so the third line is the sung one and a line shows above it.
    static let demo = Lyrics(source: "demo", synced: true, lines: [
        LyricLine(t: 0.0, text: "Static on the radio"),
        LyricLine(t: 0.9, text: "City lights are running slow"),
        LyricLine(t: 1.7, text: "Hold the tape and press rewind"),
        LyricLine(t: 6.0, text: "Every song I left behind"),
        LyricLine(t: 10.5, text: "Plays again when you are near"),
        LyricLine(t: 14.0, text: "Turn it up so I can hear"),
        LyricLine(t: 18.0, text: ""),
        LyricLine(t: 24.0, text: "Side B and the needle drops"),
        LyricLine(t: 28.0, text: "Spinning till the morning stops"),
        LyricLine(t: 32.0, text: "Hold the tape and press rewind"),
        LyricLine(t: 36.0, text: "Every song I left behind"),
    ])
}
#endif
