//! Self-hosted KakaoTalk web gateway for a small group of friends.
//!
//! - Access: the owner sets `KAKAOTALK_WEB_ACCESS_KEY` and shares `https://host/?key=<key>`. That sets a
//!   signed cookie carrying a random browser id (see `auth.rs`). No site accounts.
//! - Each browser id owns its own Kakao sessions ("slots", `?slot=name` per tab), so friends
//!   never see each other's chats and one person can run several accounts at once.
//! - Kakao passwords/tokens are never written to disk; sessions live in memory and are lost on
//!   restart. Serve it over HTTPS (reverse proxy) — never plain HTTP on the internet.

mod api;
mod auth;
mod channel;
mod channel_list;
mod client;
mod conn;
mod constants;
mod event;
mod global;
mod locale;
mod normal;
mod upload;

use std::sync::atomic::Ordering;
use std::{
    collections::HashMap,
    path::{Path as FsPath, PathBuf},
    sync::atomic::AtomicU32,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{anyhow, Context};
use axum::{
    extract::{
        ws::{Message, WebSocketUpgrade},
        Extension, Path, Query, Request, State,
    },
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use headless_talk::HeadlessTalk;
use parking_lot::RwLock;
use rand::Rng;
use serde::de::DeserializeOwned;
use serde_json::{json, to_value as j, Value};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;
use tower_http::services::{ServeDir, ServeFile};

// ---------------------------------------------------------------- system info

pub struct Sys {
    pub data_dir: PathBuf,
    pub device_name: String,
    pub locale: String,
}

impl Sys {
    pub fn language(&self) -> &str {
        &self.locale[..2]
    }
}

static SYS: OnceLock<Sys> = OnceLock::new();

pub fn sys() -> &'static Sys {
    SYS.get().expect("system info is initialised in main")
}

/// Writes a file readable only by the current user.
pub async fn write_private(path: &FsPath, bytes: &[u8]) -> anyhow::Result<()> {
    tokio::fs::write(path, bytes).await?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).await?;
    }

    Ok(())
}

async fn init_sys() -> anyhow::Result<Sys> {
    let data_dir =
        PathBuf::from(std::env::var("KAKAOTALK_WEB_DATA_DIR").unwrap_or_else(|_| "data".into()));
    tokio::fs::create_dir_all(&data_dir)
        .await
        .context("cannot create data dir")?;

    let locale = std::env::var("KAKAOTALK_WEB_LOCALE")
        .ok()
        .or_else(sys_locale::get_locale)
        .filter(|locale| locale.is_char_boundary(2) && locale.len() >= 2)
        .unwrap_or_else(|| "ko-KR".into());

    Ok(Sys {
        data_dir,
        device_name: std::env::var("KAKAOTALK_WEB_DEVICE_NAME").unwrap_or_else(|_| {
            hostname::get()
                .ok()
                .and_then(|name| name.into_string().ok())
                .unwrap_or_else(|| "Unknown".into())
        }),
        locale,
    })
}

/// Random bytes that persist across restarts (cookie signing secret, device ids).
async fn persistent_random<const N: usize>(path: &FsPath) -> anyhow::Result<[u8; N]> {
    if let Ok(bytes) = tokio::fs::read(path).await {
        if let Ok(array) = <[u8; N]>::try_from(bytes) {
            return Ok(array);
        }
    }

    let mut bytes = [0_u8; N];
    rand::thread_rng().fill(&mut bytes[..]);
    write_private(path, &bytes).await?;

    Ok(bytes)
}

// ---------------------------------------------------------------- app state

pub struct Cred {
    pub user_id: u64,
    pub access_token: String,
}

