import SwiftUI
import TapeDeckKit
import UniformTypeIdentifiers

/// Bring your library: the Mac app's import page (`player/ui/src/view/import.rs`) in one column, as the web
/// player's phone version (`importView(true)`). Import one playlist from a link, or choose the account export
/// Spotify, Apple or Google sent; watch it match; read what came over and what didn't; and how to ask each service
/// for its export. The Mac page takes a dropped file; a phone chooses it in the Files picker.
struct PlaylistImportView: View {
    let model: PlaylistsModel
    /// Opened from "Import from a link": the cursor starts in the link field.
    let linkFirst: Bool
    let onBack: () -> Void
    @Environment(\.openURL) private var openURL
    @State private var link = ""
    @State private var linkError: String?
    @State private var linkBusy = false
    @State private var choosing = false
    @FocusState private var linkFocused: Bool

    init(model: PlaylistsModel, linkFirst: Bool, onBack: @escaping () -> Void) {
        self.model = model
        self.linkFirst = linkFirst
        self.onBack = onBack
    }

    var body: some View {
        VStack(spacing: 0) {
            PlaylistNav(back: onBack) { EmptyView() }
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        Text("Bring your library").font(DS.pageTitle).foregroundStyle(DS.text).accessibilityAddTraits(.isHeader)
                        Text("Playlists, liked songs and artists from another service").font(DS.rowSubtitle).foregroundStyle(DS.text2)
                            .padding(.top, 4)
                            .padding(.bottom, Th.s24)
                        linkSection
                        // While an import is matching there is nothing to choose: its progress takes this place,
                        // as on the web player's phone page.
                        if !model.importRunning { exportSection }
                        VStack(spacing: 0) { status }.id(Self.statusID)
                        VStack(spacing: 0) {
                            ForEach(Self.guides, id: \.name) { g in guide(g) }
                        }
                        .id(Self.guidesID)
                    }
                    .padding(.horizontal, Th.pageInset390)
                }
                // 8 pt under the top row, kept as safe area: a section scrolled to (the import's result) stops
                // 16 pt under the back button, not against it.
                .safeAreaPadding(.top, Th.s8)
                .scrollDismissesKeyboard(.interactively)
                #if DEBUG
                // Screenshots: `-TapedeckBottom` starts at the import's result, or at the guides when there is none.
                .task {
                    guard ProcessInfo.processInfo.arguments.contains("-TapedeckBottom") else { return }
                    do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
                    proxy.scrollTo(model.importJob == nil ? Self.guidesID : Self.statusID, anchor: .top)
                }
                #endif
            }
        }
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.zip, .xml, .json, .commaSeparatedText, .plainText, .folder],
                      allowsMultipleSelection: true) { result in
            switch result {
            case .success(let urls): Task { await model.sendExport(urls) }
            case .failure(let error): model.exportNotRead(error.localizedDescription)
            }
        }
        .task { await model.loadImport() }
        .onDisappear { model.clearImportError() }
    }

    private static let statusID = "import-status", guidesID = "import-guides"

    // MARK: one playlist from a link

    private var linkSection: some View {
        sect("Import from a link") {
            VStack(alignment: .leading, spacing: Th.s12) {
                TextField("", text: $link, prompt: Text("Paste a Spotify, Apple Music or YouTube Music link").foregroundStyle(Th.text3))
                    .font(DS.rowTitle)
                    .foregroundStyle(DS.text)
                    .keyboardType(.URL).textContentType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .submitLabel(.go)
                    .focused($linkFocused)
                    .onSubmit(importLink)
                    .onAppear { if linkFirst { linkFocused = true } }
                    .padding(.horizontal, Th.s12)
                    .frame(minHeight: Th.minTap)
                    .background(DS.card, in: RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(linkFocused ? DS.text : Color.clear, lineWidth: 1))
                    .accessibilityLabel("Playlist link")
                    .accessibilityIdentifier("import-link")
                if let linkError { problem(linkError) }
                Button(action: importLink) { Text("Import").lineLimit(1) }
                    .buttonStyle(ImportPill())
                    .disabled(linkBusy || link.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityIdentifier("import-link-go")
            }
        }
    }

    /// Send the link. The new playlist's page opens while its songs fill in; a refusal stays here, in the server's
    /// words.
    private func importLink() {
        let text = link
        linkError = nil
        linkBusy = true
        linkFocused = false
        Task {
            let result = await model.importLink(text)
            linkBusy = false
            switch result {
            case .opened:
                link = ""
                onBack()
            case .refused(let words):
                linkError = "Can't import that link: \(words)"
            case .nothing:
                break
            }
        }
    }

    // MARK: the account export

    private var exportSection: some View {
        sect("Your export") {
            VStack(spacing: 0) {
                Glyph(icon: .download, size: Th.iconEmpty, color: Th.text2)
                Text("Choose your export").font(DS.font(20, .bold)).foregroundStyle(DS.text).padding(.top, Th.s12)
                Text("Leaving Spotify, Apple Music or YouTube Music? Ask the service for a copy of your data, then choose it here. Tapedeck reads only your playlists, liked songs and followed artists.")
                    .style(Th.bodySm, Th.text3).multilineTextAlignment(.center)
                    .frame(maxWidth: Th.emptyLineW)
                    .padding(.top, Th.s6)
                Button { choosing = true } label: { Text("Choose file or folder\u{2026}").lineLimit(1) }
                    .buttonStyle(ImportPill())
                    .disabled(model.importSending)
                    .padding(.top, Th.s16)
                    .accessibilityIdentifier("import-choose")
                exportNote
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, Th.s24)
            .padding(.horizontal, Th.s16)
            .background(DS.surface, in: RoundedRectangle(cornerRadius: DS.rCard))
        }
    }

    /// Under the button: what the upload is doing, why it failed, or what a folder upload left out.
    @ViewBuilder private var exportNote: some View {
        if let note = model.importNote {
            if note.isError {
                problem(note.text).padding(.top, Th.s12)
            } else {
                Text(note.text).style(Th.bodySm, Th.text2).padding(.top, Th.s12)
            }
        } else if !model.importSkipped.isEmpty {
            Text("Left out: \(model.importSkipped.joined(separator: ", "))").style(Th.secondary, Th.text3)
                .multilineTextAlignment(.center)
                .padding(.top, Th.s12)
        }
    }

    // MARK: how the import is going

    @ViewBuilder private var status: some View {
        if let job = model.importJob {
            if job.running {
                sect("Importing") {
                    VStack(alignment: .leading, spacing: Th.s12) {
                        Text(job.progressLine).style(Th.title)
                        PlaylistBar(fraction: job.fraction)
                        line("This runs on your server. You can leave this page; it keeps going, even after a restart.")
                    }
                    .playlistPanel()
                }
                .accessibilityIdentifier("import-running")
            } else {
                finished(job)
            }
        } else if let words = model.importFailure {
            sect("Last import") {
                VStack(alignment: .leading, spacing: Th.s8) {
                    Banner(message: words)
                    Button { Task { await model.loadImport() } } label: { PlaylistPillLabel(glyph: Icon.refresh.rawValue, text: "Retry") }
                        .buttonStyle(PlaylistPill())
                }
            }
        }
    }

    private func finished(_ job: ImportJob) -> some View {
        let failed = job.state == "failed"
        let more = job.missedCount - PlaylistText.missedShown
        return sect(failed ? "Import stopped" : "Last import") {
            VStack(alignment: .leading, spacing: 0) {
                HStack(alignment: .firstTextBaseline, spacing: Th.s8) {
                    PhGlyph(failed ? Icon.warning.rawValue : LibraryIcon.checkCircle, size: Th.icon, color: failed ? Th.danger : Th.accent)
                    Text(failed ? (job.error ?? "The import stopped.") : "Done. Your library is in Tapedeck.").style(Th.title)
                }
                ForEach(PlaylistText.summaryLines(job), id: \.self) { l in line(l).padding(.top, Th.s6) }
                if job.missedCount > 0 {
                    Text("\(thousands(job.missedCount)) not found on YouTube Music").style(Th.bodySm).padding(.top, Th.s16)
                    ForEach(Array(job.missed.prefix(PlaylistText.missedShown).enumerated()), id: \.offset) { _, m in
                        Text(m).style(Th.secondary, Th.text3).lineLimit(1)
                    }
                    if more > 0 { Text("and \(thousands(more)) more").style(Th.secondary, Th.text3) }
                }
                line("Importing the same export again adds only what is new.").padding(.top, Th.s16)
            }
            .playlistPanel()
        }
        .accessibilityIdentifier("import-finished")
    }

    // MARK: how to ask each service for its export

    /// One service's guide: name, icon, the official page, and the steps in order.
    private struct Guide {
        let name: String
        let glyph: Character
        let link: String
        let linkLabel: String
        let steps: [String]
    }

    private static let guides = [
        Guide(name: "Spotify", glyph: PlaylistIcon.spotify, link: "https://www.spotify.com/account/privacy/",
              linkLabel: "Open Spotify privacy settings",
              steps: ["Open your Spotify privacy settings and sign in.",
                      "Under Download your data, tick Account data and ask for it.",
                      "Spotify emails you a link. It can take up to 5 days.",
                      "Download the zip and choose it here."]),
        Guide(name: "Apple Music", glyph: Icon.musicNotes.rawValue, link: "https://privacy.apple.com/",
              linkLabel: "Open Apple Data and Privacy",
              steps: ["Fastest: in the Music app, choose File > Library > Export Library, then choose Library.xml here.",
                      "Or ask Apple Data and Privacy for a copy of Apple Media Services information.",
                      "Apple emails you when it is ready. It can take up to 7 days.",
                      "Download the zip and choose it here."]),
        Guide(name: "YouTube Music", glyph: Icon.radio.rawValue, link: "https://takeout.google.com/",
              linkLabel: "Open Google Takeout",
              steps: ["Open Google Takeout. Click Deselect all, then tick YouTube and YouTube Music.",
                      "Under All YouTube data included, keep music library, playlists and subscriptions. Untick videos.",
                      "Google emails you a link. It can take hours or days.",
                      "Download the zip and choose it here."]),
    ]

    private func guide(_ g: Guide) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Th.s8) {
                PhGlyph(g.glyph, size: Th.icon)
                Text(g.name).style(Th.title)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: Th.s6) {
                ForEach(Array(g.steps.enumerated()), id: \.offset) { i, step in
                    HStack(alignment: .firstTextBaseline, spacing: Th.s6) {
                        Text("\(i + 1).").style(Th.bodySm, Th.text3).frame(minWidth: Th.s20, alignment: .leading)
                        Text(step).style(Th.bodySm, Th.text2).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            .padding(.top, Th.s12)
            Button { if let url = URL(string: g.link) { openURL(url) } } label: {
                PlaylistPillLabel(glyph: Icon.link.rawValue, text: g.linkLabel, kind: .ghost)
            }
            .buttonStyle(PlaylistPill(kind: .ghost))
            .padding(.top, Th.s14 - (Th.minTap - Th.buttonH) / 2)
            .padding(.bottom, -(Th.minTap - Th.buttonH) / 2)
        }
        .playlistPanel()
        .padding(.bottom, Th.s12)
    }

    // MARK: parts

    /// A titled section of the page (`sect`).
    private func sect<Content: View>(_ title: String, @ViewBuilder _ content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title).font(DS.sectionTitle).foregroundStyle(DS.text).accessibilityAddTraits(.isHeader)
            content().padding(.top, Th.s12)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.bottom, Th.sectionGap)
    }

    /// A line of body text that wraps (13.5, `text-2`).
    private func line(_ text: String) -> some View {
        Text(text).style(Th.bodySm, Th.text2).frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Why something failed: the warning glyph, then the words, in the danger colour.
    private func problem(_ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Th.s8) {
            Glyph(icon: .warning, size: Th.iconSm, color: Th.danger)
            Text(text).style(Th.bodySm, Th.danger)
        }
        .accessibilityElement(children: .combine)
    }
}

