import Foundation
import XCTest
@testable import TapeDeckKit

final class OfflineIDTests: XCTestCase {
    func testYouTubeIdsAreValid() {
        XCTAssertTrue(OfflineID.isValid("pFptt7Cargc"))
        XCTAssertTrue(OfflineID.isValid("a-b_C9"))
        XCTAssertTrue(OfflineID.isValid(String(repeating: "x", count: 64)))
    }

    func testAnythingThatCouldLeaveTheFolderIsRefused() {
        for bad in ["", "..", ".", "../x", "a/b", "a\\b", "a.b", "a b", "é", "a\u{0}b", "~", String(repeating: "x", count: 65), "abc\n"] {
            XCTAssertFalse(OfflineID.isValid(bad), bad)
        }
    }

    func testFileNamesOnlyFromValidIdsAndKnownFormats() {
        XCTAssertEqual(OfflineFolder.fileName(id: "pFptt7Cargc", ext: "m4a"), "pFptt7Cargc.m4a")
        XCTAssertNil(OfflineFolder.fileName(id: "../etc", ext: "m4a"))
        XCTAssertNil(OfflineFolder.fileName(id: "pFptt7Cargc", ext: "exe"))
        XCTAssertNil(OfflineFolder.fileName(id: "pFptt7Cargc", ext: "m4a/../../x"))
        XCTAssertEqual(OfflineFolder.idOf(file: "pFptt7Cargc.mp3"), "pFptt7Cargc")
        XCTAssertNil(OfflineFolder.idOf(file: "../pFptt7Cargc.mp3"))
        XCTAssertNil(OfflineFolder.idOf(file: "index.json"))
        XCTAssertNil(OfflineFolder.idOf(file: "a.b.m4a"))
    }

    func testStoredNamesResolveOnlyInsideTheFolder() {
        let root = URL(fileURLWithPath: "/d/Downloads")
        XCTAssertEqual(OfflineFolder.url(of: "abc.m4a", in: root)?.path, "/d/Downloads/abc.m4a")
        XCTAssertNil(OfflineFolder.url(of: "../abc.m4a", in: root))
        XCTAssertNil(OfflineFolder.url(of: "/etc/passwd", in: root))
        XCTAssertNil(OfflineFolder.url(of: "sub/abc.m4a", in: root))
    }

    func testFormatsFromTheServersMimeType() {
        XCTAssertEqual(OfflineSize.fileExtension(mimeType: "audio/mp4"), "m4a")
        XCTAssertEqual(OfflineSize.fileExtension(mimeType: "Audio/MPEG; charset=binary"), "mp3")
        XCTAssertNil(OfflineSize.fileExtension(mimeType: "audio/webm"))
        XCTAssertNil(OfflineSize.fileExtension(mimeType: "application/json"))
        XCTAssertNil(OfflineSize.fileExtension(mimeType: nil))
    }
}

final class OfflineIndexTests: XCTestCase {
    func song(_ id: String?, _ kind: Kind = .song) -> Track { Track(title: (id ?? "none").uppercased(), videoId: id, kind: kind) }
    let t0 = Date(timeIntervalSince1970: 1_700_000_000)

    func testWantQueuesNewValidSongsOnceNewestFirst() {
        var index = OfflineIndex()
        let first = index.want([song("aaa"), song("bbb")], at: t0)
        XCTAssertEqual(first.map(\.videoId), ["aaa", "bbb"])
        let second = index.want([song("ccc"), song("aaa"), song("ccc"), song("../x"), song(nil), song("alb", .album)], at: t0)
        XCTAssertEqual(second.map(\.videoId), ["ccc"], "already wanted, repeated, invalid, missing ids and non-songs are left out")
        XCTAssertEqual(index.entries.map(\.id), ["ccc", "aaa", "bbb"])
        XCTAssertEqual(Set(index.waiting.map(\.id)), ["aaa", "bbb", "ccc"])
        XCTAssertTrue(index.done.isEmpty)
    }

    func testFinishedFailedAndRetried() {
        var index = OfflineIndex()
        _ = index.want([song("aaa"), song("bbb")], at: t0)
        XCTAssertTrue(index.finished("aaa", file: "aaa.m4a", bytes: 4_200_000))
        index.failed("bbb")
        XCTAssertEqual(index.entry("aaa")?.state, .done)
        XCTAssertEqual(index.entry("bbb")?.state, .failed)
        XCTAssertEqual(index.doneBytes, 4_200_000)
        // Asking again restarts only the failed one.
        XCTAssertEqual(index.want([song("aaa"), song("bbb")], at: t0).map(\.videoId), ["bbb"])
        XCTAssertEqual(index.entry("bbb")?.state, .waiting)
        // A finished song doesn't go back to failed.
        index.failed("aaa")
        XCTAssertEqual(index.entry("aaa")?.state, .done)
    }

