import Foundation
import XCTest
@testable import TapeDeckKit

/// Search and the detail pages decode the same recorded answers as the Mac app's `player/core/tests/parse.rs`.
final class BrowseParseTests: XCTestCase {
    func testSearchAllHasEveryKindAndATopResult() throws {
        let s = try fixture("search_all.json", as: SearchAll.self)
        XCTAssertEqual([s.songs.count, s.albums.count, s.artists.count], [5, 3, 5])
        XCTAssertFalse(s.isEmpty)
        XCTAssertTrue(s.songs.allSatisfy { $0.kind == .song && $0.videoId != nil && $0.page == nil })
        XCTAssertTrue(s.albums.allSatisfy { $0.kind == .album && $0.albumId != nil })
        XCTAssertEqual(s.albums[0].page, .album("MPREb_AjwAqo5hI0U"))
        // The first artist is the top result; it opens that artist's page.
        XCTAssertEqual(s.topResult?.title, "Tame Impala")
        XCTAssertEqual(s.topResult?.page, .artist("UCGz-eguN8tcic5kUG4s1ZgA"))
    }

    func testTopResultFallsBackToTheFirstAlbum() {
        let album = Track(title: "Currents", albumId: "MPREb_1", kind: .album)
        XCTAssertEqual(SearchAll(songs: [Track(title: "x")], albums: [album]).topResult, album)
        XCTAssertNil(SearchAll(songs: [Track(title: "x")]).topResult)
        XCTAssertTrue(SearchAll().isEmpty)
    }

