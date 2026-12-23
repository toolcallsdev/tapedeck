//! Listen anywhere: finds Tailscale on this Mac, gives the server an HTTPS address on the tailnet with
//! `tailscale serve`, and gathers what the guide and the connection check show. Everything here blocks
//! (it runs the Tailscale CLI, `pmset` and `curl`), so the UI calls it off the UI thread.
//!
//! Commands come from Tailscale's docs: https://tailscale.com/kb/1242/tailscale-serve (serve, `--bg`,
//! `--https=<port>`, `off`), https://tailscale.com/kb/1223/funnel (funnel, ports 443/8443/10000, the last
//! command for a port decides private or public), https://tailscale.com/kb/1080/cli (`status --json`, CLI
//! locations, `TAILSCALE_BE_CLI`) and https://tailscale.com/kb/1153/enabling-https (HTTPS certificates).
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// https://tailscale.com/kb/1065/macos-variants (the Standalone variant, which Tailscale recommends).
pub const MAC_DOWNLOAD: &str = "https://pkgs.tailscale.com/stable/Tailscale-latest-macos.pkg";
/// Where HTTPS certificates are turned on, when the CLI didn't print its own link.
pub const ADMIN_DNS: &str = "https://login.tailscale.com/admin/dns";
/// The App Store and Standalone apps carry the CLI inside the app (https://tailscale.com/kb/1080/cli).
pub const APP: &str = "/Applications/Tailscale.app";
const APP_CLI: &str = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";
/// Standalone's "CLI integration" launcher (kb/1080), then Homebrew's prefix for the open-source build.
const KNOWN: [&str; 3] = ["/usr/local/bin/tailscale", "/opt/homebrew/bin/tailscale", APP_CLI];
/// HTTPS ports Tapedeck may take, in order. Funnel allows only these three (kb/1223), so the same port can
/// go public later without moving.
pub const PORTS: [u16; 3] = [443, 8443, 10000];
const CLI_BUDGET: Duration = Duration::from_secs(25);
/// A read-only look (`status`, `serve status`, `pmset`) that takes longer than this counts as no answer.
const LOOK_BUDGET: Duration = Duration::from_secs(8);
pub const PORTS_FULL: &str = "Other apps on this Mac already use all three web addresses Tailscale offers (443, 8443 and 10000). \
Tapedeck won't take one over. Turn one of them off in Tailscale, then try again.";
pub const NO_PORTS: &str = "Tailscale didn't say which addresses are free. Make sure Tailscale is running, then try again.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cli(pub PathBuf);

impl Cli {
    fn cmd(&self) -> Command {
        let mut c = Command::new(&self.0);
        // Makes the app binary act as the CLI when run from a script (kb/1080); the other builds ignore it.
        c.env("TAILSCALE_BE_CLI", "1").stdin(Stdio::null());
        c
    }
}

/// `TAPEDECK_TAILSCALE` (a path, or `none` for "not installed") wins; then `PATH`; then the documented places.
pub fn find_cli(over: Option<&str>, path_var: Option<&str>, exists: impl Fn(&Path) -> bool) -> Option<Cli> {
    if let Some(o) = over.filter(|o| !o.is_empty()) {
        let p = PathBuf::from(o);
        return (o != "none" && exists(&p)).then_some(Cli(p));
    }
    let on_path = path_var.into_iter().flat_map(|v| v.split(':')).filter(|d| !d.is_empty()).map(|d| Path::new(d).join("tailscale"));
    on_path.chain(KNOWN.iter().map(PathBuf::from)).find(|p| exists(p)).map(Cli)
}

pub fn cli() -> Option<Cli> {
    let env = |k: &str| std::env::var(k).ok();
    find_cli(env("TAPEDECK_TAILSCALE").as_deref(), env("PATH").as_deref(), |p| p.is_file())
}

// ---------------------------------------------------------------- tailscale status

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backend {
    Running,
    Stopped,
    NeedsLogin,
    #[default]
    Other,
}

