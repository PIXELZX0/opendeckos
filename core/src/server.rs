//! HTTP + WebSocket bridge. Serves the UI and lets iOS/iPadOS (or any) clients act as a remote deck.
use crate::host::Host;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Query, State};
use axum::Json;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse};
use axum::routing::get;
use axum::Router;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

const INDEX: &str = include_str!("../../ui/index.html");
const EDITOR: &str = include_str!("../../ui/editor.html");

pub fn router(host: Arc<Host>) -> Router {
    Router::new()
        .route("/", get(|| async { Html(INDEX) }))
        .route("/editor", get(|| async { Html(EDITOR) }))
        .route("/api/profile", get(get_profile).put(put_profile))
        .route("/pi", get(inspector))
        .route("/plugin-files/{plugin}/{*path}", get(plugin_file))
        .route("/ws", get(ws))
        .with_state(host)
}

fn authed(host: &Host, q: &HashMap<String, String>) -> bool {
    host.token_ok(q.get("token").map(String::as_str).unwrap_or(""))
}

async fn get_profile(State(host): State<Arc<Host>>, Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    if !authed(&host, &q) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(host.profile(q.get("dev").map(String::as_str).unwrap_or(""))).into_response()
}

/// Editing can define shell commands, so it is restricted to the local machine
/// even when the remote deck is exposed on the LAN.
async fn put_profile(
    State(host): State<Arc<Host>>,
    Query(q): Query<HashMap<String, String>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    Json(p): Json<crate::profile::Profile>,
) -> impl IntoResponse {
    if !authed(&host, &q) {
        return (StatusCode::UNAUTHORIZED, "bad token".to_string());
    }
    if !peer.ip().is_loopback() {
        return (StatusCode::FORBIDDEN, "profile editing is local-only".to_string());
    }
    match host.set_profile(q.get("dev").map(String::as_str).unwrap_or(""), p) {
        Ok(()) => (StatusCode::OK, "ok".into()),
        Err(e) => (StatusCode::UNPROCESSABLE_ENTITY, e),
    }
}

