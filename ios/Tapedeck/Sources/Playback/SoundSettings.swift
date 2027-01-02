import Foundation
import Observation
import TapeDeckKit

/// Observable sound, equalizer, crossfade, volume normalization, and audiobook playback settings backed by `UserDefaults`.
/// Views bind directly to `SoundSettings.shared`; `Player` and `MusicEngine` observe changes live.
@MainActor @Observable
final class SoundSettings {
    static let shared = SoundSettings()
    static let didChangeNotification = Notification.Name("tapedeck.soundSettingsDidChange")

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var suppressNotifications = false
    /// Optional direct callback invoked on the main actor after any setting changes.
    @ObservationIgnored var onChange: (() -> Void)?

    var gapless: Bool {
        didSet {
            guard !suppressNotifications, gapless != oldValue else { return }
            defaults.set(gapless, forKey: PlaybackSettings.gapless)
            notifyChanged()
        }
    }

    var crossfadeSeconds: Int {
        didSet {
            let clamped = min(max(crossfadeSeconds, CrossfadeRules.range.lowerBound), CrossfadeRules.range.upperBound)
            if clamped != crossfadeSeconds { crossfadeSeconds = clamped; return }
            guard !suppressNotifications, crossfadeSeconds != oldValue else { return }
            defaults.set(crossfadeSeconds, forKey: PlaybackSettings.crossfadeSeconds)
            notifyChanged()
        }
    }

    var crossfadeSilenceTrim: Bool {
        didSet {
            guard !suppressNotifications, crossfadeSilenceTrim != oldValue else { return }
            defaults.set(crossfadeSilenceTrim, forKey: PlaybackSettings.crossfadeSilenceTrim)
            notifyChanged()
        }
    }

    var crossfadeSilenceDb: Float {
        didSet {
            let sanitized = CrossfadeSilencePolicy.sanitizeLevelDb(crossfadeSilenceDb)
            if sanitized != crossfadeSilenceDb { crossfadeSilenceDb = sanitized; return }
            guard !suppressNotifications, crossfadeSilenceDb != oldValue else { return }
            defaults.set(Double(crossfadeSilenceDb), forKey: PlaybackSettings.crossfadeSilenceDb)
            notifyChanged()
        }
    }

    var volumeNormalization: Bool {
        didSet {
            guard !suppressNotifications, volumeNormalization != oldValue else { return }
            defaults.set(volumeNormalization, forKey: PlaybackSettings.volumeNormalization)
            notifyChanged()
        }
    }

    var eqEnabled: Bool {
        didSet {
            guard !suppressNotifications, eqEnabled != oldValue else { return }
            defaults.set(eqEnabled, forKey: PlaybackSettings.eqEnabled)
            notifyChanged()
        }
    }

    var eqPreset: String {
        didSet {
            guard !suppressNotifications, eqPreset != oldValue else { return }
            defaults.set(eqPreset, forKey: PlaybackSettings.eqPreset)
            notifyChanged()
        }
    }

    var eqBands: [Float] {
        didSet {
            let sanitized = EqualizerPreset.sanitizeBands(eqBands)
            if sanitized != eqBands { eqBands = sanitized; return }
            guard !suppressNotifications, eqBands != oldValue else { return }
            defaults.set(eqBands.map(Double.init), forKey: PlaybackSettings.eqBands)
            notifyChanged()
        }
    }

    var eqPreampDb: Float {
        didSet {
            let sanitized = EqualizerPreset.sanitizePreamp(eqPreampDb)
            if sanitized != eqPreampDb { eqPreampDb = sanitized; return }
            guard !suppressNotifications, eqPreampDb != oldValue else { return }
            defaults.set(Double(eqPreampDb), forKey: PlaybackSettings.eqPreampDb)
            notifyChanged()
        }
    }

    var audiobookRewindSeconds: Int {
        didSet {
            let clamped = min(max(audiobookRewindSeconds, PlaybackSettings.audiobookRewindRange.lowerBound),
                              PlaybackSettings.audiobookRewindRange.upperBound)
            if clamped != audiobookRewindSeconds { audiobookRewindSeconds = clamped; return }
            guard !suppressNotifications, audiobookRewindSeconds != oldValue else { return }
            defaults.set(audiobookRewindSeconds, forKey: PlaybackSettings.audiobookRewindSeconds)
            notifyChanged()
        }
    }

