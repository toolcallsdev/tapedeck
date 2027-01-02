import SwiftUI
import TapeDeckKit

/// Sound and playback: the equalizer, loudness, what happens between two songs, how books skip, and the streamed songs
/// kept on this iPhone. Every control is bound to `SoundSettings`, which the player follows as it changes.
struct SoundSettingsPage: View {
    @Environment(Router.self) private var router
    @Environment(Player.self) private var player
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var sound = SoundSettings.shared
    @AppStorage(PlaybackSettings.cacheLimitMB) private var cacheMB = CacheRules.defaultLimitMB
    @State private var clearing = false

    private static let steps = [5, 10, 15, 30, 45, 60]
    private static let sizes = [0, 256, 512, 1024, 2048]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                soundSection
                betweenSection
                booksSection
                cacheSection
            }
            .padding(.horizontal, DS.inset)
            .padding(.top, 8)
            .padding(.bottom, 24)
            .animation(reduceMotion ? nil : .snappy(duration: 0.25), value: sound.crossfadeSeconds > 0)
            .animation(reduceMotion ? nil : .snappy(duration: 0.25), value: sound.crossfadeSilenceTrim)
        }
        .bottomForScreenshot()
        .background(DS.bg)
        .confirmationDialog("Clear the songs kept from streaming?", isPresented: $clearing, titleVisibility: .visible) {
            Button("Clear cache", role: .destructive) { StreamCache.shared.clear(protected: inUse) }
        } message: {
            Text("This frees \(OfflineSize.text(StreamCache.shared.totalBytes)). Your downloads stay.")
        }
    }

    // MARK: sound

    private var soundSection: some View {
        SettingsSection(title: "Sound", line: "Volume normalization uses the loudness written in a song. A song without it plays as it is.") {
            SettingsBox {
                Button { Haptic.light(); router.accountPath.append(.equalizer) } label: {
                    SettingsRow(symbol: "slider.vertical.3", title: "Equalizer") {
                        HStack(spacing: 6) {
                            SettingsValue(sound.eqEnabled ? sound.eqPreset : "Off")
                            Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold)).foregroundStyle(DS.text3)
                        }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(SettingsRowPress())
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("sound-equalizer")
                SettingsRule()
                SettingsSwitch(symbol: "speaker.wave.2.fill", title: "Volume normalization",
                               line: "Reduce loudness differences between songs", isOn: $sound.volumeNormalization, id: "sound-normalization")
            }
        }
    }

    // MARK: between songs

    private var betweenSection: some View {
        let fades = sound.crossfadeSeconds > 0
        return SettingsSection(title: "Between songs", line: !fades
            ? "Crossfade plays the end of one song over the start of the next."
            : sound.crossfadeSilenceTrim
                ? "Silence is found in songs kept on this iPhone. Crossfade is off on AirPlay."
                : "Crossfade is off on AirPlay.") {
            SettingsBox {
                SettingsSwitch(symbol: "infinity", title: "Gapless playback", line: "No pause between songs", isOn: $sound.gapless, id: "sound-gapless")
                SettingsRule()
                SettingsSlider(symbol: "point.topleft.down.to.point.bottomright.curvepath", title: "Crossfade",
                               value: fades ? "\(sound.crossfadeSeconds) s" : "Off",
                               spoken: fades ? "\(sound.crossfadeSeconds) seconds" : "Off",
                               amount: Binding(get: { Double(sound.crossfadeSeconds) }, set: { sound.crossfadeSeconds = Int($0.rounded()) }),
                               range: 0...12, step: 1, id: "sound-crossfade")
                if fades {
                    Group {
                        SettingsRule()
                        SettingsSwitch(symbol: "scissors", title: "Trim silence", line: "Fade where the music ends, not where the file does",
                                       isOn: $sound.crossfadeSilenceTrim, id: "sound-trim")
                        if sound.crossfadeSilenceTrim {
                            SettingsRule()
                            SettingsSlider(symbol: "waveform.path", title: "Silence level", value: "\u{2212}\(Int(-sound.crossfadeSilenceDb)) dB",
                                           spoken: "minus \(Int(-sound.crossfadeSilenceDb)) decibels",
                                           amount: Binding(get: { Double(sound.crossfadeSilenceDb) }, set: { sound.crossfadeSilenceDb = Float($0) }),
                                           range: -100 ... -60, step: 5, id: "sound-silence")
                        }
                    }
                    .transition(.opacity)
                }
            }
        }
    }

    // MARK: audiobooks

    private var booksSection: some View {
        SettingsSection(title: "Audiobooks and podcasts") {
            SettingsBox {
                SettingsSwitch(symbol: "arrow.uturn.backward", title: "Rewind when resuming",
                               line: "Go back by the rewind amount when continuing a book", isOn: $sound.audiobookRewindOnResume, id: "sound-book-resume")
                SettingsRule()
                SettingsChoice(symbol: "gobackward", title: "Rewind", options: Self.including(sound.audiobookRewindSeconds, in: Self.steps),
                               label: { "\($0) s" }, spoken: { "\($0) seconds" }, selection: $sound.audiobookRewindSeconds, id: "sound-book-back")
                SettingsRule()
                SettingsChoice(symbol: "goforward", title: "Forward", options: Self.including(sound.audiobookForwardSeconds, in: Self.steps),
                               label: { "\($0) s" }, spoken: { "\($0) seconds" }, selection: $sound.audiobookForwardSeconds, id: "sound-book-forward")
            }
        }
    }

    // MARK: the stream cache

    /// The song playing and the one after it: their files are open.
    private var inUse: Set<String> { Set([player.queue.current?.videoId, player.queue.next?.videoId].compactMap { $0 }) }

    private var cacheSection: some View {
        let used = StreamCache.shared.totalBytes
        return SettingsSection(title: "Offline stream cache",
                               line: "Keeps songs you stream, over Wi-Fi, so they play again without the network. The least recently played go first.") {
            SettingsBox {
                SettingsChoice(symbol: "internaldrive", title: "Keep up to", options: Self.including(cacheMB, in: Self.sizes),
                               label: Self.size, spoken: Self.size, selection: $cacheMB, id: "sound-cache-size")
                    .onChange(of: cacheMB) { _, now in StreamCache.shared.enforceLimit(now, protected: inUse) }
                SettingsRule()
                SettingsRow(symbol: "chart.pie.fill", title: "In use") { SettingsValue(used == 0 ? "Nothing" : OfflineSize.text(used)) }
                    .accessibilityElement(children: .combine)
                SettingsRule()
                SettingsAction(symbol: "trash", title: "Clear cache", kind: .destructive) { clearing = true }
                    .disabled(used == 0)
                    .accessibilityIdentifier("sound-cache-clear")
            }
        }
    }

    private static func size(_ mb: Int) -> String {
        mb == 0 ? "Off" : mb % 1024 == 0 ? "\(mb / 1024) GB" : "\(mb) MB"
    }

    /// The usual choices, and the one that is set when it is none of them, so the picker always shows what is true.
    private static func including(_ current: Int, in usual: [Int]) -> [Int] {
        usual.contains(current) ? usual : (usual + [current]).sorted()
    }
}