    func testAFileForAnotherSongOrARemovedSongIsRefused() {
        var index = OfflineIndex()
        _ = index.want([song("aaa")], at: t0)
        XCTAssertFalse(index.finished("aaa", file: "bbb.m4a", bytes: 1))
        XCTAssertFalse(index.finished("aaa", file: "../aaa.m4a", bytes: 1))
        XCTAssertFalse(index.finished("zzz", file: "zzz.m4a", bytes: 1))
        XCTAssertEqual(index.entry("aaa")?.state, .waiting)
        XCTAssertNil(index.entry("zzz"))
    }

    func testRemoveFreesItsBytes() {
        var index = OfflineIndex()
        _ = index.want([song("aaa"), song("bbb")], at: t0)
        index.finished("aaa", file: "aaa.m4a", bytes: 3_000_000)
        index.finished("bbb", file: "bbb.mp3", bytes: 5_000_000)
        XCTAssertEqual(index.doneBytes, 8_000_000)
        XCTAssertEqual(index.remove("bbb")?.file, "bbb.mp3")
        XCTAssertEqual(index.doneBytes, 3_000_000)
        XCTAssertNil(index.remove("bbb"))
    }

    func testALengthThatCameLateIsKeptWithTheDownload() {
        var index = OfflineIndex()
        var known = song("bbb")
        known.duration = 200
        _ = index.want([song("aaa"), known], at: t0)
        XCTAssertTrue(index.setLength(215, of: "aaa"))
        XCTAssertEqual(index.entry("aaa")?.track.duration, 215)
        XCTAssertFalse(index.setLength(215, of: "bbb"), "the length it was listed with stays")
        XCTAssertFalse(index.setLength(215, of: "zzz"), "never downloaded")
        XCTAssertFalse(index.setLength(0, of: "aaa"))
        XCTAssertEqual(index.entries.map(\.track.duration), [215, 200])
    }

    func testPlayerPrefersTheLocalFileOnlyWhenItIsReallyThere() {
        let root = URL(fileURLWithPath: "/d")
        var index = OfflineIndex()
        _ = index.want([song("aaa"), song("bbb")], at: t0)
        XCTAssertNil(index.localFile(for: "aaa", in: root) { _ in true }, "still downloading: stream it")
        index.finished("aaa", file: "aaa.m4a", bytes: 1)
        XCTAssertEqual(index.localFile(for: "aaa", in: root) { _ in true }?.path, "/d/aaa.m4a")
        XCTAssertNil(index.localFile(for: "aaa", in: root) { _ in false }, "file gone: stream it")
        XCTAssertNil(index.localFile(for: "zzz", in: root) { _ in true }, "never downloaded: stream it")
    }

    func testSummaryAndSizes() {
        var index = OfflineIndex()
        XCTAssertEqual(index.summary, "0 songs · 0 KB")
        _ = index.want([song("aaa"), song("bbb")], at: t0)
        index.finished("aaa", file: "aaa.m4a", bytes: 4_230_000)
        XCTAssertEqual(index.summary, "1 song · 4.2 MB")
        index.finished("bbb", file: "bbb.m4a", bytes: 80_000_000)
        XCTAssertEqual(index.summary, "2 songs · 84 MB")
        XCTAssertEqual(OfflineSize.text(512), "1 KB")
        XCTAssertEqual(OfflineSize.text(999_000), "999 KB")
        XCTAssertEqual(OfflineSize.text(12_400_000), "12 MB")
        XCTAssertEqual(OfflineSize.text(1_340_000_000), "1.3 GB")
    }

    func testSharedPinsRetainEntryUntilFinalPinRemoved() {
        var index = OfflineIndex()
        // First downloaded as an individual track (default pin "track:aaa")
        let first = index.want([song("aaa")], at: t0)
        XCTAssertEqual(first.map(\.videoId), ["aaa"])
        XCTAssertTrue(index.finished("aaa", file: "aaa.m4a", bytes: 4_000, revision: "\"rev1\""))
        XCTAssertEqual(index.entry("aaa")?.pins, ["track:aaa"])
        XCTAssertEqual(index.entry("aaa")?.revision, "\"rev1\"")

        // Adding album pin to an already-downloaded song attaches the pin without redownloading.
        let second = index.want([song("aaa"), song("bbb")], pin: "album:A1", at: t0)
        XCTAssertEqual(second.map(\.videoId), ["bbb"])
        XCTAssertEqual(index.entry("aaa")?.pins, ["track:aaa", "album:A1"])
        XCTAssertEqual(index.entry("bbb")?.pins, ["album:A1"])
        XCTAssertTrue(index.finished("bbb", file: "bbb.m4a", bytes: 5_000))

        // Removing album pin deletes "bbb" (only owned by album:A1) but retains "aaa" (still pinned by track:aaa).
        let removedByAlbum = index.removePin("album:A1")
        XCTAssertEqual(removedByAlbum.map(\.id), ["bbb"])
        XCTAssertNil(index.entry("bbb"))
        XCTAssertEqual(index.entry("aaa")?.pins, ["track:aaa"])

        // Removing final track pin deletes "aaa".
        let removedByTrack = index.removePin("track:aaa")
        XCTAssertEqual(removedByTrack.map(\.id), ["aaa"])
        XCTAssertNil(index.entry("aaa"))
    }

