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
    @State private var openGuides: Set<String> = []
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
                        Text("From Spotify, Apple Music or YouTube Music").font(DS.rowSubtitle).foregroundStyle(DS.text2)
                            .padding(.top, 4)
                            .padding(.bottom, Th.s24)
                        linkSection
                        // While an import is matching there is nothing to choose: its progress takes this place,
                        // as on the web player's phone page.
                        if !model.importRunning { exportSection }
                        VStack(spacing: 0) { status }.id(Self.statusID)
                        sect("Get your export") {
                            VStack(spacing: 0) {
                                ForEach(Self.guides, id: \.name) { g in guide(g) }
                            }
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
                    openGuides = ["Spotify"]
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
                    .buttonStyle(MintPill(height: 48))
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
            VStack(alignment: .leading, spacing: 0) {
                Button { choosing = true } label: {
                    HStack(spacing: 14) {
                        Image(systemName: "square.and.arrow.down").font(.system(size: 20, weight: .semibold)).foregroundStyle(DS.accent)
                            .frame(width: 44, height: 44).background(DS.accent.opacity(0.14), in: Circle())
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Choose file or folder").font(DS.button).foregroundStyle(DS.text).lineLimit(1)
                            Text("The zip or file your service sent you").font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
                        }
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right").font(.system(size: 14, weight: .semibold)).foregroundStyle(DS.text3)
                    }
                    .padding(.horizontal, 14).padding(.vertical, 14)
                    .frame(maxWidth: .infinity)
                    .background(DS.surface, in: RoundedRectangle(cornerRadius: DS.rCard))
                    .contentShape(Rectangle())
                }
                .buttonStyle(PressScale(scale: 0.98))
                .disabled(model.importSending)
                .accessibilityIdentifier("import-choose")
                exportNote
            }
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
        let open = openGuides.contains(g.name)
        return VStack(alignment: .leading, spacing: 0) {
            Button {
                Haptic.selection()
                withAnimation(.snappy(duration: 0.22)) {
                    if open { openGuides.remove(g.name) } else { openGuides.insert(g.name) }
                }
            } label: {
                HStack(spacing: 14) {
                    PhGlyph(g.glyph, size: Th.icon, color: DS.text)
                        .frame(width: 44, height: 44).background(DS.card, in: Circle())
                    VStack(alignment: .leading, spacing: 2) {
                        Text(g.name).font(DS.button).foregroundStyle(DS.text).lineLimit(1)
                        Text("How to get your export").font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
                    }
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.down").font(.system(size: 14, weight: .semibold)).foregroundStyle(DS.text3)
                        .rotationEffect(.degrees(open ? 180 : 0))
                }
                .padding(.horizontal, 14).padding(.vertical, 12)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(.isHeader)
            .accessibilityValue(open ? "Expanded" : "Collapsed")
            if open {
                VStack(alignment: .leading, spacing: Th.s6) {
                    ForEach(Array(g.steps.enumerated()), id: \.offset) { i, step in
                        HStack(alignment: .firstTextBaseline, spacing: Th.s6) {
                            Text("\(i + 1).").style(Th.bodySm, Th.text3).frame(minWidth: Th.s20, alignment: .leading)
                            Text(step).style(Th.bodySm, Th.text2).frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                    Button { if let url = URL(string: g.link) { openURL(url) } } label: {
                        PlaylistPillLabel(glyph: Icon.link.rawValue, text: g.linkLabel, kind: .ghost)
                    }
                    .buttonStyle(PlaylistPill(kind: .ghost))
                    .padding(.top, Th.s6)
                }
                .padding(.horizontal, 14).padding(.bottom, 12).padding(.leading, 58)
                .transition(.opacity)
            }
        }
        .background(DS.surface, in: RoundedRectangle(cornerRadius: DS.rCard))
        .padding(.bottom, Th.s8)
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