/// What `tailscale status --json` says. Its format "is subject to change" (kb/1080), so anything missing
/// reads as "not ready" rather than an error.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ts {
    pub backend: Backend,
    /// `mac.tailnet.ts.net`, without the trailing dot.
    pub dns: Option<String>,
    /// HTTPS certificates are on for this tailnet (node capability `https`).
    pub https: bool,
    /// The tailnet lets this Mac use Funnel (node capability `funnel`).
    pub funnel_ok: bool,
    /// Phones (iOS or Android) on the tailnet that are online now.
    pub phones: Vec<String>,
}

pub fn parse_status(json: &str) -> Ts {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Ts::default() };
    let backend = match v["BackendState"].as_str() {
        Some("Running") => Backend::Running,
        Some("Stopped") => Backend::Stopped,
        Some("NeedsLogin" | "NoState" | "NeedsMachineAuth") => Backend::NeedsLogin,
        _ => Backend::Other,
    };
    let me = &v["Self"];
    let has = |cap: &str| {
        me["CapMap"].as_object().is_some_and(|m| m.contains_key(cap))
            || me["Capabilities"].as_array().is_some_and(|a| a.iter().any(|c| c.as_str() == Some(cap)))
    };
    let dns = me["DNSName"].as_str().map(|d| d.trim_end_matches('.').to_owned()).filter(|d| !d.is_empty());
    let mut phones: Vec<String> = v["Peer"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|p| matches!(p["OS"].as_str(), Some("iOS" | "android")) && p["Online"].as_bool() == Some(true))
        .filter_map(|p| p["HostName"].as_str().map(str::to_owned))
        .collect();
    phones.sort();
    Ts { backend, dns, https: has("https"), funnel_ok: has("funnel"), phones }
}

// ---------------------------------------------------------------- tailscale serve

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Served {
    pub port: u16,
    /// Public on the internet (Funnel) rather than tailnet-only.
    pub funnel: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// Tapedeck already has an address on this port.
    Already(Served),
    /// Nothing is served on this port yet: Tapedeck may take it.
    Free(u16),
    /// Other services hold 443, 8443 and 10000; Tapedeck never overwrites them.
    Full,
}

/// From `tailscale serve status --json`: `{"TCP":{"443":{"HTTPS":true}},"Web":{"host:443":{"Handlers":
/// {"/":{"Proxy":"http://127.0.0.1:4540"}}}},"AllowFunnel":{"host:443":true}}`.
/// Ports a serve config holds, in its `TCP` and `Web` sections.
fn ports_in(cfg: &serde_json::Value) -> impl Iterator<Item = u16> + '_ {
    let tcp = cfg["TCP"].as_object().into_iter().flat_map(|m| m.keys()).filter_map(|k| k.parse().ok());
    let web = cfg["Web"].as_object().into_iter().flat_map(|m| m.keys()).filter_map(|k| k.rsplit(':').next()?.parse().ok());
    tcp.chain(web)
}

pub fn pick(serve_json: &str, local: u16) -> Pick {
    let v: serde_json::Value = serde_json::from_str(serve_json).unwrap_or_default();
    let ours = [format!("http://127.0.0.1:{local}"), format!("http://localhost:{local}"), format!("127.0.0.1:{local}")];
    let mut used: Vec<u16> = ports_in(&v).collect();
    // Another app's `tailscale serve` running in the foreground holds its port too.
    for session in v["Foreground"].as_object().into_iter().flat_map(|m| m.values()) {
        used.extend(ports_in(session));
    }
    for (hostport, web) in v["Web"].as_object().into_iter().flatten() {
        let Some(port) = hostport.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()) else { continue };
        used.push(port);
        let proxy = web["Handlers"]["/"]["Proxy"].as_str().unwrap_or("").trim_end_matches('/');
        if ours.iter().any(|o| o == proxy) {
            let funnel = v["AllowFunnel"][hostport.as_str()].as_bool() == Some(true);
            return Pick::Already(Served { port, funnel });
        }
    }
    PORTS.iter().copied().find(|p| !used.contains(p)).map_or(Pick::Full, Pick::Free)
}

pub fn address(dns: &str, port: u16) -> String {
    if port == 443 { format!("https://{dns}") } else { format!("https://{dns}:{port}") }
}

/// How a Tailscale command ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The CLI printed a link and is waiting for the person (turn on HTTPS or Funnel, or sign in).
    Link(String),
    Failed(String),
}

