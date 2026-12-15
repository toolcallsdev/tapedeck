import SwiftUI
import TapeDeckKit

/// Profile: who you are, this week's numbers, your recap (minutes, top artists and songs for this week, month or year),
/// your playlists and what you played last. A copy of the Mac app's `player/ui/src/view/profile.rs` in one column; the two shelves of cards scroll
/// sideways, as Discover's do, and the four numbers sit two by two.
struct ProfilePage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(BackroomsLink.self) private var backrooms: BackroomsLink?
    @State private var profile: Profile?
    @State private var error: String?
    @State private var notice: String?
    /// The display name being typed, while "Edit profile" is open.
    @State private var nameEdit: String?
    @State private var saving = false
    @FocusState private var nameFocused: Bool
    /// The recap's period (the Mac's `profile_period`), its answer, and why it failed.
    @State private var period = RecapPeriod.month
    @State private var recap: Recap?
    @State private var recapError: String?

    var body: some View {
        GeometryReader { geo in
            ScrollViewReader { proxy in
                ScrollView {
                    if let profile {
                        page(profile)
                    } else if let error {
                        Failure(message: error) {
                            self.error = nil
                            Task { await load() }
                        }
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, minHeight: geo.size.height)
                    } else {
                        ProfileUI.SkeletonRows()
                            .padding(.top, Th.titleTop390)
                            .padding(.horizontal, Th.pageInset390)
                    }
                }
                .refreshable { await load() }
                .onChange(of: profile == nil) { _, _ in scrollForScreenshot(proxy) }
            }
        }
        .task { await load() }
    }

    private func page(_ p: Profile) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            head(p)
                .padding(.top, Th.titleTop390)
                .padding(.horizontal, Th.pageInset390)
            if let notice {
                ProfileUI.Notice(message: notice).padding(.top, Th.s16).padding(.horizontal, Th.pageInset390)
            }
            if let backrooms, backrooms.status != nil {
                BackroomsSection(link: backrooms)
                    .padding(.top, Th.s24)
                    .padding(.horizontal, Th.pageInset390)
            }
            stats(p.stats)
                .padding(.top, Th.s24)
                .padding(.horizontal, Th.pageInset390)

            periodPicker
                .padding(.top, Th.s24)
                .padding(.horizontal, Th.pageInset390 - Th.s4)
            recapCard(p.stats)
                .padding(.top, Th.s12)
                .padding(.horizontal, Th.pageInset390)

            // Until the recap answers, this month's tops come from the profile.
            let label = recap?.label ?? period.label
            section("Top artists", label).padding(.top, Th.s28)
            topArtists(recap?.topArtists ?? (period == .month ? p.topArtists : []), label: label)
            section("Top songs", label).padding(.top, Th.s24)
            playedRows(recap?.topPlayed ?? (period == .month ? p.topSongs : []), ranked: true)
            section("Your playlists", PlayedWhen.plural(p.playlists.count, "playlist")).padding(.top, Th.s24).id("playlists")
            playlistCards(p.playlists)
            section("Recently played", "").padding(.top, Th.s24)
            playedRows(p.recent, ranked: false)

            Color.clear.frame(height: Th.s24)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    // MARK: who you are

    private func head(_ p: Profile) -> some View {
        HStack(alignment: .center, spacing: Th.profileHeadGap) {
            Text(Self.initial(p.displayName))
                .style(Th.avatarLgT, Th.accentInk)
                .frame(width: Th.avatarLg, height: Th.avatarLg)
                .background(Th.accent, in: Circle())
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 0) {
                if let name = nameEdit {
                    nameEditor(name)
                } else {
                    Text(p.displayName).style(Th.pageTitle390).lineLimit(2).accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("profile-name")
                    Text(Self.subtitle(p)).style(Th.body, Th.text2).fixedSize(horizontal: false, vertical: true)
                        .padding(.top, Th.s6)
                    ProfileUI.PillButton(icon: .pencil, label: "Edit profile") {
                        nameEdit = p.displayName
                        nameFocused = true
                    }
                    .padding(.top, Th.s14 - (Th.minTap - Th.buttonH) / 2)
                    .accessibilityIdentifier("profile-edit")
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func nameEditor(_ name: String) -> some View {
        let binding = Binding(get: { nameEdit ?? "" }, set: { nameEdit = $0 })
        let canSave = !name.trimmingCharacters(in: .whitespaces).isEmpty && !saving
        return VStack(alignment: .leading, spacing: 0) {
            TextField("", text: binding, prompt: Text("Display name").foregroundStyle(Th.text3))
                .font(Th.font(Th.body))
                .foregroundStyle(Th.text)
                .focused($nameFocused)
                .submitLabel(.done)
                .onSubmit { saveName() }
                .padding(.horizontal, Th.s12)
                .frame(minHeight: Th.minTap)
                .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rField))
                .overlay(RoundedRectangle(cornerRadius: Th.rField).strokeBorder(nameFocused ? Th.text : Th.line2, lineWidth: Th.lineW))
                .accessibilityLabel("Display name")
                .accessibilityIdentifier("profile-name-field")
            HStack(spacing: Th.s8) {
                ProfileUI.PillButton(label: "Save", kind: .primary, action: canSave ? { saveName() } : nil)
                ProfileUI.PillButton(label: "Cancel") { nameEdit = nil }
            }
            .padding(.top, Th.s8 - (Th.minTap - Th.buttonH) / 2)
        }
    }

    /// The person's initial, as the Mac's account button and Profile page show it.
    static func initial(_ name: String) -> String {
        name.trimmingCharacters(in: .whitespaces).first.map { String($0).uppercased() } ?? ""
    }

    /// "Owner of this Tapedeck · signed in on 1 other device · signs in as rowan".
    static func subtitle(_ p: Profile) -> String {
        var sub = p.owner ? "Owner of this Tapedeck" : "A person on this Tapedeck"
        // The server counts every device signed in with the password, and this iPhone is one of them.
        switch p.devices - 1 {
        case ...0: break
        case 1: sub += " · signed in on 1 other device"
        case let n: sub += " · signed in on \(n) other devices"
        }
        if let u = p.username, u != p.displayName { sub += " · signs in as \(u)" }
        return sub
    }

    // MARK: this week's numbers

    /// Four numbers in one box, split by hairlines.
    private func stats(_ s: ProfileStats) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                stat(s.minutesWeek, "Minutes this week")
                Th.line.frame(width: Th.lineW)
                stat(s.streakDays, s.streakDays == 1 ? "Day in a row" : "Days in a row")
            }
            .fixedSize(horizontal: false, vertical: true)
            Th.line.frame(height: Th.lineW)
            HStack(spacing: 0) {
                stat(s.playsWeek, "Songs played this week")
                Th.line.frame(width: Th.lineW)
                stat(s.downloads, "Songs downloaded")
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .background(Th.fill1)
        .clipShape(RoundedRectangle(cornerRadius: Th.rBox))
        .overlay(RoundedRectangle(cornerRadius: Th.rBox).strokeBorder(Th.line, lineWidth: Th.lineW))
    }

    private func stat(_ value: Int, _ label: String) -> some View {
        VStack(alignment: .leading, spacing: Th.s4) {
            Text(String(value)).style(Th.statT).lineLimit(1).minimumScaleFactor(0.6)
            Text(label).style(Th.label, Th.text2).fixedSize(horizontal: false, vertical: true)
        }
        .padding(.vertical, Th.s16)
        .padding(.horizontal, Th.statPadX)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .accessibilityElement(children: .combine)
    }

    // MARK: sections

    /// "Top artists  This month": a section title with its quiet subtitle, 12 below.
    private func section(_ title: String, _ sub: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Th.shelfTitleGap) {
            Text(title).style(Th.section).accessibilityAddTraits(.isHeader)
            if !sub.isEmpty { Text(sub).style(Th.secondary, Th.text2).lineLimit(1) }
        }
        .padding(.horizontal, Th.pageInset390)
        .padding(.bottom, Th.s12)
    }

    // MARK: the recap

    /// This week, this month, this year (the Mac's period chips).
    private var periodPicker: some View {
        HStack(spacing: Th.s8) {
            ForEach(RecapPeriod.allCases, id: \.self) { p in
                Button {
                    guard period != p else { return }
                    period = p
                    recap = nil
                    recapError = nil
                    Task { await loadRecap() }
                } label: { ChoicePill(label: p.label, on: period == p) }
                .buttonStyle(.plain)
                .accessibilityAddTraits(period == p ? .isSelected : [])
                .accessibilityIdentifier("recap-\(p.rawValue)")
            }
            Spacer(minLength: 0)
        }
    }

    /// The period's minutes as one big number, and a line that says what it means (the Mac's `wrap_card`).
    private func recapCard(_ stats: ProfileStats) -> some View {
        let soft = Th.accentInk.opacity(0.72)
        return VStack(alignment: .leading, spacing: 0) {
            if let recap, recap.plays == 0 {
                Text(recap.label).style(Th.label, soft)
                Text("Nothing played yet").style(Th.section, Th.accentInk).padding(.top, Th.s12)
                Text("Songs you play \(period == .week ? "this week" : period == .month ? "this month" : "this year") count here.")
                    .style(Th.secondary, soft).padding(.top, Th.s8)
            } else if let recap {
                Text(recap.label).style(Th.label, soft)
                Text(recap.minutes.formatted()).style(Th.recapNum, Th.accentInk).lineLimit(1).minimumScaleFactor(0.5)
                    .padding(.top, Th.s8)
                Text(recap.minutes == 1 ? "minute listened" : "minutes listened").style(Th.section, Th.accentInk)
                Text(recap.line(streak: period == .week ? stats.streakDays : 0)).style(Th.secondary, soft)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, Th.s14)
            } else if let recapError {
                Text("Your numbers didn't load").style(Th.section, Th.accentInk)
                Text(recapError).style(Th.secondary, soft).padding(.top, Th.s8)
                Button {
                    self.recapError = nil
                    Task { await loadRecap() }
                } label: {
                    Text("Retry").style(Th.button, Th.accentInk).frame(minHeight: Th.minTap)
                }
                .buttonStyle(.plain)
                .padding(.top, Th.s4)
            } else {
                Text("Counting your minutes\u{2026}").style(Th.section, soft)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(Th.s20)
        .background(Th.accent, in: RoundedRectangle(cornerRadius: Th.rBox))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("recap-card")
    }

    @ViewBuilder private func topArtists(_ artists: [TopArtist], label: String) -> some View {
        if artists.isEmpty {
            ProfileUI.Empty(icon: .musicNotes, title: "No plays yet", line: "Artists you play most \(label.lowercased()) show here.")
                .padding(.vertical, Th.s12)
        } else {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: Th.s12) {
                    ForEach(artists, id: \.self) { a in
                        VStack(spacing: 0) {
                            Cover(url: a.cover, px: 320, size: Th.profileArtist, radius: Th.profileArtist / 2)
                            Text(a.name).style(Th.label).lineLimit(1).padding(.top, Th.s8)
                            Text(PlayedWhen.plural(a.plays, "play")).style(Th.secondarySm, Th.text2).lineLimit(1)
                        }
                        .frame(width: Th.profileArtist)
                        .accessibilityElement(children: .combine)
                    }
                }
            }
            .contentMargins(.horizontal, Th.pageInset390, for: .scrollContent)
        }
    }

    @ViewBuilder private func playlistCards(_ lists: [PlaylistCard]) -> some View {
        if lists.isEmpty {
            ProfileUI.Empty(icon: .listChecks, title: "No playlists yet", line: "Playlists you make or import show here.")
                .padding(.vertical, Th.s12)
        } else {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: Th.s12) {
                    ForEach(lists) { p in
                        VStack(alignment: .leading, spacing: 0) {
                            Mosaic(covers: p.covers, size: Th.profilePlaylist)
                            Text(p.name).style(Th.title).lineLimit(1).padding(.top, Th.captionGap)
                            Text(PlayedWhen.plural(p.count, "song")).style(Th.secondary, Th.text2).lineLimit(1)
                        }
                        .frame(width: Th.profilePlaylist, alignment: .leading)
                        .accessibilityElement(children: .combine)
                    }
                }
            }
            .contentMargins(.horizontal, Th.pageInset390, for: .scrollContent)
        }
    }

    /// Top songs (with a number and plays) or recently played (with when).
    @ViewBuilder private func playedRows(_ songs: [PlayedTrack], ranked: Bool) -> some View {
        if songs.isEmpty {
            Text(ranked ? "Songs you play most show here." : "Nothing played yet.").style(Th.secondary, Th.text2)
                .padding(.horizontal, Th.pageInset390)
        } else {
            let now = Date().timeIntervalSince1970
            VStack(spacing: 0) {
                ForEach(Array(songs.enumerated()), id: \.offset) { i, s in
                    HStack(spacing: Th.s12) {
                        if ranked { Text(String(i + 1)).style(Th.num, Th.text2).frame(width: Th.s16, alignment: .leading) }
                        ProfileUI.PlayedRow(cover: s.track.cover, title: s.track.title, artist: s.track.artistLine,
                                            playing: s.track.videoId != nil && player.current?.videoId == s.track.videoId) {
                            Text(ranked ? PlayedWhen.plural(s.plays, "play") : PlayedWhen.agoLabel(now - s.ts))
                                .style(Th.secondary, Th.text2).lineLimit(1)
                        }
                    }
                    .padding(.horizontal, Th.pageInset390)
                    .accessibilityElement(children: .combine)
                    .playsOnTap(ShelfQueue.playable(s.track)) { play(songs, at: i) }
                }
            }
        }
    }

    private func play(_ songs: [PlayedTrack], at i: Int) {
        guard let client = session.client else { return }
        player.play(songs.map(\.track), at: i, client: client)
    }

    // MARK: the server

    private func load() async {
        #if DEBUG
        if let feed = session.demoFeed {
            profile = ProfileDemo.profile(from: feed)
            await loadRecap()
            return
        }
        #endif
        guard let client = session.client else { return }
        await backrooms?.refresh()
        async let recapLoad: Void = loadRecap()
        do {
            profile = try await client.profile()
            error = nil
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            self.error = errorWords(error)
        }
        await recapLoad
    }

    /// The recap for `period`. An answer for a period no longer picked is dropped.
    private func loadRecap() async {
        let asked = period
        #if DEBUG
        if session.demoFeed != nil, let p = profile {
            recap = ProfileDemo.recap(asked, from: p)
            return
        }
        #endif
        guard let client = session.client else { return }
        do {
            let answer = try await client.recap(asked)
            if period == asked { recap = answer; recapError = nil }
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            if period == asked { recapError = errorWords(error) }
        }
    }

    private func saveName() {
        guard let typed = nameEdit?.trimmingCharacters(in: .whitespaces), !typed.isEmpty, !saving, let client = session.client else { return }
        saving = true
        nameFocused = false
        Task {
            defer { saving = false }
            #if DEBUG
            if session.demoFeed != nil { profile?.displayName = typed; nameEdit = nil; return }
            #endif
            do {
                profile?.displayName = try await client.setDisplayName(typed)
                nameEdit = nil
                notice = nil
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                notice = "Couldn't save the name: \(errorWords(error))"
            }
        }
    }

    /// Debug builds: `-TapedeckScrollTo playlists` shows the lower half of the page, for CI's screenshots.
    private func scrollForScreenshot(_ proxy: ScrollViewProxy) {
        #if DEBUG
        guard let target = DebugLaunch.value("-TapedeckScrollTo") else { return }
        Task {
            try? await Task.sleep(for: .milliseconds(300))
            proxy.scrollTo(target, anchor: .top)
        }
        #endif
    }
}

