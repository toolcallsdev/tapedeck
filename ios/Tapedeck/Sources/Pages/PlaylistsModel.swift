import Foundation
import Observation
import TapeDeckKit

/// The signed-in person's playlists and library import: what the Mac app keeps in `App` (`my_playlists`,
/// `my_playlist`, `imports`, `pl_busy`, `import`), with its rules for reloading while an import runs and for
/// changes that are on their way to the server.
@MainActor @Observable
final class PlaylistsModel {
    /// One for the whole app, so "Add to playlist" on any page lists the same playlists as the Playlists page.
    static let shared = PlaylistsModel()

    enum Load<T> {
        case idle
        case loading
        case ready(T)
        case failed(String)

        var ready: T? {
            if case .ready(let v) = self { return v }
            return nil
        }
    }

    /// A line under the "Choose file" button: what the upload is doing, or why it failed.
    struct ImportNote: Equatable {
        var isError: Bool
        var text: String
    }

    /// What became of a link the person asked to import.
    enum LinkResult: Equatable {
        /// The new playlist is open and filling in.
        case opened
        /// The server's (or the network's) words for why not.
        case refused(String)
        /// Nothing was sent: an empty link, or the same link is already on its way.
        case nothing
    }

    private(set) var lists: Load<[MyPlaylistRow]> = .idle
    /// An agent token can't have playlists (the list answers 403).
    private(set) var forbidden = false
    /// The playlist Your Library has open, also while another tab or Now Playing is on screen; `nil` while the list is.
    private(set) var openID: String?
    private(set) var page: Load<MyPlaylist> = .idle
    /// A playlist made a moment ago opens with its name ready to type over.
    var renameOnOpen = false
    /// Import answers this session got, by playlist id: the total to count toward, and whether songs were cut.
    private(set) var imports: [String: ImportStarted] = [:]
    /// Links being imported and failed playlists being retried, until the server answers.
    private(set) var busy: Set<String> = []
    private(set) var toast: String?

    /// The latest library import (`nil` before the first one), once `importLoaded`.
    private(set) var importJob: ImportJob?
    private(set) var importLoaded = false
    private(set) var importFailure: String?
    private(set) var importNote: ImportNote?
    /// Files a folder upload left out, each with why.
    private(set) var importSkipped: [String] = []

    @ObservationIgnored private var client: Client?
    @ObservationIgnored private var demo = false
    @ObservationIgnored private var onSignedOut: @MainActor () -> Void = {}
    /// Changes on their way to the server. While there are any, nothing reloads: an old answer would undo them
    /// on screen.
    @ObservationIgnored private var edits = 0
    /// The names the server has for the playlists opened so far: what a rename that fails goes back to.
    @ObservationIgnored private var savedNames: [String: String] = [:]
    @ObservationIgnored private var listSeq = 0
    @ObservationIgnored private var pageSeq = 0
    @ObservationIgnored private var listReads = 0
    @ObservationIgnored private var pageReads = 0
    @ObservationIgnored private var importReads = 0
    @ObservationIgnored private var failures = 0
    @ObservationIgnored private var waitUntil = Date.distantPast
    @ObservationIgnored private var toastSeq = 0

    // MARK: the account

    /// Whose playlists these are. Another account, or no account, starts empty.
    func attach(_ client: Client?, demo: Bool, onSignedOut: @escaping @MainActor () -> Void) {
        self.onSignedOut = onSignedOut
        let same = client != nil && client?.token == self.client?.token && client?.base == self.client?.base && demo == self.demo
        self.client = client
        self.demo = demo
        if !same { reset() }
    }

    private func reset() {
        lists = .idle; forbidden = false; openID = nil; page = .idle; renameOnOpen = false
        imports = [:]; busy = []; toast = nil
        importJob = nil; importLoaded = false; importFailure = nil; importNote = nil; importSkipped = []
        edits = 0; savedNames = [:]; listSeq += 1; pageSeq += 1; failures = 0; waitUntil = .distantPast
        importReads = 0   // the old account's read may still be out; its answer is dropped by `still`
    }

    /// The answer to a request made with `asked` still belongs to the account on screen.
    private func still(_ asked: Client) -> Bool {
        client?.token == asked.token && client?.base == asked.base
    }