/// Only Tailscale's own admin links mean "waiting on you". A successful `serve` also prints a URL
/// ("Available within your tailnet:" + the ts.net address, serve_v2.go), which is not one.
fn link_in(line: &str) -> Option<String> {
    line.split_whitespace()
        .find(|w| w.starts_with("https://login.tailscale.com/"))
        .map(|w| w.trim_end_matches(['.', ',']).to_owned())
}

/// Runs a CLI command. When the feature isn't on yet, `serve`/`funnel` print a link and wait until it is
/// (`enableFeatureInteractive` in the CLI); we stop it there and hand the link to the person instead.
pub fn run(c: &mut Command, budget: Duration) -> Outcome {
    let mut child = match c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(ch) => ch,
        Err(e) => return Outcome::Failed(format!("couldn't run Tailscale: {e}")),
    };
    let (tx, rx) = mpsc::channel::<String>();
    let out = child.stdout.take().map(|s| {
        let tx = tx.clone();
        std::thread::spawn(move || BufReader::new(s).lines().map_while(Result::ok).for_each(|l| drop(tx.send(l))))
    });
    let mut err_text = String::new();
    let mut stderr = child.stderr.take();
    let errs = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    drop(tx);
    let start = Instant::now();
    let mut said = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => {
                if let Some(url) = link_in(&line) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Outcome::Link(url);
                }
                said.push(line);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) if start.elapsed() > budget => {
                let _ = child.kill();
                let _ = child.wait();
                return Outcome::Failed("Tailscale didn't answer in time.".into());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    if let Some(t) = out {
        let _ = t.join();
    }
    err_text.push_str(&errs.join().unwrap_or_default());
    match child.wait() {
        Ok(s) if s.success() => Outcome::Done,
        _ => {
            let msg = if err_text.trim().is_empty() { said.join("\n") } else { err_text };
            Outcome::Failed(msg.trim().to_owned())
        }
    }
}

/// Stdout of a command that succeeded within `budget`; a hung one is killed and counts as no answer.
fn output_within(c: &mut Command, budget: Duration) -> Option<String> {
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    let Ok(text) = rx.recv_timeout(budget) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    child.wait().ok()?.success().then_some(text)
}

fn output(cli: &Cli, args: &[&str]) -> Option<String> {
    output_within(cli.cmd().args(args), LOOK_BUDGET)
}

/// Turns on the secure address (`public`: through Funnel). The port is picked from a fresh `serve status`
/// right before the command, so an app that took a port a moment ago is never overwritten.
pub fn secure(cli: &Cli, local: u16, public: bool) -> Outcome {
    let port = match output(cli, &["serve", "status", "--json"]).map(|j| pick(&j, local)) {
        Some(Pick::Already(s)) => s.port,
        Some(Pick::Free(p)) => p,
        Some(Pick::Full) => return Outcome::Failed(PORTS_FULL.into()),
        None => return Outcome::Failed(NO_PORTS.into()),
    };
    if public { funnel_on(cli, port, local) } else { serve_on(cli, port, local) }
}

/// `tailscale serve --bg --https=<port> http://127.0.0.1:<local>`: tailnet-only. Run on a public port it
/// makes that port private again, since the last command for a port wins (kb/1223).
pub fn serve_on(cli: &Cli, port: u16, local: u16) -> Outcome {
    run(cli.cmd().args(["serve", "--bg", &format!("--https={port}"), &format!("http://127.0.0.1:{local}")]), CLI_BUDGET)
}

/// `tailscale funnel --bg --https=<port> http://127.0.0.1:<local>`: reachable from the internet.
pub fn funnel_on(cli: &Cli, port: u16, local: u16) -> Outcome {
    run(cli.cmd().args(["funnel", "--bg", &format!("--https={port}"), &format!("http://127.0.0.1:{local}")]), CLI_BUDGET)
}

/// `tailscale serve --https=<port> off` (kb/1242: the original flags plus `off`).
pub fn serve_off(cli: &Cli, port: u16) -> Outcome {
    run(cli.cmd().args(["serve", &format!("--https={port}"), "off"]), CLI_BUDGET)
}