/// One Kakao login for one browser id + slot.
pub struct Session {
    pub http: reqwest::Client,
    /// Private directory for this session (device id, chat cache).
    pub dir: PathBuf,
    /// Identifies this session to Kakao as a device. Stable so device registration survives restarts.
    pub device_uuid: String,
    /// Remaining `register_device` polls for the current passcode (see `api.rs`).
    pub register_polls: AtomicU32,
    pub cred: RwLock<Option<Cred>>,
    pub talk: RwLock<Option<Arc<HeadlessTalk>>>,
    /// JSON-serialised `ClientEvent`s, broadcast to every tab attached to this session.
    pub events: broadcast::Sender<String>,
    /// Unix seconds of the last request; idle sessions are dropped by the watchdog.
    pub last_used: std::sync::atomic::AtomicU64,
    /// Recent login / passcode attempts. Every attempt reaches Kakao, and repeated ones can get the
    /// device or account blocked, so they are capped.
    pub login_attempts: parking_lot::Mutex<Vec<std::time::Instant>>,
    /// Serialises `client::create` so a restore and a browser request cannot both connect.
    pub create_lock: tokio::sync::Mutex<()>,
    /// Recent agent sends, for rate limiting.
    pub agent_sends: parking_lot::Mutex<Vec<std::time::Instant>>,
}

/// Resumes a saved login (see `save_cred`). A rejected token is deleted instead of retried.
async fn restore(session: Arc<Session>) {
    let Ok(text) = tokio::fs::read_to_string(session.dir.join("cred.json")).await else {
        return;
    };
    let Ok(saved) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    let (Some(user_id), Some(token)) = (saved["userId"].as_u64(), saved["accessToken"].as_str())
    else {
        return;
    };

    *session.cred.write() = Some(Cred {
        user_id,
        access_token: token.to_owned(),
    });

    if let Err(err) = client::create(&session, client::Status::Unlocked).await {
        eprintln!("restore: saved login no longer works ({err:#}); deleting it");
        *session.cred.write() = None;
        session.forget_cred().await;
    } else {
        eprintln!("restore: session resumed");
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

const LOGIN_ATTEMPTS_MAX: usize = 6;
const LOGIN_ATTEMPTS_WINDOW: Duration = Duration::from_secs(10 * 60);

impl Session {
    /// Persists the Kakao login token so the session (and agents using it) survives a restart.
    /// The file is private to the server user (0600); `logout` deletes it.
    pub async fn save_cred(&self) -> anyhow::Result<()> {
        let body = self.cred.read().as_ref().map(|cred| {
            json!({ "userId": cred.user_id, "accessToken": cred.access_token }).to_string()
        });

        if let Some(body) = body {
            write_private(&self.dir.join("cred.json"), body.as_bytes()).await?;
        }
        Ok(())
    }

    async fn forget_cred(&self) {
        let _ = tokio::fs::remove_file(self.dir.join("cred.json")).await;
    }

    fn check_login_budget(&self) -> anyhow::Result<()> {
        let mut attempts = self.login_attempts.lock();
        attempts.retain(|at| at.elapsed() < LOGIN_ATTEMPTS_WINDOW);

        if attempts.len() >= LOGIN_ATTEMPTS_MAX {
            let wait = LOGIN_ATTEMPTS_WINDOW
                .saturating_sub(attempts[0].elapsed())
                .as_secs()
                / 60
                + 1;
            return Err(anyhow!(
                "too many login attempts; wait about {wait} minute(s) before trying again"
            ));
        }

        attempts.push(std::time::Instant::now());
        Ok(())
    }
}

const MAX_SLOTS_PER_BROWSER: usize = 4;
const MAX_SESSIONS: usize = 30;

pub struct App {
    http: reqwest::Client,
    sessions: RwLock<HashMap<String, Arc<Session>>>,
    media_http: reqwest::Client,
    gate: auth::Gate,
    /// Bearer token for `/agent/v1/*` and for creating `agent-*` slots; None disables both.
    agent_token: Option<String>,
}

impl App {
    /// Slot names become directory names, so they are restricted to `[A-Za-z0-9_-]{1,32}`.
    fn agent_ok(&self, token: &str) -> bool {
        self.agent_token
            .as_ref()
            .is_some_and(|expected| Sha256::digest(expected) == Sha256::digest(token))
    }

    /// `agent-*` slots belong to the owner's agent: they can only be opened with the agent token.
    async fn session(
        &self,
        browser: &str,
        slot: &str,
        agent: Option<&str>,
    ) -> anyhow::Result<Arc<Session>> {
        if slot.starts_with("agent-") && !agent.is_some_and(|token| self.agent_ok(token)) {
            return Err(anyhow!("agent slots need the agent token"));
        }
        self.open_session(browser, slot).await
    }

    async fn open_session(&self, browser: &str, slot: &str) -> anyhow::Result<Arc<Session>> {
        if slot.is_empty()
            || slot.len() > 32
            || !slot
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(anyhow!("invalid slot name"));
        }

        let key = format!("{browser}/{slot}");

        {
            let sessions = self.sessions.read();

            if let Some(session) = sessions.get(&key) {
                session.last_used.store(now_secs(), Ordering::Relaxed);
                return Ok(session.clone());
            }

            let prefix = format!("{browser}/");
            if sessions.len() >= MAX_SESSIONS {
                return Err(anyhow!("server is full"));
            }
            if sessions.keys().filter(|k| k.starts_with(&prefix)).count() >= MAX_SLOTS_PER_BROWSER {
                return Err(anyhow!("too many accounts open in this browser"));
            }
        }

        let dir = sys().data_dir.join("sessions").join(browser).join(slot);
        tokio::fs::create_dir_all(&dir).await?;

        // 64 lowercase hex chars (32 random bytes): the format device registration is known to accept.
        let device_uuid = hex::encode(persistent_random::<32>(&dir.join("device_uuid_v2")).await?);

        let session = Arc::new(Session {
            http: self.http.clone(),
            dir,
            device_uuid,
            register_polls: AtomicU32::new(0),
            cred: RwLock::new(None),
            talk: RwLock::new(None),
            events: broadcast::channel(256).0,
            last_used: std::sync::atomic::AtomicU64::new(now_secs()),
            login_attempts: parking_lot::Mutex::new(Vec::new()),
            create_lock: tokio::sync::Mutex::new(()),
            agent_sends: parking_lot::Mutex::new(Vec::new()),
        });

        let (session, fresh) = match self.sessions.write().entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => (e.get().clone(), false),
            std::collections::hash_map::Entry::Vacant(e) => (e.insert(session).clone(), true),
        };
        if fresh {
            tokio::spawn(restore(session.clone()));
        }

        Ok(session)
    }
}

