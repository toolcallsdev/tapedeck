//! What a chosen account export becomes before it goes to the server (`POST /api/my/import`).
//!
//! A zip goes as it is: the server opens it (zips inside included). A folder, or a single `Library.xml`, sends only
//! the library files inside it as text, never play history or videos, so an unpacked Takeout folder with
//! gigabytes of videos still uploads in a moment.
use std::path::{Path, PathBuf};

/// Larger than this is a Takeout export with videos left in; the person is told to export again without them.
pub const ZIP_MAX: u64 = 1024 * 1024 * 1024;
/// One library file; the largest real one (Apple's library tracks for 20,000 songs) is tens of MB.
const FILE_MAX: u64 = 50 * 1024 * 1024;
/// Play history, searches and comments are never sent (the same list as the web page).
const SKIP: [&str; 7] =
    ["streaming_history", "streaminghistory", "watch-history", "search-history", "play activity", "container activity", "comments"];

#[derive(Debug, Clone, PartialEq)]
pub enum Upload {
    Zip(Vec<u8>),
    /// Library files as (path inside the export, text), and zips inside an unpacked export (Apple's
    /// `Apple Music Library Tracks.json.zip`) as (path, bytes).
    Files { files: Vec<(String, String)>, zips: Vec<(String, Vec<u8>)> },
}

/// Several files dropped at once (an unpacked folder's files): one upload. A zip has to come alone.
pub fn read_many(paths: &[PathBuf]) -> Result<Upload, String> {
    match paths {
        [] => Err("Choose the zip file or folder your music service sent you.".into()),
        [one] => read(one),
        many => {
            let (mut files, mut zips) = (Vec::new(), Vec::new());
            for p in many {
                match read(p) {
                    Ok(Upload::Files { files: f, zips: z }) => {
                        files.extend(f);
                        zips.extend(z);
                    }
                    Ok(Upload::Zip(_)) => return Err("Drop one zip at a time, or the whole unpacked folder.".into()),
                    Err(_) => {} // a photo among the files: skip it
                }
            }
            if files.is_empty() && zips.is_empty() {
                return Err("No library files among those. Choose the zip or folder your music service sent you.".into());
            }
            Ok(Upload::Files { files, zips })
        }
    }
}

/// Read a dropped or chosen zip, folder or file. The error is a sentence for the person.
pub fn read(path: &Path) -> Result<Upload, String> {
    let meta = std::fs::metadata(path).map_err(|_| "Tapedeck can't open that file.".to_owned())?;
    if meta.is_dir() {
        let (mut files, mut zips) = (Vec::new(), Vec::new());
        collect(path, path, &mut files, &mut zips)?;
        if files.is_empty() && zips.is_empty() {
            return Err("No library files in that folder. Choose the zip or folder your music service sent you.".into());
        }
        return Ok(Upload::Files { files, zips });
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "zip" {
        if meta.len() > ZIP_MAX {
            return Err("That zip is larger than 1 GB. In Google Takeout, untick videos and export again.".into());
        }
        return std::fs::read(path).map(Upload::Zip).map_err(|e| format!("Tapedeck can't read that zip: {e}"));
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("export").to_owned();
    if wanted(&name, meta.len()) {
        let text = text(&std::fs::read(path).map_err(|e| format!("Tapedeck can't read that file: {e}"))?);
        return Ok(Upload::Files { files: vec![(name, text)], zips: Vec::new() });
    }
    Err("Choose the zip file or folder your music service sent you.".into())
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, String)>, zips: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let mut entries: Vec<PathBuf> =
        std::fs::read_dir(dir).map_err(|e| format!("Tapedeck can't open that folder: {e}"))?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        // Only the path inside the export counts: a parent folder named "comments" mustn't hide everything.
        let rel = p.strip_prefix(root).unwrap_or(&p).components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        if meta.is_dir() {
            collect(root, &p, out, zips)?;
        } else if meta.is_file() && rel.to_lowercase().ends_with(".zip") && meta.len() <= FILE_MAX && !skipped(&rel) {
            let Ok(bytes) = std::fs::read(&p) else { continue };
            zips.push((rel, bytes));
        } else if meta.is_file() && wanted(&rel, meta.len()) {
            let Ok(bytes) = std::fs::read(&p) else { continue };
            out.push((rel, text(&bytes)));
        }
    }
    Ok(())
}

