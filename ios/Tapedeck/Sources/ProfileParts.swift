import SwiftUI
import TapeDeckKit

/// The parts Profile, History and Privacy share, each a copy of a Mac app part (`player/ui/src/widgets.rs`,
/// `view/parts.rs`, `view/settings.rs`). They sit in one namespace so no other page's parts can clash with them.
enum ProfileUI {
    /// A Phosphor icon at `size` points.
    struct Ico: View {
        let icon: ProfileIcon
        var size: CGFloat = Th.icon
        var color: Color = Th.text

        init(_ icon: ProfileIcon, size: CGFloat = Th.icon, color: Color = Th.text) {
            self.icon = icon; self.size = size; self.color = color
        }

        var body: some View {
            Text(String(icon.rawValue)).font(.custom("Phosphor", fixedSize: size)).foregroundStyle(color).accessibilityHidden(true)
        }
    }

    /// `page_head` on the 390 pt frame: the page title with its tools on the same line, and the line under it.
    struct PageHead<Tools: View>: View {
        let title: String
        let sub: String
        @ViewBuilder let tools: Tools

        var body: some View {
            VStack(alignment: .leading, spacing: Th.s4) {
                HStack(alignment: .center, spacing: Th.s8) {
                    Text(title).style(Th.pageTitle390).lineLimit(1).accessibilityAddTraits(.isHeader)
                    Spacer(minLength: 0)
                    tools
                }
                Text(sub).style(Th.bodySm, Th.text3).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.top, Th.titleTop390)
            .padding(.bottom, Th.titleGap390)
            .padding(.horizontal, Th.pageInset390)
        }
    }

    enum PillKind { case primary, secondary, ghost, ghostDanger }

    /// Pill button (`.btn`), 32 pt high or 28 when `small`, in a 44 pt tap target. No action draws it disabled.
    struct PillButton: View {
        var icon: ProfileIcon?
        let label: String
        var kind: PillKind = .ghost
        var small = false
        let action: (() -> Void)?

        var body: some View {
            let ink = kind == .primary ? Th.inverse : kind == .ghostDanger ? Th.danger : Th.text
            Button { action?() } label: {
                HStack(spacing: Th.hintGap) {
                    if let icon { Ico(icon, size: Th.iconXs, color: ink) }
                    Text(label).style(small ? Th.buttonSm : Th.button, ink).lineLimit(1)
                }
            }
            .buttonStyle(PillStyle(kind: kind, small: small))
            .disabled(action == nil)
        }
    }

    struct PillStyle: ButtonStyle {
        let kind: PillKind
        let small: Bool
        @Environment(\.isEnabled) private var enabled

        func makeBody(configuration: Configuration) -> some View {
            let ghost = kind == .ghost || kind == .ghostDanger
            configuration.label
                .padding(.horizontal, small ? Th.pillPadSm : Th.pillPad)
                .frame(minHeight: small ? Th.buttonSmH : Th.buttonH)
                .background(fill(pressed: configuration.isPressed), in: Capsule())
                .overlay(Capsule().strokeBorder(ghost ? Th.line2 : .clear, lineWidth: Th.lineW))
                .opacity(enabled ? 1 : Th.disabled)
                .frame(minHeight: Th.minTap)
                .contentShape(Rectangle())
        }

        private func fill(pressed: Bool) -> Color {
            switch kind {
            case .primary: return pressed ? Th.text.opacity(1 - Th.pressedMix) : Th.text
            case .secondary: return pressed ? Th.fill3 : Th.fill2
            case .ghost, .ghostDanger: return pressed ? Th.fill3 : .clear
            }
        }
    }

    /// `.sect`: a section title (17 / 600), an optional line under it, then the body 12 pt below.
    struct Sect<Content: View>: View {
        let title: String
        var line: String?
        @ViewBuilder let content: Content

        var body: some View {
            VStack(alignment: .leading, spacing: 0) {
                Text(title).style(Th.section).accessibilityAddTraits(.isHeader)
                if let line {
                    Text(line).style(Th.secondary, Th.text3).fixedSize(horizontal: false, vertical: true).padding(.top, Th.sectLineGap)
                }
                content.padding(.top, Th.s12)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.bottom, Th.sectionGap)
        }
    }

