//! Real server responses (catalog data only) must parse into the typed structs.
use tapedeck_core::*;

fn fixture<T: serde::de::DeserializeOwned>(name: &str) -> T {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn search_all_parses_every_kind() {
    let s: SearchAll = fixture("search_all.json");
    assert!(!s.songs.is_empty() && !s.albums.is_empty() && !s.artists.is_empty());
    assert!(s.songs.iter().all(|t| t.kind == Kind::Song && t.video_id.is_some()));
    assert!(s.albums.iter().all(|t| t.kind == Kind::Album && t.album_id.is_some()));
}

#[test]
fn feed_album_artist_library_lyrics_parse() {
    let f: Feed = fixture("feed_public.json");
    assert_eq!(f.shelves.len(), 2);
    let a: Album = fixture("album.json");
    assert!(!a.tracks.is_empty() && a.tracks.iter().all(|t| t.duration.is_some()));
    let ar: Artist = fixture("artist.json");
    assert!(!ar.songs.is_empty());
    let lib: Vec<Track> = fixture("library_public.json");
    assert_eq!(lib[0].kind, Kind::Song); // library rows carry no kind; default is song
    let l: Lyrics = fixture("lyrics_public.json");
    assert!(!l.lines.is_empty());
}

#[test]
fn synced_lyric_line_lookup() {
    let l = Lyrics {
        source: "x".into(),
        synced: true,
        lines: [(1.0, "a"), (5.0, "b"), (9.0, "c")]
            .map(|(t, s)| LyricLine { t: Some(t), text: s.into() })
            .to_vec(),
    };
    assert_eq!(l.line_at(0.5), None);
    assert_eq!(l.line_at(1.0), Some(0));
    assert_eq!(l.line_at(6.0), Some(1));
    assert_eq!(l.line_at(100.0), Some(2));
}

#[test]
fn urls_carry_token_and_encode_cover() {
    let c = Client::new("http://h:4540", Some("tok".into())).unwrap();
    assert_eq!(c.stream_url("ab-c_9"), "http://h:4540/api/stream/ab-c_9?t=tok");
    // An id from someone else can't leave its place in the address.
    assert_eq!(c.stream_url("../me"), "http://h:4540/api/stream/me?t=tok");
    let u = c.cover_url("https://lh3.googleusercontent.com/x=w544", 120);
    assert!(u.starts_with("http://h:4540/api/cover?u=https%3A%2F%2Flh3") && u.ends_with("&s=120&t=tok"), "{u}");
}

#[test]
fn new_routes_parse() {
    let s: SpotifyImport = fixture("spotify_public.json");
    assert_eq!(s.name, "Currents");
    assert!(s.tracks.iter().all(|t| t.spotify_id.is_some() && t.video_id.is_none()));
    let w: WhoAmI = fixture("whoami_public.json");
    assert_eq!(w.permissions.undo, "own");
    let st: Status = fixture("status_public.json");
    assert!(st.youtube.unwrap().youtube == Some(true) && st.private_rules == Some(3));
    assert_eq!((st.downloads, st.library.as_deref()), (Some(2), Some("/music/tapedeck")));
    let h: Vec<HistoryEntry> = fixture("history_public.json");
    assert_eq!(h[0].event, "finish");
    let p: Vec<PrivateRule> = fixture("private_public.json");
    assert_eq!(p[0].r#ref.as_deref(), Some("UCxxxx"));
}

#[test]
fn phase_two_routes_parse() {
    // An agent without library access gets `downloads: null` and no owner extras.
    let st: Status = fixture("status_agent_public.json");
    let yt = st.youtube.as_ref().unwrap();
    assert!(yt.youtube == Some(false) && yt.detail.as_deref() == Some("HTTP Error 403: Forbidden"));
    assert_eq!((st.downloads, st.private_rules, st.feed_age), (None, None, None));
    assert_eq!(st.permissions.unwrap().undo, "off");
    let h: Health = fixture("health_public.json");
    assert!(h.ok && h.name == "tapedeck" && h.version.as_deref() == Some("0.2.0"));
    let jobs: Vec<Job> = fixture("jobs_public.json");
    assert_eq!(jobs.iter().map(|j| j.status.as_str()).collect::<Vec<_>>(), ["running", "queued", "failed"]);
    assert_eq!((jobs[0].done, jobs[0].total, jobs[0].finished.as_deref()), (7, 20, None));
    assert_eq!((jobs[2].failed, jobs[1].actor.as_deref()), (2, Some("agent")));
}

#[test]
fn permission_keys_match_the_server() {
    let p: Permissions = serde_json::from_str(r#"{"library":true,"feed":false,"likes":true,"download":false,"jobs":true,"undo":"all"}"#).unwrap();
    let on: Vec<&str> = Permission::ALL.iter().filter(|&&k| p.get(k)).map(|k| k.key()).collect();
    assert_eq!(on, ["library", "likes", "jobs"]);
}

#[test]
fn owner_library_rows_carry_their_job() {
    // Owner rows as service.py `_library_rows` builds them; agents never get `job`.
    let rows: Vec<Track> = fixture("library_owner_public.json");
    assert_eq!(rows.iter().map(|t| t.job).collect::<Vec<_>>(), [Some(2), Some(1)]);
    let agent: Vec<Track> = fixture("library_public.json");
    assert!(agent.iter().all(|t| t.job.is_none()));
    // The job id never goes back to the server inside an event's track.
    let sent = serde_json::to_value(&agent[0]).unwrap();
    assert!(sent.get("job").is_none());
}

#[test]
fn permission_changes_send_one_key() {
    assert_eq!(permission_body(Permission::Feed, true), serde_json::json!({ "feed": true }));
    assert_eq!(permission_body(Permission::Jobs, false), serde_json::json!({ "jobs": false }));
}

/// Joining a jam on another server answers before its host has let you in, and being removed takes you out: no `me`.
#[test]
fn a_jam_without_you_in_it_parses() {
    let s: JamState = serde_json::from_str(r#"{"id": "jam-1", "rev": 7, "state": "ended", "reason": "removed", "name": "Sara's Jam", "me": null, "role": "guest",
        "people": [], "queue": [], "index": -1, "invite": null}"#).unwrap();
    assert_eq!((s.me, s.state.as_str(), s.reason.as_deref()), (None, "ended", Some("removed")));
}

#[test]
fn my_playlists_parse() {
    // Captured from a dev server on 2026-12-07: one Spotify import done, one Apple Music import still running.
    let rows: Vec<MyPlaylistRow> = fixture("my_playlists_public.json");
    assert_eq!(rows.iter().map(|r| (r.source.as_deref(), r.state.as_str())).collect::<Vec<_>>(), [
        (Some("apple"), "importing"),
        (Some("spotify"), "ready")
    ]);
    assert_eq!(rows[1].name, "Today\u{2019}s Top Hits");
    let p: MyPlaylist = fixture("my_playlist_public.json");
    assert_eq!((p.state.as_str(), p.items.len(), p.missed.len()), ("ready", 3, 0));
    assert!(p.source_url.as_deref().is_some_and(|u| u.starts_with("https://open.spotify.com/playlist/")));
    assert_eq!(p.items.iter().map(|i| i.id).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(p.items.iter().all(|i| i.track.kind == Kind::Song && i.track.video_id.is_some()));
    // A made-here playlist has no source, and an import lists its misses.
    let made: MyPlaylist = serde_json::from_str(
        r#"{"id":"td-1","name":"Mine","source":null,"source_url":null,"state":"failed",
            "missed":["Song — Artist"],"created":1.0,"updated":2.0,"items":[]}"#,
    )
    .unwrap();
    assert_eq!((made.source, made.missed.as_slice()), (None, ["Song — Artist".to_owned()].as_slice()));
}

#[test]
fn import_answer_and_rejection_parse() {
    let s: ImportStarted = serde_json::from_str(
        r#"{"id":"td-31baa18e9403","name":"Today’s Top Hits","source":"spotify","state":"importing","total":50,"truncated":false}"#,
    )
    .unwrap();
    assert_eq!((s.total, s.truncated, s.state.as_str()), (50, false, "importing"));
    // The live server's 400 for a link it can't read: the toast shows its words.
    let body = serde_json::json!({ "error": "Paste a YouTube Music, Spotify or Apple Music playlist link" });
    assert_eq!(rejected(Some(&body)).to_string(), "Paste a YouTube Music, Spotify or Apple Music playlist link");
    assert_eq!(rejected(None).to_string(), "server said 400");
}

#[test]
fn songs_are_added_at_the_end() {
    let t = Track { title: "DtMF".into(), video_id: Some("TiebZllW8As".into()), ..Default::default() };
    let body = playlist_item_body(&t);
    assert_eq!(body["slot"], serde_json::json!(1e9));
    assert_eq!((body["track"]["video_id"].as_str(), body["track"]["kind"].as_str()), (Some("TiebZllW8As"), Some("song")));
}

#[test]
fn status_before_the_first_youtube_check_parses() {
    // The live server's answer to an agent token before any stream check (2026-12-03).
    let st: Status = serde_json::from_str(
        r#"{"version":"0.2.0","yt_dlp":"2026.11.23","scope":"agent","queue":0,"navidrome":true,
            "youtube":{"youtube":null,"at":null,"detail":"not checked yet"},"feed_age":77,"account":"owner",
            "permissions":{"library":true,"feed":true,"likes":true,"download":true,"jobs":true,"undo":"own"},"downloads":2}"#,
    )
    .unwrap();
    let y = st.youtube.unwrap();
    assert_eq!((y.youtube, y.at, y.detail.as_deref()), (None, None, Some("not checked yet")));
}

#[test]
fn share_links_open_without_tapedeck() {
    let t = |v: serde_json::Value| -> tapedeck_core::Track { serde_json::from_value(v).unwrap() };
    let song = t(serde_json::json!({ "title": "Song", "artists": ["A", "B"], "video_id": "aaaaaaaaaaa" }));
    assert_eq!(song.share_text().as_deref(), Some("Song \u{2014} A, B\nhttps://song.link/y/aaaaaaaaaaa"));
    let album = t(serde_json::json!({ "kind": "album", "title": "Alb", "artists": ["A"], "album_id": "MPREb_x" }));
    assert_eq!(album.share_link().as_deref(), Some("https://music.youtube.com/browse/MPREb_x"));
    let pl = t(serde_json::json!({ "kind": "playlist", "title": "Mix", "playlist_id": "VLPLabc" }));
    assert_eq!(pl.share_text().as_deref(), Some("Mix\nhttps://music.youtube.com/playlist?list=PLabc"));
    let own = t(serde_json::json!({ "kind": "playlist", "title": "Mine", "playlist_id": "td-0a1b2c3d4e5f" }));
    assert_eq!(own.share_link(), None);
    let nothing = t(serde_json::json!({ "title": "Local file" }));
    assert_eq!(nothing.share_text(), None);
}

#[test]
fn pairing_code_and_its_claim_parse() {
    let p: PairLoginCode = fixture("pair_public.json");
    assert_eq!(p.code.len(), 12);
    assert!(p.expires_in > 0);
    assert!(!format!("{p:?}").contains(&p.code), "Debug never prints the code");
    let l: Login = fixture("pair_claim_public.json");
    assert_eq!((l.account.as_deref(), l.username.as_deref()), (Some("owner"), Some("boss")));
}
