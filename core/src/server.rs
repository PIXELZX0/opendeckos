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
use std::sync::Arc;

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

async fn session(host: Arc<Host>, mut sock: WebSocket) {
    let mut rx = host.changed.subscribe();
    if !send_state(&mut sock, &host).await {
        return;
    }
    loop {
        tokio::select! {
            ev = rx.recv() => {
                if matches!(ev, Err(tokio::sync::broadcast::error::RecvError::Closed)) || !send_state(&mut sock, &host).await { return }
            }
            msg = sock.recv() => match msg {
                Some(Ok(Message::Text(t))) => {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(t.as_str()) {
                        if v["type"] == "press" {
                            if let Some(k) = v["key"].as_u64() { host.press(k as usize); }
                        }
                    }
                }
                Some(Ok(_)) => {}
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
