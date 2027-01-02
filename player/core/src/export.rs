//! What a chosen account export becomes before it goes to the server (`POST /api/my/import`).
//!
//! A zip goes as it is, streamed from disk: the server opens it (zips inside included). A folder, a few dropped files
//! or a single `Library.xml` send only the library files among them (Spotify's listening history and YouTube Takeout
//! watch history are included), never search history, comments or videos, so an unpacked Takeout folder with gigabytes
//! of videos still uploads in a moment. Sizes and counts are checked from the file system before anything is read.
use std::path::{Path, PathBuf};

/// Larger than this is a Takeout export with videos left in; the person is told to export again without them.
pub const ZIP_MAX: u64 = 4 * 1024 * 1024 * 1024;
/// One library file; the largest real one (Apple's library tracks for 20,000 songs) is tens of MB.
const FILE_MAX: u64 = 50 * 1024 * 1024;
/// Everything a folder upload sends; base64 and JSON make the body about a third larger, under the server's 200 MB.
const SEND_MAX: u64 = 140 * 1024 * 1024;
/// Files and folders looked at, and how deep, before a folder is called "not an export".
const ENTRIES_MAX: usize = 20_000;
const DEPTH_MAX: usize = 12;
/// Searches, Apple play-activity CSVs and comments are never sent. Spotify's listening history and YouTube Takeout
/// `watch-history.json` (plus localized JSON equivalents) travel so Recap and taste import can read them.
const SKIP: [&str; 4] = ["search-history", "play activity", "container activity", "comments"];

#[derive(Debug, Clone, PartialEq)]
pub enum Upload {
    /// A zip, streamed from disk as it is.
    Zip { path: PathBuf, size: u64 },
    /// Library files as (path inside the export, text); zips inside an unpacked export (Apple's
    /// `Apple Music Library Tracks.json.zip`) as (path, bytes); and the files left out, with why, to show the person.
    Files { files: Vec<(String, String)>, zips: Vec<(String, Vec<u8>)>, skipped: Vec<String> },
}

/// A file found on disk, not read yet.
struct Found {
    rel: String,
    path: PathBuf,
    size: u64,
    zip: bool,
}

/// What to send, decided from names and sizes only.
#[derive(Default)]
struct Plan {
    found: Vec<Found>,
    skipped: Vec<String>,
    seen: usize,
}

impl Plan {
    /// One file: a library file to send, a zip inside an export, a library file too large to send, or nothing.
    fn add(&mut self, rel: String, path: PathBuf, size: u64) {
        let low = rel.to_lowercase();
        let name = Path::new(&rel).file_name().and_then(|n| n.to_str()).unwrap_or("").to_owned();
        if name.starts_with("._") || skipped(&rel) {
            return;
        }
        let zip = low.ends_with(".zip");
        if !(zip || library_ext(&low)) {
            return;
        }
        if size > FILE_MAX && zip {
            self.skipped.push(format!("{name} (a whole export zip: drop it on its own)"));
        } else if size > FILE_MAX {
            self.skipped.push(format!("{name} (too large)"));
        } else {
            self.found.push(Found { rel, path, size, zip });
        }
    }

    fn walk(&mut self, root: &Path, dir: &Path, depth: usize) -> Result<(), String> {
        if depth > DEPTH_MAX {
            return Err("That folder is nested too deep to be a music export. Choose the folder your music service sent you.".into());
        }
        // Counted while listing: a folder with a million files stops at the cap, not after listing them all.
        let mut entries = Vec::new();
        for e in std::fs::read_dir(dir).map_err(|e| format!("Tapedeck can't open that folder: {e}"))? {
            self.seen += 1;
            if self.seen > ENTRIES_MAX {
                return Err(TOO_MANY.into());
            }
            if let Ok(e) = e {
                entries.push(e.path());
            }
        }
        entries.sort();
        for p in entries {
            let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
            // Only the path inside the export counts: a parent folder named "comments" mustn't hide everything.
            let rel = p.strip_prefix(root).unwrap_or(&p).components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            if meta.is_dir() {
                self.walk(root, &p, depth + 1)?;
            } else if meta.is_file() {
                self.add(rel, p, meta.len());
            }
        }
        Ok(())
    }

