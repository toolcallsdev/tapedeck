use crate::books::{Book, BookAccount, Shelves, Show};
use crate::smart_repeat::SmartRepeatPlan;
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

/// Longest the server may be silent during a playlist read (the app polls these every 1.5 s while an import runs).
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
    /// The same, for `get_polled`.
    polls: reqwest::Client,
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
        // The admin page lists devices by this name ("Tapedeck on Mac").
        let os = if cfg!(target_os = "macos") { "Mac" } else if cfg!(windows) { "Windows" } else { "Linux" };
        let http = || reqwest::Client::builder()
            .user_agent(format!("Tapedeck/{} ({os})", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(5))
            // A feed rebuild or a stream check paces YouTube Music calls and can pass 20 s; 120 s still ends a hung request.
            .timeout(std::time::Duration::from_secs(120));
        let build = |b: reqwest::ClientBuilder| b.build().unwrap_or_else(|_| reqwest::Client::new());
        Ok(Self { http: build(http()), polls: build(http().read_timeout(POLL_TIMEOUT)), base, token })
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
        // Only what a video id is made of: one from someone else's jam or list can't reach another path with the token.
        let id: String = video_id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
        let mut u = self.url(&format!("api/stream/{id}"), &[]);
        if let Some(t) = &self.token {
            u.query_pairs_mut().append_pair("t", t);
        }
        u.into()
    }

    /// File `n` of a book, for the native streamer (see [`Client::stream_url`]).
    pub fn book_audio_url(&self, id: &str, n: usize) -> String {
        let q = self.token.as_deref().map(|t| ("t", t));
        self.url(&format!("api/books/{}/audio/{n}", book_id(id)), q.as_slice()).into()
    }

    /// Cover art proxied through the server (Google never sees the client), sized `px`.
    /// A person's picture (`/api/avatars/…`) and a book's cover (`/api/books/…/cover`) come from the server itself;
    /// anything else, whatever it looks like, goes through the proxy, so the token only ever travels to this server.
    pub fn cover_url(&self, cover: &str, px: u32) -> String {
        if let Some(rest) = cover.strip_prefix("/api/avatars/") {
            let (who, version) = rest.split_once("?v=").unwrap_or((rest, ""));
            if !who.is_empty() && who.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
                let mut q = vec![("v", version)];
                if let Some(t) = &self.token {
                    q.push(("t", t));
                }
                return self.url(&format!("api/avatars/{who}"), &q).into();
            }
        }
        let px = px.to_string();
        if let Some((id, version)) = cover.strip_prefix("/api/books/").and_then(|r| r.split_once("/cover?v="))
            && !id.is_empty()
            && book_id(id) == id
        {
            let mut q = vec![("v", version), ("s", px.as_str())];
            if let Some(t) = &self.token {
                q.push(("t", t));
            }
            return self.url(&format!("api/books/{id}/cover"), &q).into();
        }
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

    /// Like the calls above, but a refusal comes back in the server's own words (`{"error": "…"}`), to show as it is.
    async fn ask<T: DeserializeOwned>(&self, method: reqwest::Method, path: &str, query: &[(&str, &str)], body: Option<serde_json::Value>) -> Result<T, Error> {
        let mut req = self.http.request(method, self.url(path, query));
        if let Some(b) = &body {
            req = req.json(b);
        }
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        Self::explained(req.send().await?).await
    }

    async fn explained<T: DeserializeOwned>(resp: reqwest::Response) -> Result<T, Error> {
        let status = resp.status().as_u16();
        if (200..300).contains(&status) || status == 401 {
            return Self::decode(resp).await;
        }
        let v: Option<serde_json::Value> = resp.json().await.ok();
        match v.as_ref().and_then(|v| v["error"].as_str()).filter(|s| !s.is_empty()) {
            Some(said) => Err(Error::Said(status, said.to_owned())),
            None if status == 404 => Err(Error::NotFound),
            None => Err(Error::Status(status)),
        }
    }

    /// An account that can't sign in though the password was right (turned off) comes back in the server's own words.
    pub async fn login(&self, username: &str, password: &str) -> Result<Login, Error> {
        let body = json!({ "username": username, "password": password });
        self.ask(reqwest::Method::POST, "api/login", &[], Some(body)).await
    }

    /// `tz`: minutes behind UTC, so "Late night" is said at night where the listener is.
    pub async fn feed(&self, refresh: bool, tz: i64) -> Result<Feed, Error> {
        let tz = tz.to_string();
        let mut q = vec![("tz", tz.as_str())];
        if refresh {
            q.push(("refresh", "1"));
        }
        self.get("api/feed", &q).await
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

    /// Where a request to this address ends up, when that is another one: a proxy in front of the server often only sends http on
    /// to https. Sign in there, because a password sent here crosses the network in plain text and may be lost with the redirect,
    /// and the token is never passed on.
    pub async fn moved_to(&self) -> Result<Option<String>, Error> {
        let asked = self.url("api/health", &[]);
        let resp = self.http.get(asked.clone()).send().await?;
        let at = resp.url().clone();
        if at == asked || (asked.scheme() == "https" && at.scheme() != "https") {
            return Ok(None);
        }
        Self::decode::<Health>(resp).await?; // no password for a page that is not Tapedeck's
        Ok(at.as_str().strip_suffix("/api/health").map(str::to_owned))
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

    // ---- Aurral upgrades: Taste Exclusions/Blocklist, Editable Flows, Song Bridge, Smart Repeat ----

    async fn delete_with_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        body: serde_json::Value,
    ) -> Result<T, Error> {
        let mut req = self.http.delete(self.url(path, query)).json(&body);
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        Self::explained(req.send().await?).await
    }

    /// `GET /api/taste/exclusions`: tracks and playlists excluded from taste profile calculations.
    pub async fn taste_exclusions(&self) -> Result<Vec<TasteExclusion>, Error> {
        let v: serde_json::Value = self.get("api/taste/exclusions", &[]).await?;
        let arr = if v.is_array() {
            v
        } else if let Some(inner) = v.get("exclusions").or_else(|| v.get("items")) {
            inner.clone()
        } else {
            serde_json::Value::Array(Vec::new())
        };
        serde_json::from_value(arr).map_err(|e| Error::Decode(e.to_string()))
    }

    /// `POST /api/taste/exclusions`: exclude a `"track"` or `"playlist"` from taste profile.
    pub async fn add_taste_exclusion(&self, kind: &str, target_id: &str) -> Result<serde_json::Value, Error> {
        self.ask(
            reqwest::Method::POST,
            "api/taste/exclusions",
            &[],
            Some(json!({ "kind": kind, "target_id": target_id })),
        )
        .await
    }

    /// `DELETE /api/taste/exclusions`: re-include a `"track"` or `"playlist"` in taste profile.
    pub async fn remove_taste_exclusion(&self, kind: &str, target_id: &str) -> Result<serde_json::Value, Error> {
        self.delete_with_json(
            "api/taste/exclusions",
            &[("kind", kind), ("target_id", target_id)],
            json!({ "kind": kind, "target_id": target_id }),
        )
        .await
    }

    /// `GET /api/taste/blocklist`: artists and genres blocked from recommendations.
    pub async fn taste_blocklist(&self) -> Result<Vec<TasteBlockItem>, Error> {
        let v: serde_json::Value = self.get("api/taste/blocklist", &[]).await?;
        let arr = if v.is_array() {
            v
        } else if let Some(inner) = v.get("blocklist").or_else(|| v.get("items")) {
            inner.clone()
        } else {
            serde_json::Value::Array(Vec::new())
        };
        serde_json::from_value(arr).map_err(|e| Error::Decode(e.to_string()))
    }

    /// `POST /api/taste/blocklist`: block an `"artist"` or `"genre"`.
    pub async fn add_taste_block(&self, kind: &str, key: &str, label: &str) -> Result<serde_json::Value, Error> {
        self.ask(
            reqwest::Method::POST,
            "api/taste/blocklist",
            &[],
            Some(json!({ "kind": kind, "key": key, "label": label })),
        )
        .await
    }

    /// `DELETE /api/taste/blocklist`: unblock an `"artist"` or `"genre"`.
    pub async fn remove_taste_block(&self, kind: &str, key: &str) -> Result<serde_json::Value, Error> {
        self.delete_with_json(
            "api/taste/blocklist",
            &[("kind", kind), ("key", key)],
            json!({ "kind": kind, "key": key }),
        )
        .await
    }

    /// `GET /api/flows`: list editable flows and optional starter templates.
    pub async fn flows(&self) -> Result<FlowsResponse, Error> {
        let v: serde_json::Value = self.get("api/flows", &[]).await?;
        if v.is_array() {
            let flows = serde_json::from_value(v).map_err(|e| Error::Decode(e.to_string()))?;
            return Ok(FlowsResponse { flows, templates: Vec::new() });
        }
        let flows = v
            .get("flows")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| Error::Decode(e.to_string()))?
            .unwrap_or_default();
        let templates = v
            .get("templates")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| Error::Decode(e.to_string()))?
            .unwrap_or_default();
        Ok(FlowsResponse { flows, templates })
    }

    /// `POST /api/flows`: create a flow from a recipe.
    pub async fn create_flow(&self, recipe: &FlowRecipe) -> Result<FlowDetail, Error> {
        let body = serde_json::to_value(recipe).map_err(|e| Error::Decode(e.to_string()))?;
        self.ask(reqwest::Method::POST, "api/flows", &[], Some(body)).await
    }

    /// `POST /api/flows`: create a flow from a server template id.
    pub async fn create_flow_from_template(&self, template_id: &str) -> Result<FlowDetail, Error> {
        self.ask(reqwest::Method::POST, "api/flows", &[], Some(json!({ "template": template_id }))).await
    }

    /// `GET /api/flows/{id}`: fetch one flow with its recipe and tracks.
    pub async fn flow(&self, id: &str) -> Result<FlowDetail, Error> {
        self.ask(reqwest::Method::GET, &format!("api/flows/{}", safe_segment(id)), &[], None).await
    }

    /// `PUT /api/flows/{id}`: update an existing flow's recipe.
    pub async fn update_flow(&self, id: &str, recipe: &FlowRecipe) -> Result<FlowDetail, Error> {
        let body = serde_json::to_value(recipe).map_err(|e| Error::Decode(e.to_string()))?;
        self.ask(reqwest::Method::PUT, &format!("api/flows/{}", safe_segment(id)), &[], Some(body)).await
    }

    /// `DELETE /api/flows/{id}`: delete a flow.
    pub async fn delete_flow(&self, id: &str) -> Result<serde_json::Value, Error> {
        self.ask(reqwest::Method::DELETE, &format!("api/flows/{}", safe_segment(id)), &[], None).await
    }

    /// `POST /api/flows/{id}/refresh`: regenerate a flow's tracks.
    pub async fn refresh_flow(&self, id: &str) -> Result<FlowDetail, Error> {
        self.ask(reqwest::Method::POST, &format!("api/flows/{}/refresh", safe_segment(id)), &[], Some(json!({}))).await
    }

    /// `POST /api/flows/{id}/save`: snapshot a flow's current tracks into a permanent playlist.
    pub async fn save_flow(&self, id: &str, name: Option<&str>) -> Result<NewPlaylist, Error> {
        let body = match name {
            Some(n) if !n.trim().is_empty() => json!({ "name": n.trim() }),
            _ => json!({}),
        };
        self.ask(reqwest::Method::POST, &format!("api/flows/{}/save", safe_segment(id)), &[], Some(body)).await
    }

    /// `GET /api/bridge/seeds?q=...`: search seed songs for Bridge Two Songs.
    pub async fn bridge_seeds(&self, q: &str) -> Result<Vec<Track>, Error> {
        let v: serde_json::Value = self.get("api/bridge/seeds", &[("q", q)]).await?;
        let arr = if v.is_array() {
            v
        } else if let Some(inner) = v.get("seeds").or_else(|| v.get("tracks")) {
            inner.clone()
        } else {
            serde_json::Value::Array(Vec::new())
        };
        serde_json::from_value(arr).map_err(|e| Error::Decode(e.to_string()))
    }

    /// `POST /api/bridge`: build a smooth bridge playlist between `from_id` and `to_id`.
    pub async fn bridge(
        &self,
        from_id: &str,
        to_id: &str,
        length: u8,
        avoid: &[String],
    ) -> Result<BridgeResult, Error> {
        let body = json!({
            "from_id": from_id,
            "to_id": to_id,
            "length": length.clamp(5, 20),
            "avoid": avoid,
        });
        self.ask(reqwest::Method::POST, "api/bridge", &[], Some(body)).await
    }

    /// `GET /api/track/{id}/smart-repeat`: beat grid & jump plan for Smart Repeat.
    /// Older servers without this endpoint (404) or returning `{"plan": null}` return an unavailable plan cleanly.
    pub async fn smart_repeat(&self, video_id: &str) -> Result<SmartRepeatPlan, Error> {
        let id = safe_segment(video_id);
        match self.get::<serde_json::Value>(&format!("api/track/{id}/smart-repeat"), &[]).await {
            Ok(v) => {
                if let Some(plan) = v.get("plan") {
                    if plan.is_null() {
                        return Ok(SmartRepeatPlan::default());
                    }
                    let mut parsed: SmartRepeatPlan =
                        serde_json::from_value(plan.clone()).map_err(|e| Error::Decode(e.to_string()))?;
                    if !parsed.jumps.is_empty() && plan.get("available").is_none() {
                        parsed.available = true;
                    }
                    return Ok(parsed);
                }
                serde_json::from_value(v).map_err(|e| Error::Decode(e.to_string()))
            }
            Err(Error::NotFound) => Ok(SmartRepeatPlan::default()),
            Err(e) => Err(e),
        }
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

    /// Set your profile picture from an image file's bytes (JPEG, PNG or WebP); the server crops and re-encodes it.
    /// Returns its path (see [`Client::cover_url`]).
    pub async fn set_avatar(&self, bytes: Vec<u8>) -> Result<Option<String>, Error> {
        let mut req = self.http.put(self.url("api/profile/avatar", &[])).body(bytes);
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        let v: serde_json::Value = Self::explained(req.send().await?).await?;
        Ok(v["avatar"].as_str().map(str::to_owned))
    }

    pub async fn remove_avatar(&self) -> Result<serde_json::Value, Error> {
        self.delete("api/profile/avatar").await
    }

    // ---- Admin dashboard (owner and admins only; anyone else gets 403) ----------------------

    pub async fn admin_overview(&self) -> Result<AdminOverview, Error> {
        self.ask(reqwest::Method::GET, "api/admin/overview", &[], None).await
    }

    pub async fn admin_users(&self) -> Result<Vec<AdminUser>, Error> {
        #[derive(serde::Deserialize)]
        struct Users {
            users: Vec<AdminUser>,
        }
        Ok(self.ask::<Users>(reqwest::Method::GET, "api/admin/users", &[], None).await?.users)
    }

    pub async fn admin_create_user(&self, username: &str, password: &str, display_name: &str, role: &str) -> Result<AdminUser, Error> {
        let mut body = json!({ "username": username, "password": password, "role": role });
        if !display_name.is_empty() {
            body["display_name"] = json!(display_name);
        }
        self.ask(reqwest::Method::POST, "api/admin/users", &[], Some(body)).await
    }

    /// Change any of `username`, `display_name`, `role` and `disabled`.
    pub async fn admin_change_user(&self, account: &str, change: serde_json::Value) -> Result<AdminUser, Error> {
        self.ask(reqwest::Method::PATCH, &format!("api/admin/users/{account}"), &[], Some(change)).await
    }

    pub async fn admin_set_password(&self, account: &str, password: &str, forget_history: bool) -> Result<serde_json::Value, Error> {
        let mut body = json!({ "password": password });
        if forget_history {
            body["forget_history"] = json!(true);
        }
        self.ask(reqwest::Method::POST, &format!("api/admin/users/{account}/password"), &[], Some(body)).await
    }

    pub async fn admin_remove_avatar(&self, account: &str) -> Result<serde_json::Value, Error> {
        self.ask(reqwest::Method::DELETE, &format!("api/admin/users/{account}/avatar"), &[], None).await
    }

    pub async fn admin_delete_user(&self, account: &str) -> Result<serde_json::Value, Error> {
        self.ask(reqwest::Method::DELETE, &format!("api/admin/users/{account}"), &[], None).await
    }

    pub async fn admin_sessions(&self, account: &str) -> Result<Vec<AdminSession>, Error> {
        #[derive(serde::Deserialize)]
        struct Sessions {
            sessions: Vec<AdminSession>,
        }
        Ok(self.ask::<Sessions>(reqwest::Method::GET, &format!("api/admin/users/{account}/sessions"), &[], None).await?.sessions)
    }

    /// Sign out one device (`Some`), or all of them.
    pub async fn admin_sign_out(&self, account: &str, session: Option<&str>) -> Result<serde_json::Value, Error> {
        let one = session.map(|s| format!("/{s}")).unwrap_or_default();
        self.ask(reqwest::Method::DELETE, &format!("api/admin/users/{account}/sessions{one}"), &[], None).await
    }

    pub async fn admin_activity(&self, kind: &str, before: Option<&str>) -> Result<AdminActivity, Error> {
        let mut q = vec![("kind", kind)];
        if let Some(b) = before {
            q.push(("before", b));
        }
        self.ask(reqwest::Method::GET, "api/admin/activity", &q, None).await
    }

    pub async fn admin_jobs(&self) -> Result<Vec<AdminJob>, Error> {
        #[derive(serde::Deserialize)]
        struct Jobs {
            jobs: Vec<AdminJob>,
        }
        Ok(self.ask::<Jobs>(reqwest::Method::GET, "api/admin/jobs", &[], None).await?.jobs)
    }

    /// Ask Navidrome to look for new files, and measure the music folder again.
    pub async fn admin_settings(&self) -> Result<AdminSettings, Error> {
        self.ask(reqwest::Method::GET, "api/admin/settings", &[], None).await
    }

    /// Change some of the server's settings; the answer is all of them.
    pub async fn admin_change_settings(&self, change: serde_json::Value) -> Result<AdminSettings, Error> {
        self.ask(reqwest::Method::PATCH, "api/admin/settings", &[], Some(change)).await
    }

    /// Whether Navidrome answers at this address with this sign-in, and what it said.
    pub async fn admin_test_navidrome(&self, body: serde_json::Value) -> Result<(bool, String), Error> {
        let v: serde_json::Value = self.ask(reqwest::Method::POST, "api/admin/settings/navidrome/test", &[], Some(body)).await?;
        Ok((v["ok"].as_bool().unwrap_or(false), v["detail"].as_str().unwrap_or_default().to_owned()))
    }

    /// Songs this person asked not to be recommended, newest first.
    pub async fn dislikes(&self) -> Result<Vec<TurnedDown>, Error> {
        self.ask(reqwest::Method::GET, "api/dislikes", &[("limit", "1000")], None).await
    }

    /// Lock this person's listening history with their password, or open it again. How many devices were signed out.
    pub async fn encrypt_history(&self, on: bool, password: &str) -> Result<u64, Error> {
        let v: serde_json::Value = self.ask(reqwest::Method::PUT, "api/privacy/encryption", &[], Some(json!({ "on": on, "password": password }))).await?;
        Ok(v["signed_out"].as_u64().unwrap_or(0))
    }

    pub async fn admin_scan(&self) -> Result<serde_json::Value, Error> {
        self.ask(reqwest::Method::POST, "api/admin/library/scan", &[], Some(json!({}))).await
    }

    // ---- Friends, shared playlists and jams (people only; agents get 403) -------------------

    async fn social<T: DeserializeOwned>(&self, method: &str, path: &str, body: Option<serde_json::Value>) -> Result<T, Error> {
        let m = reqwest::Method::from_bytes(method.as_bytes()).expect("static method");
        self.ask(m, &format!("api/{path}"), &[], body).await
    }

    pub async fn friends(&self) -> Result<Friends, Error> {
        self.social("GET", "social/friends", None).await
    }

    pub async fn share_listening(&self, on: bool) -> Result<serde_json::Value, Error> {
        self.social("PUT", "social/settings", Some(json!({ "share_listening": on }))).await
    }

    /// What this device plays, for people on this server: `{"now": song}`, or `null` for nothing. A book is `{"now": null,
    /// "book": …}`: nobody sees that, and a server from before it takes it for nothing. The server counts the position on.
    pub async fn social_now(&self, said: serde_json::Value) -> Result<serde_json::Value, Error> {
        self.social("POST", "social/now", Some(said)).await
    }

    pub async fn people(&self) -> Result<Vec<Person>, Error> {
        self.social("GET", "social/people", None).await
    }

    pub async fn share(&self, pid: &str) -> Result<Share, Error> {
        self.social("GET", &format!("social/playlists/{pid}/share"), None).await
    }

    /// Make a link: `{"role": "viewer"}`, `{"role": "editor"}` or `{"to": "backrooms", "friends": null}`.
    pub async fn share_with(&self, pid: &str, how: serde_json::Value) -> Result<Share, Error> {
        self.social("POST", &format!("social/playlists/{pid}/share"), Some(how)).await
    }

    /// Share with one person here as "viewer" or "editor", or (`None`) stop.
    pub async fn share_person(&self, pid: &str, who: &str, role: Option<&str>) -> Result<Share, Error> {
        let path = format!("social/playlists/{pid}/people/{who}");
        match role {
            Some(r) => self.social("PUT", &path, Some(json!({ "role": r }))).await,
            None => self.social("DELETE", &path, None).await,
        }
    }

    pub async fn stop_sharing(&self, pid: &str) -> Result<Share, Error> {
        self.social("DELETE", &format!("social/playlists/{pid}/share"), None).await
    }

    pub async fn shared_with_me(&self) -> Result<Vec<WithMe>, Error> {
        #[derive(serde::Deserialize)]
        struct Rows {
            with_me: Vec<WithMe>,
        }
        Ok(self.social::<Rows>("GET", "social/playlists", None).await?.with_me)
    }

    pub async fn shared_list(&self, code: &str) -> Result<SharedList, Error> {
        self.social("GET", &format!("social/shared/{code}"), None).await
    }

    /// Your own copy of a shared playlist; later changes don't reach it.
    pub async fn copy_shared(&self, code: &str) -> Result<NewPlaylist, Error> {
        self.social("POST", &format!("social/shared/{code}/copy"), None).await
    }

    /// Keep a shared playlist in your library; answers its id.
    pub async fn join_shared(&self, code: &str) -> Result<String, Error> {
        let v: serde_json::Value = self.social("POST", &format!("social/shared/{code}/join"), None).await?;
        Ok(v["playlist_id"].as_str().unwrap_or_default().to_owned())
    }

    pub async fn leave_shared(&self, pid: &str) -> Result<serde_json::Value, Error> {
        self.social("DELETE", &format!("social/playlists/{pid}/membership"), None).await
    }

    pub async fn jams(&self) -> Result<Jams, Error> {
        self.social("GET", "jams", None).await
    }

    pub async fn start_jam(&self, queue: &[Track], index: usize, position_ms: f64, paused: bool) -> Result<JamState, Error> {
        self.social("POST", "jams", Some(json!({ "queue": queue, "index": index, "position_ms": position_ms as i64, "paused": paused }))).await
    }

    pub async fn join_jam(&self, code: &str) -> Result<JamState, Error> {
        self.social("POST", "jams/join", Some(json!({ "code": code }))).await
    }

    /// Waits up to 25 s for the jam to change from `rev`; also says "still here".
    pub async fn jam(&self, id: &str, rev: i64) -> Result<JamState, Error> {
        let mut req = self.http.get(self.url(&format!("api/jams/{id}"), &[("rev", &rev.to_string()), ("wait", "25")]));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        // A connection that died while the computer slept is noticed soon after the server should have answered.
        #[cfg(not(target_arch = "wasm32"))]
        let req = req.timeout(std::time::Duration::from_secs(35));
        Self::explained(req.send().await?).await
    }

    pub async fn jam_act(&self, id: &str, action: serde_json::Value) -> Result<JamState, Error> {
        self.social("POST", &format!("jams/{id}/act"), Some(action)).await
    }

    pub async fn jam_invite(&self, id: &str, who: serde_json::Value) -> Result<JamState, Error> {
        self.social("POST", &format!("jams/{id}/invite"), Some(who)).await
    }

    pub async fn leave_jam(&self, id: &str) -> Result<serde_json::Value, Error> {
        self.social("POST", &format!("jams/{id}/leave"), None).await
    }

    // ---- Audiobooks and podcasts from the person's Audiobookshelf (people only; agents get 403) ----

    pub async fn book_account(&self) -> Result<BookAccount, Error> {
        self.ask(reqwest::Method::GET, "api/audiobookshelf", &[], None).await
    }

    /// Sign in to Audiobookshelf. `url` is its address, for those who may choose it.
    pub async fn book_sign_in(&self, url: Option<&str>, username: &str, password: &str) -> Result<BookAccount, Error> {
        let mut body = json!({ "username": username, "password": password });
        if let Some(u) = url {
            body["url"] = json!(u);
        }
        self.ask(reqwest::Method::PUT, "api/audiobookshelf", &[], Some(body)).await
    }

    pub async fn book_sign_out(&self) -> Result<BookAccount, Error> {
        self.ask(reqwest::Method::DELETE, "api/audiobookshelf", &[], None).await
    }

    pub async fn books(&self) -> Result<Shelves, Error> {
        self.ask(reqwest::Method::GET, "api/books", &[], None).await
    }

    pub async fn book(&self, id: &str) -> Result<Book, Error> {
        self.ask(reqwest::Method::GET, &format!("api/books/{}", book_id(id)), &[], None).await
    }

    pub async fn podcast(&self, id: &str) -> Result<Show, Error> {
        self.ask(reqwest::Method::GET, &format!("api/podcasts/{}", book_id(id)), &[], None).await
    }

    /// The listener is `at` this second of the book, after `listened` seconds of listening since the last report.
    pub async fn keep_place(&self, id: &str, at: f64, listened: f64) -> Result<serde_json::Value, Error> {
        self.ask(reqwest::Method::POST, &place_path(id), &[], Some(place_body(at, listened))).await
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

    /// A read the app repeats while an import runs: it ends after [`POLL_TIMEOUT`] without a byte so a hung request
    /// can't hold the next poll back (it comes back as `Network`, like no answer at all). A long playlist on a slow
    /// line may take longer than that to arrive.
    async fn get_polled<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        let mut req = self.polls.get(self.url(path, &[]));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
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

    /// A YouTube Music, Spotify or Apple Music link becomes a playlist. `into` (Retry): the stopped import to fill up
    /// instead; an older server doesn't know it and makes a new playlist. A refusal comes in the server's own words.
    pub async fn import_playlist(&self, link: &str, into: Option<&str>) -> Result<ImportStarted, Error> {
        let mut body = json!({ "link": link });
        if let Some(pid) = into {
            body["into"] = json!(pid);
        }
        self.ask(reqwest::Method::POST, "api/my/playlists/import", &[], Some(body)).await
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

/// Only what a book's or a show's id is made of (`<show>.<episode>`), so none can reach another path with the token.
fn book_id(id: &str) -> String {
    let id: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
    id.trim_matches('.').to_owned()
}

/// Safe single URL path segment (video id, flow id, etc.).
fn safe_segment(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect()
}

/// `POST /api/books/{id}/place`: its path and its body, also for the desktop app, which says it once more as it quits.
pub fn place_path(id: &str) -> String {
    format!("api/books/{}/place", book_id(id))
}
pub fn place_body(at: f64, listened: f64) -> serde_json::Value {
    let tenths = |s: f64| (s * 10.0).round() / 10.0;
    json!({ "at": tenths(at), "listened": tenths(listened) })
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

    /// A long playlist over a slow line takes longer than a hung server gets, but it never stops arriving.
    #[test]
    fn a_long_playlist_opens_over_a_slow_line() {
        use std::io::{Read, Write};
        let items: Vec<_> = (0..400).map(|i| json!({ "id": i, "slot": i as f64, "track": { "title": format!("Song {i}"), "video_id": format!("{i:011}") } })).collect();
        let body = json!({ "id": "td-1", "name": "Long", "state": "ready", "items": items }).to_string().into_bytes();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = s.read(&mut [0u8; 4096]);
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
            for part in body.chunks(body.len() / 12) {
                if s.write_all(part).is_err() {
                    return; // the app hung up: the assert below says so
                }
                std::thread::sleep(POLL_TIMEOUT / 6);
            }
        });
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let c = Client::new(&format!("http://{addr}"), Some("t".into())).unwrap();
        let got = rt.block_on(c.my_playlist("td-1"));
        server.join().unwrap();
        assert_eq!(got.map(|p| p.items.len()).map_err(|e| e.to_string()), Ok(400));
    }

    /// The password was right, but an admin turned the account off: the person reads the server's sentence.
    #[test]
    fn a_refused_sign_in_says_why() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let (mut got, mut buf) = (Vec::new(), [0u8; 1024]);
            while !got.ends_with(b"}") {
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0, "the request ended early");
                got.extend_from_slice(&buf[..n]);
            }
            let body = r#"{"error":"This account is turned off. Ask the person who runs this server."}"#;
            write!(socket, "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let c = Client::new(&format!("http://{addr}"), None).unwrap();
        let said = rt.block_on(c.login("sara", "right")).unwrap_err().to_string();
        assert_eq!(said, "This account is turned off. Ask the person who runs this server.");
        server.join().unwrap();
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

    #[test]
    fn a_books_sound_is_on_this_server() {
        let c = Client::new("http://nas:4540", Some("se&cret".into())).unwrap();
        assert_eq!(c.book_audio_url("a-1.b_2", 3), "http://nas:4540/api/books/a-1.b_2/audio/3?t=se%26cret");
        assert_eq!(c.book_audio_url("../../x", 0), "http://nas:4540/api/books/x/audio/0?t=se%26cret");
        assert_eq!(c.without_token().book_audio_url("a", 0), "http://nas:4540/api/books/a/audio/0");
    }

    /// A cover is a string another person can send (a shared playlist): none of these may take the token elsewhere.
    #[test]
    fn covers_never_take_the_token_to_another_host() {
        let c = Client::new("http://nas:4540", Some("secret".into())).unwrap();
        assert_eq!(c.cover_url("/api/avatars/sara?v=abc", 96), "http://nas:4540/api/avatars/sara?v=abc&t=secret");
        assert_eq!(c.cover_url("/api/books/3e70-cf.4/cover?v=17", 96), "http://nas:4540/api/books/3e70-cf.4/cover?v=17&s=96&t=secret");
        for bad in ["/api/books/../../x/cover?v=1", "/api/books//evil.example/cover?v=1", "/api/books/../cover?v=1", "/https://evil.example/x.jpg", "///evil.example/x", "//evil.example", "/api/avatars//evil.example/x", "/api/avatars/../../x", "/api/avatars/http://evil.example", "https://evil.example/x"] {
            let u = Url::parse(&c.cover_url(bad, 96)).unwrap();
            assert_eq!((u.host_str(), u.path()), (Some("nas"), "/api/cover"), "{bad}");
        }
    }

    #[test]
    fn status_health_and_feed_tolerate_missing_and_present_aurral_fields() {
        let old_status: Status = serde_json::from_str(r#"{"version":"0.7.0"}"#).unwrap();
        assert!(old_status.features.is_empty());
        assert!(!old_status.has_feature("smartRepeat"));

        let new_status: Status = serde_json::from_str(r#"{"version":"0.8.0","features":["smartRepeat","songBridge"]}"#).unwrap();
        assert!(new_status.has_feature("smartRepeat"));
        assert!(new_status.has_feature("songBridge"));
        assert!(!new_status.has_feature("unknown"));

        let old_health: Health = serde_json::from_str(r#"{"ok":true,"name":"Tapedeck"}"#).unwrap();
        assert!(!old_health.has_feature("flows"));

        let new_health: Health = serde_json::from_str(r#"{"ok":true,"name":"Tapedeck","features":["flows"]}"#).unwrap();
        assert!(new_health.has_feature("flows"));

        let old_feed: Feed = serde_json::from_str(r#"{"generated":1.0,"shelves":[]}"#).unwrap();
        assert!(old_feed.start_with_song.is_empty());

        let new_feed: Feed = serde_json::from_str(
            r#"{"generated":1.0,"shelves":[],"start_with_song":[{"title":"Midnight City","artists":["M83"],"video_id":"dX3k_QDnzHE"}]}"#,
        )
        .unwrap();
        assert_eq!(new_feed.start_with_song.len(), 1);
        assert_eq!(new_feed.start_with_song[0].title, "Midnight City");
    }

    #[test]
    fn aurral_endpoints_decode_and_handle_older_servers() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..5 {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let (status, body) = if first_line.starts_with("GET /api/taste/exclusions") {
                    ("200 OK", r#"{"exclusions":[{"id":1,"kind":"track","target_id":"abc12345678"}]}"#)
                } else if first_line.starts_with("GET /api/flows") {
                    (
                        "200 OK",
                        r#"{"flows":[{"id":"f1","name":"Night Drive","count":25}],"templates":[{"id":"tpl-focus","name":"Focus","recipe":{"name":"Focus","size":20}}]}"#,
                    )
                } else if first_line.starts_with("POST /api/bridge") {
                    (
                        "200 OK",
                        r#"{"tracks":[{"title":"A","video_id":"aaaaaaaaaaa"},{"title":"B","video_id":"bbbbbbbbbbb"}],"source":"taste"}"#,
                    )
                } else if first_line.starts_with("GET /api/track/missing1234/smart-repeat") {
                    ("404 Not Found", r#"{"error":"not found"}"#)
                } else {
                    (
                        "200 OK",
                        r#"{"available":true,"bpm":120.0,"beats":[0.5,1.0],"last_branch":180.0,"jumps":[{"enter":12.0,"exit":180.0,"distance":0.1}]}"#,
                    )
                };
                write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let c = Client::new(&format!("http://{addr}"), Some("tok".into())).unwrap();

        let ex = rt.block_on(c.taste_exclusions()).unwrap();
        assert_eq!(ex.len(), 1);
        assert_eq!(ex[0].kind, "track");
        assert_eq!(ex[0].target_id, "abc12345678");

        let flows = rt.block_on(c.flows()).unwrap();
        assert_eq!(flows.flows.len(), 1);
        assert_eq!(flows.flows[0].id, "f1");
        assert_eq!(flows.templates.len(), 1);
        assert_eq!(flows.templates[0].id, "tpl-focus");

        let br = rt.block_on(c.bridge("aaaaaaaaaaa", "bbbbbbbbbbb", 10, &[])).unwrap();
        assert_eq!(br.tracks.len(), 2);
        assert_eq!(br.source.as_deref(), Some("taste"));

        let missing = rt.block_on(c.smart_repeat("missing1234")).unwrap();
        assert!(!missing.available);

        let plan = rt.block_on(c.smart_repeat("abc12345678")).unwrap();
        assert!(plan.available);
        assert_eq!(plan.jumps.len(), 1);
        assert_eq!(plan.last_branch, Some(180.0));

        server.join().unwrap();
    }
}