    /// `.box`: `fill-1` with a `line` border. Put a `Rule` between its rows.
    struct Box<Content: View>: View {
        @ViewBuilder let content: Content

        var body: some View {
            VStack(spacing: 0) { content }
                .frame(maxWidth: .infinity)
                .background(Th.fill1)
                .clipShape(RoundedRectangle(cornerRadius: Th.rBox))
                .overlay(RoundedRectangle(cornerRadius: Th.rBox).strokeBorder(Th.line, lineWidth: Th.lineW))
        }
    }

    /// A 1 pt `line`.
    struct Rule: View {
        var body: some View { Th.line.frame(height: Th.lineW).accessibilityHidden(true) }
    }

    /// `.set`: at least 56 pt, an icon (18, in 20), a title and an optional line, the control on the right.
    struct SetRow<Right: View>: View {
        let icon: ProfileIcon
        let title: String
        var line: String?
        @ViewBuilder let right: Right

        var body: some View {
            HStack(spacing: Th.s14) {
                Ico(icon, size: Th.icon, color: Th.text2).frame(width: Th.settingsIconW)
                VStack(alignment: .leading, spacing: 0) {
                    Text(title).style(Th.title).lineLimit(1)
                    if let line { Text(line).style(Th.secondary, Th.text3).lineLimit(3) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                right
            }
            .padding(.vertical, Th.settingsPadY)
            .padding(.horizontal, Th.settingsPadX)
            .frame(minHeight: Th.settingsRow)
        }
    }

    /// 36 x 22 switch (`.tog`): accent track and white knob when on, `fill-3` when off. No action draws it
    /// read-only (40%).
    struct Switch: View {
        let on: Bool
        let label: String
        let action: (() -> Void)?

        var body: some View {
            let a = action == nil ? Th.disabled : 1
            Button { action?() } label: {
                Capsule().fill((on ? Th.accent : Th.fill3).opacity(a))
                    .frame(width: Th.toggleW, height: Th.toggleH)
                    .overlay(alignment: on ? .trailing : .leading) {
                        Circle().fill((on ? Th.knobOn : Th.text).opacity(a))
                            .frame(width: Th.toggleKnob, height: Th.toggleKnob)
                            .padding((Th.toggleH - Th.toggleKnob) / 2)
                    }
                    .frame(minWidth: Th.minTap, minHeight: Th.minTap)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(action == nil)
            // The 44 pt tap target reaches past the 36 pt track without moving it.
            .padding(.horizontal, -(Th.minTap - Th.toggleW) / 2)
            .accessibilityLabel(label)
            .accessibilityValue(on ? "On" : "Off")
            .accessibilityAddTraits(.isToggle)
        }
    }

    /// Segmented control (`.seg`): the chosen option on `fill-3`. No `pick` draws it read-only.
    struct Segmented: View {
        let options: [String]
        let chosen: Int
        let pick: ((Int) -> Void)?

        var body: some View {
            // Each option's tap target reaches 44 pt without making the control taller than the Mac's.
            let reach = max(0, (Th.minTap - Th.buttonSmH) / 2)
            HStack(spacing: 0) {
                ForEach(Array(options.enumerated()), id: \.offset) { i, label in
                    Button { pick?(i) } label: {
                        Text(label).style(Th.buttonSm, i == chosen ? Th.text : Th.text2).lineLimit(1)
                            .padding(.vertical, Th.segmentPadY)
                            .padding(.horizontal, Th.s12)
                            .background(i == chosen ? Th.fill3 : .clear, in: RoundedRectangle(cornerRadius: Th.rSegment))
                            .padding(.vertical, reach)
                            .contentShape(Rectangle())
                            .padding(.vertical, -reach)
                    }
                    .buttonStyle(.plain)
                    .disabled(pick == nil)
                    .accessibilityAddTraits(i == chosen ? .isSelected : [])
                }
            }
            .padding(Th.s2)
            .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rIconButton))
            .overlay(RoundedRectangle(cornerRadius: Th.rIconButton).strokeBorder(Th.line, lineWidth: Th.lineW))
            .opacity(pick == nil ? Th.disabled : 1)
            .fixedSize()
        }
    }

