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
                        LoadingDots().padding(.top, 80)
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
                .padding(.top, DS.inset)
                .padding(.horizontal, DS.inset)
            if let notice {
                ProfileUI.Notice(message: notice).padding(.top, DS.inset).padding(.horizontal, DS.inset)
            }
            // Only the server's owner may link: whoever runs the server can read the link it keeps.
            if p.owner, let backrooms, backrooms.status != nil {
                BackroomsSection(link: backrooms)
                    .padding(.top, 28)
                    .padding(.horizontal, DS.inset)
            }
            section("Your listening", "").padding(.top, 28)
            stats(p.stats)
                .padding(.horizontal, DS.inset)

            periodPicker
                .padding(.top, 20)
            recapCard(p.stats)
                .padding(.top, 4)
                .padding(.horizontal, DS.inset)

            // Until the recap answers, this month's tops come from the profile.
            let label = recap?.label ?? period.label
            section("Top artists", label).padding(.top, 28)
            topArtists(recap?.topArtists ?? (period == .month ? p.topArtists : []), label: label)
            section("Top songs", label).padding(.top, 28)
            playedRows(recap?.topPlayed ?? (period == .month ? p.topSongs : []), ranked: true)
            section("Your playlists", PlayedWhen.plural(p.playlistCount, "playlist")).padding(.top, 28).id("playlists")
            playlistCards(p.playlists)
            section("Recently played", "").padding(.top, 28)
            playedRows(p.recent, ranked: false)

            Color.clear.frame(height: 24)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    // MARK: who you are

    /// Spotify's profile header: a big round avatar, the name at 28 bold, one plain line of numbers, an "Edit" pill.
    private func head(_ p: Profile) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 16) {
                Text(Self.initial(p.displayName))
                    .font(.system(size: 40, weight: .bold)).foregroundStyle(DS.onAccent)
                    .frame(width: Th.avatarLg, height: Th.avatarLg)
                    .background(DS.accent, in: Circle())
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    if let name = nameEdit {
                        nameEditor(name)
                    } else {
                        Text(p.displayName).font(DS.font(28, .bold, relativeTo: .title1)).foregroundStyle(DS.text)
                            .lineLimit(2).minimumScaleFactor(0.7)
                            .accessibilityAddTraits(.isHeader)
                            .accessibilityIdentifier("profile-name")
                        Text(Self.numbersLine(p.stats)).font(DS.rowSubtitle).foregroundStyle(DS.text2)
                            .lineLimit(1).minimumScaleFactor(0.85)
                        OutlinePill(label: "Edit") {
                            nameEdit = p.displayName
                            nameFocused = true
                        }
                        .padding(.vertical, -6)
                        .accessibilityIdentifier("profile-edit")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if nameEdit == nil {
                Text(Self.subtitle(p)).font(DS.caption).foregroundStyle(DS.text2)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func nameEditor(_ name: String) -> some View {
        let binding = Binding(get: { nameEdit ?? "" }, set: { nameEdit = $0 })
        let canSave = !name.trimmingCharacters(in: .whitespaces).isEmpty && !saving
        return VStack(alignment: .leading, spacing: 8) {
            TextField("", text: binding, prompt: Text("Display name").foregroundStyle(DS.text3))
                .font(DS.font(17, .regular, relativeTo: .body))
                .foregroundStyle(DS.text)
                .focused($nameFocused)
                .submitLabel(.done)
                .onSubmit { saveName() }
                .padding(.horizontal, 12)
                .frame(height: 48)
                .background(DS.card, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(nameFocused ? DS.text : .clear, lineWidth: 1))
                .accessibilityLabel("Display name")
                .accessibilityIdentifier("profile-name-field")
            HStack(spacing: 8) {
                Button("Save") { saveName() }
                    .buttonStyle(MintPill(fullWidth: false, height: 36))
                    .disabled(!canSave)
                    .accessibilityIdentifier("profile-name-save")
                OutlinePill(label: "Cancel") { nameEdit = nil }
                    .accessibilityIdentifier("profile-name-cancel")
            }
        }
    }

    /// The person's initial, as the Mac's account button and Profile page show it.
    static func initial(_ name: String) -> String {
        name.trimmingCharacters(in: .whitespaces).first.map { String($0).uppercased() } ?? ""
    }

    /// "606 min · 10 day streak": plain words under the name.
    static func numbersLine(_ s: ProfileStats) -> String {
        var line = "\(s.minutesWeek.formatted())\u{00A0}min"
        if s.streakDays > 0 { line += " · \(s.streakDays)\u{00A0}day\u{00A0}streak" }
        return line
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

    /// Four cards of big bold numbers, two by two, like the cards of a listening recap.
    private func stats(_ s: ProfileStats) -> some View {
        Grid(horizontalSpacing: 8, verticalSpacing: 8) {
            GridRow {
                stat("clock.fill", s.minutesWeek, "Minutes")
                stat("flame.fill", s.streakDays, "Day streak")
            }
            GridRow {
                stat("play.fill", s.playsWeek, "Plays")
                stat("arrow.down.circle.fill", s.downloads, "Downloads")
            }
        }
    }

    private func stat(_ symbol: String, _ value: Int, _ label: String) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Image(systemName: symbol).font(.system(size: 14, weight: .semibold)).foregroundStyle(DS.accent)
            Text(value.formatted()).font(DS.font(34, .heavy, relativeTo: .largeTitle)).foregroundStyle(DS.text)
                .lineLimit(1).minimumScaleFactor(0.6).padding(.top, 10)
            Text(label).font(DS.caption).foregroundStyle(DS.text2).lineLimit(1).padding(.top, 2)
        }
        .padding(16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(DS.elevated, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .accessibilityElement(children: .combine)
    }

    // MARK: sections

    /// "Top artists  This month": a 22 bold section title with its grey subtitle.
    private func section(_ title: String, _ sub: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(title).font(DS.sectionTitle).foregroundStyle(DS.text).accessibilityAddTraits(.isHeader)
            if !sub.isEmpty { Text(sub).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1) }
        }
        .padding(.horizontal, DS.inset)
        .padding(.bottom, 12)
    }

    // MARK: the recap

    /// This week, this month, this year (the Mac's period chips): Spotify's filter capsules, the picked one mint.
    private var periodPicker: some View {
        HStack(spacing: 8) {
            ForEach(RecapPeriod.allCases, id: \.self) { p in
                FilterChip(label: p.label, selected: period == p) {
                    guard period != p else { return }
                    period = p
                    recap = nil
                    recapError = nil
                    Task { await loadRecap() }
                }
                .accessibilityIdentifier("recap-\(p.rawValue)")
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, DS.inset)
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
        .background(Th.accent, in: RoundedRectangle(cornerRadius: DS.rSheet, style: .continuous))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("recap-card")
    }

    @ViewBuilder private func topArtists(_ artists: [TopArtist], label: String) -> some View {
        if artists.isEmpty {
            DSEmpty(symbol: "music.mic", title: "No plays yet", message: "Artists you play most \(label.lowercased()) show here.")
                .padding(.vertical, 12)
        } else {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: 16) {
                    ForEach(artists, id: \.self) { a in
                        VStack(spacing: 0) {
                            Cover(url: a.cover, px: 320, size: Th.profileArtist, radius: Th.profileArtist / 2)
                            Text(a.name).font(DS.font(14, .bold, relativeTo: .subheadline)).foregroundStyle(DS.text).lineLimit(1).padding(.top, 8)
                            Text(PlayedWhen.plural(a.plays, "play")).font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
                        }
                        .frame(width: Th.profileArtist)
                        .accessibilityElement(children: .combine)
                    }
                }
            }
            .contentMargins(.horizontal, DS.inset, for: .scrollContent)
        }
    }

    @ViewBuilder private func playlistCards(_ lists: [PlaylistCard]) -> some View {
        if lists.isEmpty {
            DSEmpty(symbol: "music.note.list", title: "No playlists yet", message: "Playlists you make or import show here.")
                .padding(.vertical, 12)
        } else {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: 16) {
                    ForEach(lists) { p in
                        VStack(alignment: .leading, spacing: 0) {
                            Mosaic(covers: p.covers, size: Th.profilePlaylist)
                            Text(p.name).font(DS.font(14, .bold, relativeTo: .subheadline)).foregroundStyle(DS.text).lineLimit(1).padding(.top, 8)
                            Text(PlayedWhen.plural(p.count, "song")).font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
                        }
                        .frame(width: Th.profilePlaylist, alignment: .leading)
                        .accessibilityElement(children: .combine)
                    }
                }
            }
            .contentMargins(.horizontal, DS.inset, for: .scrollContent)
        }
    }

    /// Top songs (with a number and plays) or recently played (with when).
    @ViewBuilder private func playedRows(_ songs: [PlayedTrack], ranked: Bool) -> some View {
        if songs.isEmpty {
            Text(ranked ? "Songs you play most show here." : "Nothing played yet.").font(DS.rowSubtitle).foregroundStyle(DS.text2)
                .padding(.horizontal, DS.inset)
        } else {
            let now = Date().timeIntervalSince1970
            VStack(spacing: 0) {
                ForEach(Array(songs.enumerated()), id: \.offset) { i, s in
                    HStack(spacing: 12) {
                        if ranked { Text(String(i + 1)).font(DS.font(16, .bold)).foregroundStyle(DS.text2).frame(width: 20, alignment: .leading) }
                        ProfileUI.PlayedRow(cover: s.track.cover, title: s.track.title, artist: s.track.artistLine,
                                            playing: s.track.videoId != nil && player.current?.videoId == s.track.videoId) {
                            Text(ranked ? PlayedWhen.plural(s.plays, "play") : PlayedWhen.agoLabel(now - s.ts))
                                .font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
                        }
                    }
                    .padding(.horizontal, DS.inset)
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

/// The account's Backrooms link, as a settings group: who it shares as, with "Pause sharing" and "Disconnect" as rows
/// (Disconnect in red, after asking), or the pairing code field and a Connect row.
private struct BackroomsSection: View {
    let link: BackroomsLink
    @Environment(\.openURL) private var openURL
    @FocusState private var codeFocused: Bool
    @State private var disconnectConfirm = false

    var body: some View {
        SettingsSection(title: "Backrooms", line: footer) {
            SettingsBox {
                if let name = link.status?.username, link.status?.connected == true {
                    connected(name)
                } else {
                    pairing
                }
            }
        }
        .padding(.bottom, -28)
        .confirmationDialog("Disconnect Backrooms?", isPresented: $disconnectConfirm, titleVisibility: .visible) {
            Button("Disconnect", role: .destructive) { link.disconnect() }
        } message: {
            Text("Tapedeck stops sharing what you play there. You can connect again with a new code.")
        }
    }

    private var footer: String? {
        link.status?.connected == true ? nil : "Get a code in Backrooms: Settings, Privacy, Connected Apps."
    }

    private var caption: String {
        guard let s = link.status, s.connected, let name = s.username else { return "Not connected" }
        // A server from before 0.6.0 lets only the Mac app end a pause it made.
        let suffix = s.paused && !s.canPause ? " · Sharing paused in the Mac app" : link.sharingPaused ? " · Sharing paused" : ""
        return "Connected as @\(name)\(suffix)"
    }

    private func connected(_ name: String) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingsRow(symbol: "person.2.fill", title: caption)
                .accessibilityIdentifier("backrooms-caption")
            if link.status?.canPause == true || link.status?.paused != true {
                SettingsRule(inset: DS.inset)
                SettingsAction(title: link.sharingPaused ? "Resume sharing" : "Pause sharing") { link.togglePause() }
                    .disabled(link.busy)
                    .accessibilityIdentifier("backrooms-pause")
            }
            SettingsRule(inset: DS.inset)
            SettingsAction(title: "Disconnect", kind: .destructive) { disconnectConfirm = true }
                .disabled(link.busy)
                .accessibilityIdentifier("backrooms-disconnect")
        }
    }

    private var pairing: some View {
        @Bindable var link = link
        return VStack(alignment: .leading, spacing: 0) {
            TextField("", text: $link.code, prompt: Text("Pairing code").foregroundStyle(DS.text3))
                .font(DS.font(17, .regular, relativeTo: .body))
                .foregroundStyle(DS.text)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .focused($codeFocused)
                .submitLabel(.go)
                .onSubmit { connect() }
                .padding(.horizontal, DS.inset)
                .frame(minHeight: SettingsMetrics.row)
                .accessibilityLabel("Pairing code")
                .accessibilityIdentifier("backrooms-code")
            SettingsRule(inset: DS.inset)
            SettingsAction(title: link.pairing ? "Connecting…" : "Connect", busy: link.pairing, action: connect)
                .disabled(link.pairing)
                .accessibilityIdentifier("backrooms-connect")
        }
    }

    private func connect() {
        codeFocused = false
        link.connect { openURL($0) }
    }
}