/// The address Tapedeck has for its server on `local`, if any. Another app's address never counts.
fn served(cli: &Cli, local: u16) -> Option<Served> {
    match pick(&output(cli, &["serve", "status", "--json"])?, local) {
        Pick::Already(s) => Some(s),
        _ => None,
    }
}

/// The server moved from port `was` to `local`: its address goes along, as private or public as it was. Left behind, it
/// would show whatever program uses `was` next.
pub fn follow(cli: &Cli, was: u16, local: u16) {
    let Some(s) = served(cli, was) else { return };
    let o = if s.funnel { funnel_on(cli, s.port, local) } else { serve_on(cli, s.port, local) };
    if o != Outcome::Done {
        eprintln!("listen anywhere: the address still points at port {was}: {o:?}");
    }
}

/// The server on `local` was removed: its address goes too.
pub fn release(cli: &Cli, local: u16) {
    let Some(s) = served(cli, local) else { return };
    let o = serve_off(cli, s.port);
    if o != Outcome::Done {
        eprintln!("listen anywhere: the address on port {} is still on: {o:?}", s.port);
    }
}

/// A bare `tailscale up` brings a signed-in Tailscale back on without changing its settings
/// (`simpleUp` in the CLI's up.go).
pub fn turn_on(cli: &Cli) -> Outcome {
    run(cli.cmd().arg("up"), CLI_BUDGET)
}

pub fn open(target: &str) {
    let _ = Command::new("/usr/bin/open").arg(target).spawn().map(|mut c| std::thread::spawn(move || c.wait()));
}

/// Opens the Tailscale app (sign-in happens there), or its download when it isn't in Applications.
pub fn open_app() {
    open(if Path::new(APP).exists() { APP } else { MAC_DOWNLOAD });
}

// ---------------------------------------------------------------- sleep

/// From `pmset -g`: minutes until this Mac sleeps on its own, or `None` when it stays awake (`sleep 0`, or
/// caffeinate or this app's "Keep my music on" (`awake.rs`) holds it awake: `sleep 10 (sleep prevented by caffeinate, …)`).
/// Other holders, like music playing (`coreaudiod`), let go on their own, so they don't count.
pub fn sleeps_after(pmset: &str) -> Option<u32> {
    let line = pmset.lines().map(str::trim).find(|l| l.split_whitespace().next() == Some("sleep"))?;
    if line.split_once("prevented by").is_some_and(|(_, who)| who.contains("caffeinate") || who.contains("tapedeck-player")) {
        return None;
    }
    line.split_whitespace().nth(1)?.parse().ok().filter(|&m| m > 0)
}

/// The one `caffeinate` this app started, so repeated clicks never start a second.
static AWAKE: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);

/// `caffeinate -s -w <pid>`: no system sleep while plugged in, for as long as the server runs (`man caffeinate`).
pub fn keep_awake(pid: i32) -> bool {
    let Ok(mut held) = AWAKE.lock() else { return false };
    if let Some(c) = held.as_mut()
        && matches!(c.try_wait(), Ok(None))
    {
        return true; // still holding
    }
    match Command::new("/usr/bin/caffeinate").args(["-s", "-w", &pid.to_string()]).stdin(Stdio::null()).spawn() {
        Ok(c) => {
            *held = Some(c); // replacing a finished one reaps it
            true
        }
        Err(_) => false,
    }
}

// ---------------------------------------------------------------- the whole picture

/// The server's last visit through Tailscale (`GET /api/remote`).
#[derive(Debug, Clone, PartialEq)]
pub struct Visit {
    pub via: String,
    pub device: String,
    /// Unix seconds.
    pub at: f64,
}

pub fn parse_visit(body: &str) -> Option<Visit> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let last = &v["last"];
    Some(Visit {
        via: last["via"].as_str()?.to_owned(),
        device: last["device"].as_str().unwrap_or("phone").to_owned(),
        at: last["at"].as_f64().unwrap_or(0.0),
    })
}

