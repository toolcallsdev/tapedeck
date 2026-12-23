import Foundation
import XCTest
@testable import TapeDeckKit

/// A recorded server answer, exactly as the server wrote it.
private func raw(_ name: String) throws -> String {
    let repo = (0..<5).reduce(URL(fileURLWithPath: #filePath)) { u, _ in u.deletingLastPathComponent() }
    return try String(contentsOf: repo.appendingPathComponent("player/core/tests/fixtures/\(name)"), encoding: .utf8)
}

private func json(_ r: URLRequest) throws -> [String: Any] {
    try XCTUnwrap(JSONSerialization.jsonObject(with: r.httpBody ?? Data()) as? [String: Any])
}

/// Library, Likes, downloads, jobs and undo against the Mac app's recorded answers.
final class LibraryClientTests: XCTestCase {
    var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    func testLibraryAsksForTheNewestRowsAndMarksThemOwned() async throws {
        StubProtocol.answer = (200, try raw("library_public.json"))
        let rows = try await client.library()
        XCTAssertEqual(rows.map(\.title), ["Let It Happen", "Nangs", "The Moment"])
        XCTAssertTrue(rows.allSatisfy { $0.owned && $0.kind == .song && $0.job == nil })
        XCTAssertEqual(rows[0].videoId, "pFptt7Cargc")
        XCTAssertNotNil(rows[0].cover)
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "GET")
        XCTAssertEqual(r.url?.path, "/api/library")
        XCTAssertEqual(r.url?.query, "limit=5000")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
    }

    func testOwnerLibraryRowsCarryTheirJobAndNeverSendItBack() async throws {
        StubProtocol.answer = (200, try raw("library_owner_public.json"))
        let rows = try await client.library(limit: 2)
        XCTAssertEqual(rows.map(\.job), [2, 1])
        XCTAssertEqual(StubProtocol.seen.first?.url?.query, "limit=2")

        // Unliking or playing a library row sends its track without the job.
        StubProtocol.seen = []
        StubProtocol.answer = (200, #"{"ok":true}"#)
        try await client.event(rows[0], .unlike)
        let event = try json(try XCTUnwrap(StubProtocol.seen.first))
        let track = try XCTUnwrap(event["track"] as? [String: Any])
        XCTAssertEqual(track["video_id"] as? String, "pFptt7Cargc")
        XCTAssertNil(track["job"], "the job id must never be sent back")

        // Downloading a row sends its video id and nothing else.
        StubProtocol.seen = []
        StubProtocol.answer = (202, #"{"id":7,"status":"queued","label":"Let It Happen","actor":"owner","total":1}"#)
        let item = try XCTUnwrap(DownloadItem(rows[0]))
        let job = try await client.download([item])
        XCTAssertEqual(job.id, 7)
        let sent = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(try json(sent) as NSDictionary, ["items": [["video_id": "pFptt7Cargc"]]] as NSDictionary)
        XCTAssertFalse(String(decoding: sent.httpBody ?? Data(), as: UTF8.self).contains("job"))
    }

    func testLikesAreAPlainList() async throws {
        StubProtocol.answer = (200, try raw("library_public.json"))
        let rows = try await client.likes()
        XCTAssertEqual(rows.count, 3)
        XCTAssertFalse(rows[0].owned, "only library rows are marked owned by the client")
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.url?.path, "/api/likes")
        XCTAssertNil(r.url?.query)
    }

    func testJobsAskForTheNewestFifty() async throws {
        StubProtocol.answer = (200, try raw("jobs_public.json"))
        let jobs = try await client.jobs()
        XCTAssertEqual(jobs.map(\.id), [6, 5, 4])
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.url?.path, "/api/jobs")
        XCTAssertEqual(r.url?.query, "limit=50")
    }

    func testDownloadPostsEveryItemAsOneJob() async throws {
        StubProtocol.answer = (202, #"{"id":8,"status":"queued"}"#)
        let job = try await client.download([.videoId("aaaaaaaaaaa"), .albumId("MPREb_1"), .playlistId("PL1"), .spotify("https://open.spotify.com/album/x")])
        XCTAssertEqual(job.id, 8)
        XCTAssertEqual(job.total, 0)
        XCTAssertTrue(job.isActive)
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/downloads")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Content-Type"), "application/json")
        let expected: NSDictionary = ["items": [["video_id": "aaaaaaaaaaa"], ["album_id": "MPREb_1"], ["playlist_id": "PL1"],
                                                ["spotify": "https://open.spotify.com/album/x"]]]
        XCTAssertEqual(try json(r) as NSDictionary, expected)
    }

    func testDownloadRefusedShowsTheServersWords() async {
        StubProtocol.answer = (400, #"{"error":"items must be a non-empty list of objects"}"#)
        do { _ = try await client.download([]); XCTFail("downloaded nothing") }
        catch { XCTAssertEqual(error, .rejected("items must be a non-empty list of objects")) }
    }

    func testUndoPostsToTheJobAndCountsTheFilesRemoved() async throws {
        StubProtocol.answer = (200, #"{"removed":2}"#)
        let removed = try await client.undoJob(4)
        XCTAssertEqual(removed, 2)
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/jobs/4/undo")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
        XCTAssertTrue(try json(r).isEmpty, "undo sends an empty object")
    }

    func testUndoRefusalsKeepTheirStatus() async {
        // Still running: the page says "That download is still running."
        StubProtocol.answer = (409, #"{"error":"job 6 is still running; undo it when it has finished"}"#)
        do { _ = try await client.undoJob(6); XCTFail("undid a running job") }
        catch { XCTAssertEqual(error, .status(409)) }
        // Someone else's download.
        StubProtocol.answer = (403, #"{"error":"you can only undo downloads you started"}"#)
        do { _ = try await client.undoJob(3); XCTFail("undid someone else's job") }
        catch { XCTAssertEqual(error, .status(403)) }
        // No files recorded for the job.
        StubProtocol.answer = (404, #"{"error":"no files recorded for job 9"}"#)
        do { _ = try await client.undoJob(9); XCTFail("undid nothing") }
        catch { XCTAssertEqual(error, .notFound) }
        StubProtocol.answer = (401, "{}")
        do { _ = try await client.undoJob(4); XCTFail("undid while signed out") }
        catch { XCTAssertEqual(error, .unauthorized) }
    }
}

/// The shapes and the words of the Library, Likes and Activity pages.
final class LibraryTextTests: XCTestCase {
    func testJobsFixtureDecodes() throws {
        let jobs = try fixture("jobs_public.json", as: [Job].self)
        XCTAssertEqual(jobs.map(\.status), ["running", "queued", "failed"])
        XCTAssertEqual(jobs[0].done, 7)
        XCTAssertEqual(jobs[0].total, 20)
        XCTAssertNil(jobs[0].finished)
        XCTAssertEqual(jobs[2].failed, 2)
        XCTAssertEqual(jobs[1].actor, "agent")
        XCTAssertEqual(jobs[2].finished, "2026-11-30T21:14:00.000000+00:00")
        XCTAssertEqual(jobs.map(\.isActive), [true, true, false])
        XCTAssertEqual(jobs.map(\.canUndo), [false, false, true])
        XCTAssertEqual(jobs[0].progress, 0.35, accuracy: 0.0001)
    }

    func testUndoIsOnlyOfferedWhereADownloadAddedFiles() throws {
        // Every song of the second one was in the library already. An older server (the third) doesn't say.
        let json = #"[{"id":3,"status":"done","done":2,"added":1},{"id":2,"status":"done","done":2,"added":0},{"id":1,"status":"done","done":2}]"#
        XCTAssertEqual(try JSONDecoder().decode([Job].self, from: Data(json.utf8)).map(\.canUndo), [true, false, true])
    }

    func testJobRowsSayWhatTheMacSays() throws {
        let jobs = try fixture("jobs_public.json", as: [Job].self)
        XCTAssertEqual(jobs[0].title, "HARDSTONE PSYCHO")
        XCTAssertEqual(jobs[0].startedLine, "Started by owner · 20 songs")
        XCTAssertEqual(jobs[1].startedLine, "Started by an agent · 50 songs")
        XCTAssertEqual(Job(id: 1, status: "done", actor: "sam", total: 1).startedLine, "Started by sam · 1 song")
        XCTAssertEqual(Job(id: 1, status: "done", total: 2).startedLine, "Started by owner · 2 songs", "the first servers named no one")
        XCTAssertEqual(Job(id: 1, status: "done").title, "Download")
        XCTAssertEqual(jobs[0].countLine, "7 / 20")
        XCTAssertNil(jobs[0].chip, "a running job shows its progress bar")
        XCTAssertNil(jobs[0].failedChip)
        XCTAssertEqual(jobs[1].chip?.label, "Queued")
        XCTAssertEqual(jobs[1].chip?.tone, .plain)
        XCTAssertEqual(jobs[2].chip?.label, "Failed")
        XCTAssertEqual(jobs[2].chip?.tone, .bad)
        XCTAssertEqual(jobs[2].failedChip, "2 failed")
        XCTAssertEqual(Job(id: 1, status: "done").chip?.label, "Done")
        XCTAssertEqual(Job(id: 1, status: "done").chip?.tone, .ok)
        XCTAssertEqual(Job(id: 1, status: "undone").chip?.label, "Undone")
        XCTAssertEqual(Job(id: 1, status: "paused").chip?.label, "Unknown")
        XCTAssertEqual(Job(id: 1, status: "running", total: 0).progress, 0)
        XCTAssertEqual(Job(id: 1, status: "running", total: 2, done: 5).progress, 1)
    }

    /// The Mac app's `job_times_follow_the_status`.
    func testJobTimesFollowTheStatus() throws {
        func job(_ status: String) -> Job { Job(id: 1, status: status, total: 1, created: "2026-12-02T21:10:00+00:00") }
        let created = try XCTUnwrap(LibraryText.parseISO("2026-12-02T21:10:00+00:00"))
        let utc = try XCTUnwrap(TimeZone(secondsFromGMT: 0))
        let plusTwo = try XCTUnwrap(TimeZone(secondsFromGMT: 7200))
        XCTAssertEqual(job("queued").timeLine(now: created + 60), "Waiting")
        XCTAssertEqual(job("running").timeLine(now: created + 120), "Started 2 min ago")
        XCTAssertEqual(job("done").timeLine(now: created, zone: utc), "2026-12-02 21:10")
        XCTAssertEqual(job("failed").timeLine(now: created, zone: plusTwo), "2026-12-02 23:10")
        XCTAssertEqual(Job(id: 1, status: "done").timeLine(now: created), "")
        XCTAssertEqual(Job(id: 1, status: "running").timeLine(now: created), "")
    }

    func testServerTimesParse() throws {
        XCTAssertEqual(LibraryText.parseISO("1970-01-02T00:00:00Z"), 86_400)
        XCTAssertEqual(LibraryText.parseISO("1970-01-01 00:01:00"), 60)
        let reference = try XCTUnwrap(ISO8601DateFormatter().date(from: "2026-11-30T21:10:00+00:00")).timeIntervalSince1970
        XCTAssertEqual(LibraryText.parseISO("2026-11-30T21:10:00.000000+00:00"), reference)
        XCTAssertEqual(LibraryText.parseISO("2026-11-30T23:10:00+02:00"), reference)
        XCTAssertEqual(LibraryText.parseISO("2026-11-30T15:40:00-05:30"), reference)
        XCTAssertEqual(LibraryText.parseISO(" 2026-11-30 21:10:00 "), reference)
        XCTAssertEqual(LibraryText.parseISO("2026-11-30"), reference - 21 * 3600 - 600)
        XCTAssertEqual(LibraryText.parseISO("2024-02-29T00:00:00Z"), try XCTUnwrap(ISO8601DateFormatter().date(from: "2024-02-29T00:00:00Z")).timeIntervalSince1970)
        XCTAssertNil(LibraryText.parseISO("yesterday"))
        XCTAssertNil(LibraryText.parseISO(""))
    }

    func testAgoAndTotals() {
        XCTAssertEqual(LibraryText.ago(-5), "just now")
        XCTAssertEqual(LibraryText.ago(59), "just now")
        XCTAssertEqual(LibraryText.ago(4 * 60 + 30), "4 min ago")
        XCTAssertEqual(LibraryText.ago(2 * 3600 + 5), "2 hr ago")
        XCTAssertEqual(LibraryText.ago(47 * 3600), "47 hr ago")
        XCTAssertEqual(LibraryText.ago(3 * 86_400 + 60), "3 days ago")
        XCTAssertEqual(LibraryText.total(seconds: 19 * 60 + 10), "19 min")
        XCTAssertEqual(LibraryText.total(seconds: 3600 + 4 * 60), "1 hr 4 min")
        XCTAssertEqual(LibraryText.total(seconds: 3569), "59 min")
        XCTAssertEqual(LibraryText.total(seconds: 3570), "1 hr 0 min")
        XCTAssertEqual(LibraryText.total(seconds: 7199), "2 hr 0 min")
        XCTAssertEqual(LibraryText.removed(1), "Removed 1 file")
        XCTAssertEqual(LibraryText.removed(2), "Removed 2 files")
        XCTAssertEqual(LibraryText.removed(0), "Removed 0 files")
    }

    func testSongsAndTimeAddsTheLengthsItHas() throws {
        let songs = try fixture("feed_public.json", as: Feed.self).shelves[0].items
        XCTAssertEqual(songs.compactMap(\.duration), [169, 225, 217])
        XCTAssertEqual(LibraryText.songsAndTime(songs), "4 songs · 10 min")
        XCTAssertEqual(LibraryText.songsAndTime([Track(title: "One", duration: 3600 + 240)]), "1 song · 1 hr 4 min")
        XCTAssertEqual(LibraryText.songsAndTime([]), "0 songs · 0 min")
    }

    func testFilterLooksAtTitleArtistAndAlbum() throws {
        let rows = try fixture("library_public.json", as: [Track].self)
        XCTAssertEqual(LibraryText.filter(rows, " nangs ").map(\.title), ["Nangs"])
        XCTAssertEqual(LibraryText.filter(rows, "TAME").count, 3)
        XCTAssertEqual(LibraryText.filter(rows, "currents").count, 3)
        XCTAssertEqual(LibraryText.filter(rows, "   "), rows)
        XCTAssertTrue(LibraryText.filter(rows, "zzz").isEmpty)
        XCTAssertEqual(LibraryText.filter([Track(title: "No album")], "album").count, 1)
        XCTAssertTrue(LibraryText.filter([Track(title: "No album")], "currents").isEmpty)
    }

    func testSongsSortByTitleOrByFirstArtist() {
        let rows = [Track(title: "Nangs", artists: ["Tame Impala"]), Track(title: "alone again", artists: ["beach house", "Zed"]),
                    Track(title: "Let It Happen", artists: ["Tame Impala"]), Track(title: "Intro")]
        XCTAssertEqual(LibraryText.alphabetical(rows).map(\.title), ["alone again", "Intro", "Let It Happen", "Nangs"])
        XCTAssertEqual(LibraryText.alphabetical(rows, byArtist: true).map(\.title), ["Intro", "alone again", "Let It Happen", "Nangs"])
    }

    func testDownloadItemTakesOnlyTheId() throws {
        XCTAssertEqual(DownloadItem(Track(title: "S", videoId: "abcdefghijk", albumId: "MPRE1", job: 9)), .videoId("abcdefghijk"))
        XCTAssertEqual(DownloadItem(Track(title: "A", videoId: "abcdefghijk", albumId: "MPRE1", kind: .album)), .albumId("MPRE1"))
        XCTAssertEqual(DownloadItem(Track(title: "P", playlistId: "PL1", kind: .playlist)), .playlistId("PL1"))
        XCTAssertNil(DownloadItem(Track(title: "Artist", artistId: "UC1", kind: .artist)))
        XCTAssertNil(DownloadItem(Track(title: "No id")))
        XCTAssertNil(DownloadItem(Track(title: "Empty id", videoId: "")))
        // The same keys under a plain encoder and under the client's snake_case one.
        for encoder in [JSONEncoder(), Client.encoder] {
            let one = try JSONSerialization.jsonObject(with: encoder.encode(DownloadItem.videoId("abcdefghijk"))) as? [String: String]
            XCTAssertEqual(one, ["video_id": "abcdefghijk"])
            let list = try JSONSerialization.jsonObject(with: encoder.encode(DownloadItem.playlistId("PL1"))) as? [String: String]
            XCTAssertEqual(list, ["playlist_id": "PL1"])
        }
    }
}