    func testAnswerWithMissingKindsStillDecodes() throws {
        let s = try Client.decoder.decode(SearchAll.self, from: Data(#"{"songs":[{"title":"a","video_id":"v1"}]}"#.utf8))
        XCTAssertEqual(s.songs.map(\.videoId), ["v1"])
        XCTAssertTrue(s.albums.isEmpty && s.artists.isEmpty)
    }

    func testAlbumHasItsTracksAndMetaLine() throws {
        let a = try fixture("album.json", as: Album.self)
        XCTAssertEqual(a.albumId, "MPREb_AjwAqo5hI0U")
        XCTAssertEqual(a.title, "Currents")
        XCTAssertEqual(a.year, "2015")
        XCTAssertEqual(a.artists, ["Tame Impala"])
        XCTAssertNotNil(a.cover)
        XCTAssertEqual(a.tracks.count, 13)
        XCTAssertTrue(a.tracks.allSatisfy { $0.duration != nil && $0.videoId != nil })
        XCTAssertEqual(a.tracks[0].title, "Let It Happen")
        XCTAssertEqual(a.meta, "Tame Impala · 2015 · 13 songs · 51 min")
        XCTAssertEqual(a.artistId, "UCGz-eguN8tcic5kUG4s1ZgA")
        // Every track is by the album's artist, so no row repeats the name.
        XCTAssertFalse(a.tracks.contains(where: a.showsArtists))
        var guest = a.tracks[0]
        guest.artists = ["Tame Impala", "SZA"]
        XCTAssertTrue(a.showsArtists(of: guest))
    }

    func testAlbumMetaLeavesOutWhatTheServerDidNotSend() {
        let a = Album(albumId: "x", title: "t", tracks: [Track(title: "one", duration: 60)])
        XCTAssertEqual(a.meta, "1 song · 1 min")
        XCTAssertNil(a.artistId)
    }

    func testArtistHasSongsShelvesAndARadioSeed() throws {
        let a = try fixture("artist.json", as: Artist.self)
        XCTAssertEqual(a.artistId, "UCGz-eguN8tcic5kUG4s1ZgA")
        XCTAssertEqual(a.name, "Tame Impala")
        XCTAssertEqual([a.songs.count, a.albums.count, a.singles.count, a.related.count], [5, 7, 10, 10])
        XCTAssertEqual(a.radioSeed, "JWxoRY7AFSw")
        XCTAssertEqual(a.albums[0].page, .album("MPREb_YhRdWFSgBWD"))
        // Related artists carry only a title, a cover and their id.
        XCTAssertEqual(a.related[0].kind, .artist)
        XCTAssertEqual(a.related[0].page, .artist("UCU3rXoHt2bCYbpV3s_sJlgw"))
    }

    func testArtistWithOnlyANameDecodes() throws {
        let a = try Client.decoder.decode(Artist.self, from: Data(#"{"artist_id":"UC1","name":"New"}"#.utf8))
        XCTAssertTrue(a.songs.isEmpty && a.albums.isEmpty && a.singles.isEmpty && a.related.isEmpty)
        XCTAssertNil(a.radioSeed)
    }

    func testPlaylistDecodes() throws {
        let json = #"{"playlist_id":"PLabc","title":"Road","tracks":[{"title":"a","video_id":"v1","duration":61},{"title":"b","video_id":"v2"}]}"#
        let p = try Client.decoder.decode(Playlist.self, from: Data(json.utf8))
        XCTAssertEqual(p.playlistId, "PLabc")
        XCTAssertEqual(p.title, "Road")
        XCTAssertNil(p.cover)
        XCTAssertEqual(p.tracks.map(\.videoId), ["v1", "v2"])
        XCTAssertEqual(BrowseText.songsAndTime(p.tracks), "2 songs · 1 min")
    }

    func testSpotifyTracksAreNotYetMatched() throws {
        let s = try fixture("spotify_public.json", as: SpotifyImport.self)
        XCTAssertEqual(s.name, "Currents")
        XCTAssertFalse(s.truncated)
        XCTAssertEqual(s.tracks.count, 4)
        XCTAssertTrue(s.tracks.allSatisfy { $0.spotifyId != nil && $0.videoId == nil })
        // A Spotify track is found by searching for its title and artists.
        XCTAssertEqual(s.tracks[0].searchText, "Let It Happen Tame Impala")
    }
}

final class BrowseTextTests: XCTestCase {
    func testTimesAndTotalsReadAsTheMacAppWritesThem() {
        XCTAssertEqual(BrowseText.time(67), "1:07")
        XCTAssertEqual(BrowseText.time(253), "4:13")
        XCTAssertEqual(BrowseText.time(-3), "0:00")
        XCTAssertEqual(BrowseText.total(19 * 60 + 10), "19 min")
        XCTAssertEqual(BrowseText.total(3600 + 4 * 60), "1 hr 4 min")
        XCTAssertEqual(BrowseText.total(7199), "2 hr 0 min")
        let t = { (d: Int) in Track(title: "x", duration: d) }
        XCTAssertEqual(BrowseText.songsAndTime([t(1200), t(2640)]), "2 songs · 1 hr 4 min")
        XCTAssertEqual(BrowseText.songsAndTime([t(60)]), "1 song · 1 min")
        XCTAssertEqual(BrowseText.songsAndTime([]), "0 songs · 0 min")
    }

    func testSpotifyLinksAreRecognised() {
        XCTAssertEqual(BrowseText.spotifyLink(" https://open.spotify.com/playlist/37i9dQZF1DX0XUsuxWHRQd?si=x "),
                       "https://open.spotify.com/playlist/37i9dQZF1DX0XUsuxWHRQd?si=x")
        XCTAssertEqual(BrowseText.spotifyLink("spotify:album:1"), "spotify:album:1")
        XCTAssertNil(BrowseText.spotifyLink("don toliver"))
        XCTAssertNil(BrowseText.spotifyLink("https://music.youtube.com/watch?v=abc"))
        XCTAssertNil(BrowseText.spotifyLink(""))
    }

    func testFilterNamesTheServersKind() {
        XCTAssertEqual(SearchFilter.allCases.map(\.label), ["All", "Songs", "Albums", "Artists"])
        XCTAssertEqual(SearchFilter.allCases.map(\.kind), [nil, "songs", "albums", "artists"])
    }

    func testASongOpensNoPageAndAnItemWithoutItsIdOpensNone() {
        XCTAssertNil(Track(title: "s", videoId: "v").page)
        XCTAssertNil(Track(title: "a", kind: .album).page)
        XCTAssertEqual(Track(title: "p", playlistId: "PL1", kind: .playlist).page, .playlist("PL1"))
    }
}

/// What each call asks the server for, against the stub in `ClientTests.swift`.
final class BrowseClientTests: XCTestCase {
    var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    private func seenURL() throws -> String {
        try XCTUnwrap(StubProtocol.seen.first?.url?.absoluteString)
    }

    func testSearchAllAsksForEveryKindWithTheQueryEncoded() async throws {
        StubProtocol.answer = (200, #"{"songs":[{"title":"a","video_id":"v1","kind":"song"}],"albums":[],"artists":[]}"#)
        let s = try await client.search("tame impala & co", limit: 12)
        XCTAssertEqual(s.songs.first?.videoId, "v1")
        XCTAssertEqual(try seenURL(), "http://h:4540/api/search?q=tame%20impala%20%26%20co&kind=all&limit=12")
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "GET")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
    }

    func testFilterAllAsksForTwelveOfEachKind() async throws {
        StubProtocol.answer = (200, #"{"songs":[],"albums":[{"title":"c","album_id":"MPREb_1","kind":"album"}],"artists":[]}"#)
        let s = try await client.search("currents", filter: .all)
        XCTAssertEqual(s.albums.first?.albumId, "MPREb_1")
        XCTAssertEqual(try seenURL(), "http://h:4540/api/search?q=currents&kind=all&limit=12")
    }

    func testOneKindAnswersAListPutIntoThatKind() async throws {
        StubProtocol.answer = (200, #"[{"title":"a","video_id":"v1","kind":"song"},{"title":"b","video_id":"v2","kind":"song"}]"#)
        let songs = try await client.search("x", filter: .songs)
        XCTAssertEqual(songs.songs.map(\.videoId), ["v1", "v2"])
        XCTAssertTrue(songs.albums.isEmpty && songs.artists.isEmpty)
        XCTAssertEqual(try seenURL(), "http://h:4540/api/search?q=x&kind=songs&limit=20")

        StubProtocol.seen = []
        StubProtocol.answer = (200, #"[{"title":"c","album_id":"MPREb_1","kind":"album"}]"#)
        let albums = try await client.search("x", filter: .albums)
        XCTAssertEqual(albums.albums.map(\.albumId), ["MPREb_1"])
        XCTAssertTrue(albums.songs.isEmpty && albums.artists.isEmpty)
        XCTAssertEqual(try seenURL(), "http://h:4540/api/search?q=x&kind=albums&limit=20")

        StubProtocol.seen = []
        StubProtocol.answer = (200, #"[{"title":"t","artist_id":"UC1","kind":"artist"}]"#)
        let artists = try await client.search("x", filter: .artists)
        XCTAssertEqual(artists.artists.map(\.artistId), ["UC1"])
        XCTAssertTrue(artists.songs.isEmpty && artists.albums.isEmpty)
        XCTAssertEqual(try seenURL(), "http://h:4540/api/search?q=x&kind=artists&limit=20")
    }

    func testAlbumArtistAndPlaylistAskByTheirId() async throws {
        StubProtocol.answer = (200, #"{"album_id":"MPREb_1","title":"Currents","tracks":[]}"#)
        let album = try await client.album("MPREb_1")
        XCTAssertEqual(album.title, "Currents")
        XCTAssertEqual(try seenURL(), "http://h:4540/api/album/MPREb_1")

        StubProtocol.seen = []
        StubProtocol.answer = (200, #"{"artist_id":"UC1","name":"Tame Impala"}"#)
        let artist = try await client.artist("UC1")
        XCTAssertEqual(artist.name, "Tame Impala")
        XCTAssertEqual(try seenURL(), "http://h:4540/api/artist/UC1")

        StubProtocol.seen = []
        StubProtocol.answer = (200, #"{"playlist_id":"PLabc","title":"Road","tracks":[]}"#)
        let playlist = try await client.playlist("PLabc")
        XCTAssertEqual(playlist.playlistId, "PLabc")
        XCTAssertEqual(try seenURL(), "http://h:4540/api/playlist/PLabc")
    }

    func testRadioAnswersAListOfSongs() async throws {
        StubProtocol.answer = (200, #"[{"title":"a","video_id":"v1"},{"title":"b","video_id":"v2"}]"#)
        let list = try await client.radio("v1")
        XCTAssertEqual(list.map(\.videoId), ["v1", "v2"])
        XCTAssertEqual(try seenURL(), "http://h:4540/api/radio/v1")
        XCTAssertEqual(StubProtocol.seen.first?.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
    }

    func testSpotifySendsTheLinkEncoded() async throws {
        StubProtocol.answer = (200, #"{"name":"Currents","tracks":[{"title":"Let It Happen","spotify_id":"2X4"}]}"#)
        let s = try await client.spotify("https://open.spotify.com/album/79dL7FLiJFOO0EoehUHQBv?si=1")
        XCTAssertEqual(s.name, "Currents")
        XCTAssertFalse(s.truncated)
        XCTAssertEqual(s.tracks.first?.spotifyId, "2X4")
        XCTAssertEqual(try seenURL(), "http://h:4540/api/spotify?link=https%3A%2F%2Fopen.spotify.com%2Falbum%2F79dL7FLiJFOO0EoehUHQBv%3Fsi%3D1")
    }

    func testALinkTheServerCannotReadShowsItsWords() async {
        StubProtocol.answer = (400, #"{"error":"That Spotify link is private"}"#)
        do { _ = try await client.spotify("https://open.spotify.com/playlist/x"); XCTFail("read a private link") }
        catch { XCTAssertEqual(error, .rejected("That Spotify link is private")) }
    }

    func testAMissingAlbumIsNotFoundAndASignedOutSearchIsUnauthorized() async {
        StubProtocol.answer = (404, "{}")
        do { _ = try await client.album("gone"); XCTFail("found a missing album") }
        catch { XCTAssertEqual(error, .notFound) }
        StubProtocol.answer = (401, "{}")
        do { _ = try await client.search("x", filter: .all); XCTFail("searched while signed out") }
        catch { XCTAssertEqual(error, .unauthorized) }
    }

    func testSpotifySourceSendsSourceParamAndDecodesPlaylists() async throws {
        StubProtocol.answer = (200, """
        {"songs":[{"title":"Spot Track","video_id":"v1","kind":"song"}],
         "albums":[{"title":"Spot LP","album_id":"spotify:album:2222222222222222222222","kind":"album"}],
         "artists":[{"title":"Spot Singer","artist_id":"spotify:artist:3333333333333333333333","kind":"artist"}],
         "playlists":[{"title":"Late Night","playlist_id":"spotify:playlist:4444444444444444444444","kind":"playlist"}]}
        """)
        let found = try await client.search("lofi", filter: .all, source: .spotify)
        XCTAssertEqual(try seenURL(), "http://h:4540/api/search?q=lofi&kind=all&limit=12&source=spotify")
        XCTAssertEqual(found.playlists.count, 1)
        XCTAssertEqual(found.playlists[0].page, .playlist("spotify:playlist:4444444444444444444444"))
        XCTAssertEqual(found.albums[0].page, .album("spotify:album:2222222222222222222222"))
        XCTAssertEqual(found.artists[0].page, .artist("spotify:artist:3333333333333333333333"))
    }
}