    var importRunning: Bool { importJob?.running == true }
    /// An upload is being read or sent right now.
    var importSending: Bool { importNote?.isError == false }

    /// The playlists "Add to playlist" offers for a song: the newest, without the one whose page asks.
    func addTargets(leavingOut here: String?) -> [MyPlaylistRow] {
        Array((lists.ready ?? []).filter { $0.id != here }.prefix(Th.addMenuRows))
    }

    /// The link a failed playlist's Retry imports again; `nil` while a Retry of it (or an import of its link) is
    /// on its way.
    func retryLink(_ p: MyPlaylist) -> String? {
        guard let link = p.sourceUrl, !busy.contains(p.id), !busy.contains(link) else { return nil }
        return link
    }

    // MARK: reading

    func loadLists() async {
        #if DEBUG
        if demo { loadDemoLists(); return }
        #endif
        guard let client else { return }
        if lists.ready == nil { lists = .loading }
        listSeq += 1
        let seq = listSeq
        listReads += 1
        defer { listReads -= 1 }
        do {
            let rows = try await client.myPlaylists()
            guard seq == listSeq else { return }
            readOK()
            forbidden = false
            lists = .ready(rows)
        } catch {
            guard seq == listSeq, let words = failed(error) else { return }
            readFailed()
            if clientError(error) == .status(403) { forbidden = true }
            // A list already on screen stays there; an agent token's 403 always shows.
            if lists.ready == nil || forbidden { lists = .failed(words) }
        }
    }

    /// Show playlist `id`.
    func open(_ id: String) async {
        if page.ready?.id != id { page = .loading }
        openID = id
        await reloadPage()
    }

    /// Back to the list.
    func close() {
        openID = nil
        renameOnOpen = false
    }

    func reloadPage() async {
        guard let id = openID else { return }
        #if DEBUG
        if demo { loadDemoPage(id); return }
        #endif
        guard let client else { return }
        pageSeq += 1
        let seq = pageSeq
        pageReads += 1
        defer { pageReads -= 1 }
        do {
            let p = try await client.myPlaylist(id)
            guard seq == pageSeq, openID == id else { return }
            readOK()
            // The list's row follows the page (count, state and name) between reloads of the list.
            updateRow(id) { $0.count = p.items.count; $0.state = p.state; $0.name = p.name }
            savedNames[id] = p.name
            page = .ready(p)
        } catch {
            guard seq == pageSeq, openID == id else { return }
            if clientError(error) == .notFound {
                // Deleted somewhere else: leave its page.
                show("That playlist no longer exists")
                leave(id)
                await loadLists()
                return
            }
            guard let words = failed(error) else { return }
            readFailed()
            // A failed reload keeps the page already shown.
            if page.ready?.id != id { page = .failed(words) }
        }
    }

    /// One tick of the 1.5 s clock while the Playlists page is on screen: reload what an import is filling.
    /// Not while a change is on its way, not while the last read is still out, and later after failed reads.
    func poll() async {
        guard !demo, edits == 0, Date() >= waitUntil else { return }
        let pageImporting = page.ready.map { $0.state == "importing" && $0.id == openID } ?? false
        let listImporting = (lists.ready ?? []).contains { $0.state == "importing" }
        guard pageImporting || listImporting else { return }
        if pageImporting && pageReads == 0 { await reloadPage() }
        if listReads == 0 { await loadLists() }
    }

    private func readOK() {
        failures = 0
        waitUntil = .distantPast
    }

    /// Failed reads back off 3 s, 6, 12, 24, then 30.
    private func readFailed() {
        failures += 1
        let wait = min(3000 * (1 << min(failures - 1, 4)), Th.playlistPollMaxMs)
        waitUntil = Date().addingTimeInterval(Double(wait) / 1000)
    }

    // MARK: changes

