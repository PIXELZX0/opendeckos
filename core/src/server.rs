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
    Json(host.profile()).into_response()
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
    match host.set_profile(p) {
        Ok(()) => (StatusCode::OK, "ok".into()),
        Err(e) => (StatusCode::UNPROCESSABLE_ENTITY, e),
    }
}

async fn ws(State(host): State<Arc<Host>>, Query(q): Query<HashMap<String, String>>, up: WebSocketUpgrade) -> impl IntoResponse {
    if !host.token_ok(q.get("token").map(String::as_str).unwrap_or("")) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    up.on_upgrade(move |s| session(host, s)).into_response()
}

async fn send_state(sock: &mut WebSocket, host: &Host) -> bool {
    let json = serde_json::to_string(&host.state()).unwrap();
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

/// Apply one message from a remote. Remotes only name positions, never commands.
fn handle(host: &Host, text: &str) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return };
    let index = |name: &str| v[name].as_u64().map(|n| n as usize);
    match v["type"].as_str() {
        Some("press") => {
            if let Some(k) = index("key") {
                host.press(k);
            }
        }
        Some("dial") => {
            let Some(d) = index("dial") else { return };
            match v["turn"].as_i64() {
                Some(t) => host.turn_dial(d, t.clamp(-8, 8) as i8),
                None => host.press_dial(d),
            }
        }
        Some("page") => match v["delta"].as_i64() {
            Some(d @ (-1 | 1)) => host.step_page(d as isize),
            _ => {}
        },
        _ => {}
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
            msg = sock.recv() => match msg {
                Some(Ok(m)) => {
                    seen = Instant::now();
                    if let Message::Text(t) = m { handle(&host, t.as_str()) }
                }
                _ => return,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Profile;

    #[test]
    fn remote_messages() {
        let mut p = Profile::default();
        let dial = serde_json::json!({"index": 0, "press": {"type": "next_page"}});
        p.pages[0].dials.push(serde_json::from_value(dial).unwrap());
        let h = Host::new(p, "t".into());
        handle(&h, r#"{"type":"dial","dial":0}"#);
        assert_eq!(h.page(), 1);
        handle(&h, r#"{"type":"page","delta":-1}"#);
        assert_eq!(h.page(), 0);
        handle(&h, r#"{"type":"page","delta":99}"#);
        handle(&h, "not json");
        assert_eq!(h.page(), 0);
        handle(&h, r#"{"type":"press","key":14}"#);
        assert_eq!(h.page(), 1);
    }
}