/// One cover, or four in a square when the playlist has them.
private struct Mosaic: View {
    let covers: [String]
    let size: CGFloat

    var body: some View {
        if covers.count < 4 {
            Cover(url: covers.first, px: 320, size: size, radius: Th.rShelfCover)
        } else {
            let half = size / 2
            VStack(spacing: 0) {
                HStack(spacing: 0) {
                    Cover(url: covers[0], px: 160, size: half, radius: 0)
                    Cover(url: covers[1], px: 160, size: half, radius: 0)
                }
                HStack(spacing: 0) {
                    Cover(url: covers[2], px: 160, size: half, radius: 0)
                    Cover(url: covers[3], px: 160, size: half, radius: 0)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: Th.rShelfCover))
            .accessibilityHidden(true)
        }
    }
}

/// The account's Backrooms link: who it shares as, with "Pause sharing" and "Disconnect", or the pairing code field.
private struct BackroomsSection: View {
    let link: BackroomsLink
    @Environment(\.openURL) private var openURL
    @FocusState private var codeFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Th.s8 - (Th.minTap - Th.buttonH) / 2) {
            VStack(alignment: .leading, spacing: Th.s4) {
                Text("Backrooms").style(Th.title).accessibilityAddTraits(.isHeader)
                Text(caption).style(Th.secondary, Th.text2).fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("backrooms-caption")
            }
            if let name = link.status?.username, link.status?.connected == true {
                connected(name)
            } else {
                pairing.padding(.top, (Th.minTap - Th.buttonH) / 2)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var caption: String {
        guard let s = link.status, s.connected, let name = s.username else {
            return "Get a code in Backrooms → Settings → Privacy → Connected Apps."
        }
        // The Mac app pauses the whole account. This iPhone can pause only what it plays itself.
        let suffix = s.paused ? " · Sharing paused in the Mac app" : link.pausedHere ? " · Sharing paused" : ""
        return "Connected as @\(name)\(suffix)"
    }

    private func connected(_ name: String) -> some View {
        HStack(spacing: Th.s8) {
            if link.status?.paused != true {
                ProfileUI.PillButton(label: link.pausedHere ? "Resume sharing" : "Pause sharing") { link.togglePause() }
                    .accessibilityIdentifier("backrooms-pause")
            }
            ProfileUI.PillButton(label: "Disconnect", kind: .ghostDanger, action: link.busy ? nil : { link.disconnect() })
                .accessibilityIdentifier("backrooms-disconnect")
        }
    }

    private var pairing: some View {
        @Bindable var link = link
        return HStack(spacing: Th.s8) {
            TextField("", text: $link.code, prompt: Text("Pairing code").foregroundStyle(Th.text3))
                .font(Th.font(Th.body))
                .foregroundStyle(Th.text)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .focused($codeFocused)
                .submitLabel(.go)
                .onSubmit { connect() }
                .padding(.horizontal, Th.s8)
                .frame(width: Th.pairCodeW)
                .frame(minHeight: Th.minTap)
                .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rField))
                .overlay(RoundedRectangle(cornerRadius: Th.rField).strokeBorder(codeFocused ? Th.text : Th.line2, lineWidth: Th.lineW))
                .accessibilityLabel("Pairing code")
                .accessibilityIdentifier("backrooms-code")
            ProfileUI.PillButton(label: link.pairing ? "Connecting…" : "Connect", kind: .primary, small: true,
                                 action: link.pairing ? nil : { connect() })
                .accessibilityIdentifier("backrooms-connect")
        }
    }

    private func connect() {
        codeFocused = false
        link.connect { openURL($0) }
    }
}