// ---------------------------------------------------------------- access gate

#[derive(Clone)]
pub struct BrowserId(pub String);

/// Same-origin check, then the browser cookie, then the one-time `?key=` entry link.
/// The Origin check matters: cookies are SameSite=Strict, but this also stops other sites from
/// opening WebSockets or POSTing to the API from a visitor's browser.
async fn gate(State(app): State<Arc<App>>, mut req: Request, next: Next) -> Response {
    let headers = req.headers();

    let same_origin = match headers.get(header::ORIGIN) {
        None => true,
        Some(origin) => {
            let origin = origin.to_str().unwrap_or_default();
            let host = headers
                .get(header::HOST)
                .and_then(|host| host.to_str().ok())
                .unwrap_or_default();

            origin.split_once("://").map(|(_, authority)| authority) == Some(host)
        }
    };
    if !same_origin {
        return StatusCode::FORBIDDEN.into_response();
    }

    // The agent API authenticates with its own bearer token, not the browser cookie.
    if req.uri().path().starts_with("/agent/") {
        return next.run(req).await;
    }

    if let Some(id) = auth::cookie_value(headers).and_then(|cookie| app.gate.verify(&cookie)) {
        req.extensions_mut().insert(BrowserId(id));
        return next.run(req).await;
    }

    let wants_html = headers
        .get(header::ACCEPT)
        .and_then(|accept| accept.to_str().ok())
        .is_some_and(|accept| accept.contains("text/html"));

    // Entry link: only on plain page loads, so a key never travels in XHR/WebSocket URLs.
    let mut attempted = false;
    if req.method() == Method::GET && wants_html {
        if let Ok(url) = reqwest::Url::parse(&format!("http://host{}", req.uri())) {
            let (keys, rest): (Vec<_>, Vec<_>) =
                url.query_pairs().partition(|(name, _)| name == "key");

            if let Some((_, key)) = keys.first() {
                attempted = true;

                if app.gate.key_ok(key) {
                    let mut location = url.path().to_owned();
                    if !rest.is_empty() {
                        let mut clean = url.clone();
                        clean.set_query(None);
                        clean.query_pairs_mut().extend_pairs(rest.iter());
                        location =
                            format!("{}?{}", clean.path(), clean.query().unwrap_or_default());
                    }

                    return (
                        StatusCode::SEE_OTHER,
                        [
                            (header::LOCATION, location),
                            (header::SET_COOKIE, auth::set_cookie(&app.gate.issue())),
                            (header::REFERRER_POLICY, "no-referrer".to_owned()),
                        ],
                    )
                        .into_response();
                }
            }
        }
    }

    // Slow down key guessing.
    if attempted {
        tokio::time::sleep(Duration::from_millis(750)).await;
    }

    if wants_html {
        (
            StatusCode::UNAUTHORIZED,
            [(header::REFERRER_POLICY, "no-referrer")],
            Html(auth::ENTER_PAGE),
        )
            .into_response()
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

// ---------------------------------------------------------------- rpc

fn field<T: DeserializeOwned>(args: &Value, key: &str) -> anyhow::Result<T> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null))
        .with_context(|| format!("bad argument `{key}`"))
}

