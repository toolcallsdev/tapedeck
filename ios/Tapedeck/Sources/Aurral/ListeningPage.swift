import SwiftUI
import TapeDeckKit

/// "Listening & Blocklist" in the account sheet: the songs and playlists left out of the taste profile, and the artists
/// and genres that are not recommended. One tap on a row's x takes it off the list.
struct ListeningPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var names: [String: Named] = [:]

    /// What an excluded id is called. The list has only ids.
    struct Named { var title: String; var line: String; var cover: String? }

    var body: some View {
        let store = TasteStore.shared
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let failure = store.failure {
                    ProfileUI.Notice(message: failure).padding(.bottom, DS.inset)
                }
                if session.has(.tasteExclusions) {
                    SettingsSection(title: "Left out of your taste", line: "You can still play these. Plays of them don't shape what Tapedeck recommends.") {
                        excluded(store.exclusions, failed: store.failure != nil)
                    }
                }
                if session.has(.tasteBlocklist) {
                    SettingsSection(title: "Not recommended", line: "These artists and genres stay out of Home, radio and your Flows. Search still finds them.") {
                        blocked(store.blocks, failed: store.failure != nil)
                    }
                }
            }
            .padding(.horizontal, DS.inset)
            .padding(.top, 8)
            .padding(.bottom, 24)
        }
        .refreshable { await store.load() }
        .background(DS.bg)
        .libraryToast(player.noticeBinding)
        .task { await store.load() }
        .task(id: store.exclusions?.map(\.targetId)) { await nameThem(store.exclusions ?? []) }
    }

    @ViewBuilder private func excluded(_ list: [TasteExclusion]?, failed: Bool) -> some View {
        if let list, list.isEmpty {
            SettingsBox {
                SettingsRow(symbol: "waveform", title: "Everything counts", line: "To leave a song out, open its \u{2026} menu and choose Exclude from taste profile.")
            }
        } else if let list {
            SettingsBox {
                ForEach(Array(list.enumerated()), id: \.element.targetId) { k, item in
                    if k > 0 { SettingsRule(inset: DS.inset + 40 + 12) }
                    let named = names[item.targetId]
                    row(named?.title ?? (item.kind == "playlist" ? "Playlist" : "Song"), named?.line ?? (item.kind == "playlist" ? "Playlist" : "Song"),
                        remove: "Include \(named?.title ?? "this") in your taste profile", id: "taste-include") {
                        if item.kind == "playlist", named?.cover == nil {
                            SymbolTile(symbol: "music.note.list", size: 40, tint: DS.text2)
                        } else {
                            Cover(url: named?.cover, px: 144, size: 40, radius: DS.rArt)
                        }
                    } action: {
                        TasteStore.shared.setExcluded(false, item.kind, item.targetId, player: player)
                    }
                }
            }
        } else if !failed {
            LoadingDots()
        }
    }

    @ViewBuilder private func blocked(_ list: [TasteBlockItem]?, failed: Bool) -> some View {
        if let list, list.isEmpty {
            SettingsBox {
                SettingsRow(symbol: "hand.raised", title: "Nobody is blocked", line: "To stop an artist from coming up, open a song's \u{2026} menu and choose Don't recommend artist.")
            }
        } else if let list {
            SettingsBox {
                ForEach(Array(list.enumerated()), id: \.element) { k, item in
                    if k > 0 { SettingsRule(inset: DS.inset + 40 + 12) }
                    let genre = item.kind == "genre"
                    row(item.label, genre ? "Genre" : "Artist", remove: "Recommend \(item.label) again", id: "taste-unblock") {
                        SymbolTile(symbol: genre ? "guitars.fill" : "person.fill", size: 40, tint: DS.text2, round: !genre)
                    } action: {
                        TasteStore.shared.unblock(item, player: player)
                    }
                }
            }
        } else if !failed {
            LoadingDots()
        }
    }

    private func row<Art: View>(_ title: String, _ line: String, remove: String, id: String, @ViewBuilder art: () -> Art,
                                action: @escaping () -> Void) -> some View {
        HStack(spacing: 12) {
            art()
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(DS.font(17, .regular, relativeTo: .body)).foregroundStyle(DS.text).lineLimit(1)
                Text(line).font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button { Haptic.light(); action() } label: {
                Image(systemName: "xmark.circle.fill").font(.system(size: 22)).foregroundStyle(DS.text3)
                    .frame(width: DS.minTap, height: DS.minTap)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PressScale())
            .padding(.trailing, -12)
            .accessibilityLabel(remove)
            .accessibilityIdentifier(id)
        }
        .padding(.vertical, 8)
        .padding(.horizontal, DS.inset)
        .frame(minHeight: 56)
    }

    /// Looks up what each id is called: playlists and Flows from the person's own lists, songs one by one.
    private func nameThem(_ list: [TasteExclusion]) async {
        let missing = list.filter { names[$0.targetId] == nil }
        guard !missing.isEmpty else { return }
        #if DEBUG
        if session.demoFeed != nil { names = AurralDemo.names; return }
        #endif
        guard let client = session.client else { return }
        if missing.contains(where: { $0.kind == "playlist" }), let mine = try? await client.myPlaylists() {
            for p in mine { names[p.id] = Named(title: p.name, line: "Playlist \u{2022} \(p.count) \(p.count == 1 ? "song" : "songs")") }
        }
        for item in missing where item.kind == "track" {
            guard !Task.isCancelled else { return }
            guard let t = try? await client.listenAlongTrack(item.targetId) else { continue }
            names[item.targetId] = Named(title: t.title, line: t.rowSubtitle, cover: t.cover)
        }
    }
}
