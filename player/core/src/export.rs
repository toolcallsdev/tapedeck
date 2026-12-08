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
    /// (path inside the export, text)
    Files(Vec<(String, String)>),
}

/// Read a dropped or chosen zip, folder or file. The error is a sentence for the person.
pub fn read(path: &Path) -> Result<Upload, String> {
    let meta = std::fs::metadata(path).map_err(|_| "Tapedeck can't open that file.".to_owned())?;
    if meta.is_dir() {
        let mut files = Vec::new();
        collect(path, path, &mut files)?;
        if files.is_empty() {
            return Err("No library files in that folder. Choose the zip or folder your music service sent you.".into());
        }
        return Ok(Upload::Files(files));
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "zip" {
        if meta.len() > ZIP_MAX {
            return Err("That zip is larger than 1 GB. In Google Takeout, untick videos and export again.".into());
        }
        return std::fs::read(path).map(Upload::Zip).map_err(|e| format!("Tapedeck can't read that zip: {e}"));
    }
    if wanted(path, meta.len()) {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("export").to_owned();
        let text = text(&std::fs::read(path).map_err(|e| format!("Tapedeck can't read that file: {e}"))?);
        return Ok(Upload::Files(vec![(name, text)]));
    }
    Err("Choose the zip file or folder your music service sent you.".into())
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) -> Result<(), String> {
    let mut entries: Vec<PathBuf> =
        std::fs::read_dir(dir).map_err(|e| format!("Tapedeck can't open that folder: {e}"))?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        if meta.is_dir() {
            collect(root, &p, out)?;
        } else if meta.is_file() && wanted(&p, meta.len()) {
            let Ok(bytes) = std::fs::read(&p) else { continue };
            let rel = p.strip_prefix(root).unwrap_or(&p).components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            out.push((rel, text(&bytes)));
        }
    }
    Ok(())
}

fn wanted(p: &Path, size: u64) -> bool {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let low = p.to_string_lossy().to_lowercase();
    !name.starts_with("._")
        && matches!(ext.as_str(), "json" | "csv" | "xml" | "txt")
        && size <= FILE_MAX
        && !SKIP.iter().any(|s| low.contains(s))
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
        let Upload::Files(files) = read(&d).unwrap() else { panic!("a folder is sent as files") };
        assert_eq!(files, vec![("Spotify Account Data/Playlist1.json".to_owned(), r#"{"playlists":[]}"#.to_owned())]);
    }

    #[test]
    fn zip_goes_as_it_is_and_utf16_text_is_decoded() {
        let d = tmp("zip");
        std::fs::write(d.join("my_spotify_data.zip"), b"PK\x03\x04rest").unwrap();
        assert_eq!(read(&d.join("my_spotify_data.zip")).unwrap(), Upload::Zip(b"PK\x03\x04rest".to_vec()));
        let mut b = vec![0xFF, 0xFE];
        b.extend("Name\tArtist".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(d.join("Road trip.txt"), b).unwrap();
        assert_eq!(read(&d.join("Road trip.txt")).unwrap(), Upload::Files(vec![("Road trip.txt".into(), "Name\tArtist".into())]));
    }

    #[test]
    fn an_empty_folder_or_a_photo_says_what_to_choose() {
        let d = tmp("empty");
        assert!(read(&d).unwrap_err().contains("No library files"));
        std::fs::write(d.join("cat.jpg"), "x").unwrap();
        assert!(read(&d.join("cat.jpg")).unwrap_err().contains("zip file or folder"));
    }

    #[test]
    fn thousands_and_progress_line() {
        assert_eq!(crate::thousands(2031), "2,031");
        assert_eq!(crate::thousands(999), "999");
        assert_eq!(crate::thousands(1_234_567), "1,234,567");
    }
}