async fn dispatch(app: &Session, plugin: &str, cmd: &str, a: Value) -> anyhow::Result<Value> {
    let config_path = app.dir.join("configuration.json");

    Ok(match (plugin, cmd) {
        ("system", "get_device_locale") => j(&sys().locale)?,
        ("system", "get_device_name") => j(&sys().device_name)?,

        ("configuration", "load") => j(tokio::fs::read(&config_path)
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice::<global::GlobalConfiguration>(&bytes).ok())
            .unwrap_or_default())?,
        ("configuration", "save") => {
            let config: global::GlobalConfiguration = field(&a, "configuration")?;
            write_private(&config_path, &serde_json::to_vec(&config)?).await?;
            Value::Null
        }

        ("api", "logon") => j(app.cred.read().is_some())?,
        ("api", "default_login_form") => j(api::default_login_form())?,
        ("api", "login") => {
            app.check_login_budget()?;
            j(api::login(app, field(&a, "form")?, field(&a, "forced")?).await?)?
        }
        ("api", "auto_login") => j(api::auto_login())?,
        ("api", "logout") => {
            let was_logged_in = app.cred.write().take().is_some();
            app.talk.write().take();
            app.forget_cred().await;
            // Chat cache is plaintext on disk; remove it when the user logs out.
            let _ = tokio::fs::remove_dir_all(app.dir.join("userdata")).await;
            j(was_logged_in)?
        }
        ("api", "request_passcode") => {
            app.check_login_budget()?;
            j(api::request_passcode(
                app,
                field(&a, "email")?,
                field(&a, "password")?,
                field(&a, "permanent")?,
            )
            .await?)?
        }
        ("api", "register_device") => {
            j(api::register_device(app, field(&a, "email")?, field(&a, "password")?).await?)?
        }
        ("api", "me_profile") => j(api::me_profile(app).await?)?,
        ("api", "friend_profile") => j(api::friend_profile(app, field(&a, "id")?).await?)?,
        ("api", "update_friends") => j(api::update_friends(app, field(&a, "friendIds")?).await?)?,

        ("client", "created") => j(app.talk.read().is_some())?,
        ("client", "create") => {
            client::create(app, field(&a, "status")?).await?;
            j(0)?
        }
        ("client", "destroy") => {
            app.talk
                .write()
                .take()
                .ok_or_else(|| anyhow!("client is not created"))?;
            Value::Null
        }
        ("client", "channel_list") => j(channel_list::channel_list(&*client::talk(app)?).await?)?,
        ("client", "load_channel") => {
            j(channel::load_channel(&*client::talk(app)?, field(&a, "id")?).await?)?
        }
        ("client", "channel_send_text") => {
            j(
                channel::send_text(&*client::talk(app)?, field(&a, "id")?, field(&a, "text")?)
                    .await?,
            )?
        }
        ("client", "channel_load_chat") => j(channel::load_chat(
            &*client::talk(app)?,
            field(&a, "id")?,
            field(&a, "fromLogId")?,
            field(&a, "count")?,
            field(&a, "exclusive")?,
        )
        .await?)?,
        ("client", "normal_channel_read_chat") => {
            normal::read_chat(&*client::talk(app)?, field(&a, "id")?, field(&a, "logId")?).await?;
            Value::Null
        }

        _ => return Err(anyhow!("unknown command {plugin}|{cmd}")),
    })
}