    /// Make "New playlist", with `track` in it when given. `opening` shows its page with the name ready to type
    /// over (the Playlists page does that); elsewhere a toast says the song was added. True when all of it worked.
    @discardableResult
    func newPlaylist(with track: Track? = nil, opening: Bool = true) async -> Bool {
        #if DEBUG
        if demo { newDemoPlaylist(with: track, opening: opening); return true }
        #endif
        guard let client else { return false }
        let made: NewPlaylist
        do { made = try await client.createPlaylist(name: PlaylistText.newPlaylist) } catch {
            if let words = failed(error) { show("Couldn't make a playlist: \(words)") }
            return false
        }
        // The song goes in first, so the page opens with it.
        var addFailed: String?
        var signedOut = false
        if let track {
            do { try await client.addToPlaylist(made.id, track) } catch {
                addFailed = failed(error)
                signedOut = addFailed == nil
            }
        }
        if signedOut { return false }
        if let addFailed {
            show("Made the playlist, but the song wasn't added: \(addFailed)")
        } else if track != nil && !opening {
            show("Added to \(made.name)")
        }
        if opening {
            renameOnOpen = true
            await open(made.id)
        }
        await loadLists()
        return addFailed == nil
    }

    func rename(to raw: String) async {
        let name = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard case .ready(var p) = page, !name.isEmpty, name != p.name else { return }
        p.name = name
        page = .ready(p)
        updateRow(p.id) { $0.name = name }
        guard !demo, let client else { return }
        beginEdit()
        do {
            try await client.renamePlaylist(p.id, name: name)
            endEdit()
            savedNames[p.id] = name
        } catch {
            endEdit()
            if let words = failed(error) { show("Not renamed: \(words)") }
            // The old name comes back here: without a connection the reload below fails too. A newer name typed since stays.
            if let old = savedNames[p.id] {
                if case .ready(var now) = page, now.id == p.id, now.name == name {
                    now.name = old
                    page = .ready(now)
                }
                updateRow(p.id) { if $0.name == name { $0.name = old } }
            }
        }
        await resync()
    }

    /// Delete the playlist on screen and go back to the list.
    func deleteOpen() async {
        guard let p = page.ready, p.id == openID else { return }
        if demo {
            show("Deleted \(p.name)")
            leave(p.id)
            return
        }
        guard let client else { return }
        beginEdit()
        do {
            try await client.deletePlaylist(p.id)
            endEdit()
            show("Deleted \(p.name)")
            leave(p.id)
        } catch {
            endEdit()
            if let words = failed(error) { show("Not deleted: \(words)") }
        }
        await resync()
    }

    /// Add a song to the end of playlist `pid`. True when the server took it.
    @discardableResult
    func add(_ track: Track, to pid: String) async -> Bool {
        let name = (lists.ready ?? []).first(where: { $0.id == pid })?.name ?? "playlist"
        if demo {
            updateRow(pid) { $0.count += 1 }
            show("Added to \(name)")
            return true
        }
        guard let client else { return false }
        beginEdit()
        defer { Task { await resync() } }   // the answer doesn't wait for it
        do {
            try await client.addToPlaylist(pid, track)
            endEdit()
            show("Added to \(name)")
            return true
        } catch {
            endEdit()
            if let words = failed(error) { show("Not added to \(name): \(words)") }
            return false
        }
    }

    /// Take the song with item id `item` out of the playlist on screen.
    func remove(item: Int) async {
        guard case .ready(var p) = page, let i = p.items.firstIndex(where: { $0.id == item }) else { return }
        let gone = p.items.remove(at: i)
        page = .ready(p)
        updateRow(p.id) { $0.count = max(0, $0.count - 1) }
        show("Removed from \(p.name): \(gone.track.title)")
        guard !demo, let client else { return }
        beginEdit()
        do {
            try await client.removeFromPlaylist(p.id, item: gone.id)
            endEdit()
        } catch {
            endEdit()
            if let words = failed(error) { show("Not removed: \(words)") }
            // The song comes back here: without a connection the reload below fails too.
            if case .ready(var now) = page, now.id == p.id {
                now.putBack(gone)
                page = .ready(now)
                updateRow(p.id) { $0.count = now.items.count }
            } else {
                updateRow(p.id) { $0.count += 1 }
            }
        }
        await resync()
    }