    /// Read what was planned. A file that can't be read is listed as skipped, not dropped silently.
    fn read(self) -> Result<Upload, String> {
        if self.found.iter().map(|f| f.size).sum::<u64>() > SEND_MAX {
            return Err("Those files are too large to be a music library. Choose the zip your music service sent you instead.".into());
        }
        let (mut files, mut zips, mut skipped) = (Vec::new(), Vec::new(), self.skipped);
        for f in self.found {
            match std::fs::read(&f.path) {
                Ok(bytes) if f.zip => zips.push((f.rel, bytes)),
                Ok(bytes) => files.push((f.rel, text(&bytes))),
                Err(e) => skipped.push(format!("{} (can't be read: {})", f.rel, e.kind())),
            }
        }
        if files.is_empty() && zips.is_empty() {
            return Err(match skipped.first() {
                Some(s) => format!("No library file Tapedeck could read: {s}."),
                None => "No library files there. Choose the zip or folder your music service sent you.".into(),
            });
        }
        Ok(Upload::Files { files, zips, skipped })
    }
}

const TOO_MANY: &str = "That folder has too many files to be a music export. Choose the folder your music service sent you.";

/// One dropped or chosen zip, folder or file, or several dropped together (an unpacked folder's files: one upload).
/// The error is a sentence for the person.
pub fn read_many(paths: &[PathBuf]) -> Result<Upload, String> {
    if let [one] = paths
        && one.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        let size = std::fs::metadata(one).map_err(|_| "Tapedeck can't open that file.".to_owned())?.len();
        if size > ZIP_MAX {
            return Err("That zip is larger than 4 GB. In Google Takeout, untick videos and export again.".into());
        }
        return Ok(Upload::Zip { path: one.clone(), size });
    }
    if paths.is_empty() {
        return Err("Choose the zip file or folder your music service sent you.".into());
    }
    let mut plan = Plan::default();
    for p in paths {
        let meta = std::fs::metadata(p).map_err(|_| "Tapedeck can't open that file.".to_owned())?;
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if meta.is_dir() {
            plan.walk(p, p, 0)?;
        } else if name.to_lowercase().ends_with(".zip") && meta.len() > FILE_MAX {
            return Err("Drop one export zip at a time, or the whole unpacked folder.".into());
        } else {
            let before = (plan.found.len(), plan.skipped.len());
            plan.add(name.clone(), p.clone(), meta.len());
            if (plan.found.len(), plan.skipped.len()) == before && paths.len() > 1 {
                plan.skipped.push(format!("{name} (not part of a music export)"));
            }
        }
    }
    plan.read()
}

/// One dropped or chosen zip, folder or file.
pub fn read(path: &Path) -> Result<Upload, String> {
    read_many(&[path.to_path_buf()])
}

fn library_ext(low: &str) -> bool {
    [".json", ".csv", ".xml", ".txt"].iter().any(|e| low.ends_with(e))
}

fn skipped(rel: &str) -> bool {
    let low = rel.to_lowercase();
    // Skip non-JSON watch-history artifacts (e.g. watch-history.txt), while keeping watch-history.json.
    if low.contains("watch-history") && !is_youtube_takeout_path(rel) {
        return true;
    }
    SKIP.iter().any(|s| low.contains(s))
}

/// True when `path` ends with Google Takeout's English `watch-history.json` filename.
pub fn is_youtube_takeout_path(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.eq_ignore_ascii_case("watch-history.json")
}

/// Google Takeout localizes the history filename to the account's language (e.g. Spanish
/// `historial de reproducciones.json`). Detect YouTube Takeout history JSON by its row shape
/// (matching Aurral's `lib/youtubeTakeout.ts` `isYouTubeHistory`).
pub fn is_youtube_takeout_history_json(raw: &str) -> bool {
    let Ok(serde_json::Value::Array(rows)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return false;
    };
    rows.iter().any(|row| {
        row.as_object().is_some_and(|obj| {
            obj.get("header").and_then(|v| v.as_str()).is_some()
                && obj.get("titleUrl").and_then(|v| v.as_str()).is_some()
                && obj.get("time").and_then(|v| v.as_str()).is_some()
        })
    })
}