async fn rpc(
    State(app): State<Arc<App>>,
    Extension(BrowserId(browser)): Extension<BrowserId>,
    Path((plugin, cmd)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
    Json(args): Json<Value>,
) -> Response {
    let slot = headers
        .get("x-kakaotalk-web-slot")
        .and_then(|slot| slot.to_str().ok())
        .unwrap_or("default");

    let agent = headers
        .get("x-kakaotalk-web-agent")
        .and_then(|v| v.to_str().ok());
    let result = match app.session(&browser, slot, agent).await {
        Ok(session) => dispatch(&session, &plugin, &cmd, args).await,
        Err(err) => Err(err),
    };

    // Log the command and its outcome only (never the arguments: they hold Kakao credentials).
    let outcome = match &result {
        Ok(value) if value["type"] == "Failure" => format!("kakao status {}", value["content"]),
        Ok(_) => "ok".to_owned(),
        Err(err) => format!("error: {err:#}"),
    };
    eprintln!("rpc {plugin}|{cmd} -> {outcome}");

    match result {
        Ok(value) => Json(value).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!(format!("{err:?}"))),
        )
            .into_response(),
    }
}

async fn events(
    State(app): State<Arc<App>>,
    Extension(BrowserId(browser)): Extension<BrowserId>,
    Query(query): Query<HashMap<String, String>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let slot = query.get("slot").map(String::as_str).unwrap_or("default");
    let session = match app
        .session(&browser, slot, query.get("agent").map(String::as_str))
        .await
    {
        Ok(session) => session,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };

    upgrade.on_upgrade(move |mut socket| async move {
        let mut rx = session.events.subscribe();

        loop {
            tokio::select! {
                event = rx.recv() => match event {
                    Ok(text) => if socket.send(Message::Text(text)).await.is_err() { break },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
                msg = socket.recv() => match msg {
                    None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                    _ => {}
                },
            }
        }
    })
}

// ---------------------------------------------------------------- media proxy

const MEDIA_HOST_SUFFIXES: [&str; 3] = [".kakao.com", ".kakao.co.kr", ".kakaocdn.net"];
const MEDIA_MAX_BYTES: usize = 100 * 1024 * 1024; // Kakao file limit; buffered in memory, fine for a few friends

/// Fetches Kakao CDN assets (emoticons) for the browser, which cannot do so itself because of CORS.
/// Only https URLs on Kakao hosts are allowed, so this cannot be used to reach other servers.
async fn media(
    State(app): State<Arc<App>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let Some(url) = query
        .get("url")
        .and_then(|url| reqwest::Url::parse(url).ok())
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    let allowed = url.scheme() == "https"
        && url.port().is_none()
        && url.host_str().is_some_and(|host| {
            MEDIA_HOST_SUFFIXES
                .iter()
                .any(|suffix| host.ends_with(suffix))
        });
    if !allowed {
        return StatusCode::FORBIDDEN.into_response();
    }

    let host = url.host_str().unwrap_or_default().to_owned();
    match app.media_http.get(url).send().await {
        Ok(res) if !res.status().is_success() => {
            eprintln!("media {host} -> upstream HTTP {}", res.status());
            StatusCode::BAD_GATEWAY.into_response()
        }
        Ok(res) => match res.bytes().await {
            Ok(bytes) if bytes.len() <= MEDIA_MAX_BYTES => {
                // `name` turns the response into a file download (browser saves it under that name).
                let mut res =
                    ([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response();
                if let Some(name) = query.get("name") {
                    let safe: String = name
                        .chars()
                        .map(|c| {
                            if c.is_control() || "\"\\/;".contains(c) {
                                '_'
                            } else {
                                c
                            }
                        })
                        .collect();
                    let encoded: String = safe
                        .bytes()
                        .map(|b| match b {
                            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => {
                                (b as char).to_string()
                            }
                            _ => format!("%{b:02X}"),
                        })
                        .collect();
                    if let Ok(value) = format!("attachment; filename*=UTF-8''{encoded}").parse() {
                        res.headers_mut().insert(header::CONTENT_DISPOSITION, value);
                    }
                }
                res
            }
            _ => StatusCode::BAD_GATEWAY.into_response(),
        },
        Err(err) => {
            eprintln!("media {host} -> request failed: {err}");
            StatusCode::BAD_GATEWAY.into_response()
        }
    }
}

// ---------------------------------------------------------------- agent API
//
// For the owner's AI agent: `Authorization: Bearer <KAKAOTALK_WEB_AGENT_TOKEN>`. It sees only slots named
// `agent-*` (log in once in the browser at `/?slot=agent-main&agent=<token>`; the login is then kept on disk).
// Only the commands below are reachable; login, logout and configuration are not.

const AGENT_CMDS: [(&str, &str); 6] = [
    ("client", "channel_list"),
    ("client", "load_channel"),
    ("client", "channel_load_chat"),
    ("client", "channel_send_text"),
    ("client", "normal_channel_read_chat"),
    ("api", "me_profile"),
];
const AGENT_SENDS_PER_MINUTE: usize = 20;

fn agent_authorized(app: &App, headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|token| app.agent_ok(token))
}

fn agent_session(app: &App, slot: &str) -> Option<Arc<Session>> {
    if !slot.starts_with("agent-") {
        return None;
    }
    let suffix = format!("/{slot}");
    app.sessions
        .read()
        .iter()
        .filter(|(key, _)| key.ends_with(&suffix))
        .map(|(_, session)| session.clone())
        .max_by_key(|session| session.last_used.load(Ordering::Relaxed))
}

async fn agent_sessions(State(app): State<Arc<App>>, headers: axum::http::HeaderMap) -> Response {
    if !agent_authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let list: Vec<Value> = app
        .sessions
        .read()
        .iter()
        .filter_map(|(key, session)| {
            let slot = key.rsplit('/').next()?;
            slot.starts_with("agent-").then(|| {
                json!({
                    "slot": slot,
                    "loggedIn": session.cred.read().is_some(),
                    "connected": session.talk.read().is_some(),
                })
            })
        })
        .collect();

    Json(list).into_response()
}

async fn agent_call(
    State(app): State<Arc<App>>,
    headers: axum::http::HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !agent_authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let text = |key: &str| body[key].as_str().unwrap_or_default().to_owned();
    let (slot, plugin, cmd) = (text("slot"), text("plugin"), text("cmd"));

    let result = async {
        if !AGENT_CMDS.contains(&(plugin.as_str(), cmd.as_str())) {
            return Err(anyhow!("command not allowed for agents"));
        }
        let session = agent_session(&app, &slot)
            .ok_or_else(|| anyhow!("no such agent slot; log in once in the browser first"))?;
        if session.talk.read().is_none() {
            return Err(anyhow!(
                "slot is not connected; log in again in the browser"
            ));
        }
        session.last_used.store(now_secs(), Ordering::Relaxed);

        if cmd == "channel_send_text" {
            let mut sends = session.agent_sends.lock();
            sends.retain(|at| at.elapsed() < Duration::from_secs(60));
            if sends.len() >= AGENT_SENDS_PER_MINUTE {
                return Err(anyhow!(
                    "send rate limit reached ({AGENT_SENDS_PER_MINUTE}/minute)"
                ));
            }
            sends.push(std::time::Instant::now());
        }

        dispatch(&session, &plugin, &cmd, body["args"].clone()).await
    }
    .await;

    // Audit line: who/what, never the message text.
    eprintln!(
        "agent {plugin}|{cmd} slot={slot} channel={} -> {}",
        body["args"]["id"].as_str().unwrap_or("-"),
        match &result {
            Ok(_) => "ok".to_owned(),
            Err(err) => format!("error: {err:#}"),
        }
    );

    match result {
        Ok(value) => Json(value).into_response(),
        Err(err) => (StatusCode::BAD_REQUEST, Json(json!(format!("{err:#}")))).into_response(),
    }
}

// ---------------------------------------------------------------- watchdog

const IDLE_LIMIT_SECS: u64 = 12 * 60 * 60;

/// Every minute: drop sessions nobody has touched for 12h, and tell tabs when their Kakao connection died
/// (they get a Kickout and return to the login screen instead of sitting on a dead chat list).
async fn watchdog(app: Arc<App>) {
    use talk_loco_client::talk::session::TalkSession;

    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;

        let sessions: Vec<(String, Arc<Session>)> = app
            .sessions
            .read()
            .iter()
            .map(|(key, session)| (key.clone(), session.clone()))
            .collect();

        for (key, session) in sessions {
            if now_secs().saturating_sub(session.last_used.load(Ordering::Relaxed))
                > IDLE_LIMIT_SECS
                && session.events.receiver_count() == 0
            {
                eprintln!("watchdog: dropping idle session");
                app.sessions.write().remove(&key);
                continue;
            }

            let Some(talk) = session.talk.read().clone() else {
                continue;
            };

            let alive = tokio::time::timeout(
                Duration::from_secs(20),
                TalkSession(&talk.conn.session).ping(),
            )
            .await
            .is_ok_and(|res| res.is_ok());

            if !alive {
                eprintln!("watchdog: kakao connection lost; closing client");
                *session.talk.write() = None;
                let _ = session
                    .events
                    .send(r#"{"type":"Kickout","content":{"reason":-1}}"#.to_owned());
            }
        }
    }
}

// ---------------------------------------------------------------- main

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let access_key = std::env::var("KAKAOTALK_WEB_ACCESS_KEY").context(
        "set KAKAOTALK_WEB_ACCESS_KEY (the key friends use to enter, e.g. `openssl rand -hex 16`)",
    )?;
    if access_key.len() < 16 {
        return Err(anyhow!(
            "KAKAOTALK_WEB_ACCESS_KEY must be at least 16 characters"
        ));
    }

    SYS.set(init_sys().await?).ok();

    let secret = persistent_random::<32>(&sys().data_dir.join("cookie_secret")).await?;

    let app = Arc::new(App {
        http: reqwest::Client::new(),
        sessions: RwLock::new(HashMap::new()),
        media_http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(120))
            .build()?,
        gate: auth::Gate::new(&access_key, secret),
        agent_token: std::env::var("KAKAOTALK_WEB_AGENT_TOKEN")
            .ok()
            .filter(|t| t.len() >= 24),
    });

    // Resume every saved login (one at a time, so Kakao does not see a burst of connections).
    if let Ok(mut browsers) = tokio::fs::read_dir(sys().data_dir.join("sessions")).await {
        while let Ok(Some(browser)) = browsers.next_entry().await {
            let Ok(mut slots) = tokio::fs::read_dir(browser.path()).await else {
                continue;
            };
            while let Ok(Some(slot)) = slots.next_entry().await {
                if slot.path().join("cred.json").exists() {
                    let _ = app
                        .open_session(
                            &browser.file_name().to_string_lossy(),
                            &slot.file_name().to_string_lossy(),
                        )
                        .await;
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    }

    let dist = PathBuf::from(
        std::env::var("KAKAOTALK_WEB_DIST").unwrap_or_else(|_| "frontend/dist".into()),
    );

    let watch_app = app.clone();
    let router = Router::new()
        .route("/rpc/:plugin/:cmd", post(rpc))
        .route("/events", get(events))
        .route("/media", get(media))
        .route("/agent/v1/sessions", get(agent_sessions))
        .route("/agent/v1/call", post(agent_call))
        .route(
            "/upload",
            post(upload::upload).layer(axum::extract::DefaultBodyLimit::max(
                upload::UPLOAD_MAX_BYTES,
            )),
        )
        .fallback_service(ServeDir::new(&dist).fallback(ServeFile::new(dist.join("index.html"))))
        .layer(middleware::from_fn_with_state(app.clone(), gate))
        .with_state(app);

    // Loopback by default; terminate TLS in a reverse proxy (see docker-compose.web.yml).
    let bind = std::env::var("KAKAOTALK_WEB_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .with_context(|| format!("cannot bind {bind}"))?;

    eprintln!("kakaotalk-web listening on http://{bind}");
    tokio::spawn(watchdog(watch_app));
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;

    Ok(())
}
