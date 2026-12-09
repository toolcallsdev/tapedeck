//! The remote-mode session (server address + token) on a Mac, as a file the owner alone can read:
//! `~/Library/Application Support/tapedeck/session`, mode 0600. Other systems keep it in their credential store.
//!
//! It used to live only in the Keychain. The app is signed ad hoc, so every new build looked like a different
//! app to the Keychain and macOS asked for the login password again. The file never prompts, and it outlives the
//! app: deleting Tapedeck.app and downloading it again signs straight back in.
//!
//! The Keychain item is only read, never written or deleted, so an older Tapedeck still finds its login there.
//! A new build with no file yet copies it from the Keychain once (one last prompt at most). Signing out writes `{}`
//! rather than deleting the file, so the old Keychain login is not copied back in on the next launch.
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use tapedeck_ui::Session;

pub fn parse(raw: &str) -> Option<Session> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    Some(Session { base: v["base"].as_str()?.to_owned(), token: v["token"].as_str()?.to_owned() })
}

pub fn to_json(s: &Session) -> String {
    serde_json::json!({ "base": s.base, "token": s.token }).to_string()
}

/// The saved session. With no file at all, `fallback` (the Keychain) is asked once and its answer is saved here.
pub fn load(path: &Path, fallback: impl FnOnce() -> Option<Session>) -> Option<Session> {
    match fs::read_to_string(path) {
        Ok(raw) => parse(&raw),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let s = fallback()?;
            let _ = write(path, &to_json(&s));
            Some(s)
        }
        Err(_) => None,
    }
}

pub fn save(path: &Path, s: &Session) -> io::Result<()> {
    write(path, &to_json(s))
}

/// Signed out: an empty record, so `load` neither returns a session nor falls back to the Keychain.
pub fn clear(path: &Path) -> io::Result<()> {
    write(path, "{}")
}

/// Write through a 0600 temp file and rename it into place, so a crash never leaves half a token behind.
fn write(path: &Path, body: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    f.write_all(body.as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tapedeck-session-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d.join("tapedeck/session")
    }

    fn s(token: &str) -> Session {
        Session { base: "http://mini:4540".into(), token: token.into() }
    }

    #[test]
    fn first_launch_copies_the_keychain_login_once_then_never_asks_again() {
        let p = tmp("migrate");
        assert_eq!(load(&p, || Some(s("kc"))), Some(s("kc")));
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&p).unwrap().permissions()) & 0o777, 0o600);
        // The file answers now; the Keychain is not consulted.
        assert_eq!(load(&p, || panic!("asked the Keychain again")), Some(s("kc")));
    }

    #[test]
    fn save_replaces_and_sign_out_sticks_even_with_a_keychain_login() {
        let p = tmp("signout");
        save(&p, &s("one")).unwrap();
        save(&p, &s("two")).unwrap();
        assert_eq!(load(&p, || None), Some(s("two")));
        clear(&p).unwrap();
        assert_eq!(load(&p, || Some(s("old-keychain"))), None);
        assert!(!p.with_extension("tmp").exists());
    }

    #[test]
    fn no_file_and_no_keychain_login_means_signed_out_and_writes_nothing() {
        let p = tmp("empty");
        assert_eq!(load(&p, || None), None);
        assert!(!p.exists());
    }
}
