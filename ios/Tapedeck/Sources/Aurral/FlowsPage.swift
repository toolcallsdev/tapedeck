import SwiftUI
import TapeDeckKit

/// Flows: mixes the server keeps refreshing by a recipe. The person's own on top, then the starters, then Bridge two
/// songs. Pushed on Home's stack or Your Library's.
struct FlowsPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var opened: FlowRef?
    @State private var creating = false
    @State private var bridging = false
    @State private var launched = false

    /// The Flow whose page is pushed. `fresh`: just made, so its page need not ask for it again.
    struct FlowRef: Hashable {
        let id: String
        var name = ""
    }

    var body: some View {
        let store = FlowsStore.shared
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let failure = store.failure {
                    if store.flows == nil {
                        Failure(message: failure) { Task { await store.load(session) } }.frame(maxWidth: .infinity, minHeight: 360)
                    } else {
                        Banner(message: failure).padding(.horizontal, DS.inset).padding(.bottom, 12)
                    }
                }
                if let flows = store.flows {
                    if flows.isEmpty {
                        intro
                    } else {
                        ForEach(flows) { flow in
                            Button { Haptic.selection(); opened = FlowRef(id: flow.id, name: flow.name) } label: {
                                LibraryListRow(title: flow.name, subtitle: subtitle(flow)) { FlowArt(flow: flow) }
                            }
                            .buttonStyle(PressScale(scale: 0.98))
                            .accessibilityIdentifier("flow-row")
                        }
                    }
                    if !store.templates.isEmpty { starters(store) }
                    if session.has(.songBridge) { bridgeRow }
                } else if store.failure == nil {
                    LoadingDots().padding(.top, 80)
                }
                Color.clear.frame(height: 24)
            }
            .padding(.top, 8)
        }
        .refreshable { await store.load(session) }
        .background(DS.bg.ignoresSafeArea())
        .toolbar(.visible, for: .navigationBar)
        .toolbarBackground(DS.bg, for: .navigationBar)
        .toolbarColorScheme(.dark, for: .navigationBar)
        .navigationTitle("Flows")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button { Haptic.selection(); creating = true } label: { Image(systemName: "plus") }
                    .tint(DS.text)
                    .accessibilityLabel("New Flow")
                    .accessibilityIdentifier("flow-new")
            }
        }
        .navigationDestination(item: $opened) { FlowPage(id: $0.id, name: $0.name) }
        .sheet(isPresented: $creating) {
            FlowEditor(recipe: FlowRecipe(name: "My Flow"), isNew: true) { recipe in
                switch await store.make(recipe, session: session) {
                case .success(let flow): opened = FlowRef(id: flow.id, name: flow.name); return nil
                case .failure(let why): return why.words
                }
            }
        }
        .sheet(isPresented: $bridging) { BridgeSheet() }
        .task {
            await store.load(session)
            launch(store)
        }
    }

    private func subtitle(_ flow: FlowSummary) -> String {
        [FlowText.songs(flow.count), FlowText.refreshed(flow.refreshedAt) ?? "Not refreshed yet"].joined(separator: " \u{2022} ")
    }

    private var intro: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Mixes that refresh themselves").font(DS.sectionTitle).foregroundStyle(DS.text).accessibilityAddTraits(.isHeader)
            Text("Start from one of these, then change its recipe: where songs come from, which artists and tags, which years.")
                .font(DS.rowSubtitle).foregroundStyle(DS.text2).fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, DS.inset)
        .padding(.top, 8)
    }

    private func starters(_ store: FlowsStore) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            SectionHeader(title: "Starters").padding(.top, 24).padding(.bottom, 8)
            ForEach(store.templates) { t in
                Button { start(t, store) } label: {
                    MixRow(symbol: FlowText.symbol(t.id), title: t.name, line: t.description ?? "", busy: store.making == t.id, trailing: "plus.circle")
                }
                .buttonStyle(PressScale(scale: 0.98))
                .disabled(store.making != nil)
                .accessibilityHint("Makes this Flow")
                .accessibilityIdentifier("flow-starter-\(t.id)")
            }
        }
    }

    private var bridgeRow: some View {
        VStack(alignment: .leading, spacing: 0) {
            SectionHeader(title: "One-time mix").padding(.top, 24).padding(.bottom, 8)
            Button { Haptic.light(); bridging = true } label: {
                MixRow(symbol: BridgeSheet.symbol, title: "Bridge two songs", line: "Pick a first and a last song and hear the way between them.",
                       trailing: "chevron.right")
            }
            .buttonStyle(PressScale(scale: 0.98))
            .accessibilityIdentifier("flows-bridge")
        }
    }

    private func start(_ t: FlowTemplate, _ store: FlowsStore) {
        Haptic.light()
        Task {
            switch await store.make(from: t, session: session) {
            case .success(let flow):
                Haptic.success()
                opened = FlowRef(id: flow.id, name: flow.name)
            case .failure(let why):
                player.showNotice("Couldn't make \(t.name). \(why.words)", seconds: 5)
            }
        }
    }

    /// Debug builds: `-TapedeckAurral flow|flow-editor|flow-new` goes on from this page, for CI's screenshots.
    private func launch(_ store: FlowsStore) {
        #if DEBUG
        guard !launched, session.demoFeed != nil else { return }
        launched = true
        switch DebugLaunch.value("-TapedeckAurral") {
        case "flow", "flow-editor", "flow-editor-more": if let f = store.flows?.first { opened = FlowRef(id: f.id, name: f.name) }
        case "flow-new": creating = true
        default: break
        }
        #endif
    }
}

/// A Flow's square: a collage of its songs' covers, or its template's symbol while it has none.
private struct FlowArt: View {
    let flow: FlowSummary
    var body: some View {
        if flow.covers.isEmpty {
            SymbolTile(symbol: FlowText.symbol(flow.recipe.template), size: DS.libraryArt)
        } else {
            LibraryArt(covers: flow.covers, size: DS.libraryArt)
        }
    }
}

/// A row that starts something: a 48 pt symbol tile, a title, up to two grey lines, and a glyph or spinner at the right.
struct MixRow: View {
    let symbol: String
    let title: String
    let line: String
    var busy = false
    let trailing: String

    var body: some View {
        HStack(spacing: 12) {
            SymbolTile(symbol: symbol, size: DS.rowArt, radius: DS.rCard)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(DS.rowTitle).foregroundStyle(DS.text)
                Text(busy ? "Picking songs\u{2026}" : line).font(DS.caption).foregroundStyle(DS.text2).lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, alignment: .leading)
            if busy { ProgressView().controlSize(.small).tint(DS.accent) } else {
                Image(systemName: trailing).font(.system(size: trailing == "chevron.right" ? 13 : 20, weight: .semibold))
                    .foregroundStyle(trailing == "chevron.right" ? DS.text3 : DS.text2)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, DS.inset)
        .padding(.vertical, 8)
        .frame(minHeight: DS.rowPitch)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}