/// Property inspector (a plugin's settings page) for the key at `context`, hosted like the Stream Deck app does:
/// load the plugin's HTML, then call its `connectElgatoStreamDeckSocket`. Local-only: it can change settings.
async fn inspector(
    State(host): State<Arc<Host>>,
    Query(q): Query<HashMap<String, String>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
) -> impl IntoResponse {
    if !authed(&host, &q) || !peer.ip().is_loopback() || !local_host_header(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let ctx = q.get("context").cloned().unwrap_or_default();
    let Some(info) = crate::plugins::action_info(&host, &ctx) else { return (StatusCode::NOT_FOUND, "no plugin action on that key").into_response() };
    let cat = host.catalog();
    let Some((plugin, action)) = cat.action(info["action"].as_str().unwrap_or("")) else {
        return (StatusCode::NOT_FOUND, "plugin not installed").into_response();
    };
    let (Some(pi), Some(port)) = (action.pi.clone(), host.plugin_port.get()) else {
        return Html("<body style='background:#2d2d2d;color:#ccc;font:14px system-ui;padding:16px'>This action has no settings.</body>".to_string()).into_response();
    };
    let src = format!("/plugin-files/{}/{}", enc(&plugin.uuid), pi.split('/').map(enc).collect::<Vec<_>>().join("/"));
    let app_info = crate::plugins::info_json(&host, &plugin.uuid, &plugin.version).to_string();
    // JSON strings are valid JS literals; escape "</" so they cannot close the <script>.
    let js = |v: &str| serde_json::to_string(v).unwrap().replace("</", "<\\/");
    let page = format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>{title}</title>
<style>html,body{{margin:0;height:100%;background:#2d2d2d}}iframe{{border:0;width:100%;height:100%;display:block}}</style></head>
<body><iframe id="pi" src={src}></iframe><script>
const f = document.getElementById("pi");
f.onload = () => f.contentWindow.connectElgatoStreamDeckSocket({port}, {ctx}, "registerPropertyInspector", {info}, {action});
</script></body></html>"#,
        title = html_escape(&action.name),
        src = js(&src),
        ctx = js(&ctx),
        info = js(&app_info),
        action = js(&info.to_string()),
    );
    Html(page).into_response()
}

/// DNS-rebinding guard: a page on another site resolving to 127.0.0.1 still sends its own Host name.
fn local_host_header(h: &axum::http::HeaderMap) -> bool {
    let v = h.get(axum::http::header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    let host = v.rsplit_once(':').map_or(v, |(h, _)| h);
    ["127.0.0.1", "localhost", "[::1]"].contains(&host)
}

fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Static files of an installed plugin (property inspector HTML, scripts, images). Local-only.
async fn plugin_file(
    State(host): State<Arc<Host>>,
    axum::extract::Path((plugin, path)): axum::extract::Path<(String, String)>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
) -> impl IntoResponse {
    if !peer.ip().is_loopback() || !local_host_header(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(dir) = host.catalog().plugin(&plugin).map(|p| p.dir.clone()) else { return StatusCode::NOT_FOUND.into_response() };
    // Canonicalize both sides so `..` or symlinks cannot escape the plugin folder.
    let (Ok(root), Ok(file)) = (dir.canonicalize(), dir.join(&path).canonicalize()) else { return StatusCode::NOT_FOUND.into_response() };
    if !file.starts_with(&root) || !file.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mime = match file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    };
    match std::fs::read(&file) {
        Ok(b) => ([(axum::http::header::CONTENT_TYPE, mime)], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn ws(State(host): State<Arc<Host>>, Query(q): Query<HashMap<String, String>>, up: WebSocketUpgrade) -> impl IntoResponse {
    if !host.token_ok(q.get("token").map(String::as_str).unwrap_or("")) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    up.on_upgrade(move |s| session(host, s)).into_response()
}

async fn send_state(sock: &mut WebSocket, host: &Host) -> bool {
    let json = serde_json::to_string(&host.state("")).unwrap();
    sock.send(Message::Text(json.into())).await.is_ok()
}

/// Counts a remote deck as connected for as long as its session lives.
struct Connected(Arc<Host>);

impl Connected {
    fn new(host: Arc<Host>) -> Self {
        host.remotes.fetch_add(1, Ordering::SeqCst);
        Connected(host)
    }
}

impl Drop for Connected {
    fn drop(&mut self) {
        self.0.remotes.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn session(host: Arc<Host>, mut sock: WebSocket) {
    let _connected = Connected::new(host.clone());
    let mut rx = host.changed.subscribe();
    if !send_state(&mut sock, &host).await {
        return;
    }
    // A phone that sleeps or leaves Wi-Fi never closes the socket, so require signs of life.
    let mut ping = tokio::time::interval(Duration::from_secs(4));
    let mut seen = Instant::now();
    loop {
        tokio::select! {
            ev = rx.recv() => {
                if matches!(ev, Err(tokio::sync::broadcast::error::RecvError::Closed)) || !send_state(&mut sock, &host).await { return }
            }
            _ = ping.tick() => {
                if seen.elapsed() > Duration::from_secs(12) || sock.send(Message::Ping(Vec::new().into())).await.is_err() { return }
            }
            msg = sock.recv() => {
                let Some(Ok(msg)) = msg else { return };
                seen = Instant::now();
                let Message::Text(t) = msg else { continue };
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(t.as_str()) {
                    if v["type"] == "press" {
                        if let Some(k) = v["key"].as_u64() { host.press("", k as usize); host.release("", k as usize); }
                    }
                }
            }
        }
    }
}

/// Bind and serve until the task is dropped. Returns the bound address.
pub async fn serve(host: Arc<Host>, addr: std::net::SocketAddr) -> anyhow::Result<std::net::SocketAddr> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let bound = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(host).into_make_service_with_connect_info::<std::net::SocketAddr>()).await;
    });
    Ok(bound)
}

pub fn new_token() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("os rng");
    b.iter().map(|x| format!("{x:02x}")).collect()
}