/// "just now", "5 min ago", "3 hours ago", "2 days ago".
pub fn ago(now: f64, at: f64) -> String {
    let m = ((now - at).max(0.0) / 60.0) as u64;
    match m {
        0..=1 => "just now".into(),
        2..=59 => format!("{m} min ago"),
        60..=2879 => format!("{} hours ago", m / 60),
        _ => format!("{} days ago", m / 1440),
    }
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub installed: bool,
    pub ts: Ts,
    pub pick: Option<Pick>,
    /// Tapedeck's HTTPS address, once it is served.
    pub url: Option<String>,
    /// That address answered this Mac's own `curl` with Tapedeck's health check.
    pub reachable: bool,
    pub sleeps_after: Option<u32>,
    pub visit: Option<Visit>,
    /// `/api/remote` answered with this error status (an older server, or a token it no longer takes).
    pub visit_error: Option<u16>,
}

impl Snapshot {
    pub fn served(&self) -> Option<Served> {
        match self.pick {
            Some(Pick::Already(s)) => Some(s),
            _ => None,
        }
    }
}

/// Where the guide is. Each step is what the person does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Install,
    SignIn,
    TurnOn,
    Secure,
    Phone,
    Connected,
}

pub fn step(s: &Snapshot) -> Step {
    if !s.installed {
        return Step::Install;
    }
    match s.ts.backend {
        Backend::Running => {}
        Backend::Stopped => return Step::TurnOn,
        Backend::NeedsLogin | Backend::Other => return Step::SignIn,
    }
    if s.served().is_none() {
        return Step::Secure;
    }
    if s.visit.is_some() { Step::Connected } else { Step::Phone }
}

/// One fix button on the connection check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    Download,
    OpenApp,
    TurnOn,
    Serve,
    KeepAwake,
    ShowCode,
}

/// A connection-check line: what's fine, or what's wrong and the one button that fixes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Good(String),
    Bad(String, Fix),
}

pub fn check(s: &Snapshot) -> Vec<Line> {
    use Line::{Bad, Good};
    let tailscale = match (s.installed, s.ts.backend) {
        (false, _) => Bad("Tailscale isn't on this Mac yet.".into(), Fix::Download),
        (true, Backend::Running) => Good("Tailscale is on.".into()),
        (true, Backend::Stopped) => Bad("Tailscale is off.".into(), Fix::TurnOn),
        (true, _) => Bad("Tailscale is signed out.".into(), Fix::OpenApp),
    };
    let ready = s.installed && s.ts.backend == Backend::Running;
    let address = match (&s.url, s.reachable) {
        (Some(u), true) => Good(format!("Your secure address works: {u}")),
        (Some(_), false) => Bad("Your secure address isn't answering.".into(), Fix::Serve),
        (None, _) if ready && s.pick == Some(Pick::Full) => {
            Bad("Other apps use every address Tapedeck could take (443, 8443, 10000).".into(), Fix::Serve)
        }
        (None, _) => Bad("Your secure address is off.".into(), Fix::Serve),
    };
    let awake = match s.sleeps_after {
        None => Good("Your Mac stays awake, so your music is always there.".into()),
        Some(m) => Bad(
            format!("Your Mac goes to sleep after {m} min, and your phone can't reach it then. Keep Awake works while it's plugged in."),
            Fix::KeepAwake,
        ),
    };
    let phone = match (&s.visit, s.visit_error) {
        (_, Some(code)) => Bad(
            format!("Tapedeck couldn't check for your phone (its server answered {code}). Restart the server from the Tapedeck menu."),
            Fix::ShowCode,
        ),
        (Some(v), None) => {
            let how = if v.via == "internet" { "over the internet" } else { "through Tailscale" };
            Good(format!("Your phone can reach Tapedeck. Last visit: your {}, {how}, {}.", v.device, ago(now(), v.at)))
        }
        (None, None) => Bad("No phone has opened Tapedeck through Tailscale yet.".into(), Fix::ShowCode),
    };
    vec![tailscale, address, awake, phone]
}