/// The bar under "Matching 412 of 2,031 songs" (`bar` in `view/import.rs`).
struct PlaylistBar: View {
    let fraction: Double

    var body: some View {
        let done = min(max(fraction, 0), 1)
        GeometryReader { geo in
            Capsule().fill(Th.accent).frame(width: geo.size.width * done)
        }
        .frame(height: Th.barH)
        .background(Th.fill2, in: Capsule())
        .clipShape(Capsule())
        .accessibilityElement()
        .accessibilityLabel("Progress")
        .accessibilityValue("\(Int((done * 100).rounded())) percent")
    }
}

extension View {
    /// A box with padding around free content (`panel` in `view/import.rs`).
    func playlistPanel() -> some View {
        padding(.vertical, Th.s16).padding(.horizontal, Th.settingsPadX)
            .frame(maxWidth: .infinity, alignment: .leading)
            .playlistBox()
    }
}

/// Spotify's sheet button (`addplaylist-1` "New playlist"): a white capsule, black 16 pt bold label, 44 pt high.
private struct ImportPill: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(DS.button).foregroundStyle(.black)
            .padding(.horizontal, 28)
            .frame(minHeight: 44)
            .frame(maxWidth: .infinity)
            .background(.white, in: Capsule())
            .opacity(enabled ? (configuration.isPressed ? 0.8 : 1) : 0.4)
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
    }
}
