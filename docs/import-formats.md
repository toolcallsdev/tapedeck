# Library import: export formats and sources

What `src/tapedeck/exports.py` reads, and where each field name comes from. Strongest source: `UChicagoSUPERgroup/dsar-export-schemas`, schemas generated from real participant exports
(https://github.com/UChicagoSUPERgroup/dsar-export-schemas/tree/main/schemas), cross-checked with open-source
parsers. No real personal export was opened; fixtures are built from these documented fields.

**Spotify** (spotify.com/account/privacy → Account data; zip folder `Spotify Account Data/`)
- `Playlist1.json`, `Playlist2.json`…: `{"playlists":[{"name", "items":[{"track":{"trackName","artistName",
  "albumName","trackUri"}, "episode", "localTrack", "addedDate"}]}]}`. Non-song items have no `track` object.
  Source: dsar-export-schemas `Spotify/Spotify Account Data/Playlist#.json.schema.json`; Prism `SpotifyExport.kt`.
- `YourLibrary.json`: `tracks[]` (`artist`, `album`, `track`, `uri`) = Liked Songs; `artists[]` (`name`, `uri`) =
  followed artists. Source: dsar-export-schemas `YourLibrary.json.schema.json`; Prism.
- Listening history, stored in its own table (`outside_plays`) and counted in Recap and Profile together with
  Tapedeck's own plays (Profile's streak stays Tapedeck listening only). Plays under 30 s, podcasts and rows with no track or artist name are skipped; the same play in
  both files, or imported twice, is one row (time floored to the minute).
  - `StreamingHistory_music_#.json` (past year): `endTime` ("YYYY-MM-DD HH:MM", UTC), `artistName`, `trackName`,
    `msPlayed`. Source: dsar-export-schemas `Spotify/Spotify Account Data/StreamingHistory_music_#.json.schema.json`.
  - `Streaming_History_Audio_*.json` / `endsong_*.json` (extended, lifetime): `ts` (ISO, UTC), `ms_played`,
    `master_metadata_track_name`, `master_metadata_album_artist_name`, `master_metadata_album_album_name`,
    `spotify_track_uri`. NOT verified against a schema or a real file: Spotify's support page doesn't list the keys; they
    are the names commonly seen in these files.
- Spotify: account data "can take up to 5 days" (support.spotify.com/article/understanding-my-data).

**Apple Music, privacy export** (privacy.apple.com → Apple Media Services information; zip of zips)
- `Apple Music Activity/Apple Music Library Tracks.json` (newer: `.json.zip`): `Track Identifier`, `Title`,
  `Artist`, `Album`, `Favorite Status - Track` (bool), `Track Like Rating` (`"liked"`).
- `Apple Music Library Playlists.json`: `Container Type` (`"Playlist"` = made by the person), `Container
  Identifier`, `Title`, `Playlist Item Identifiers` (= `Track Identifier`).
- `Apple Music - Favorites.csv`: `Favorite Type,Item Reference,Item Description,Last Modified,Preference`;
  `Item Description` is `Artist - Title` for a song; `Preference` `LIKE`/`DISLIKE`.
- Sources: dsar-export-schemas `Apple/Apple_Media_Services/Apple Music Activity/`; Tempo `AppleMusicExportParser.kt`;
  logbook `export.ts`; beatfinder `apple_export_parser.py`; CassetteCat `HistoryImport.kt`.

**Apple Music, Music app** (File > Library > Export Library; support.apple.com/guide/music/mus27cd5060f/mac)
- `Library.xml` plist: `Tracks` {`Track ID`, `Name`, `Artist`, `Album`, `Loved`}, `Playlists` [{`Name`,
  `Playlist Persistent ID`, `Playlist Items` [{`Track ID`}]}]; skip `Master`, `Distinguished Kind`, `Smart Info`,
  `Folder`. Sources: owntone `filescanner_itunes.c`, wamp `ITunesLibraryXML.swift`, beatfinder `library_parser.py`.
  `Favorited` appears in no source; read `Loved` and accept `Favorited` too.
- Export Playlist as text: tab-separated, header row with `Name`, `Artist`, `Album`; encoding unconfirmed, so read a
  UTF-16 byte-order mark when there is one, else UTF-8.

**YouTube Music, Google Takeout** (takeout.google.com → YouTube and YouTube Music)
- `playlists/<title>-videos.csv`: `Video ID,Playlist Video Creation Timestamp`, video ids only. Older exports put a
  playlist block and a blank line before a `Video Id` header: find the row whose first cell is `video id`.
  Sources: Invidious issue #4069 and commit 7be6fbd7; forage `TakeoutCsv.kt`; patina `takeout.rs`; Google
  data-portability schema reference.
- `music (library and uploads)/music library songs.csv`: `Video ID,Song Title,Album Title,Artist Name 1,…`. Sources:
  hikari `takeout.rs`, Ytmusic_analitycs_V2. Ids starting with `-` carry a leading space: trim.
- `subscriptions/subscriptions.csv`: `Channel Id,Channel Url,Channel Title`. Source: dsar-export-schemas
  `subscriptions.csv.schema.json`; Invidious `imports.cr` (reads by position, headers are translated).
- File names, folder names and header rows follow the account language, so each CSV is recognised by the shape of its
  first rows, not its name or header: a `UC` + 22-character channel id first (subscriptions); an 11-character video
  id first with 4 or more columns (library songs, read by Takeout's column order when the header isn't English); or
  with 2-3 columns (a playlist). Only the first 64 KB is read to decide; anything else is never read in full.
- The videos a person uploaded (`video metadata/videos.csv`, their texts and drafts) also have a video id first and
  4 or more columns. They are told from songs by the channel id in the row, or a time in the second column. Source:
  Google data-portability schema reference.
- Liked songs: no real source names the liked-music file. Two real parsers (hikari, marusic) treat `music library
  songs.csv` as likes; that is what this import does. A playlist file titled `Liked music` also counts as likes;
  `Watch later` is skipped.