    /// A YouTube Music, Spotify or Apple Music playlist link becomes a playlist, and its page opens while the
    /// songs fill in. `into` is the failed playlist a Retry fills up instead: one import per link, and per failed
    /// playlist, until the server answers.
    func importLink(_ raw: String, into stopped: String? = nil) async -> LinkResult {
        let link = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if link.isEmpty || busy.contains(link) { return .nothing }
        if let stopped, busy.contains(stopped) { return .nothing }
        guard !demo, let client else { return .nothing }
        busy.insert(link)
        if let stopped { busy.insert(stopped) }
        show("Reading the link\u{2026}")
        let started: ImportStarted
        do { started = try await client.importPlaylist(link: link, into: stopped) } catch {
            guard still(client) else { return .nothing }
            busy.remove(link)
            if let stopped { busy.remove(stopped) }
            guard let words = failed(error) else { return .nothing }
            return .refused(words)
        }
        guard still(client) else { return .nothing }
        busy.remove(link)
        if let stopped { busy.remove(stopped) }
        imports[started.id] = started
        show("Importing \(started.name)")
        // Retry gets the same playlist back. An older server makes a new one; the stopped one then stays too, because
        // only the person knows what they added to it.
        if case .ready(var p) = page, p.id == started.id {
            p.state = started.state
            page = .ready(p)
        }
        await open(started.id)
        await loadLists()
        return .opened
    }

    // MARK: the library import

    func loadImport() async {
        guard !demo, let client, importReads == 0 else { return }
        importReads += 1
        defer { importReads = max(0, importReads - 1) }
        do {
            let job = try await client.libraryImport()
            guard still(client) else { return }
            importJob = job
            importLoaded = true
            importFailure = nil
        } catch {
            guard still(client), let words = failed(error) else { return }
            // A failed reload keeps what is on screen; the next tick tries again.
            if !importLoaded { importFailure = words }
        }
    }

    /// Send a chosen export: the zip as it is, or the library files out of a folder. It is read off the main
    /// thread (a zip can be hundreds of MB). One upload at a time: the first one's answer decides.
    func sendExport(_ urls: [URL]) async {
        guard !urls.isEmpty, !importSending else { return }
        if importRunning {
            importNote = ImportNote(isError: true, text: "An import is already running. Wait for it to finish.")
            return
        }
        guard !demo, let client else { return }
        importNote = ImportNote(isError: false, text: "Reading your export\u{2026}")
        importSkipped = []
        // The Files app lends these for a while: hold them until the upload ends.
        let held = urls.filter { $0.startAccessingSecurityScopedResource() }
        defer { held.forEach { $0.stopAccessingSecurityScopedResource() } }
        let upload: Upload
        do {
            upload = try await Task.detached(priority: .userInitiated) { try Export.read(urls) }.value
        } catch {
            // A local file problem.
            importNote = ImportNote(isError: true, text: (error as? ExportError)?.message ?? error.localizedDescription)
            return
        }
        do {
            let job = try await client.importLibrary(upload)
            guard still(client) else { return }
            importNote = nil
            importSkipped = upload.skipped
            importJob = job
            importLoaded = true
            importFailure = nil
        } catch {
            guard still(client) else { return }
            let words = failed(error)
            importNote = words.map { ImportNote(isError: true, text: $0) }
        }
    }

    /// The Files picker could not hand over what was chosen.
    func exportNotRead(_ words: String) {
        importNote = ImportNote(isError: true, text: words)
    }

    /// A page was left: an old error doesn't greet you on the way back.
    func clearImportError() {
        if importNote?.isError == true { importNote = nil }
    }

    // MARK: toast

    /// A short line over the page that goes away by itself.
    func show(_ text: String) {
        toastSeq += 1
        let seq = toastSeq
        toast = text
        Task {
            try? await Task.sleep(for: .seconds(Th.motionToastStay))
            if seq == self.toastSeq { self.toast = nil }
        }
    }

    // MARK: helpers

    private func clientError(_ error: any Error) -> ClientError? { error as? ClientError }

    /// The words for a failure, or `nil` when the server dropped the session (the app goes to sign-in).
    private func failed(_ error: any Error) -> String? {
        if clientError(error) == .unauthorized {
            onSignedOut()
            return nil
        }
        return (error as? ClientError)?.errorDescription ?? error.localizedDescription
    }

