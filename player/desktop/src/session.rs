//! The session a person signed in with (server address + token) on a Mac, as a file the owner alone can read:
//! `~/Library/Application Support/tapedeck/session`, mode 0600. Other systems keep it in their credential store,
//! and in such a file in the app's support folder only when that store can't keep it. The Backrooms link is kept the same way.
//! It is for another computer's server (remote mode), or a password sign-in to this computer's own (local mode).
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

/// Separate from the music-server login: a server sign-in must never overwrite
/// a Backrooms bearer, nor may another music account inherit sharing.
#[derive(Clone)]
pub struct Connection {
    pub credentials: Session,
    pub username: String,
    pub paused: bool,
    /// The answer to "share the link with the signed-in server?" when that server is not this computer's own.
    /// `None` until asked. Kept in the record of the music account (server + token) it was asked for.
    pub server_share: Option<bool>,
    /// That account whatever its session (`person`), once the server said who it is: a new session of it gets the link back.
    pub account: Option<String>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Connection") }
}

fn account(client: &tapedeck_core::Client) -> Option<String> {
    Some(on_server(client, client.token()?))
}

/// The music account `id` on the client's server. `None` for an empty id: the server hasn't said which it is.
pub fn person(client: &tapedeck_core::Client, id: &str) -> Option<String> {
    (!id.is_empty()).then(|| on_server(client, id))
}

fn on_server(client: &tapedeck_core::Client, what: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(client.url("", &[]).as_str());
    hash.update([0]);
    hash.update(what);
    format!("{:x}", hash.finalize())
}

fn backrooms_entry() -> Option<keyring::Entry> {
    keyring::Entry::new("tapedeck", "backrooms").ok()
}

/// The saved link, and whether this session saved it. If not, `Connection::account` says whose it is.
pub fn load_connection(client: &tapedeck_core::Client) -> Option<(Connection, bool)> {
    let owner = account(client)?;
    // Except on a Mac the file is there only when the credential store refused the last change, so it is the newer one.
    let raw = match fs::read_to_string(crate::support_file("backrooms")?) {
        Ok(raw) => raw,
        Err(_) if cfg!(target_os = "macos") => return None,
        Err(_) => backrooms_entry()?.get_password().ok()?,
    };
    from_record(&raw, &owner)
}

/// The saved link, for the session (`account`) that saved it, or with the account it belongs to.
fn from_record(raw: &str, owner: &str) -> Option<(Connection, bool)> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let ours = value["owner"].as_str()? == owner;
    let account = value["account"].as_str().map(str::to_owned);
    if !ours && account.is_none() { return None; }
    let mut credentials = parse(raw)?;
    credentials.base = tapedeck_core::backrooms::trusted_origin(&credentials.base)?;
    let link = Connection {
        credentials,
        username: value["username"].as_str()?.into(),
        paused: value["paused"].as_bool()?,
        server_share: value["serverShare"].as_bool(),
        account,
    };
    Some((link, ours))
}

pub fn save_connection(client: &tapedeck_core::Client, connection: Option<&Connection>) -> bool {
    let raw = record(account(client), connection);
    let Some(file) = crate::support_file("backrooms") else { return false };
    if !cfg!(target_os = "macos") && backrooms_entry().is_some_and(|entry| entry.set_password(&raw).is_ok()) {
        let _ = fs::remove_file(file);
        return true;
    }
    write(&file, &raw).is_ok()
}

fn record(owner: Option<String>, connection: Option<&Connection>) -> String {
    match connection {
        Some(c) => serde_json::json!({"owner":owner, "username":c.username, "paused":c.paused,
            "serverShare":c.server_share, "account":c.account, "base":c.credentials.base, "token":c.credentials.token}).to_string(),
        None => "{}".into(),
    }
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
    fn a_kept_answer_comes_back_only_for_the_account_that_saved_it() {
        let client = |base: &str, token: &str| tapedeck_core::Client::new(base, Some(token.into())).unwrap();
        for (base, elsewhere) in [("https://friend.example", "https://other.example"), ("http://192.168.1.210:4540", "http://192.168.1.211:4540")] {
            let friend = account(&client(base, "t1")).unwrap();
            let link = Connection {
                credentials: Session { base: "https://thebackrooms.app".into(), token: "br_app_fixture".into() },
                username: "alice".into(),
                paused: true,
                server_share: Some(true),
                account: None,
            };
            let raw = record(Some(friend.clone()), Some(&link));
            let back = from_record(&raw, &friend).unwrap().0;
            assert_eq!((back.username.as_str(), back.paused, back.server_share), ("alice", true, Some(true)));
            assert_eq!(back.credentials, link.credentials);
            // Another server with the same token, or the same server with another token: nothing, not even the answer.
            for other in [client(elsewhere, "t1"), client(base, "t2")] {
                assert!(from_record(&raw, &account(&other).unwrap()).is_none());
            }
            // A link saved before the question existed has no answer yet.
            let old = r#"{"owner":"OWNER","username":"alice","paused":false,"base":"https://thebackrooms.app","token":"br_app_x"}"#;
            assert_eq!(from_record(&old.replace("OWNER", &friend), &friend).unwrap().0.server_share, None);
            assert!(from_record("{}", &friend).is_none());
            // Once the server said who it is, another session of theirs finds it too, marked as not its own.
            let (home, new) = (client(base, "t1"), client(base, "t2"));
            let raw = record(Some(friend.clone()), Some(&Connection { account: person(&home, "maya"), ..link }));
            assert!(from_record(&raw, &friend).unwrap().1);
            let (back, ours) = from_record(&raw, &account(&new).unwrap()).unwrap();
            assert!(!ours && back.account == person(&new, "maya"));
            assert!(back.account != person(&new, "sara") && back.account != person(&client(elsewhere, "t1"), "maya"));
        }
    }

    #[test]
    fn no_file_and_no_keychain_login_means_signed_out_and_writes_nothing() {
        let p = tmp("empty");
        assert_eq!(load(&p, || None), None);
        assert!(!p.exists());
    }
}
