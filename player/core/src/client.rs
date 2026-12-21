use crate::types::*;
use serde::de::DeserializeOwned;
use serde_json::json;
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("signed out (401)")]
    Unauthorized,
    #[error("not found")]
    NotFound,
    #[error("server said {0}")]
    Status(u16),
    #[error("network: {0}")]
    Network(String),
    #[error("bad server address: {0}")]
    Url(String),
    #[error("bad answer from the server: {0}")]
    Decode(String),
    /// A 400 with the server's own words (`{"error": ...}`), e.g. a link it can't read.
    #[error("{0}")]
    Rejected(String),
    /// A refusal the server explained (`{"error": "..."}`), shown to the person as it is.
    #[error("{1}")]
    Said(u16, String),
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        Error::Network(e.without_url().to_string())
    }
}

/// `PUT /api/permissions` body that changes one permission only.
pub fn permission_body(p: Permission, on: bool) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(p.key().to_owned(), serde_json::Value::Bool(on));
    serde_json::Value::Object(m)
}

/// What a 400 said: the body's `error` text, or the status when there is none.
pub fn rejected(body: Option<&serde_json::Value>) -> Error {
    let msg = body.and_then(|v| v["error"].as_str()).filter(|s| !s.is_empty()).unwrap_or("server said 400");
    Error::Rejected(msg.to_owned())
}

/// `POST /api/playlists/{pid}/items` body: the song, at the end of the list.
pub fn playlist_item_body(track: &Track) -> serde_json::Value {
    json!({ "track": track, "slot": PLAYLIST_END })
}

/// A slot past any real one: the server sorts by slot, so the song lands last.
pub const PLAYLIST_END: f64 = 1e9;

/// Longest a playlist read may take (the app polls these every 1.5 s while an import runs).
/// Tests use a short one so the hung-server test runs fast.
pub const POLL_TIMEOUT: std::time::Duration =
    std::time::Duration::from_millis(if cfg!(test) { 300 } else { 15_000 });

/// A server address as typed: `nas.local:4540` or `192.168.1.5:4540` gets `http://` in front. Without it the
/// URL parser reads `nas.local` as the scheme, and joining API paths onto that address fails.
pub fn with_scheme(base: &str) -> String {
    let base = base.trim();
    if base.contains("://") { base.to_owned() } else { format!("http://{base}") }
}

/// Cheap to clone: `reqwest::Client` is an `Arc` inside, so every UI task can own one.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: Url,
    token: Option<String>,
}