    func testLegacyEntryJsonWithoutPinsDecodesWithDefaultTrackPin() throws {
        let legacyJSON = """
        {
          "entries": [
            {
              "id": "abc12345678",
              "track": { "title": "Legacy", "artists": ["A"], "videoId": "abc12345678", "kind": "song", "owned": false, "liked": false },
              "state": "done",
              "file": "abc12345678.m4a",
              "bytes": 12345,
              "added": 1700000000
            }
          ]
        }
        """
        let decoded = try JSONDecoder().decode(OfflineIndex.self, from: Data(legacyJSON.utf8))
        XCTAssertEqual(decoded.entries.count, 1)
        XCTAssertEqual(decoded.entries[0].pins, ["track:abc12345678"])
        XCTAssertNil(decoded.entries[0].revision)
    }
}

final class OfflineFolderTests: XCTestCase {
    var dir: URL!
    var folder: OfflineFolder!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("offline-\(UUID().uuidString)")
        folder = OfflineFolder(root: dir.appendingPathComponent("Downloads"))
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    func temp(_ bytes: Int) throws -> URL {
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent(UUID().uuidString)
        try Data(count: bytes).write(to: url)
        return url
    }

    func testAdoptStoresTheDownloadUnderItsIdAndTheIndexSurvivesARestart() throws {
        let landed = try XCTUnwrap(folder.adopt(try temp(2_000), id: "aaa", ext: "m4a"))
        XCTAssertEqual(landed.file, "aaa.m4a")
        XCTAssertEqual(landed.bytes, 2_000)
        var index = OfflineIndex()
        _ = index.want([Track(title: "A", videoId: "aaa")], at: Date(timeIntervalSince1970: 1_700_000_000))
        XCTAssertTrue(index.finished("aaa", file: landed.file, bytes: landed.bytes))
        folder.save(index)
        let again = OfflineFolder(root: folder.root).loadIndex()
        XCTAssertEqual(again, index)
        let url = try XCTUnwrap(again.localFile(for: "aaa", in: folder.root) { FileManager.default.fileExists(atPath: $0.path) })
        XCTAssertEqual(try Data(contentsOf: url).count, 2_000)
    }

    func testAdoptRefusesBadIdsAndDeletesTheTemporaryFile() throws {
        let tmp = try temp(10)
        XCTAssertNil(folder.adopt(tmp, id: "../../evil", ext: "m4a"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: tmp.path))
        XCTAssertNil(folder.adopt(try temp(10), id: "aaa", ext: "sh"))
        XCTAssertEqual(folder.usedBytes(), 0)
        XCTAssertFalse(FileManager.default.fileExists(atPath: dir.appendingPathComponent("evil.m4a").path))
    }

    func testDeletingADownloadFreesItsSpaceOnDisk() throws {
        var index = OfflineIndex()
        _ = index.want([Track(title: "A", videoId: "aaa"), Track(title: "B", videoId: "bbb")], at: .now)
        for id in ["aaa", "bbb"] {
            let landed = try XCTUnwrap(folder.adopt(try temp(50_000), id: id, ext: "mp3"))
            index.finished(id, file: landed.file, bytes: landed.bytes)
        }
        folder.save(index)
        XCTAssertEqual(folder.usedBytes(), 100_000, "the index file is not counted")
        let removed = try XCTUnwrap(index.remove("aaa"))
        folder.delete(file: try XCTUnwrap(removed.file))
        XCTAssertEqual(folder.usedBytes(), 50_000)
        XCTAssertNil(index.localFile(for: "aaa", in: folder.root) { FileManager.default.fileExists(atPath: $0.path) })
    }

