//! Stream Deck SDK plugin host. Loads `*.sdPlugin` folders, runs each plugin (Node.js or native
//! executable) and speaks the SDK's WebSocket protocol, so existing Stream Deck plugins work unchanged.
//! Property inspectors (plugin settings pages) are served by `server.rs` and connect here too.
use crate::host::{context, parse_context, Host};
use crate::profile::Action;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::IntoResponse;
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

/// The deck as plugins see it. All attached hardware and remotes share one logical device.
pub const DEVICE_ID: &str = "opendeckos";
/// Stream Deck app version we report. SDK v3 plugins refuse to start below 7.1; we implement 7.1's
/// settings semantics (get* replies echo the request `id`; a sender's own setSettings is not echoed back).
const APP_VERSION: &str = "7.1.0";

#[derive(Debug)]
pub enum Cmd {
    KeyDown(String),
    KeyUp(String),
    /// Re-read the plugins folder and start plugins that are not running yet.
    Rescan,
}

// ---- manifest.json ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct ManifestState {
    image: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ManifestAction {
    #[serde(rename = "UUID")]
    uuid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    tooltip: Option<String>,
    #[serde(default)]
    property_inspector_path: Option<String>,
    #[serde(default)]
    states: Vec<ManifestState>,
    #[serde(default)]
    disable_automatic_states: bool,
    #[serde(default)]
    visible_in_action_list: Option<bool>,
    #[serde(default)]
    controllers: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Manifest {
    #[serde(rename = "UUID", default)]
    uuid: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    category_icon: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    code_path: Option<String>,
    #[serde(default)]
    code_path_mac: Option<String>,
    #[serde(default)]
    code_path_win: Option<String>,
    #[serde(default)]
    property_inspector_path: Option<String>,
    #[serde(default)]
    nodejs: Option<Value>,
    #[serde(default)]
    actions: Vec<ManifestAction>,
}

// ---- catalog -----------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ActionDef {
    pub uuid: String,
    pub name: String,
    pub tooltip: String,
    /// Icon for the action list.
    pub icon: Option<PathBuf>,
    /// Default key image per state.
    pub states: Vec<Option<PathBuf>>,
    pub auto_states: bool,
    /// Property inspector page, relative to the plugin folder.
    pub pi: Option<String>,
    pub plugin: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    Node(PathBuf),
    Native(PathBuf),
    Unsupported(String),
}

#[derive(Clone, Debug)]
pub struct PluginDef {
    pub uuid: String,
    pub name: String,
    pub version: String,
    pub category: String,
    pub icon: Option<PathBuf>,
    pub dir: PathBuf,
    pub launch: Launch,
    pub actions: Vec<ActionDef>,
}

#[derive(Default, Debug)]
pub struct Catalog {
    pub plugins: Vec<PluginDef>,
    /// Folders that could not be loaded, with the reason.
    pub errors: Vec<(PathBuf, String)>,
}

impl Catalog {
    pub fn scan(dir: &Path) -> Catalog {
        let mut cat = Catalog::default();
        let Ok(rd) = std::fs::read_dir(dir) else { return cat };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("manifest.json").is_file()).collect();
        dirs.sort();
        for d in dirs {
            match load_plugin(&d) {
                Ok(p) => cat.plugins.push(p),
                Err(e) => cat.errors.push((d, format!("{e:#}"))),
            }
        }
        cat
    }

    pub fn action(&self, uuid: &str) -> Option<(&PluginDef, &ActionDef)> {
        self.plugins.iter().find_map(|p| p.actions.iter().find(|a| a.uuid == uuid).map(|a| (p, a)))
    }

    pub fn plugin(&self, uuid: &str) -> Option<&PluginDef> {
        self.plugins.iter().find(|p| p.uuid == uuid)
    }
}

/// `imgs/foo` -> the best existing file among foo@2x.png, foo.png, foo.svg, … (or the path itself).
fn resolve_image(dir: &Path, rel: &str) -> Option<PathBuf> {
    let base = dir.join(rel);
    if base.extension().is_some() && base.is_file() {
        return Some(base);
    }
    let s = base.to_string_lossy();
    ["@2x.png", ".png", ".svg", "@2x.jpg", ".jpg", ".gif"].iter().map(|ext| PathBuf::from(format!("{s}{ext}"))).find(|p| p.is_file())
}