/// Standard base64 with padding, for zips sent inside the JSON upload.
pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= c.len() { A[((n >> shift) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// UTF-8, or UTF-16 with a byte-order mark (the Music app's plain-text playlist export).
fn text(b: &[u8]) -> String {
    let utf16 = |le: bool, rest: &[u8]| {
        let units: Vec<u16> =
            rest.as_chunks::<2>().0.iter().map(|&c| if le { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) }).collect();
        String::from_utf16_lossy(&units)
    };
    match b {
        [0xFF, 0xFE, rest @ ..] => utf16(true, rest),
        [0xFE, 0xFF, rest @ ..] => utf16(false, rest),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(b).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tapedeck-export-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn folder_sends_library_files_with_spotify_and_youtube_takeout_history_and_skips_noise() {
        let d = tmp("folder");
        std::fs::create_dir_all(d.join("Spotify Account Data")).unwrap();
        std::fs::write(d.join("Spotify Account Data/Playlist1.json"), r#"{"playlists":[]}"#).unwrap();
        std::fs::write(d.join("Spotify Account Data/StreamingHistory_music_0.json"), "[]").unwrap();
        std::fs::write(d.join("Spotify Account Data/search-history.json"), "[]").unwrap();
        std::fs::write(d.join("Spotify Account Data/clip.mp4"), "x").unwrap();
        std::fs::create_dir_all(d.join("Takeout/YouTube and YouTube Music/history")).unwrap();
        let yt_row = r#"[{"header":"YouTube Music","title":"Watched Song","titleUrl":"https://music.youtube.com/watch?v=abc12345678","time":"2026-05-01T12:00:00Z"}]"#;
        std::fs::write(d.join("Takeout/YouTube and YouTube Music/history/watch-history.json"), yt_row).unwrap();
        std::fs::write(d.join("Takeout/YouTube and YouTube Music/history/watch-history.html"), "<html></html>").unwrap();
        std::fs::write(d.join("Takeout/YouTube and YouTube Music/history/historial de reproducciones.json"), yt_row).unwrap();
        let Upload::Files { files, zips, skipped } = read(&d).unwrap() else { panic!("a folder is sent as files") };
        assert_eq!(
            files,
            vec![
                ("Spotify Account Data/Playlist1.json".to_owned(), r#"{"playlists":[]}"#.to_owned()),
                ("Spotify Account Data/StreamingHistory_music_0.json".to_owned(), "[]".to_owned()),
                ("Takeout/YouTube and YouTube Music/history/historial de reproducciones.json".to_owned(), yt_row.to_owned()),
                ("Takeout/YouTube and YouTube Music/history/watch-history.json".to_owned(), yt_row.to_owned()),
            ]
        );
        assert!(zips.is_empty() && skipped.is_empty());
        assert!(is_youtube_takeout_path("Takeout/YouTube/history/watch-history.json"));
        assert!(is_youtube_takeout_path(r"history\WATCH-HISTORY.JSON"));
        assert!(!is_youtube_takeout_path("history/watch-history.html"));
        assert!(is_youtube_takeout_history_json(yt_row));
        assert!(!is_youtube_takeout_history_json(r#"[{"title":"No header or url"}]"#));
        // The lifetime history comes in a download of its own.
        let only = tmp("history");
        std::fs::write(only.join("Streaming_History_Audio_2020_0.json"), "[]").unwrap();
        let Upload::Files { files, .. } = read(&only).unwrap() else { panic!("a folder is sent as files") };
        assert_eq!(files, vec![("Streaming_History_Audio_2020_0.json".to_owned(), "[]".to_owned())]);
    }

    #[test]
    fn a_zip_is_streamed_from_disk_and_utf16_text_is_decoded() {
        let d = tmp("zip");
        std::fs::write(d.join("my_spotify_data.zip"), b"PK\x03\x04rest").unwrap();
        assert_eq!(read(&d.join("my_spotify_data.zip")).unwrap(), Upload::Zip { path: d.join("my_spotify_data.zip"), size: 8 });
        let mut b = vec![0xFF, 0xFE];
        b.extend("Name\tArtist".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(d.join("Road trip.txt"), b).unwrap();
        assert_eq!(
            read(&d.join("Road trip.txt")).unwrap(),
            Upload::Files { files: vec![("Road trip.txt".into(), "Name\tArtist".into())], zips: vec![], skipped: vec![] }
        );
    }

    #[test]
    fn an_empty_folder_or_a_photo_says_what_to_choose() {
        let d = tmp("empty");
        assert!(read(&d).unwrap_err().contains("No library files"));
        std::fs::write(d.join("cat.jpg"), "x").unwrap();
        assert!(read(&d.join("cat.jpg")).unwrap_err().contains("zip or folder"));
    }

    #[test]
    fn apples_zipped_tracks_file_travels_and_a_parent_folder_name_hides_nothing() {
        let d = tmp("comments"); // the folder's own name holds a skip word
        std::fs::create_dir_all(d.join("Apple Music Activity")).unwrap();
        std::fs::write(d.join("Apple Music Activity/Apple Music Library Tracks.json.zip"), b"PKzip").unwrap();
        std::fs::write(d.join("Apple Music Activity/Apple Music - Favorites.csv"), "a,b").unwrap();
        std::fs::write(d.join("Apple Music Activity/Apple Music Play Activity.csv"), "x").unwrap();
        let Upload::Files { files, zips, .. } = read(&d).unwrap() else { panic!() };
        assert_eq!(files, vec![("Apple Music Activity/Apple Music - Favorites.csv".to_owned(), "a,b".to_owned())]);
        assert_eq!(zips, vec![("Apple Music Activity/Apple Music Library Tracks.json.zip".to_owned(), b"PKzip".to_vec())]);
    }

    #[test]
    fn dropped_files_are_one_upload_and_a_small_zip_among_them_travels_too() {
        let d = tmp("many");
        std::fs::write(d.join("Apple Music Library Playlists.json"), "[]").unwrap();
        std::fs::write(d.join("Apple Music Library Tracks.json.zip"), b"PK").unwrap();
        std::fs::write(d.join("cat.jpg"), "x").unwrap();
        let picked = [d.join("Apple Music Library Playlists.json"), d.join("Apple Music Library Tracks.json.zip"), d.join("cat.jpg")];
        let Upload::Files { files, zips, skipped } = read_many(&picked).unwrap() else { panic!() };
        assert_eq!((files.len(), zips.len()), (1, 1), "the zipped tracks file travels with the rest");
        assert_eq!(skipped, vec!["cat.jpg (not part of a music export)".to_owned()]);
        // a whole export zip dropped with other files: one at a time
        let big = std::fs::File::create(d.join("export.zip")).unwrap();
        big.set_len(FILE_MAX + 1).unwrap(); // sparse: no real disk used
        assert!(read_many(&[d.join("Apple Music Library Playlists.json"), d.join("export.zip")]).unwrap_err().contains("one export zip"));
    }

    #[test]
    fn too_large_and_unreadable_files_are_reported_not_swallowed() {
        let d = tmp("skips");
        std::fs::write(d.join("Playlist1.json"), "{}").unwrap();
        std::fs::File::create(d.join("YourLibrary.json")).unwrap().set_len(FILE_MAX + 1).unwrap();
        std::fs::write(d.join("Playlist2.json"), "{}").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(d.join("Playlist2.json"), std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let Upload::Files { files, skipped, .. } = read(&d).unwrap() else { panic!() };
        // Windows has no mode bits to make Playlist2.json unreadable, so it is read there.
        assert_eq!(files.len(), if cfg!(unix) { 1 } else { 2 });
        assert!(skipped.contains(&"YourLibrary.json (too large)".to_owned()), "{skipped:?}");
        #[cfg(unix)]
        assert!(skipped.iter().any(|s| s.starts_with("Playlist2.json (can't be read")), "{skipped:?}");
    }

    #[test]
    fn a_folder_too_big_or_too_deep_is_refused_before_reading() {
        let d = tmp("big");
        for i in 0..4 {
            std::fs::File::create(d.join(format!("Playlist{i}.json"))).unwrap().set_len(FILE_MAX - 1).unwrap(); // sparse
        }
        assert!(read(&d).unwrap_err().contains("too large"), "200 MB of library files is refused from sizes alone");
        let deep = tmp("deep");
        let mut p = deep.clone();
        for i in 0..=DEPTH_MAX + 1 {
            p = p.join(format!("d{i}"));
        }
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("Playlist1.json"), "{}").unwrap();
        assert!(read(&deep).unwrap_err().contains("nested too deep"));
        let wide = tmp("wide");
        for i in 0..=ENTRIES_MAX {
            std::fs::File::create(wide.join(format!("n{i}"))).unwrap();
        }
        assert!(read(&wide).unwrap_err().contains("too many files"), "counted while listing");
        let _ = std::fs::remove_dir_all(&wide);
    }

    #[test]
    fn a_whole_export_zip_inside_a_folder_says_to_drop_it_alone() {
        let d = tmp("zipinside");
        std::fs::write(d.join("Playlist1.json"), "{}").unwrap();
        std::fs::File::create(d.join("takeout-001.zip")).unwrap().set_len(FILE_MAX + 1).unwrap(); // sparse
        let Upload::Files { skipped, .. } = read(&d).unwrap() else { panic!() };
        assert_eq!(skipped, vec!["takeout-001.zip (a whole export zip: drop it on its own)".to_owned()]);
    }

    #[test]
    fn a_stalled_upload_ends_after_a_time_that_grows_with_its_size() {
        use std::time::Duration;
        assert_eq!(crate::client::upload_timeout(0), Duration::from_secs(120));
        assert_eq!(crate::client::upload_timeout(1024 * 1024 * 1024), Duration::from_secs(120 + 4096), "1 GB at 256 KB/s");
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xFB, 0xFF]), "+/8=");
    }

    #[test]
    fn thousands_and_progress_line() {
        assert_eq!(crate::thousands(2031), "2,031");
        assert_eq!(crate::thousands(999), "999");
        assert_eq!(crate::thousands(1_234_567), "1,234,567");
    }
}