    /// `.chip` in one of the four tones.
    struct ToneChip: View {
        let label: String
        var tone: HistoryEntry.Tone = .plain

        var body: some View {
            switch tone {
            case .plain: Chip(icon: nil, label: label, ink: Th.text2, fill: Th.fill2)
            case .ok: Chip(icon: nil, label: label, ink: Th.accent, fill: Th.accent.opacity(Th.chipAlpha))
            case .bad: Chip(icon: nil, label: label, ink: Th.danger, fill: Th.danger.opacity(Th.chipAlpha))
            case .warn: Chip(icon: nil, label: label, ink: Th.warn, fill: Th.warn.opacity(Th.chipAlpha))
            }
        }
    }

    /// `.empty`: an icon, a title and one sentence, centred.
    struct Empty: View {
        let icon: ProfileIcon
        let title: String
        let line: String

        var body: some View {
            VStack(spacing: 0) {
                Ico(icon, size: Th.iconEmpty, color: Th.text3)
                Text(title).style(Th.emptyTitle).multilineTextAlignment(.center).padding(.top, Th.emptyIconGap)
                Text(line).style(Th.bodySm, Th.text3).multilineTextAlignment(.center)
                    .frame(maxWidth: Th.emptyLineW).padding(.top, Th.emptyGap)
            }
            .frame(maxWidth: .infinity)
            .padding(.horizontal, Th.pageInset390)
            .accessibilityElement(children: .combine)
        }
    }

    /// Why a change did not stick (`.banner`): the Mac app says these in a toast.
    struct Notice: View {
        let message: String

        var body: some View {
            HStack(alignment: .center, spacing: Th.bannerGap) {
                Ico(.warning, size: Th.icon, color: Th.warn)
                Text(message).style(Th.button, Th.warn).frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.leading, Th.bannerPadL).padding(.trailing, Th.bannerPadR).padding(.vertical, Th.s12)
            .frame(minHeight: Th.bannerH)
            .background(Th.bannerBg, in: RoundedRectangle(cornerRadius: Th.rBanner))
            .overlay(RoundedRectangle(cornerRadius: Th.rBanner).strokeBorder(Th.bannerLine, lineWidth: Th.lineW))
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("page-notice")
        }
    }

    /// Loading: rows of a cover and two lines, pulsing 1 → 0.6 → 1 like Discover's.
    struct SkeletonRows: View {
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        @State private var low = false
        let count: Int

        init(count: Int = Th.skelRows) { self.count = count }

        var body: some View {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(0..<count, id: \.self) { k in
                    HStack(spacing: Th.s12) {
                        Skel(w: Th.coverRow390, h: Th.coverRow390, r: Th.rCoverMd)
                        VStack(alignment: .leading, spacing: Th.s6) {
                            Skel(w: Th.skelLine1 - CGFloat(k % 3) * Th.skelLineStep, h: Th.skelLine1H)
                            Skel(w: Th.skelLine2, h: Th.skelLine2H)
                        }
                    }
                    .frame(height: Th.quickRow390)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .opacity(low ? Th.skeletonLow : 1)
            .onAppear {
                guard !reduceMotion else { return }
                withAnimation(.easeInOut(duration: Th.motionSkeleton).repeatForever(autoreverses: true)) { low = true }
            }
            .accessibilityElement()
            .accessibilityLabel("Loading")
        }
    }

    /// A song row of these pages: a 44 pt cover, the title over the artists, and something on the right.
    struct PlayedRow<Right: View>: View {
        let cover: String?
        let title: String
        let artist: String
        var playing = false
        @ViewBuilder let right: Right