/// `rel` is the path inside the export ("Spotify Account Data/Playlist1.json").
fn wanted(rel: &str, size: u64) -> bool {
    let p = Path::new(rel);
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    !name.starts_with("._") && matches!(ext.as_str(), "json" | "csv" | "xml" | "txt") && size <= FILE_MAX && !skipped(rel)
}

fn skipped(rel: &str) -> bool {
    let low = rel.to_lowercase();
    SKIP.iter().any(|s| low.contains(s))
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
            rest.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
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
    fn folder_sends_library_files_and_never_history_or_videos() {
        let d = tmp("folder");
        std::fs::create_dir_all(d.join("Spotify Account Data")).unwrap();
        std::fs::write(d.join("Spotify Account Data/Playlist1.json"), r#"{"playlists":[]}"#).unwrap();
        std::fs::write(d.join("Spotify Account Data/StreamingHistory_music_0.json"), "[]").unwrap();
        std::fs::write(d.join("Spotify Account Data/clip.mp4"), "x").unwrap();
        let Upload::Files { files, zips } = read(&d).unwrap() else { panic!("a folder is sent as files") };
        assert_eq!(files, vec![("Spotify Account Data/Playlist1.json".to_owned(), r#"{"playlists":[]}"#.to_owned())]);
        assert!(zips.is_empty());
    }

    #[test]
    fn zip_goes_as_it_is_and_utf16_text_is_decoded() {
        let d = tmp("zip");
        std::fs::write(d.join("my_spotify_data.zip"), b"PK\x03\x04rest").unwrap();
        assert_eq!(read(&d.join("my_spotify_data.zip")).unwrap(), Upload::Zip(b"PK\x03\x04rest".to_vec()));
        let mut b = vec![0xFF, 0xFE];
        b.extend("Name\tArtist".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(d.join("Road trip.txt"), b).unwrap();
        assert_eq!(
            read(&d.join("Road trip.txt")).unwrap(),
            Upload::Files { files: vec![("Road trip.txt".into(), "Name\tArtist".into())], zips: vec![] }
        );
    }

    #[test]
    fn an_empty_folder_or_a_photo_says_what_to_choose() {
        let d = tmp("empty");
        assert!(read(&d).unwrap_err().contains("No library files"));
        std::fs::write(d.join("cat.jpg"), "x").unwrap();
        assert!(read(&d.join("cat.jpg")).unwrap_err().contains("zip file or folder"));
    }

    #[test]
    fn apples_zipped_tracks_file_travels_and_a_parent_folder_name_hides_nothing() {
        let d = tmp("comments"); // the folder's own name holds a skip word
        std::fs::create_dir_all(d.join("Apple Music Activity")).unwrap();
        std::fs::write(d.join("Apple Music Activity/Apple Music Library Tracks.json.zip"), b"PKzip").unwrap();
        std::fs::write(d.join("Apple Music Activity/Apple Music - Favorites.csv"), "a,b").unwrap();
        std::fs::write(d.join("Apple Music Activity/Apple Music Play Activity.csv"), "x").unwrap();
        let Upload::Files { files, zips } = read(&d).unwrap() else { panic!() };
        assert_eq!(files, vec![("Apple Music Activity/Apple Music - Favorites.csv".to_owned(), "a,b".to_owned())]);
        assert_eq!(zips, vec![("Apple Music Activity/Apple Music Library Tracks.json.zip".to_owned(), b"PKzip".to_vec())]);
    }

    #[test]
    fn several_dropped_files_are_one_upload_but_a_zip_comes_alone() {
        let d = tmp("many");
        std::fs::write(d.join("Playlist1.json"), "{}").unwrap();
        std::fs::write(d.join("YourLibrary.json"), "[]").unwrap();
        std::fs::write(d.join("export.zip"), b"PK").unwrap();
        let Upload::Files { files, .. } = read_many(&[d.join("Playlist1.json"), d.join("YourLibrary.json")]).unwrap() else { panic!() };
        assert_eq!(files.len(), 2);
        assert!(read_many(&[d.join("Playlist1.json"), d.join("export.zip")]).unwrap_err().contains("one zip"));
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