impl Client {
    pub fn new(base: &str, token: Option<String>) -> Result<Self, Error> {
        let mut base = Url::parse(&with_scheme(base)).map_err(|e| Error::Url(e.to_string()))?;
        // `url()` joins API paths onto this base, which only works on an http(s) address with a host.
        if !matches!(base.scheme(), "http" | "https") || base.cannot_be_a_base() || base.host_str().is_none() {
            return Err(Error::Url(format!("not a web address: {base}")));
        }
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            // A feed rebuild or a stream check paces YouTube Music calls and can pass 20 s; 120 s still ends a hung request.
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Ok(Self { http, base, token })
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub fn without_token(&self) -> Self {
        Self { token: None, ..self.clone() }
    }

    pub fn with_token(&self, token: String) -> Self {
        Self { token: Some(token), ..self.clone() }
    }

    /// `path` is relative, e.g. `api/feed`. Query pairs are appended encoded.
    pub fn url(&self, path: &str, query: &[(&str, &str)]) -> Url {
        let mut u = self.base.join(path).expect("static API path");
        if !query.is_empty() {
            u.query_pairs_mut().extend_pairs(query);
        }
        u
    }

    /// For players that can't set headers (`<audio>`, the native streamer): `?t=<token>`.
    pub fn stream_url(&self, video_id: &str) -> String {
        let mut u = self.url(&format!("api/stream/{video_id}"), &[]);
        if let Some(t) = &self.token {
            u.query_pairs_mut().append_pair("t", t);
        }
        u.into()
    }

    /// Cover art proxied through the server (Google never sees the client), sized `px`.
    pub fn cover_url(&self, cover: &str, px: u32) -> String {
        let px = px.to_string();
        let mut q = vec![("u", cover), ("s", px.as_str())];
        if let Some(t) = &self.token {
            q.push(("t", t));
        }
        self.url("api/cover", &q).into()
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T, Error> {
        let mut req = self.http.get(self.url(path, query));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        Self::decode(req.send().await?).await
    }

    async fn send_json<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: serde_json::Value,
    ) -> Result<T, Error> {
        let mut req = self.http.request(method, self.url(path, &[])).json(&body);
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        Self::decode(req.send().await?).await
    }

    async fn decode<T: DeserializeOwned>(resp: reqwest::Response) -> Result<T, Error> {
        match resp.status().as_u16() {
            // The server answered; a body that doesn't parse is not "unreachable".
            200..=299 => resp.json().await.map_err(|e| Error::Decode(e.without_url().to_string())),
            400 => {
                let body: Option<serde_json::Value> = resp.json().await.ok();
                Err(rejected(body.as_ref()))
            }
            401 => Err(Error::Unauthorized),
            404 => Err(Error::NotFound),
            s => Err(Error::Status(s)),
        }
    }

    pub async fn login(&self, username: &str, password: &str) -> Result<Login, Error> {
        self.send_json(
            reqwest::Method::POST,
            "api/login",
            json!({ "username": username, "password": password }),
        )
        .await
    }

    pub async fn feed(&self, refresh: bool) -> Result<Feed, Error> {
        let q: &[(&str, &str)] = if refresh { &[("refresh", "1")] } else { &[] };
        self.get("api/feed", q).await
    }

    pub async fn search(&self, q: &str, limit: u32) -> Result<SearchAll, Error> {
        self.search_with_source(q, limit, "youtube").await
    }

    pub async fn search_with_source(&self, q: &str, limit: u32, source: &str) -> Result<SearchAll, Error> {
        self.search_with_options(q, limit, source, false).await
    }

    pub async fn search_with_options(&self, q: &str, limit: u32, source: &str, include_videos: bool) -> Result<SearchAll, Error> {
        let limit = limit.to_string();
        let mut params = vec![("q", q), ("kind", "all"), ("limit", limit.as_str())];
        if source != "youtube" {
            params.push(("source", source));
        }
        if include_videos {
            params.push(("videos", "1"));
        }
        self.get("api/search", &params).await
    }

    /// One kind only (`songs`, `albums`, `artists` or `playlists`): the server answers a plain list.
    pub async fn search_kind(&self, q: &str, kind: &str, limit: u32) -> Result<Vec<Track>, Error> {
        self.search_kind_with_source(q, kind, limit, "youtube").await
    }

    pub async fn search_kind_with_source(&self, q: &str, kind: &str, limit: u32, source: &str) -> Result<Vec<Track>, Error> {
        self.search_kind_with_options(q, kind, limit, source, false).await
    }

    pub async fn search_kind_with_options(&self, q: &str, kind: &str, limit: u32, source: &str, include_videos: bool) -> Result<Vec<Track>, Error> {
        let limit = limit.to_string();
        let mut params = vec![("q", q), ("kind", kind), ("limit", limit.as_str())];
        if source != "youtube" {
            params.push(("source", source));
        }
        if include_videos {
            params.push(("videos", "1"));
        }
        self.get("api/search", &params).await
    }

    pub async fn album(&self, id: &str) -> Result<Album, Error> {
        self.get(&format!("api/album/{id}"), &[]).await
    }

    pub async fn artist(&self, id: &str) -> Result<Artist, Error> {
        self.get(&format!("api/artist/{id}"), &[]).await
    }

    pub async fn playlist(&self, id: &str) -> Result<Playlist, Error> {
        self.get(&format!("api/playlist/{id}"), &[]).await
    }

    pub async fn radio(&self, video_id: &str) -> Result<Vec<Track>, Error> {
        self.get(&format!("api/radio/{video_id}"), &[]).await
    }

    pub async fn lyrics(&self, video_id: &str) -> Result<Option<Lyrics>, Error> {
        match self.get(&format!("api/lyrics/{video_id}"), &[]).await {
            Ok(l) => Ok(Some(l)),
            Err(Error::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// What to play when the queue runs out. `exclude` = video ids already queued.
    pub async fn autoplay(&self, video_id: &str, exclude: &[String], limit: u32) -> Result<Vec<Track>, Error> {
        let ex = exclude.join(",");
        let limit = limit.to_string();
        self.get(&format!("api/autoplay/{video_id}"), &[("exclude", &ex), ("limit", &limit)]).await
    }

    pub async fn library(&self, limit: u32) -> Result<Vec<Track>, Error> {
        let limit = limit.to_string();
        self.get("api/library", &[("limit", &limit)]).await
    }

    pub async fn likes(&self) -> Result<Vec<Track>, Error> {
        self.get("api/likes", &[]).await
    }

    pub async fn jobs(&self, limit: u32) -> Result<Vec<Job>, Error> {
        let limit = limit.to_string();
        self.get("api/jobs", &[("limit", &limit)]).await
    }

    pub async fn event(&self, track: &Track, event: Event) -> Result<serde_json::Value, Error> {
        self.send_json(reqwest::Method::POST, "api/events", json!({ "track": track, "event": event }))
            .await
    }

    pub async fn download(&self, items: &[DownloadItem]) -> Result<Job, Error> {
        self.send_json(reqwest::Method::POST, "api/downloads", json!({ "items": items })).await
    }

    /// Warm the server's stream cache for the next songs (web player does this too).
    pub async fn prefetch(&self, video_ids: &[String]) -> Result<serde_json::Value, Error> {
        self.send_json(reqwest::Method::POST, "api/prefetch", json!({ "video_ids": video_ids })).await
    }

    /// A one-time code for "Pair a phone" (`POST /api/pair`); the phone claims it for its own session.
    pub async fn pair_code(&self) -> Result<PairLoginCode, Error> {
        self.send_json(reqwest::Method::POST, "api/pair", json!({})).await
    }

    /// End this device's session on the server.
    pub async fn logout(&self) -> Result<serde_json::Value, Error> {
        self.send_json(reqwest::Method::POST, "api/logout", json!({})).await
    }

    pub async fn track(&self, video_id: &str) -> Result<Track, Error> {
        self.get(&format!("api/track/{video_id}"), &[]).await
    }

    /// No token needed: is there a tapedeck server at this address?
    pub async fn health(&self) -> Result<Health, Error> {
        self.http_get_open("api/health").await
    }

    async fn http_get_open<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        let req = self.http.get(self.url(path, &[]));
        // A dead LAN address would otherwise wait for the OS connect timeout (about a minute).
        #[cfg(not(target_arch = "wasm32"))]
        let req = req.timeout(std::time::Duration::from_secs(5));
        Self::decode(req.send().await?).await
    }

    /// Change agent permissions (owner only); `body` is the subset to change.
    pub async fn set_permissions(&self, body: serde_json::Value) -> Result<Permissions, Error> {
        self.send_json(reqwest::Method::PUT, "api/permissions", body).await
    }

    /// Turn one agent permission on or off.
    pub async fn set_permission(&self, p: Permission, on: bool) -> Result<Permissions, Error> {
        self.set_permissions(permission_body(p, on)).await
    }

    /// Which download jobs an agent may undo: "off", "own" or "all".
    pub async fn set_undo(&self, who: &str) -> Result<Permissions, Error> {
        self.set_permissions(json!({ "undo": who })).await
    }

    pub async fn whoami(&self) -> Result<WhoAmI, Error> {
        self.get("api/whoami", &[]).await
    }

    pub async fn status(&self) -> Result<Status, Error> {
        self.get("api/status", &[]).await
    }

    pub async fn permissions(&self) -> Result<Permissions, Error> {
        self.get("api/permissions", &[]).await
    }

    pub async fn spotify(&self, link: &str) -> Result<SpotifyImport, Error> {
        self.get("api/spotify", &[("link", link)]).await
    }

    pub async fn history(&self, limit: u32) -> Result<Vec<HistoryEntry>, Error> {
        let limit = limit.to_string();
        self.get("api/history", &[("limit", &limit)]).await
    }

    pub async fn private_rules(&self) -> Result<Vec<PrivateRule>, Error> {
        self.get("api/private", &[]).await
    }

    pub async fn undo_job(&self, id: i64) -> Result<serde_json::Value, Error> {
        self.send_json(reqwest::Method::POST, &format!("api/jobs/{id}/undo"), json!({})).await
    }

    pub async fn check_stream(&self) -> Result<YoutubeReach, Error> {
        self.send_json(reqwest::Method::POST, "api/check-stream", json!({})).await
    }

    pub async fn privacy_settings(&self) -> Result<PrivacySettings, Error> {
        self.get("api/privacy/settings", &[]).await
    }

    pub async fn set_visitor_reporting(&self, enabled: bool) -> Result<PrivacySettings, Error> {
        self.send_json(reqwest::Method::PUT, "api/privacy/settings", json!({ "visitor_reporting": enabled })).await
    }

    pub async fn reset_visitor_id(&self) -> Result<PrivacySettings, Error> {
        self.send_json(reqwest::Method::POST, "api/privacy/visitor/reset", json!({})).await
    }

    pub async fn reset_taste(&self) -> Result<ResetTasteResult, Error> {
        self.send_json(reqwest::Method::POST, "api/privacy/reset-taste", json!({})).await
    }

    pub async fn export_data_bytes(&self) -> Result<(String, Vec<u8>), Error> {
        let mut req = self.http.get(self.url("api/export", &[]));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        let resp = req.send().await?;
        let status = resp.status();
        if status.as_u16() == 401 {
            return Err(Error::Unauthorized);
        }
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            if let Some(msg) = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_owned))
                .filter(|s| !s.is_empty())
            {
                return Err(Error::Said(status.as_u16(), msg));
            }
            return Err(Error::Status(status.as_u16()));
        }
        let filename = resp
            .headers()
            .get(reqwest::header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split("filename=\"").nth(1))
            .and_then(|s| s.split('"').next())
            .filter(|s| !s.is_empty())
            .unwrap_or("tapedeck-export.json")
            .to_owned();
        let bytes = resp.bytes().await?.to_vec();
        Ok((filename, bytes))
    }