        var body: some View {
            HStack(spacing: Th.s12) {
                Cover(url: cover, px: 96, size: Th.coverRow390, radius: Th.rCoverMd)
                VStack(alignment: .leading, spacing: 0) {
                    Text(title).style(Th.title, playing ? Th.accent : Th.text).lineLimit(1)
                    if !artist.isEmpty { Text(artist).style(Th.secondary, Th.text2).lineLimit(1) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                right
            }
            .frame(minHeight: Th.quickRow390)
            .contentShape(Rectangle())
        }
    }

    /// What the server said, in words a person can read.
    static func words(_ error: Error) -> String {
        (error as? ClientError)?.errorDescription ?? error.localizedDescription
    }
}

#if DEBUG
/// Demo mode (`-TapedeckDemo`) has no server: these pages show the Mac app's recorded answers, read in place, and
/// songs from the recorded feed where no answer was recorded.
enum ProfileDemo {
    /// The word after a launch argument, e.g. `-TapedeckScrollTo playlists`.
    static func argument(_ name: String) -> String? {
        let args = ProcessInfo.processInfo.arguments
        guard let i = args.firstIndex(of: name), args.indices.contains(i + 1) else { return nil }
        return args[i + 1]
    }

    static func fixture<T: Decodable>(_ name: String, as: T.Type = T.self) -> T? {
        let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        guard let data = try? Data(contentsOf: repo.appendingPathComponent("player/core/tests/fixtures/\(name)")) else { return nil }
        return try? Client.decoder.decode(T.self, from: data)
    }

    static func profile(from feed: Feed) -> Profile {
        let all = feed.shelves.flatMap(\.items)
        let songs = all.filter { $0.kind == .song }
        let artists = all.filter { $0.kind == .artist }
        let albums = all.filter { $0.kind == .album }
        let now = Date().timeIntervalSince1970
        let plays = [38, 31, 27, 22, 19]
        let ago: [Double] = [36 * 60, 42 * 60, 3600, 4 * 3600, 30 * 3600]
        let covers = (albums + songs).compactMap(\.cover)
        return Profile(
            account: "demo", username: "demo", displayName: "rowan", owner: true, devices: 1,
            stats: ProfileStats(minutesWeek: 606, streakDays: 10, playsWeek: 158, downloads: 4),
            topArtists: artists.enumerated().map { TopArtist(name: $1.title, artistId: nil, cover: $1.cover, plays: plays[$0 % plays.count]) },
            topSongs: songs.enumerated().map { PlayedTrack(track: $1, plays: plays[$0 % plays.count]) },
            playlists: [PlaylistCard(id: "demo-1", name: "Sunday", count: 4, covers: Array(covers.prefix(4))),
                        PlaylistCard(id: "demo-2", name: "Late drive", count: 12, covers: Array(covers.dropFirst(1).prefix(1))),
                        PlaylistCard(id: "demo-3", name: "Chill", count: 201, covers: Array(covers.dropFirst(2).prefix(1)))],
            recent: songs.reversed().enumerated().map { PlayedTrack(track: $1, ts: now - ago[$0 % ago.count]) })
    }

    /// One rule of each kind, named after what the recorded feed holds.
    static func rules(from feed: Feed) -> [PrivateRule] {
        let all = feed.shelves.flatMap(\.items)
        let picks: [(String, Track?)] = [("artist", all.first { $0.kind == .artist }), ("album", all.first { $0.kind == .album }),
                                         ("song", all.first { $0.kind == .song })]
        let rules = picks.enumerated().compactMap { k, pick in
            pick.1.map { PrivateRule(id: k + 1, kind: pick.0, key: $0.title, label: $0.title) }
        }
        return rules.isEmpty ? fixture("private_public.json") ?? [] : rules
    }

    static func history(from feed: Feed) -> [HistoryEntry] {
        let songs = feed.shelves.flatMap(\.items).filter { $0.kind == .song }
        guard !songs.isEmpty else { return fixture("history_public.json") ?? [] }
        let now = Date().timeIntervalSince1970
        let events = ["play", "finish", "skip", "like", "play", "finish", "dislike", "play", "finish"]
        let ago: [Double] = [4 * 60, 9 * 60, 14 * 60, 15 * 60, 26 * 3600, 26.1 * 3600, 27 * 3600, 75 * 3600, 75.2 * 3600]
        return events.enumerated().map { k, event in
            let t = songs[k % songs.count]
            return HistoryEntry(id: 100 - k, ts: now - ago[k], videoId: t.videoId, title: t.title,
                                artist: t.artists.isEmpty ? nil : t.artistLine, album: t.album, cover: t.cover, event: event)
        }
    }
}
#endif