const PROTECTED: &str = "copy-protected by the Elgato Marketplace: only Elgato's Stream Deck app can run it";

/// True if a program or script file starts like neither, as encrypted files do.
fn scrambled(path: &Path) -> bool {
    use std::io::Read;
    let mut b = vec![];
    if std::fs::File::open(path).and_then(|f| f.take(4096).read_to_end(&mut b)).is_err() || b.is_empty() {
        return false; // missing: reported when it is started
    }
    // Windows, Linux and macOS (thin both ways, universal) programs.
    let program = [&b"MZ"[..], b"\x7fELF", b"\xcf\xfa\xed\xfe", b"\xce\xfa\xed\xfe", b"\xca\xfe\xba\xbe"].iter().any(|m| b.starts_with(m));
    // The cut at 4096 bytes may split a character, which is not an error (`error_len` is None).
    let text = !b.contains(&0) && std::str::from_utf8(&b).map_or_else(|e| e.error_len().is_none(), |_| true);
    !program && !text
}

fn load_plugin(dir: &Path) -> anyhow::Result<PluginDef> {
    let raw = std::fs::read(dir.join("manifest.json"))?;
    let raw = String::from_utf8(raw).map_err(|_| anyhow::anyhow!(PROTECTED))?;
    let m: Manifest = serde_json::from_str(raw.trim_start_matches('\u{feff}'))?;
    let folder = dir.file_name().unwrap_or_default().to_string_lossy();
    let uuid = m.uuid.clone().unwrap_or_else(|| folder.trim_end_matches(".sdPlugin").to_string());
    // The UUID names files (logs, global settings), so it must not contain path syntax.
    anyhow::ensure!(
        !uuid.is_empty() && !uuid.contains("..") && uuid.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)),
        "invalid plugin UUID {uuid:?}"
    );
    let code = if cfg!(target_os = "macos") {
        m.code_path_mac.clone().or(m.code_path.clone())
    } else if cfg!(windows) {
        m.code_path_win.clone().or(m.code_path.clone())
    } else {
        m.code_path.clone()
    };
    let launch = match code {
        None => Launch::Unsupported("no CodePath for this OS".into()),
        Some(c) => {
            let lower = c.to_ascii_lowercase();
            if scrambled(&dir.join(&c)) {
                Launch::Unsupported(PROTECTED.into())
            } else if lower.ends_with(".html") || lower.ends_with(".htm") {
                Launch::Unsupported("HTML plugins need the Stream Deck app's built-in browser".into())
            } else if m.nodejs.is_some() || [".js", ".mjs", ".cjs"].iter().any(|e| lower.ends_with(e)) {
                Launch::Node(dir.join(c))
            } else {
                Launch::Native(dir.join(c))
            }
        }
    };
    let category = m.category.clone().unwrap_or_else(|| m.name.clone());
    let actions = m
        .actions
        .iter()
        .filter(|a| a.visible_in_action_list != Some(false))
        .filter(|a| a.controllers.is_empty() || a.controllers.iter().any(|c| c == "Keypad"))
        .map(|a| ActionDef {
            uuid: a.uuid.clone(),
            name: if a.name.is_empty() { a.uuid.clone() } else { a.name.clone() },
            tooltip: a.tooltip.clone().unwrap_or_default(),
            icon: a.icon.as_deref().and_then(|i| resolve_image(dir, i)),
            states: a.states.iter().map(|s| s.image.as_deref().and_then(|i| resolve_image(dir, i))).collect(),
            auto_states: a.states.len() == 2 && !a.disable_automatic_states,
            pi: a.property_inspector_path.clone().or(m.property_inspector_path.clone()),
            plugin: uuid.clone(),
        })
        .collect();
    Ok(PluginDef {
        name: if m.name.is_empty() { uuid.clone() } else { m.name.clone() },
        version: m.version.clone(),
        category,
        icon: m.category_icon.as_deref().or(m.icon.as_deref()).and_then(|i| resolve_image(dir, i)),
        dir: dir.to_path_buf(),
        launch,
        actions,
        uuid,
    })
}