    private func beginEdit() {
        edits += 1
        // Answers already on their way were written before this change: drop them.
        listSeq += 1
        pageSeq += 1
    }

    private func endEdit() { edits = max(0, edits - 1) }

    /// After a change: read the list and the open playlist again, once nothing else is on its way.
    private func resync() async {
        guard edits == 0 else { return }
        await loadLists()
        await reloadPage()
    }

    private func updateRow(_ id: String, _ change: (inout MyPlaylistRow) -> Void) {
        guard case .ready(var rows) = lists, let i = rows.firstIndex(where: { $0.id == id }) else { return }
        change(&rows[i])
        lists = .ready(rows)
    }

    /// Playlist `id` no longer exists: back to the list, without its row.
    private func leave(_ id: String) {
        if case .ready(var rows) = lists {
            rows.removeAll { $0.id == id }
            lists = .ready(rows)
        }
        imports[id] = nil
        guard openID == id else { return }
        openID = nil
        page = .idle
        renameOnOpen = false
    }

    // MARK: demo data

    #if DEBUG
    /// `-TapedeckDemo`: the Mac app's recorded answers, read in place. There is no server, so changes stay on screen
    /// only.
    private static func recorded<T: Decodable>(_ name: String, as type: T.Type) -> T? {
        let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let file = repo.appendingPathComponent("player/core/tests/fixtures/\(name)")
        guard let data = try? Data(contentsOf: file) else { return nil }
        return try? Client.decoder.decode(type, from: data)
    }

    private func loadDemoLists() {
        if lists.ready == nil { lists = .ready(Self.recorded("my_playlists_public.json", as: [MyPlaylistRow].self) ?? []) }
    }

    private func loadDemoPage(_ id: String) {
        if page.ready?.id == id { return }
        guard let row = (lists.ready ?? []).first(where: { $0.id == id }) else { page = .failed("Not found."); return }
        var p = Self.recorded("my_playlist_public.json", as: MyPlaylist.self) ?? MyPlaylist(id: id, name: row.name)
        if p.id != id {
            // The one recorded playlist stands in for the others: its songs under this row's name and state. One
            // that is importing has matched three songs in five so far.
            let importing = row.state == "importing"
            let shown = importing ? row.count * 3 / 5 : row.count
            p = MyPlaylist(id: id, name: row.name, source: row.source, state: row.state, items: Array(p.items.prefix(shown)))
            if importing { imports[id] = ImportStarted(id: id, name: row.name, source: row.source, total: row.count) }
        }
        page = .ready(p)
    }

    private func newDemoPlaylist(with track: Track?, opening: Bool) {
        let id = "td-demo-\((lists.ready ?? []).count)"
        let items = track.map { [MyPlaylistItem(id: 1, slot: 1, track: $0)] } ?? []
        lists = .ready([MyPlaylistRow(id: id, name: PlaylistText.newPlaylist, count: items.count)] + (lists.ready ?? []))
        if opening {
            renameOnOpen = true
            openID = id
            page = .ready(MyPlaylist(id: id, name: PlaylistText.newPlaylist, items: items))
        } else if track != nil {
            show("Added to \(PlaylistText.newPlaylist)")
        }
    }

    /// Demo only: the import page with a library import under way, or finished. The numbers are the ones the Mac
    /// app's own import test uses.
    func showDemoImport(running: Bool) {
        let missed = running ? [] : (Self.recorded("spotify_public.json", as: SpotifyImport.self)?.tracks ?? []).prefix(4)
            .map { "\($0.title) \u{2014} \($0.artistLine)" }
        let found = 2031 - missed.count
        importJob = ImportJob(id: 1, service: "spotify", state: running ? "matching" : "done", total: 2051, done: running ? 412 : 2051,
                              playlists: 12,
                              songs: ImportCount(total: 2031, done: running ? 412 : 2031, matched: running ? 400 : found, added: running ? 400 : found),
                              artists: ImportCount(total: 20, done: running ? 0 : 20, matched: running ? 0 : 19, added: running ? 0 : 19),
                              missed: Array(missed), missedCount: missed.count)
        importLoaded = true
    }
    #endif
}