    func testSweepDeletesFilesNoFinishedSongPointsAt() throws {
        var index = OfflineIndex()
        _ = index.want([Track(title: "A", videoId: "aaa"), Track(title: "B", videoId: "bbb")], at: .now)
        let a = try XCTUnwrap(folder.adopt(try temp(1_000), id: "aaa", ext: "m4a"))
        index.finished("aaa", file: a.file, bytes: a.bytes)
        _ = folder.adopt(try temp(3_000), id: "bbb", ext: "m4a")   // landed, but its song was removed meanwhile
        index.remove("bbb")
        folder.save(index)
        XCTAssertEqual(folder.sweep(keeping: index), 3_000)
        XCTAssertEqual(folder.usedBytes(), 1_000)
        XCTAssertNotNil(index.localFile(for: "aaa", in: folder.root) { FileManager.default.fileExists(atPath: $0.path) })
        XCTAssertTrue(FileManager.default.fileExists(atPath: folder.root.appendingPathComponent("index.json").path))
    }

    func testSweepRespectsExcludedLeasedIDs() throws {
        var index = OfflineIndex()
        _ = index.want([Track(title: "A", videoId: "aaa")], at: .now)
        _ = try XCTUnwrap(folder.adopt(try temp(2_500), id: "aaa", ext: "m4a"))
        index.remove("aaa")
        folder.save(index)
        // Leased song file is preserved while in use, then deleted once lease is released.
        XCTAssertEqual(folder.sweep(keeping: index, excludingIDs: ["aaa"]), 0)
        XCTAssertEqual(folder.usedBytes(), 2_500)
        XCTAssertEqual(folder.sweep(keeping: index), 2_500)
        XCTAssertEqual(folder.usedBytes(), 0)
    }

    func testAHandEditedIndexCannotPointOutsideTheFolder() throws {
        let bad = OfflineIndex(entries: [
            OfflineEntry(id: "aaa", track: Track(title: "A", videoId: "aaa"), state: .done, file: "../../secret.m4a", bytes: 1, added: .now),
            OfflineEntry(id: "../x", track: Track(title: "X"), state: .done, file: "x.m4a", bytes: 1, added: .now),
            OfflineEntry(id: "bbb", track: Track(title: "B", videoId: "bbb"), state: .done, file: "bbb.m4a", bytes: 1, added: .now),
        ])
        folder.save(bad)
        XCTAssertEqual(folder.loadIndex().entries.map(\.id), ["bbb"])
    }
}

final class OfflineClientTests: XCTestCase {
    var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    func testAnAlbumDownloadsItsSongsFromTheRecordedAnswer() async throws {
        let here = URL(fileURLWithPath: #filePath)
        let repo = (0..<5).reduce(here) { u, _ in u.deletingLastPathComponent() }
        StubProtocol.answer = (200, try String(contentsOf: repo.appendingPathComponent("player/core/tests/fixtures/album.json"), encoding: .utf8))
        let songs = try await client.songsToDownload(Track(title: "Currents", albumId: "MPREb_AjwAqo5hI0U", kind: .album))
        XCTAssertEqual(StubProtocol.seen.first?.url?.path, "/api/album/MPREb_AjwAqo5hI0U")
        XCTAssertEqual(StubProtocol.seen.first?.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
        XCTAssertFalse(songs.isEmpty)
        XCTAssertEqual(songs.first?.videoId, "pFptt7Cargc")
        XCTAssertTrue(songs.allSatisfy { $0.kind == .song })
    }

    func testAPlaylistAsksForThePlaylist() async throws {
        StubProtocol.answer = (200, #"{"playlist_id":"PL1","title":"Mix","tracks":[{"title":"One","video_id":"abc"}]}"#)
        let songs = try await client.songsToDownload(Track(title: "Mix", playlistId: "PL1", kind: .playlist))
        XCTAssertEqual(StubProtocol.seen.first?.url?.path, "/api/playlist/PL1")
        XCTAssertEqual(songs.map(\.videoId), ["abc"])
    }

    /// The Downloads page prints it after "Couldn't download ...".
    func testAnAlbumOrPlaylistThatCantBeListedShowsTheServersWords() async {
        StubProtocol.answer = (502, #"{"error":"YouTube didn't answer. Try again in a moment."}"#)
        for item in [Track(title: "Currents", albumId: "MPREb_1", kind: .album), Track(title: "Mix", playlistId: "PL1", kind: .playlist)] {
            do { _ = try await client.songsToDownload(item); XCTFail("listed") }
            catch { XCTAssertEqual(error, .rejected("YouTube didn't answer. Try again in a moment.")) }
        }
    }

    func testASongIsItselfAndAnArtistIsNothing() async throws {
        let s = Track(title: "S", videoId: "abc")
        let got = try await client.songsToDownload(s)
        XCTAssertEqual(got, [s])
        let none = try await client.songsToDownload(Track(title: "A", artistId: "UC1", kind: .artist))
        XCTAssertTrue(none.isEmpty)
        XCTAssertTrue(StubProtocol.seen.isEmpty, "neither asks the server")
    }
}