    pub async fn proxy_status(&self) -> Result<ProxyInfo, Error> {
        self.get("api/proxy", &[]).await
    }

    pub async fn set_proxy(&self, url: Option<&str>) -> Result<ProxyInfo, Error> {
        self.send_json(reqwest::Method::PUT, "api/proxy", json!({ "url": url })).await
    }

    pub async fn test_proxy(&self, url: Option<&str>) -> Result<ProxyTestResult, Error> {
        self.send_json(reqwest::Method::POST, "api/proxy/test", json!({ "url": url })).await
    }

    async fn delete(&self, path: &str) -> Result<serde_json::Value, Error> {
        let mut req = self.http.delete(self.url(path, &[]));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        Self::decode(req.send().await?).await
    }

    pub async fn remove_history(&self, id: Option<i64>) -> Result<serde_json::Value, Error> {
        match id {
            Some(id) => self.delete(&format!("api/history/{id}")).await,
            None => self.delete("api/history").await,
        }
    }

    /// Hide from agents (owner only). Same body as the web player:
    /// song `{kind:"song", key: video_id}`, album `{key: album_id, ref: title}`, artist `{key: name, ref: artist_id}`.
    pub async fn add_private_rule(
        &self,
        kind: &str,
        key: &str,
        r#ref: Option<&str>,
        label: &str,
    ) -> Result<serde_json::Value, Error> {
        self.send_json(
            reqwest::Method::POST,
            "api/private",
            json!({ "kind": kind, "key": key, "ref": r#ref, "label": label }),
        )
        .await
    }

    pub async fn remove_private_rule(&self, id: i64) -> Result<serde_json::Value, Error> {
        self.delete(&format!("api/private/{id}")).await
    }

    /// Onboarding: artists to pick from, and the picks saved so far.
    pub async fn taste_suggest(&self) -> Result<TasteSuggest, Error> {
        self.get("api/taste/suggest", &[]).await
    }

    /// Onboarding: save the picked artists (replaces earlier picks); Genius seeds a new listener's feed from them.
    pub async fn taste_seed(&self, picks: &[Pick]) -> Result<serde_json::Value, Error> {
        self.send_json(reqwest::Method::POST, "api/taste/seed", json!({ "artists": picks })).await
    }

    pub async fn profile(&self) -> Result<Profile, Error> {
        self.get("api/profile", &[]).await
    }

    /// `period`: "week", a year ("2026") or a month ("2026-12"); `tz`: minutes behind UTC, as the web's
    /// `Date.getTimezoneOffset()` gives it, so months end at the listener's midnight.
    pub async fn recap(&self, period: &str, tz: i64) -> Result<Recap, Error> {
        self.get("api/recap", &[("period", period), ("tz", &tz.to_string())]).await
    }

    /// Edit profile: the display name (not the sign-in username).
    pub async fn set_display_name(&self, name: &str) -> Result<serde_json::Value, Error> {
        self.send_json(reqwest::Method::PUT, "api/profile", json!({ "display_name": name })).await
    }

    // ---- Tapedeck's own playlists (people only; agents get 403) ----------------------------

    pub async fn my_playlists(&self) -> Result<Vec<MyPlaylistRow>, Error> {
        self.get_polled("api/my/playlists").await
    }

    /// Ids of the playlists that already hold this song (`?has=`), so "Add to playlist" can tick them.
    pub async fn playlists_holding(&self, video_id: &str) -> Result<Vec<String>, Error> {
        #[derive(serde::Deserialize)]
        struct Holds {
            id: String,
            #[serde(default)]
            has: bool,
        }
        let rows: Vec<Holds> = self.get("api/my/playlists", &[("has", video_id)]).await?;
        Ok(rows.into_iter().filter(|r| r.has).map(|r| r.id).collect())
    }

    pub async fn my_playlist(&self, id: &str) -> Result<MyPlaylist, Error> {
        self.get_polled(&format!("api/my/playlists/{id}")).await
    }

    /// A read the app repeats while an import runs: it ends after [`POLL_TIMEOUT`] so a hung request
    /// can't hold the next poll back (it comes back as `Network`, like no answer at all).
    async fn get_polled<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        let mut req = self.http.get(self.url(path, &[]));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let req = req.timeout(POLL_TIMEOUT);
        Self::decode(req.send().await?).await
    }

    pub async fn create_playlist(&self, name: &str) -> Result<NewPlaylist, Error> {
        self.send_json(reqwest::Method::POST, "api/my/playlists", json!({ "name": name })).await
    }

    pub async fn rename_playlist(&self, id: &str, name: &str) -> Result<serde_json::Value, Error> {
        self.send_json(reqwest::Method::PUT, &format!("api/my/playlists/{id}"), json!({ "name": name })).await
    }

    pub async fn delete_playlist(&self, id: &str) -> Result<serde_json::Value, Error> {
        self.delete(&format!("api/my/playlists/{id}")).await
    }

    /// A YouTube Music, Spotify or Apple Music link becomes a playlist; a link it can't read is `Rejected`.
    pub async fn import_playlist(&self, link: &str) -> Result<ImportStarted, Error> {
        self.send_json(reqwest::Method::POST, "api/my/playlists/import", json!({ "link": link })).await
    }

    /// Append a song to the end of playlist `pid`.
    pub async fn add_to_playlist(&self, pid: &str, track: &Track) -> Result<NewItem, Error> {
        self.send_json(reqwest::Method::POST, &format!("api/playlists/{pid}/items"), playlist_item_body(track)).await
    }

    pub async fn remove_from_playlist(&self, pid: &str, item: i64) -> Result<serde_json::Value, Error> {
        self.delete(&format!("api/playlists/{pid}/items/{item}")).await
    }

    /// The latest library import (`None` before the first one).
    pub async fn library_import(&self) -> Result<Option<ImportJob>, Error> {
        self.get("api/my/import", &[]).await
    }

    /// Start a library import from an account export: the zip as it is, or files picked out of a folder.
    pub async fn import_library(&self, upload: crate::export::Upload) -> Result<ImportJob, Error> {
        // A stalled upload (the Mac slept, Wi-Fi went) must end, or the one-upload-at-a-time rule blocks every later
        // import: allow two minutes plus a slow 256 KB/s for the size.
        let size = match &upload {
            crate::export::Upload::Zip { size, .. } => *size,
            crate::export::Upload::Files { files, zips, .. } => {
                files.iter().map(|(_, t)| t.len() as u64).sum::<u64>() + zips.iter().map(|(_, z)| z.len() as u64 * 4 / 3).sum::<u64>()
            }
        };
        let req = self.http.post(self.url("api/my/import", &[])).timeout(upload_timeout(size));
        let mut req = match upload {
            crate::export::Upload::Zip { path, size } => {
                let file = tokio::fs::File::open(&path).await.map_err(|e| Error::Said(0, format!("Tapedeck can't read that zip: {e}")))?;
                req.header(reqwest::header::CONTENT_TYPE, "application/zip")
                    .header(reqwest::header::CONTENT_LENGTH, size)
                    .body(reqwest::Body::from(file))
            }
            crate::export::Upload::Files { files, zips, .. } => {
                let map: serde_json::Map<String, serde_json::Value> =
                    files.into_iter().map(|(k, v)| (k, serde_json::Value::String(v))).collect();
                let zips: serde_json::Map<String, serde_json::Value> =
                    zips.into_iter().map(|(k, v)| (k, serde_json::Value::String(crate::export::base64(&v)))).collect();
                req.json(&json!({ "files": map, "zips": zips }))
            }
        };
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        let resp = req.send().await?;
        let code = resp.status().as_u16();
        if (400..500).contains(&code) && code != 401 && code != 404 {
            let said = resp.json::<serde_json::Value>().await.ok().and_then(|v| v["error"].as_str().map(str::to_owned));
            return Err(said.map_or(Error::Status(code), |m| Error::Said(code, m)));
        }
        Self::decode(resp).await
    }
}

/// How long a library upload of `size` bytes may take before it counts as stalled.
pub fn upload_timeout(size: u64) -> std::time::Duration {
    std::time::Duration::from_secs(120 + size / (256 * 1024))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that takes the connection and never answers: the playlist reads give up as a network error.
    #[test]
    fn playlist_reads_end_when_the_server_hangs() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hold = std::thread::spawn(move || {
            let held: Vec<_> = listener.incoming().take(2).filter_map(Result::ok).collect();
            std::thread::sleep(std::time::Duration::from_secs(3));
            drop(held);
        });
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let c = Client::new(&format!("http://{addr}"), Some("t".into())).unwrap();
        let start = std::time::Instant::now();
        let list = rt.block_on(c.my_playlists());
        let one = rt.block_on(c.my_playlist("td-1"));
        assert!(matches!(list, Err(Error::Network(_))), "{list:?}");
        assert!(matches!(one, Err(Error::Network(_))), "{one:?}");
        assert!(start.elapsed() < std::time::Duration::from_secs(2), "{:?}", start.elapsed());
        hold.join().unwrap();
    }

    /// Typed without `http://`, an address used to parse as a scheme-only URL and the first API call panicked.
    #[test]
    fn addresses_without_a_scheme_get_http() {
        for typed in ["localhost:4540", "nas.local:4540", "192.168.1.5:4540", " tapedeck.example.com "] {
            let c = Client::new(typed, None).unwrap_or_else(|e| panic!("{typed}: {e:?}"));
            let u = c.url("api/health", &[]);
            assert_eq!(u.scheme(), "http", "{typed}");
            assert_eq!(u.path(), "/api/health", "{typed}");
        }
        assert_eq!(with_scheme("https://nas:4540"), "https://nas:4540");
        assert_eq!(with_scheme(" nas:4540 "), "http://nas:4540");
        for bad in ["file:///etc/passwd", "ftp://nas/", "http://"] {
            assert!(matches!(Client::new(bad, None), Err(Error::Url(_))), "{bad}");
        }
    }
}