/// Everything the guide and check show. `token` goes to the local server only (see `local::owner_get`).
pub fn gather(cli: Option<&Cli>, local: u16, token: Option<&str>, trusted: bool) -> Snapshot {
    let mut s = Snapshot { installed: cli.is_some(), ..Default::default() };
    s.sleeps_after = output_within(Command::new("/usr/bin/pmset").arg("-g"), LOOK_BUDGET).and_then(|o| sleeps_after(&o));
    match token.and_then(|t| crate::local::owner_get(local, "/api/remote", t, trusted)) {
        Some((200, body)) => s.visit = parse_visit(&body),
        Some((code, _)) => s.visit_error = Some(code),
        None => {} // the server is down: the main window already says so
    }
    let Some(cli) = cli else { return s };
    s.ts = output(cli, &["status", "--json"]).map(|j| parse_status(&j)).unwrap_or_default();
    if s.ts.backend != Backend::Running {
        return s;
    }
    s.pick = output(cli, &["serve", "status", "--json"]).map(|j| pick(&j, local));
    if let (Some(served), Some(dns)) = (s.served(), s.ts.dns.as_deref()) {
        let url = address(dns, served.port);
        // Harness only: a stand-in CLI's address can't answer, so captures of the all-good state say so here.
        s.reachable = std::env::var_os("TAPEDECK_ANYWHERE_REACHABLE").is_some() || reachable(&url);
        s.url = Some(url);
    }
    s
}

/// This Mac fetches its own address the way a phone would: over the tailnet, with Tailscale's certificate.
fn reachable(url: &str) -> bool {
    Command::new("/usr/bin/curl")
        .args(["-s", "-m", "6", "-o", "/dev/null", "-w", "%{http_code}", &format!("{url}/api/health")])
        .output()
        .is_ok_and(|o| o.stdout == b"200")
}

// ---------------------------------------------------------------- QR code