/// Install a `.streamDeckPlugin` file (a zip) or a `*.sdPlugin` folder into `plugins_dir`.
pub fn install(src: &Path, plugins_dir: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(plugins_dir)?;
    let tmp = plugins_dir.join(format!(".install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let res = (|| {
        let found = if src.join("manifest.json").is_file() {
            let dst = tmp.join(src.file_name().unwrap_or_default());
            copy_dir(src, &dst)?;
            dst
        } else {
            // bsdtar (macOS, Windows 10+) reads zip; GNU tar does not, so fall back to unzip.
            let ok = std::process::Command::new("tar").arg("-xf").arg(src).arg("-C").arg(&tmp).status().is_ok_and(|s| s.success())
                || std::process::Command::new("unzip").arg("-oq").arg(src).arg("-d").arg(&tmp).status().is_ok_and(|s| s.success());
            anyhow::ensure!(ok, "could not extract {} (is it a .streamDeckPlugin file?)", src.display());
            std::fs::read_dir(&tmp)?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.join("manifest.json").is_file())
                .ok_or_else(|| anyhow::anyhow!("no *.sdPlugin folder with manifest.json inside"))?
        };
        // Validate before replacing an existing install.
        if let Launch::Unsupported(why) = load_plugin(&found)?.launch {
            anyhow::ensure!(why != PROTECTED, PROTECTED);
        }
        let dst = plugins_dir.join(found.file_name().unwrap_or_default());
        // Keep the old install until the new one is in place.
        let bak = plugins_dir.join(format!(".old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bak);
        let had_old = dst.exists();
        if had_old {
            std::fs::rename(&dst, &bak)?;
        }
        if let Err(e) = std::fs::rename(&found, &dst) {
            if had_old {
                let _ = std::fs::rename(&bak, &dst);
            }
            return Err(e.into());
        }
        let _ = std::fs::remove_dir_all(&bak);
        Ok(dst)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

fn node_bin() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("OPENDECK_NODE") {
        return Some(p.into());
    }
    let exe = if cfg!(windows) { "node.exe" } else { "node" };
    // GUI apps on macOS get a minimal PATH, so also try the usual install locations.
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    dirs.into_iter().map(|d| d.join(exe)).find(|p| p.is_file())
}

// ---- runtime -----------------------------------------------------------------------------------

/// One plugin action placed on a key of the visible page.
#[derive(Clone, PartialEq, Debug)]
struct Inst {
    action: String,
    settings: Value,
    col: usize,
    row: usize,
}

#[derive(Clone)]
enum Peer {
    Plugin(String),
    Inspector(String),
}

struct Rt {
    host: Arc<Host>,
    dir: PathBuf,
    port: u16,
    plugins: Mutex<HashMap<String, UnboundedSender<String>>>,
    inspectors: Mutex<HashMap<String, UnboundedSender<String>>>,
    visible: Mutex<HashMap<String, Inst>>,
    launched: Mutex<HashSet<String>>,
}

pub fn plugins_dir(base: &Path) -> PathBuf {
    base.join("plugins")
}

fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

fn device_json(host: &Host) -> Value {
    let p = host.profile("");
    json!({"id": DEVICE_ID, "name": "OpenDeck OS", "type": 0, "size": {"columns": p.cols, "rows": p.rows}})
}

/// The `-info` / `inInfo` JSON given to plugins and property inspectors.
pub fn info_json(host: &Host, plugin: &str, version: &str) -> Value {
    json!({
        "application": {"font": "", "language": "en", "platform": platform(), "platformVersion": "", "version": APP_VERSION},
        "plugin": {"uuid": plugin, "version": version},
        "devicePixelRatio": 2,
        "colors": {
            "buttonPressedBackgroundColor": "#303030FF", "buttonPressedBorderColor": "#646464FF",
            "buttonPressedTextColor": "#969696FF", "disabledColor": "#007AFF7F",
            "highlightColor": "#007AFFFF", "mouseDownColor": "#2EA8FFFF"
        },
        "devices": [device_json(host)],
    })
}

/// The plugin action at `ctx` in the saved profile (any page), as the SDK describes it.
pub fn action_info(host: &Host, ctx: &str) -> Option<Value> {
    let (dev, page, index) = parse_context(ctx)?;
    let p = host.profile(&dev);
    let Action::Plugin { uuid, settings } = &p.key(page, index)?.action else { return None };
    Some(json!({
        "action": uuid, "context": ctx, "device": DEVICE_ID,
        "payload": {"settings": settings, "coordinates": {"column": index % p.cols, "row": index / p.cols}, "controller": "Keypad"}
    }))
}

/// Plugin keys on the visible page of every deck.
fn instances(host: &Host) -> HashMap<String, Inst> {
    let mut out = HashMap::new();
    for dev in host.decks() {
        let p = host.profile(&dev);
        let page = host.page(&dev);
        let Some(pg) = p.pages.get(page) else { continue };
        for k in &pg.keys {
            if let Action::Plugin { uuid, settings } = &k.action {
                out.insert(
                    context(&dev, page, k.index),
                    Inst { action: uuid.clone(), settings: settings.clone(), col: k.index % p.cols, row: k.index / p.cols },
                );
            }
        }
    }
    out
}

impl Rt {
    fn plugin_of(&self, action: &str) -> Option<String> {
        self.host.catalog().action(action).map(|(p, _)| p.uuid.clone())
    }

    fn to_plugin(&self, plugin: &str, msg: Value) {
        if let Some(tx) = self.plugins.lock().unwrap().get(plugin) {
            let _ = tx.send(msg.to_string());
        }
    }

    fn to_inspector(&self, ctx: &str, msg: Value) {
        if let Some(tx) = self.inspectors.lock().unwrap().get(ctx) {
            let _ = tx.send(msg.to_string());
        }
    }

    fn key_event(&self, event: &str, ctx: &str, i: &Inst) -> Value {
        json!({
            "event": event, "action": i.action, "context": ctx, "device": DEVICE_ID,
            "payload": {
                "settings": i.settings, "coordinates": {"column": i.col, "row": i.row},
                "controller": "Keypad", "state": self.host.overlay(ctx).state, "isInMultiAction": false
            }
        })
    }

    fn send_key_event(&self, event: &str, ctx: &str, i: &Inst) {
        if let Some(plugin) = self.plugin_of(&i.action) {
            self.to_plugin(&plugin, self.key_event(event, ctx, i));
        }
    }

    /// Diff the plugin keys on the visible page against what plugins were last told.
    fn sync(&self) {
        let now = instances(&self.host);
        let prev = std::mem::replace(&mut *self.visible.lock().unwrap(), now.clone());
        for (ctx, old) in &prev {
            if now.get(ctx).is_none_or(|n| n.action != old.action) {
                self.send_key_event("willDisappear", ctx, old);
                self.host.clear_overlay(ctx);
            }
        }
        for (ctx, new) in &now {
            match prev.get(ctx) {
                Some(old) if old.action == new.action => {
                    if old.settings != new.settings || old.col != new.col || old.row != new.row {
                        self.send_key_event("didReceiveSettings", ctx, new);
                    }
                }
                _ => self.send_key_event("willAppear", ctx, new),
            }
        }
    }

    fn key(&self, ctx: &str, down: bool) {
        // By context, not the visible page: a key released after a page switch still gets its keyUp.
        let Some(info) = action_info(&self.host, ctx) else { return };
        let c = &info["payload"]["coordinates"];
        let i = Inst {
            action: info["action"].as_str().unwrap_or("").to_string(),
            settings: info["payload"]["settings"].clone(),
            col: c["column"].as_u64().unwrap_or(0) as usize,
            row: c["row"].as_u64().unwrap_or(0) as usize,
        };
        self.send_key_event(if down { "keyDown" } else { "keyUp" }, ctx, &i);
        if !down && self.host.catalog().action(&i.action).is_some_and(|(_, a)| a.auto_states) {
            self.host.update_overlay(ctx, |o| o.state = 1 - o.state.min(1));
        }
    }

    fn globals_path(&self, plugin: &str) -> PathBuf {
        self.dir.join("plugin-settings").join(format!("{plugin}.json"))
    }

    fn globals(&self, plugin: &str) -> Value {
        std::fs::read_to_string(self.globals_path(plugin)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| json!({}))
    }

    fn launch(self: &Arc<Self>, p: &PluginDef) {
        if self.launched.lock().unwrap().contains(&p.uuid) {
            return;
        }
        let (prog, mut args): (PathBuf, Vec<String>) = match &p.launch {
            Launch::Node(js) => match node_bin() {
                Some(node) => (node, vec![js.to_string_lossy().into_owned()]),
                None => return eprintln!("plugin {}: needs Node.js (install it or set OPENDECK_NODE)", p.uuid),
            },
            Launch::Native(exe) => (exe.clone(), vec![]),
            Launch::Unsupported(why) => return eprintln!("plugin {}: not supported: {why}", p.uuid),
        };
        // Only now: a plugin that could not start (e.g. Node missing) is retried on the next rescan.
        self.launched.lock().unwrap().insert(p.uuid.clone());
        let info = info_json(&self.host, &p.uuid, &p.version).to_string();
        args.extend(["-port".into(), self.port.to_string(), "-pluginUUID".into(), p.uuid.clone(), "-registerEvent".into(), "registerPlugin".into(), "-info".into(), info]);
        let (dir, uuid) = (p.dir.clone(), p.uuid.clone());
        let log_dir = self.dir.join("logs");
        let rt = self.clone();
        tokio::spawn(async move {
            let _ = std::fs::create_dir_all(&log_dir);
            // ponytail: fixed 5 restarts; add backoff/health reporting if plugins flap in practice.
            for _ in 0..5 {
                let log = std::fs::OpenOptions::new().create(true).append(true).open(log_dir.join(format!("{uuid}.log")));
                let mut cmd = tokio::process::Command::new(&prog);
                cmd.args(&args).current_dir(&dir).kill_on_drop(true).stdin(std::process::Stdio::null());
                if let Ok(f) = log {
                    if let Ok(f2) = f.try_clone() {
                        cmd.stdout(f).stderr(f2);
                    }
                }
                match cmd.status().await {
                    Ok(st) => eprintln!("plugin {uuid} exited ({st}); restarting"),
                    Err(e) => {
                        eprintln!("plugin {uuid}: cannot start {}: {e}", prog.display());
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            rt.launched.lock().unwrap().remove(&uuid);
        });
    }

    fn rescan(self: &Arc<Self>) {
        let cat = Catalog::scan(&plugins_dir(&self.dir));
        for (d, e) in &cat.errors {
            eprintln!("plugin {}: {e}", d.display());
        }
        let plugins = cat.plugins.clone();
        self.host.set_catalog(cat);
        for p in &plugins {
            self.launch(p);
        }
    }

    fn registered(&self, plugin: &str) {
        let d = device_json(&self.host);
        self.to_plugin(plugin, json!({"event": "deviceDidConnect", "device": DEVICE_ID, "deviceInfo": {"name": d["name"], "type": 0, "size": d["size"]}}));
        let vis = self.visible.lock().unwrap().clone();
        for (ctx, i) in &vis {
            if self.plugin_of(&i.action).as_deref() == Some(plugin) {
                self.to_plugin(plugin, self.key_event("willAppear", ctx, i));
            }
        }
    }

    /// A message from a plugin or a property inspector.
    fn handle(&self, from: &Peer, v: &Value) {
        let event = v["event"].as_str().unwrap_or("");
        let ctx = v["context"].as_str().unwrap_or("");
        let payload = &v["payload"];
        // Which plugin this message concerns.
        let plugin = match from {
            Peer::Plugin(p) => Some(p.clone()),
            Peer::Inspector(c) => action_info(&self.host, c).and_then(|a| self.plugin_of(a["action"].as_str()?)),
        };
        // Messages about a key may only come from that key's plugin or its own property inspector.
        let key_scoped = !matches!(event, "setGlobalSettings" | "getGlobalSettings" | "openUrl" | "logMessage");
        if key_scoped {
            let owner = action_info(&self.host, ctx).and_then(|a| self.plugin_of(a["action"].as_str()?));
            let ok = match from {
                Peer::Plugin(p) => owner.as_deref() == Some(p.as_str()),
                Peer::Inspector(c) => c == ctx,
            };
            if !ok {
                return;
            }
        }
        match event {
            "setSettings" => {
                if let Some(i) = self.visible.lock().unwrap().get_mut(ctx) {
                    i.settings = payload.clone(); // so sync() does not echo it back to the plugin
                }
                self.host.set_key_settings(ctx, payload.clone());
                let Some(info) = action_info(&self.host, ctx) else { return };
                let mut msg = info.clone();
                msg["event"] = json!("didReceiveSettings");
                match from {
                    Peer::Plugin(_) => self.to_inspector(ctx, msg),
                    Peer::Inspector(_) => {
                        if let Some(p) = &plugin {
                            self.to_plugin(p, msg);
                        }
                    }
                }
            }
            "getSettings" => {
                let Some(mut msg) = action_info(&self.host, ctx) else { return };
                msg["event"] = json!("didReceiveSettings");
                if !v["id"].is_null() {
                    msg["id"] = v["id"].clone();
                }
                match from {
                    Peer::Plugin(p) => self.to_plugin(p, msg),
                    Peer::Inspector(c) => self.to_inspector(c, msg),
                }
            }
            "setGlobalSettings" | "getGlobalSettings" => {
                let Some(p) = plugin else { return };
                if event == "setGlobalSettings" {
                    let path = self.globals_path(&p);
                    let _ = std::fs::create_dir_all(path.parent().unwrap());
                    let _ = std::fs::write(&path, payload.to_string());
                }
                let set = event == "setGlobalSettings";
                let mut msg = json!({"event": "didReceiveGlobalSettings", "payload": {"settings": self.globals(&p)}});
                if !set && !v["id"].is_null() {
                    msg["id"] = v["id"].clone();
                }
                match from {
                    // A change goes to the other side; a request is answered to the asker.
                    Peer::Plugin(_) if set => {
                        let pis: Vec<String> = self.inspectors.lock().unwrap().keys().cloned().collect();
                        for c in pis {
                            if action_info(&self.host, &c).and_then(|a| self.plugin_of(a["action"].as_str()?)).as_deref() == Some(p.as_str()) {
                                self.to_inspector(&c, msg.clone());
                            }
                        }
                    }
                    Peer::Plugin(_) => self.to_plugin(&p, msg),
                    Peer::Inspector(_) if set => self.to_plugin(&p, msg),
                    Peer::Inspector(c) => self.to_inspector(c, msg),
                }
            }
            // Resources (7.1) are not stored yet; answer so `getResources()` does not hang.
            "getResources" => {
                let msg = json!({"event": "didReceiveResources", "action": v["action"], "context": ctx, "id": v["id"], "payload": {"resources": {}}});
                match from {
                    Peer::Plugin(p) => self.to_plugin(p, msg),
                    Peer::Inspector(c) => self.to_inspector(c, msg),
                }
            }
            "setTitle" => {
                let t = payload["title"].as_str().map(String::from);
                self.host.update_overlay(ctx, |o| o.title = t);
            }
            "setImage" => {
                let img = payload["image"].as_str().filter(|s| !s.is_empty()).and_then(crate::render::decode_data_url).map(Arc::new);
                self.host.update_overlay(ctx, |o| o.image = img);
            }
            "setState" => {
                let s = payload["state"].as_u64().unwrap_or(0) as usize;
                self.host.update_overlay(ctx, |o| o.state = s);
            }
            "showOk" | "showAlert" => {
                let ok = event == "showOk";
                self.host.update_overlay(ctx, |o| o.flash = Some(ok));
                let (host, ctx) = (self.host.clone(), ctx.to_string());
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    host.update_overlay(&ctx, |o| o.flash = None);
                });
            }
            "openUrl" => {
                if let Some(url) = payload["url"].as_str().filter(|u| crate::actions::url_allowed(u)) {
                    let _ = open::that(url);
                }
            }
            "logMessage" => eprintln!("[plugin {}] {}", plugin.unwrap_or_default(), payload["message"].as_str().unwrap_or("")),
            "sendToPropertyInspector" => {
                self.to_inspector(ctx, json!({"event": "sendToPropertyInspector", "action": v["action"], "context": ctx, "payload": payload}));
            }
            "sendToPlugin" => {
                if let Some(p) = plugin {
                    self.to_plugin(&p, json!({"event": "sendToPlugin", "action": v["action"], "context": ctx, "payload": payload}));
                }
            }
            _ => {} // switchToProfile, setFeedback, … are not supported (no profiles/dials yet)
        }
    }
}

/// Browsers always send `Origin`; plugin processes do not. Accept browsers only from loopback pages
/// (our property inspector host), so a web site cannot drive the SDK socket.
fn browser_origin(headers: &axum::http::HeaderMap) -> Result<bool, ()> {
    let Some(o) = headers.get(axum::http::header::ORIGIN) else { return Ok(false) };
    let o = o.to_str().map_err(|_| ())?;
    let host = o.strip_prefix("http://").ok_or(())?;
    let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
    if ["127.0.0.1", "localhost", "[::1]"].contains(&host) {
        Ok(true)
    } else {
        Err(())
    }
}

async fn ws(State(rt): State<Arc<Rt>>, headers: axum::http::HeaderMap, up: WebSocketUpgrade) -> axum::response::Response {
    match browser_origin(&headers) {
        Ok(browser) => up.on_upgrade(move |s| connection(rt, s, browser)).into_response(),
        Err(()) => axum::http::StatusCode::FORBIDDEN.into_response(),
    }
}

async fn connection(rt: Arc<Rt>, sock: WebSocket, browser: bool) {
    let (mut out, mut inp) = sock.split();
    let (tx, mut rx) = unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if out.send(Message::Text(m.into())).await.is_err() {
                break;
            }
        }
    });
    let mut peer: Option<Peer> = None;
    while let Some(Ok(msg)) = inp.next().await {
        let Message::Text(t) = msg else { continue };
        let Ok(v) = serde_json::from_str::<Value>(t.as_str()) else { continue };
        let uuid = v["uuid"].as_str().unwrap_or("").to_string();
        match v["event"].as_str() {
            Some("registerPlugin") if !browser && peer.is_none() && rt.host.catalog().plugin(&uuid).is_some() => {
                rt.plugins.lock().unwrap().insert(uuid.clone(), tx.clone());
                rt.registered(&uuid);
                peer = Some(Peer::Plugin(uuid));
            }
            Some("registerPropertyInspector") if peer.is_none() => {
                if let Some(info) = action_info(&rt.host, &uuid) {
                    rt.inspectors.lock().unwrap().insert(uuid.clone(), tx.clone());
                    if let Some(p) = rt.plugin_of(info["action"].as_str().unwrap_or("")) {
                        rt.to_plugin(&p, json!({"event": "propertyInspectorDidAppear", "action": info["action"], "context": uuid, "device": DEVICE_ID}));
                    }
                    peer = Some(Peer::Inspector(uuid));
                }
            }
            _ => {
                if let Some(p) = &peer {
                    rt.handle(p, &v);
                }
            }
        }
    }
    match &peer {
        Some(Peer::Plugin(u)) => {
            let mut m = rt.plugins.lock().unwrap();
            if m.get(u).is_some_and(|t| t.same_channel(&tx)) {
                m.remove(u);
            }
        }
        Some(Peer::Inspector(c)) => {
            let mut m = rt.inspectors.lock().unwrap();
            if m.get(c).is_some_and(|t| t.same_channel(&tx)) {
                m.remove(c);
            }
            drop(m);
            if let Some(info) = action_info(&rt.host, c) {
                if let Some(p) = rt.plugin_of(info["action"].as_str().unwrap_or("")) {
                    rt.to_plugin(&p, json!({"event": "propertyInspectorDidDisappear", "action": info["action"], "context": c, "device": DEVICE_ID}));
                }
            }
        }
        None => {}
    }
    writer.abort();
}

/// Start the plugin host: SDK WebSocket on a loopback port, then every installed plugin.
/// `base` is the app data folder (`~/.opendeckos`); plugins live in `base/plugins`.
/// Must be called inside a Tokio runtime.
pub async fn start(host: Arc<Host>, base: PathBuf) -> anyhow::Result<u16> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let rt = Arc::new(Rt {
        host: host.clone(),
        dir: base,
        port,
        plugins: Mutex::default(),
        inspectors: Mutex::default(),
        visible: Mutex::default(),
        launched: Mutex::default(),
    });
    let app = axum::Router::new().route("/", get(ws)).with_state(rt.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let _ = host.plugin_port.set(port);

    let (tx, mut rx) = unbounded_channel();
    host.connect_plugins(tx);
    let r = rt.clone();
    tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            match cmd {
                Cmd::KeyDown(c) => r.key(&c, true),
                Cmd::KeyUp(c) => r.key(&c, false),
                Cmd::Rescan => r.rescan(),
            }
        }
    });
    let r = rt.clone();
    let mut changed = host.changed.subscribe();
    tokio::spawn(async move {
        while let Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) = changed.recv().await {
            r.sync();
        }
    });
    rt.rescan();
    rt.sync();
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("odk-plug-{tag}-{}", std::process::id())).join("com.test.demo.sdPlugin");
        std::fs::create_dir_all(d.join("imgs")).unwrap();
        std::fs::write(d.join("imgs/key.png"), crate::render::encode_png(&image::RgbImage::new(4, 4))).unwrap();
        std::fs::write(
            d.join("manifest.json"),
            r#"{"Name":"Demo","Version":"1.0","CodePath":"bin/plugin.js","Category":"Demo Cat",
               "Actions":[{"UUID":"com.test.demo.count","Name":"Count","Icon":"imgs/key","States":[{"Image":"imgs/key"},{"Image":"imgs/key"}]},
                          {"UUID":"com.test.demo.dial","Name":"Dial","Controllers":["Encoder"]}]}"#,
        )
        .unwrap();
        d
    }

    #[test]
    fn scans_manifest() {
        let d = fixture("scan");
        let cat = Catalog::scan(d.parent().unwrap());
        assert_eq!(cat.plugins.len(), 1, "{:?}", cat.errors);
        let p = &cat.plugins[0];
        assert_eq!(p.uuid, "com.test.demo");
        assert_eq!(p.category, "Demo Cat");
        assert!(matches!(p.launch, Launch::Node(_)));
        assert_eq!(p.actions.len(), 1, "encoder-only action is hidden");
        let (_, a) = cat.action("com.test.demo.count").unwrap();
        assert!(a.icon.as_ref().unwrap().ends_with("imgs/key.png"));
        assert!(a.auto_states);
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
    }

    #[test]
    fn install_folder() {
        let d = fixture("install");
        let dst = d.parent().unwrap().join("installed");
        let got = install(&d, &dst).unwrap();
        assert!(got.join("manifest.json").is_file());
        assert_eq!(Catalog::scan(&dst).plugins.len(), 1);
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
    }

    #[test]
    fn refuses_protected() {
        let d = fixture("drm");
        let dst = d.parent().unwrap().join("installed");
        std::fs::create_dir_all(d.join("bin")).unwrap();
        let code = d.join("bin/plugin.js");
        std::fs::write(&code, "// 한글 ".repeat(1000)).unwrap();
        install(&d, &dst).unwrap();
        std::fs::write(&code, [0x91, 0x00, 0xff, 0x13]).unwrap();
        assert!(install(&d, &dst).unwrap_err().to_string().contains("copy-protected"));
        std::fs::write(d.join("manifest.json"), [0x91, 0x00, 0xff, 0x13]).unwrap();
        assert!(install(&d, &dst).unwrap_err().to_string().contains("copy-protected"));
        assert_eq!(Catalog::scan(&dst).plugins.len(), 1, "the working install stays");
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
    }

    #[test]
    fn origins() {
        let h = |o: &str| {
            let mut m = axum::http::HeaderMap::new();
            m.insert(axum::http::header::ORIGIN, o.parse().unwrap());
            browser_origin(&m)
        };
        assert_eq!(browser_origin(&axum::http::HeaderMap::new()), Ok(false));
        assert_eq!(h("http://127.0.0.1:7878"), Ok(true));
        assert_eq!(h("http://localhost:7878"), Ok(true));
        assert!(h("https://evil.example").is_err());
        assert!(h("http://127.0.0.1.evil.example").is_err());
        assert!(h("null").is_err());
    }

    #[test]
    fn rejects_path_uuid() {
        let d = fixture("uuid");
        let m = std::fs::read_to_string(d.join("manifest.json")).unwrap().replacen("\"Name\"", "\"UUID\":\"../../x\",\"Name\"", 1);
        std::fs::write(d.join("manifest.json"), m).unwrap();
        assert!(load_plugin(&d).is_err());
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
    }

    #[test]
    fn context_roundtrip() {
        assert_eq!(parse_context(&context("", 3, 14)), Some(("".into(), 3, 14)));
        assert_eq!(parse_context("nope"), None);
    }
}