    var audiobookForwardSeconds: Int {
        didSet {
            let clamped = min(max(audiobookForwardSeconds, PlaybackSettings.audiobookForwardRange.lowerBound),
                              PlaybackSettings.audiobookForwardRange.upperBound)
            if clamped != audiobookForwardSeconds { audiobookForwardSeconds = clamped; return }
            guard !suppressNotifications, audiobookForwardSeconds != oldValue else { return }
            defaults.set(audiobookForwardSeconds, forKey: PlaybackSettings.audiobookForwardSeconds)
            notifyChanged()
        }
    }

    var audiobookRewindOnResume: Bool {
        didSet {
            guard !suppressNotifications, audiobookRewindOnResume != oldValue else { return }
            defaults.set(audiobookRewindOnResume, forKey: PlaybackSettings.audiobookRewindOnResume)
            notifyChanged()
        }
    }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        self.suppressNotifications = true
        self.gapless = PlaybackSettings.isGapless(defaults)
        self.crossfadeSeconds = PlaybackSettings.crossfade(defaults)
        self.crossfadeSilenceTrim = PlaybackSettings.crossfadeSilenceTrim(defaults)
        self.crossfadeSilenceDb = PlaybackSettings.crossfadeSilenceDb(defaults)
        self.volumeNormalization = PlaybackSettings.volumeNormalization(defaults)
        self.eqEnabled = PlaybackSettings.eqEnabled(defaults)
        self.eqPreset = PlaybackSettings.eqPreset(defaults)
        self.eqBands = PlaybackSettings.eqBands(defaults)
        self.eqPreampDb = PlaybackSettings.eqPreampDb(defaults)
        self.audiobookRewindSeconds = PlaybackSettings.audiobookRewindSeconds(defaults)
        self.audiobookForwardSeconds = PlaybackSettings.audiobookForwardSeconds(defaults)
        self.audiobookRewindOnResume = PlaybackSettings.audiobookRewindOnResume(defaults)
        self.suppressNotifications = false
    }

    /// Snapshot of the currently configured equalizer curve.
    var currentEqualizerPreset: EqualizerPreset {
        EqualizerPreset(id: eqPreset.lowercased().replacingOccurrences(of: " ", with: "-"),
                        name: eqPreset,
                        bandGainsDb: eqBands,
                        preampDb: eqPreampDb)
    }

    /// Applies a built-in or custom equalizer preset atomically with a single live update.
    func applyPreset(_ preset: EqualizerPreset) {
        batchUpdate {
            eqPreset = preset.name
            eqBands = EqualizerPreset.sanitizeBands(preset.bandGainsDb)
            eqPreampDb = EqualizerPreset.sanitizePreamp(preset.preampDb)
            defaults.set(eqPreset, forKey: PlaybackSettings.eqPreset)
            defaults.set(eqBands.map(Double.init), forKey: PlaybackSettings.eqBands)
            defaults.set(Double(eqPreampDb), forKey: PlaybackSettings.eqPreampDb)
        }
    }

    /// Adjusts a single equalizer band slider (`0..<18`) and updates the preset label to `"Custom"` (or matching built-in name).
    func setBand(_ index: Int, gainDb: Float) {
        guard (0..<EqualizerPreset.bandCount).contains(index) else { return }
        let clamped = gainDb.isFinite ? min(max(gainDb, EqualizerPreset.minGainDb), EqualizerPreset.maxGainDb) : 0
        var updated = eqBands
        if updated.count != EqualizerPreset.bandCount {
            updated = EqualizerPreset.sanitizeBands(updated)
        }
        updated[index] = clamped
        let matched = EqualizerPreset.builtIn.first { $0.bandGainsDb == updated && $0.preampDb == eqPreampDb }?.name ?? "Custom"
        batchUpdate {
            eqBands = updated
            eqPreset = matched
            defaults.set(eqBands.map(Double.init), forKey: PlaybackSettings.eqBands)
            defaults.set(eqPreset, forKey: PlaybackSettings.eqPreset)
        }
    }

    /// Resets all 18 bands and preamp to `Flat`.
    func resetEqualizer() {
        applyPreset(.flat)
    }

    private func batchUpdate(_ work: () -> Void) {
        suppressNotifications = true
        work()
        suppressNotifications = false
        notifyChanged()
    }

    private func notifyChanged() {
        onChange?()
        NotificationCenter.default.post(name: Self.didChangeNotification, object: self)
    }
}