/// The QR code for `text` as RGBA pixels: `scale` px per module and the standard 4-module white border.
pub fn qr_rgba(text: &str, scale: u32) -> Option<(u32, Vec<u8>)> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let w = code.width() as u32;
    let colors = code.to_colors();
    let side = (w + 8) * scale;
    let mut px = vec![255u8; (side * side * 4) as usize];
    for (i, c) in colors.iter().enumerate() {
        if *c != qrcode::Color::Dark {
            continue;
        }
        let (mx, my) = (i as u32 % w + 4, i as u32 / w + 4);
        for y in my * scale..(my + 1) * scale {
            for x in mx * scale..(mx + 1) * scale {
                let o = ((y * side + x) * 4) as usize;
                px[o..o + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
    }
    Some((side, px))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = r#"{"BackendState":"Running","Self":{"DNSName":"mac.tail1.ts.net.","CapMap":{"https":null},
        "Capabilities":["funnel"]},"Peer":{"a":{"HostName":"janes-iphone","OS":"iOS","Online":true},
        "b":{"HostName":"pixel","OS":"android","Online":false},"c":{"HostName":"nas","OS":"linux","Online":true}}}"#;

    #[test]
    fn status_reads_state_address_features_and_phones() {
        let ts = parse_status(STATUS);
        assert_eq!(ts.backend, Backend::Running);
        assert_eq!(ts.dns.as_deref(), Some("mac.tail1.ts.net"));
        assert!(ts.https && ts.funnel_ok);
        assert_eq!(ts.phones, vec!["janes-iphone".to_owned()]);
        assert_eq!(parse_status(r#"{"BackendState":"NeedsLogin"}"#).backend, Backend::NeedsLogin);
        assert_eq!(parse_status(r#"{"BackendState":"Stopped","Self":{}}"#).backend, Backend::Stopped);
        assert_eq!(parse_status("not json"), Ts::default());
        assert!(!parse_status(r#"{"BackendState":"Running","Self":{"CapMap":{}}}"#).https);
    }

    #[test]
    fn pick_never_takes_a_port_another_app_serves() {
        // This Mac's real shape: other apps on 443 and 8443.
        let busy = r#"{"TCP":{"443":{"HTTPS":true},"8443":{"HTTPS":true}},"Web":{"m.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:3773"}}},
            "m.ts.net:8443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:8090"}}}}}"#;
        assert_eq!(pick(busy, 4540), Pick::Free(10000));
        assert_eq!(pick("{}", 4540), Pick::Free(443));
        assert_eq!(pick("", 4540), Pick::Free(443));
        let ours = r#"{"TCP":{"8443":{"HTTPS":true}},"Web":{"m.ts.net:8443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:4540"}}}},"AllowFunnel":{"m.ts.net:8443":true}}"#;
        assert_eq!(pick(ours, 4540), Pick::Already(Served { port: 8443, funnel: true }));
        assert_eq!(pick(ours, 4541), Pick::Free(443), "another port's server isn't ours");
        let full = r#"{"TCP":{"443":{},"8443":{},"10000":{}}}"#;
        assert_eq!(pick(full, 4540), Pick::Full);
        let fg = r#"{"Foreground":{"sess1":{"TCP":{"443":{"HTTPS":true}},"Web":{"m.ts.net:443":{}}}}}"#;
        assert_eq!(pick(fg, 4540), Pick::Free(8443), "a foreground serve holds its port too");
    }

    #[test]
    fn addresses_leave_out_the_default_port() {
        assert_eq!(address("m.ts.net", 443), "https://m.ts.net");
        assert_eq!(address("m.ts.net", 10000), "https://m.ts.net:10000");
    }

    #[test]
    fn cli_is_found_by_override_then_path_then_known_places() {
        let only = |hit: &'static str| move |p: &Path| p == Path::new(hit);
        assert_eq!(find_cli(Some("none"), Some("/x"), |_| true), None);
        assert_eq!(find_cli(Some("/t/fake"), None, only("/t/fake")), Some(Cli("/t/fake".into())));
        assert_eq!(find_cli(None, Some("/a:/b"), only("/b/tailscale")), Some(Cli("/b/tailscale".into())));
        assert_eq!(find_cli(None, Some("/usr/bin"), only(APP_CLI)), Some(Cli(APP_CLI.into())));
        assert_eq!(find_cli(None, None, |_| false), None);
    }

    #[test]
    fn sleep_setting_is_read_from_pmset() {
        assert_eq!(sleeps_after(" displaysleep 10\n sleep                1\n"), Some(1));
        assert_eq!(sleeps_after(" sleep                0\n"), None);
        assert_eq!(sleeps_after(" sleep 10 (sleep prevented by caffeinate, xcodebuild)\n"), None);
        assert_eq!(sleeps_after(" sleep 10 (sleep prevented by coreaudiod)\n"), Some(10), "music playing lets go by itself");
        assert_eq!(sleeps_after(" sleep 1 (sleep prevented by tapedeck-player, coreaudiod)\n"), None, "\"Keep my music on\" holds it awake");
        assert_eq!(sleeps_after(" disksleep 10\n"), None);
    }

    fn snap(installed: bool, backend: Backend, pick: Option<Pick>, visit: bool) -> Snapshot {
        Snapshot {
            installed,
            ts: Ts { backend, dns: Some("m.ts.net".into()), ..Default::default() },
            pick,
            visit: visit.then(|| Visit { via: "tailnet".into(), device: "iPhone".into(), at: 0.0 }),
            ..Default::default()
        }
    }

    #[test]
    fn the_guide_walks_install_sign_in_secure_phone() {
        let on = Some(Pick::Already(Served { port: 443, funnel: false }));
        assert_eq!(step(&snap(false, Backend::Other, None, false)), Step::Install);
        assert_eq!(step(&snap(true, Backend::NeedsLogin, None, false)), Step::SignIn);
        assert_eq!(step(&snap(true, Backend::Stopped, None, false)), Step::TurnOn);
        assert_eq!(step(&snap(true, Backend::Running, Some(Pick::Free(443)), false)), Step::Secure);
        assert_eq!(step(&snap(true, Backend::Running, on, false)), Step::Phone);
        assert_eq!(step(&snap(true, Backend::Running, on, true)), Step::Connected);
    }

    #[test]
    fn every_problem_gets_one_fix() {
        let mut s = snap(true, Backend::Stopped, None, false);
        s.sleeps_after = Some(10);
        let lines = check(&s);
        assert_eq!(lines[0], Line::Bad("Tailscale is off.".into(), Fix::TurnOn));
        assert!(matches!(lines[1], Line::Bad(_, Fix::Serve)));
        assert!(matches!(lines[2], Line::Bad(_, Fix::KeepAwake)));
        assert!(matches!(lines[3], Line::Bad(_, Fix::ShowCode)));
        let mut good = snap(true, Backend::Running, Some(Pick::Already(Served { port: 443, funnel: false })), true);
        good.url = Some("https://m.ts.net".into());
        good.reachable = true;
        assert!(check(&good).iter().all(|l| matches!(l, Line::Good(_))), "{:?}", check(&good));
        assert!(matches!(check(&snap(false, Backend::Other, None, false))[0], Line::Bad(_, Fix::Download)));
        good.visit_error = Some(404);
        assert!(matches!(&check(&good)[3], Line::Bad(m, Fix::ShowCode) if m.contains("404")), "an old server is named, not hidden");
    }

    #[test]
    fn visits_come_from_the_server() {
        assert_eq!(parse_visit(r#"{"last":null}"#), None);
        assert_eq!(
            parse_visit(r#"{"last":{"at":1,"via":"tailnet","device":"iPhone"}}"#),
            Some(Visit { via: "tailnet".into(), device: "iPhone".into(), at: 1.0 })
        );
        assert_eq!(ago(1000.0, 990.0), "just now");
        assert_eq!(ago(10_000.0, 10_000.0 - 600.0), "10 min ago");
        assert_eq!(ago(100_000.0, 100_000.0 - 7200.0), "2 hours ago");
        assert_eq!(ago(1e6, 1e6 - 3.0 * 86400.0), "3 days ago");
    }

    #[test]
    fn qr_code_has_a_white_border_and_dark_finder_corners() {
        let (side, px) = qr_rgba("https://m.ts.net:10000", 4).expect("encodes");
        assert_eq!(px.len(), (side * side * 4) as usize);
        let at = |x: u32, y: u32| px[((y * side + x) * 4) as usize];
        assert_eq!(at(0, 0), 255, "quiet zone");
        assert_eq!(at(4 * 4, 4 * 4), 0, "top-left finder pattern");
        assert_eq!(at(side - 1 - 4 * 4, 4 * 4), 0, "top-right finder pattern");
    }

    /// The commands against a stand-in `tailscale` script: what it was asked, and how links and errors come back.
    #[cfg(unix)]
    #[test]
    fn commands_run_against_a_fake_tailscale() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("tapedeck-fake-ts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("tailscale");
        let log = dir.join("calls");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"$TAILSCALE_BE_CLI $*\" >> '{}'\ncase \"$1 $FAKE\" in\n\
                 'serve nohttps') echo 'Serve is not enabled on your tailnet.'; echo; echo '   https://login.tailscale.com/f/serve?node=abc'; sleep 30;;\n\
                 'funnel broken') echo 'error: funnel not available' >&2; exit 1;;\n\
                 *) printf 'Available within your tailnet:\\n\\nhttps://m.ts.net:10000/\\n|-- proxy http://127.0.0.1:4540\\n'; exit 0;;\nesac\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cli = Cli(script.clone());
        assert_eq!(serve_on(&cli, 10000, 4540), Outcome::Done);
        let mut c = cli.cmd();
        c.env("FAKE", "nohttps").args(["serve", "--bg", "--https=443", "http://127.0.0.1:4540"]);
        let t0 = Instant::now();
        assert_eq!(run(&mut c, CLI_BUDGET), Outcome::Link("https://login.tailscale.com/f/serve?node=abc".into()));
        assert!(t0.elapsed() < Duration::from_secs(10), "stops waiting once the link shows");
        let mut c = cli.cmd();
        c.env("FAKE", "broken").args(["funnel", "--bg", "--https=443", "4540"]);
        assert_eq!(run(&mut c, CLI_BUDGET), Outcome::Failed("error: funnel not available".into()));
        assert_eq!(serve_off(&cli, 10000), Outcome::Done);
        // A look that hangs is cut off instead of freezing the screen.
        let t0 = Instant::now();
        assert_eq!(output_within(Command::new("/bin/sleep").arg("30"), Duration::from_millis(300)), None);
        assert!(t0.elapsed() < Duration::from_secs(5));
        assert_eq!(turn_on(&cli), Outcome::Done);
        let calls = std::fs::read_to_string(&log).unwrap();
        let calls: Vec<&str> = calls.lines().collect();
        assert_eq!(calls[0], "1 serve --bg --https=10000 http://127.0.0.1:4540");
        assert_eq!(calls[3], "1 serve --https=10000 off");
        assert_eq!(calls[4], "1 up");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
