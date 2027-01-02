import Foundation
import XCTest
@testable import TapeDeckKit

/// A library import as `GET /api/my/import` writes it: 412 of 2,031 playlist songs matched so far, 20 artists to go.
private let matchingJob = #"""
{"id":7,"service":"spotify","state":"matching","error":null,"created":1796701917.6,"updated":1796701935.1,"total":2051,"done":412,
 "playlists":12,"songs":{"total":2031,"done":412,"matched":400,"added":400},"likes":{"total":0,"done":0,"matched":0,"added":0},
 "artists":{"total":20,"done":0,"matched":0,"added":0},"missed":["Song — Artist"],"missed_count":12}
"""#

/// The Mac app's `player/core/tests/parse.rs` playlist cases, against the same recorded answers.
final class PlaylistParseTests: XCTestCase {
    func testMyPlaylistsParse() throws {
        // Captured from a dev server on 2026-12-07: one Spotify import done, one Apple Music import still running.
        let rows = try fixture("my_playlists_public.json", as: [MyPlaylistRow].self)
        XCTAssertEqual(rows.map(\.source), ["apple", "spotify"])
        XCTAssertEqual(rows.map(\.state), ["importing", "ready"])
        XCTAssertEqual(rows.map(\.count), [20, 50])
        XCTAssertEqual(rows[1].name, "Today\u{2019}s Top Hits")
        XCTAssertEqual(rows[1].id, "td-31baa18e9403")
        let p = try fixture("my_playlist_public.json", as: MyPlaylist.self)
        XCTAssertEqual(p.state, "ready")
        XCTAssertEqual(p.items.count, 3)
        XCTAssertTrue(p.missed.isEmpty)
        XCTAssertEqual(p.sourceUrl?.hasPrefix("https://open.spotify.com/playlist/"), true)
        XCTAssertEqual(p.items.map(\.id), [1, 2, 3])
        XCTAssertEqual(p.items.map(\.slot), [1, 2, 3])
        XCTAssertTrue(p.items.allSatisfy { $0.track.kind == .song && $0.track.videoId != nil })
        XCTAssertEqual(p.tracks.first?.title, "DtMF")
    }

    func testAPlaylistMadeHereHasNoSourceAndAnImportListsItsMisses() throws {
        let json = #"{"id":"td-1","name":"Mine","source":null,"source_url":null,"state":"failed","missed":["Song — Artist"],"created":1.0,"updated":2.0,"items":[]}"#
        let made = try Client.decoder.decode(MyPlaylist.self, from: Data(json.utf8))
        XCTAssertNil(made.source)
        XCTAssertNil(made.sourceUrl)
        XCTAssertEqual(made.missed, ["Song — Artist"])
        XCTAssertEqual(made.state, "failed")
    }

    func testASongPutBackIsWhereItWas() {
        let songs = (1...4).map { MyPlaylistItem(id: $0, slot: Double($0), track: Track(title: "Song \($0)")) }
        var p = MyPlaylist(id: "td-1", name: "Mine", items: [songs[0], songs[3]])
        p.putBack(songs[1])
        p.putBack(songs[2])
        XCTAssertEqual(p.items, songs)
        // The page was read again meanwhile and has it already.
        p.putBack(songs[2])
        XCTAssertEqual(p.items, songs)
        p.items.removeLast()
        p.putBack(songs[3])
        XCTAssertEqual(p.items, songs)
    }

    func testImportAnswerParses() throws {
        let json = #"{"id":"td-31baa18e9403","name":"Today’s Top Hits","source":"spotify","state":"importing","total":50,"truncated":false}"#
        let s = try Client.decoder.decode(ImportStarted.self, from: Data(json.utf8))
        XCTAssertEqual(s.total, 50)
        XCTAssertFalse(s.truncated)
        XCTAssertEqual(s.state, "importing")
        XCTAssertEqual(s.source, "spotify")
    }

    func testImportJobParsesAndCountsSongsThenArtists() throws {
        var j = try Client.decoder.decode(ImportJob.self, from: Data(matchingJob.utf8))
        XCTAssertEqual(j.id, 7)
        XCTAssertTrue(j.running)
        XCTAssertEqual(j.songs, ImportCount(total: 2031, done: 412, matched: 400, added: 400))
        XCTAssertEqual(j.missedCount, 12)
        XCTAssertEqual(j.missed, ["Song — Artist"])
        XCTAssertEqual(j.progressLine, "Matching 412 of 2,031 songs")
        XCTAssertEqual(j.fraction, 412.0 / 2051.0, accuracy: 1e-9)
        j.songs.done = 2031
        j.artists.done = 5
        XCTAssertEqual(j.progressLine, "Finding 5 of 20 artists")
        // A job with only its required fields: every count is zero and the bar is empty, not a crash.
        let bare = try Client.decoder.decode(ImportJob.self, from: Data(#"{"id":1,"service":"apple","state":"done"}"#.utf8))
        XCTAssertFalse(bare.running)
        XCTAssertEqual(bare.fraction, 0)
        XCTAssertEqual(bare.likes, ImportCount())
    }

    func testThousands() {
        XCTAssertEqual(thousands(2031), "2,031")
        XCTAssertEqual(thousands(999), "999")
        XCTAssertEqual(thousands(1_234_567), "1,234,567")
        XCTAssertEqual(thousands(0), "0")
    }
}

/// The words of the Mac app's playlist and import pages (`view/playlists.rs`, `view/import.rs`, `widgets.rs`).
final class PlaylistTextTests: XCTestCase {
    func testNoteLinesReadWell() {
        XCTAssertEqual(PlaylistText.missedLine(1), "1 song wasn't found on YouTube Music")
        XCTAssertEqual(PlaylistText.missedLine(3), "3 songs weren't found on YouTube Music")
        XCTAssertEqual(PlaylistText.matchingLine(12, total: 50), "Matching songs\u{2026} 12 of 50")
        XCTAssertEqual(PlaylistText.matchingLine(60, total: 50), "Matching songs\u{2026} 50 of 50", "ten were there before the import")
        XCTAssertEqual(PlaylistText.matchingLine(4, total: nil), "Matching songs\u{2026} 4 so far")
    }

    func testSourceLabels() {
        XCTAssertEqual(PlaylistText.sourceLabel("spotify"), "Imported from Spotify")
        XCTAssertEqual(PlaylistText.sourceLabel("apple"), "Imported from Apple Music")
        XCTAssertEqual(PlaylistText.sourceLabel("youtube"), "Imported from YouTube Music")
        XCTAssertEqual(PlaylistText.sourceLabel(nil), "Playlist")
        XCTAssertEqual(PlaylistText.sourceLabel("other"), "Playlist")
    }

    func testSummarySaysWhatCameOver() throws {
        var j = try Client.decoder.decode(ImportJob.self, from: Data(matchingJob.utf8))
        j.state = "done"
        XCTAssertEqual(PlaylistText.summaryLines(j), ["12 playlists: 400 of 2,031 songs found.", "Artists: 0 of 20 found. They shape your Discover feed."])
        j.playlists = 1
        j.likes = ImportCount(total: 1200, done: 1200, matched: 1100, added: 1050)
        XCTAssertEqual(PlaylistText.summaryLines(j)[0], "1 playlist: 400 of 2,031 songs found.")
        XCTAssertEqual(PlaylistText.summaryLines(j)[1], "Liked songs: 1,100 of 1,200 found, 1,050 new likes.")
    }

    /// Spotify sends the listening history as an export of its own: no playlists, no likes, only plays.
    func testSummaryTellsOfAListeningHistory() throws {
        func lines(plays: Int, added: Int) throws -> [String] {
            let json = #"{"id":1,"service":"spotify","state":"done","total":0,"done":0,"playlists":0,"history":{"plays":\#(plays),"added":\#(added)}}"#
            return PlaylistText.summaryLines(try Client.decoder.decode(ImportJob.self, from: Data(json.utf8)))
        }
        XCTAssertEqual(try lines(plays: 40_123, added: 40_100), ["40,100 plays from your Spotify history, now counted in your stats."])
        XCTAssertEqual(try lines(plays: 1, added: 1), ["1 play from your Spotify history, now counted in your stats."])
        XCTAssertEqual(try lines(plays: 40_123, added: 0), ["Your Spotify history (40,123 plays) was already here."], "the same export again")
        XCTAssertEqual(try lines(plays: 0, added: 0), [])
    }

    /// The lines under a playlist's hero, as the Mac app's `playlist_notes` orders them.
    func testNotesUnderThePlaylist() throws {
        let ready = try fixture("my_playlist_public.json", as: MyPlaylist.self)
        XCTAssertEqual(ready.notes(started: nil, missedOpen: false), [])

        var importing = MyPlaylist(id: "td-1", name: "Top Hits", source: "spotify", state: "importing")
        let started = ImportStarted(id: "td-1", name: "Top Hits", source: "spotify", total: 50, truncated: true)
        XCTAssertEqual(importing.notes(started: started, missedOpen: false), [.importing(0, 50), .truncated])
        importing.items = ready.items
        // An import this session didn't start: no total to count toward.
        XCTAssertEqual(importing.notes(started: nil, missedOpen: false), [.importing(3, nil)])

        var done = ready
        done.missed = ["A — B", "C — D"]
        XCTAssertEqual(done.notes(started: nil, missedOpen: false), [.missed(2)])
        XCTAssertEqual(done.notes(started: nil, missedOpen: true), [.missed(2), .missedLine(0), .missedLine(1)])

        // Only Spotify's cut is explained with Spotify's limit.
        XCTAssertTrue(PlaylistText.truncated("spotify").contains("first 100 songs"))
        XCTAssertTrue(PlaylistText.truncated("youtube").contains("first 1,000 songs"))

        XCTAssertEqual(MyPlaylist(id: "td-2", name: "x", state: "failed").notes(started: nil, missedOpen: false), [.failed])
        XCTAssertEqual(MyPlaylist(id: "td-3", name: "New playlist").notes(started: nil, missedOpen: false), [.empty])
    }
}

/// What each playlist call asks the server, and what it makes of the answer.
final class PlaylistClientTests: XCTestCase {
    var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    override func tearDown() { removeScratch() }

    private func sent() throws -> URLRequest { try XCTUnwrap(StubProtocol.seen.last) }

    private func body(_ r: URLRequest) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: r.httpBody ?? Data()) as? [String: Any])
    }

    func testListAndOnePlaylistAreShortReadsWithTheToken() async throws {
        StubProtocol.answer = (200, #"[{"id":"td-1","name":"Mine","source":null,"state":"ready","count":2}]"#)
        let rows = try await client.myPlaylists()
        XCTAssertEqual(rows, [MyPlaylistRow(id: "td-1", name: "Mine", count: 2)])
        var r = try sent()
        XCTAssertEqual(r.httpMethod, "GET")
        XCTAssertEqual(r.url?.path, "/api/my/playlists")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
        // A hung server must not hold the next poll back.
        XCTAssertEqual(r.timeoutInterval, 15)
        XCTAssertEqual(Client.pollTimeout, 15)

        StubProtocol.answer = (200, #"{"id":"td-1","name":"Mine","state":"ready"}"#)
        let p = try await client.myPlaylist("td-1")
        XCTAssertEqual(p.name, "Mine")
        XCTAssertTrue(p.items.isEmpty)
        r = try sent()
        XCTAssertEqual(r.url?.path, "/api/my/playlists/td-1")
        XCTAssertEqual(r.timeoutInterval, 15)
    }

    func testAnAgentTokenIsRefusedAndAMissingPlaylistIsNotFound() async {
        StubProtocol.answer = (403, #"{"error":"playlists are owner-only"}"#)
        do { _ = try await client.myPlaylists(); XCTFail("listed") } catch { XCTAssertEqual(error, .status(403)) }
        StubProtocol.answer = (404, #"{"error":"no such playlist"}"#)
        do { _ = try await client.myPlaylist("td-gone"); XCTFail("found") } catch { XCTAssertEqual(error, .notFound) }
        do { try await client.deletePlaylist("td-gone"); XCTFail("deleted") } catch { XCTAssertEqual(error, .notFound) }
    }

    func testCreateRenameAndDelete() async throws {
        StubProtocol.answer = (201, #"{"id":"td-9","name":"New playlist"}"#)
        let made = try await client.createPlaylist(name: PlaylistText.newPlaylist)
        XCTAssertEqual(made.id, "td-9")
        var r = try sent()
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/my/playlists")
        XCTAssertEqual(try body(r) as? [String: String], ["name": "New playlist"])

        StubProtocol.answer = (200, #"{"ok":true}"#)
        try await client.renamePlaylist("td-9", name: "Road trip")
        r = try sent()
        XCTAssertEqual(r.httpMethod, "PUT")
        XCTAssertEqual(r.url?.path, "/api/my/playlists/td-9")
        XCTAssertEqual(try body(r) as? [String: String], ["name": "Road trip"])

        try await client.deletePlaylist("td-9")
        r = try sent()
        XCTAssertEqual(r.httpMethod, "DELETE")
        XCTAssertEqual(r.url?.path, "/api/my/playlists/td-9")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
    }

    func testSongsAreAddedAtTheEnd() async throws {
        StubProtocol.answer = (201, #"{"id":4}"#)
        let t = Track(title: "DtMF", artists: ["Bad Bunny"], videoId: "TiebZllW8As", job: 3)
        let item = try await client.addToPlaylist("td-1", t)
        XCTAssertEqual(item, NewItem(id: 4))
        let r = try sent()
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/playlists/td-1/items")
        let b = try body(r)
        XCTAssertEqual(b["slot"] as? Double, 1e9)
        XCTAssertEqual(Client.playlistEnd, 1e9)
        let track = try XCTUnwrap(b["track"] as? [String: Any])
        XCTAssertEqual(track["video_id"] as? String, "TiebZllW8As")
        XCTAssertEqual(track["kind"] as? String, "song")
        XCTAssertEqual(track["title"] as? String, "DtMF")
        XCTAssertNil(track["videoId"])
        XCTAssertNil(track["job"])
    }

    func testASongIsRemovedByItsItemId() async throws {
        StubProtocol.answer = (200, #"{"ok":true}"#)
        try await client.removeFromPlaylist("td-1", item: 12)
        let r = try sent()
        XCTAssertEqual(r.httpMethod, "DELETE")
        XCTAssertEqual(r.url?.path, "/api/playlists/td-1/items/12")
    }

    func testALinkImportStartsOrShowsTheServersWords() async throws {
        let link = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"
        StubProtocol.answer = (201, #"{"id":"td-31baa18e9403","name":"Today’s Top Hits","source":"spotify","state":"importing","total":50,"truncated":true}"#)
        let s = try await client.importPlaylist(link: link)
        XCTAssertEqual(s, ImportStarted(id: "td-31baa18e9403", name: "Today’s Top Hits", source: "spotify", total: 50, truncated: true))
        let r = try sent()
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/my/playlists/import")
        XCTAssertEqual(try body(r) as? [String: String], ["link": link])
        _ = try await client.importPlaylist(link: link, into: "td-31baa18e9403") // Retry
        XCTAssertEqual(try body(sent()) as? [String: String], ["link": link, "into": "td-31baa18e9403"])

        // The live server's 400 for a link it can't read: the page shows its words.
        StubProtocol.answer = (400, #"{"error":"Paste a YouTube Music, Spotify or Apple Music playlist link"}"#)
        do { _ = try await client.importPlaylist(link: "nope"); XCTFail("imported") } catch {
            XCTAssertEqual(error, .rejected("Paste a YouTube Music, Spotify or Apple Music playlist link"))
            XCTAssertEqual(error.errorDescription, "Paste a YouTube Music, Spotify or Apple Music playlist link")
        }
        StubProtocol.answer = (400, "")
        do { _ = try await client.importPlaylist(link: "nope"); XCTFail("imported") } catch {
            XCTAssertEqual(error, .rejected("The server said 400."))
        }
    }

    func testNoImportYetIsNilAndARunningOneParses() async throws {
        StubProtocol.answer = (200, "null")
        let none = try await client.libraryImport()
        XCTAssertNil(none)
        XCTAssertEqual(try sent().url?.path, "/api/my/import")
        XCTAssertEqual(try sent().httpMethod, "GET")
        StubProtocol.answer = (200, matchingJob)
        let job = try await client.libraryImport()
        XCTAssertEqual(job?.progressLine, "Matching 412 of 2,031 songs")
    }

    func testAFolderUploadSendsItsFilesAsJsonWithThePathsUntouched() async throws {
        StubProtocol.answer = (201, matchingJob)
        let upload = Upload.files(files: ["Spotify Account Data/Playlist1.json": #"{"playlists":[]}"#],
                                  zips: ["Apple Music Activity/Apple Music Library Tracks.json.zip": Data("PKzip".utf8)], skipped: [])
        let job = try await client.importLibrary(upload)
        XCTAssertEqual(job.id, 7)
        let r = try sent()
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/my/import")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Content-Type"), "application/json")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
        let b = try body(r)
        XCTAssertEqual(b["files"] as? [String: String], ["Spotify Account Data/Playlist1.json": #"{"playlists":[]}"#])
        XCTAssertEqual(b["zips"] as? [String: String], ["Apple Music Activity/Apple Music Library Tracks.json.zip": "UEt6aXA="])
    }

    func testAZipUploadGoesAsItIs() async throws {
        let dir = try scratch("upload")
        let zip = dir.appendingPathComponent("my_spotify_data.zip")
        try Data("PK\u{3}\u{4}rest".utf8).write(to: zip)
        StubProtocol.answer = (201, matchingJob)
        let job = try await client.importLibrary(try Export.read([zip]))
        XCTAssertTrue(job.running)
        let r = try sent()
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/my/import")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Content-Type"), "application/zip")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
    }

    func testAnUploadRefusalShowsTheServersWords() async {
        let upload = Upload.files(files: ["Playlist1.json": "{}"], zips: [:], skipped: [])
        StubProtocol.answer = (409, #"{"error":"An import is already running. Wait for it to finish, then try again."}"#)
        do { _ = try await client.importLibrary(upload); XCTFail("started") } catch {
            XCTAssertEqual(error, .rejected("An import is already running. Wait for it to finish, then try again."))
        }
        StubProtocol.answer = (403, #"{"error":"library imports is owner-only"}"#)
        do { _ = try await client.importLibrary(upload); XCTFail("started") } catch {
            XCTAssertEqual(error, .rejected("library imports is owner-only"))
        }
        StubProtocol.answer = (413, "too big")
        do { _ = try await client.importLibrary(upload); XCTFail("started") } catch { XCTAssertEqual(error, .status(413)) }
        StubProtocol.answer = (401, "{}")
        do { _ = try await client.importLibrary(upload); XCTFail("started") } catch { XCTAssertEqual(error, .unauthorized) }
        StubProtocol.answer = (200, "<html>router login</html>")
        do { _ = try await client.importLibrary(upload); XCTFail("started") } catch {
            if case .decode = error {} else { XCTFail("\(error)") }
        }
    }

    func testAStalledUploadEndsAfterATimeThatGrowsWithItsSize() {
        XCTAssertEqual(Client.uploadTimeout(bytes: 0), 120)
        XCTAssertEqual(Client.uploadTimeout(bytes: 1024 * 1024 * 1024), 120 + 4096, "1 GB at 256 KB/s")
    }
}

/// Folders the tests made; each test class removes them when it ends.
private var scratchFolders: [URL] = []

/// A new, empty folder for one test.
private func scratch(_ name: String) throws -> URL {
    let d = FileManager.default.temporaryDirectory.appendingPathComponent("tapedeck-export-\(name)-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
    scratchFolders.append(d)
    return d
}

private func removeScratch() {
    for d in scratchFolders { try? FileManager.default.removeItem(at: d) }
    scratchFolders = []
}

private func write(_ text: String, _ url: URL) throws {
    try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    try Data(text.utf8).write(to: url)
}

/// A file of `size` bytes that takes no real disk space.
private func sparse(_ url: URL, _ size: Int) throws {
    try Data().write(to: url)
    let h = try FileHandle(forWritingTo: url)
    try h.truncate(atOffset: UInt64(size))
    try h.close()
}

private func message(_ body: () throws -> Upload) -> String {
    do { _ = try body(); return "" } catch { return (error as? ExportError)?.message ?? "\(error)" }
}

/// The Mac app's `player/core/src/export.rs` cases.
final class ExportTests: XCTestCase {
    override func tearDown() { removeScratch() }

    func testAFolderSendsLibraryFilesWithSpotifysHistoryAndNeverOtherHistoryOrVideos() throws {
        let d = try scratch("folder")
        let ytRow = #"[{"header":"YouTube Music","title":"Watched Song","titleUrl":"https://music.youtube.com/watch?v=abc12345678","time":"2026-05-01T12:00:00Z"}]"#
        try write(#"{"playlists":[]}"#, d.appendingPathComponent("Spotify Account Data/Playlist1.json"))
        try write("[]", d.appendingPathComponent("Spotify Account Data/StreamingHistory_music_0.json"))
        try write("[]", d.appendingPathComponent("Spotify Account Data/search-history.json"))
        try write(ytRow, d.appendingPathComponent("Takeout/YouTube/history/watch-history.json"))
        try write(ytRow, d.appendingPathComponent("Takeout/YouTube/history/historial de reproducciones.json"))
        try write("x", d.appendingPathComponent("Spotify Account Data/clip.mp4"))
        XCTAssertEqual(try Export.read([d]), .files(files: [
            "Spotify Account Data/Playlist1.json": #"{"playlists":[]}"#,
            "Spotify Account Data/StreamingHistory_music_0.json": "[]",
            "Takeout/YouTube/history/watch-history.json": ytRow,
            "Takeout/YouTube/history/historial de reproducciones.json": ytRow,
        ], zips: [:], skipped: []))
        // The lifetime history comes in a download of its own.
        let only = try scratch("history")
        try write("[]", only.appendingPathComponent("Streaming_History_Audio_2020_0.json"))
        XCTAssertEqual(try Export.read([only]), .files(files: ["Streaming_History_Audio_2020_0.json": "[]"], zips: [:], skipped: []))
    }

    func testAZipIsStreamedFromDiskAndUtf16TextIsDecoded() throws {
        let d = try scratch("zip")
        let zip = d.appendingPathComponent("my_spotify_data.zip")
        try Data("PK\u{3}\u{4}rest".utf8).write(to: zip)
        XCTAssertEqual(try Export.read([zip]), .zip(url: zip, size: 8))
        var b = Data([0xFF, 0xFE])
        for u in "Name\tArtist".utf16 { b.append(UInt8(u & 0xFF)); b.append(UInt8(u >> 8)) }
        let txt = d.appendingPathComponent("Road trip.txt")
        try b.write(to: txt)
        XCTAssertEqual(try Export.read([txt]), .files(files: ["Road trip.txt": "Name\tArtist"], zips: [:], skipped: []))
        var big = Data([0xFE, 0xFF])
        for u in "Né".utf16 { big.append(UInt8(u >> 8)); big.append(UInt8(u & 0xFF)) }
        XCTAssertEqual(Export.text(big), "Né")
        XCTAssertEqual(Export.text(Data([0xEF, 0xBB, 0xBF]) + Data("a,b".utf8)), "a,b")
    }

    func testAnEmptyFolderOrAPhotoSaysWhatToChoose() throws {
        let d = try scratch("empty")
        XCTAssertTrue(message { try Export.read([d]) }.contains("No library files"))
        let cat = d.appendingPathComponent("cat.jpg")
        try write("x", cat)
        XCTAssertTrue(message { try Export.read([cat]) }.contains("zip or folder"))
        XCTAssertTrue(message { try Export.read([]) }.contains("Choose the zip file or folder"))
        XCTAssertEqual(message { try Export.read([d.appendingPathComponent("gone.zip")]) }, "Tapedeck can't open that file.")
    }

    func testApplesZippedTracksFileTravelsAndAParentFolderNameHidesNothing() throws {
        let d = try scratch("comments") // the folder's own name holds a skip word
        try write("PKzip", d.appendingPathComponent("Apple Music Activity/Apple Music Library Tracks.json.zip"))
        try write("a,b", d.appendingPathComponent("Apple Music Activity/Apple Music - Favorites.csv"))
        try write("x", d.appendingPathComponent("Apple Music Activity/Apple Music Play Activity.csv"))
        try write("x", d.appendingPathComponent("Apple Music Activity/._Apple Music - Favorites.csv"))
        XCTAssertEqual(try Export.read([d]), .files(files: ["Apple Music Activity/Apple Music - Favorites.csv": "a,b"],
                                                    zips: ["Apple Music Activity/Apple Music Library Tracks.json.zip": Data("PKzip".utf8)], skipped: []))
    }

    func testChosenFilesAreOneUploadAndASmallZipAmongThemTravelsToo() throws {
        let d = try scratch("many")
        let lists = d.appendingPathComponent("Apple Music Library Playlists.json")
        let tracks = d.appendingPathComponent("Apple Music Library Tracks.json.zip")
        let cat = d.appendingPathComponent("cat.jpg")
        try write("[]", lists)
        try write("PK", tracks)
        try write("x", cat)
        XCTAssertEqual(try Export.read([lists, tracks, cat]),
                       .files(files: ["Apple Music Library Playlists.json": "[]"], zips: ["Apple Music Library Tracks.json.zip": Data("PK".utf8)],
                              skipped: ["cat.jpg (not part of a music export)"]))
        // A whole export zip chosen with other files: one at a time.
        let big = d.appendingPathComponent("export.zip")
        try sparse(big, Export.fileMax + 1)
        XCTAssertTrue(message { try Export.read([lists, big]) }.contains("one export zip"))
    }

    func testTooLargeAndUnreadableFilesAreReportedNotSwallowed() throws {
        let d = try scratch("skips")
        try write("{}", d.appendingPathComponent("Playlist1.json"))
        try sparse(d.appendingPathComponent("YourLibrary.json"), Export.fileMax + 1)
        let locked = d.appendingPathComponent("Playlist2.json")
        try write("{}", locked)
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: locked.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: locked.path) }
        let up = try Export.read([d])
        XCTAssertTrue(up.skipped.contains("YourLibrary.json (too large)"), "\(up.skipped)")
        guard case .files(let files, _, _) = up else { return XCTFail("a folder is sent as files") }
        if getuid() == 0 {
            XCTAssertEqual(files.count, 2) // root reads any file
        } else {
            XCTAssertEqual(Array(files.keys), ["Playlist1.json"])
            XCTAssertTrue(up.skipped.contains("Playlist2.json (can't be read)"), "\(up.skipped)")
        }
    }

    func testAFolderTooBigOrTooDeepIsRefusedBeforeReading() throws {
        let d = try scratch("big")
        for i in 0..<4 { try sparse(d.appendingPathComponent("Playlist\(i).json"), Export.fileMax - 1) }
        XCTAssertTrue(message { try Export.read([d]) }.contains("too large"), "200 MB of library files is refused from sizes alone")
        let deep = try scratch("deep")
        var p = deep
        for i in 0...(Export.depthMax + 1) { p = p.appendingPathComponent("d\(i)") }
        try write("{}", p.appendingPathComponent("Playlist1.json"))
        XCTAssertTrue(message { try Export.read([deep]) }.contains("nested too deep"))
        let wide = try scratch("wide")
        for i in 0...Export.entriesMax { FileManager.default.createFile(atPath: wide.appendingPathComponent("n\(i)").path, contents: nil) }
        XCTAssertTrue(message { try Export.read([wide]) }.contains("too many files"))
    }

    func testAWholeExportZipInsideAFolderSaysToChooseItAlone() throws {
        let d = try scratch("zipinside")
        try write("{}", d.appendingPathComponent("Playlist1.json"))
        try sparse(d.appendingPathComponent("takeout-001.zip"), Export.fileMax + 1)
        XCTAssertEqual(try Export.read([d]).skipped, ["takeout-001.zip (a whole export zip: choose it on its own)"])
    }

    func testTwoChosenFilesWithOneNameKeepTheFirstAndSaySo() throws {
        let a = try scratch("samename-a"), b = try scratch("samename-b")
        try write("{\"a\":1}", a.appendingPathComponent("Playlist1.json"))
        try write("{\"b\":2}", b.appendingPathComponent("Playlist1.json"))
        let upload = try Export.read([a.appendingPathComponent("Playlist1.json"), b.appendingPathComponent("Playlist1.json")])
        XCTAssertEqual(upload.skipped, ["Playlist1.json (another chosen file has the same name)"])
        guard case .files(let files, _, _) = upload else { return XCTFail("chosen files are sent as files") }
        XCTAssertEqual(files["Playlist1.json"].map { $0.contains("\"a\"") }, true)
    }

    func testALinkInsideAFolderIsNotFollowed() throws {
        let d = try scratch("link")
        let outside = try scratch("outside")
        try write("{}", outside.appendingPathComponent("Playlist9.json"))
        try write("{}", d.appendingPathComponent("Playlist1.json"))
        try FileManager.default.createSymbolicLink(at: d.appendingPathComponent("elsewhere"), withDestinationURL: outside)
        guard case .files(let files, _, _) = try Export.read([d]) else { return XCTFail("a folder is sent as files") }
        XCTAssertEqual(Array(files.keys), ["Playlist1.json"])
    }
}
