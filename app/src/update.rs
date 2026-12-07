//! Self-update from GitHub releases: the release workflow attaches OpenDeckOS-macos.dmg and
//! OpenDeckOS-windows-x64.zip. The new build is downloaded and unpacked next to the installed one
//! while the app runs; a small detached script swaps it in once this process exits and relaunches it.
use std::path::{Path, PathBuf};
use std::process::Command;

const API: &str = "https://api.github.com/repos/PIXELZX0/opendeckos/releases/latest";
#[cfg(target_os = "macos")]
const ASSET: &str = "OpenDeckOS-macos.dmg";
#[cfg(windows)]
const ASSET: &str = "OpenDeckOS-windows-x64.zip";
#[cfg(not(any(target_os = "macos", windows)))]
const ASSET: &str = "";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    url: String,
}

/// Version of this build: the release tag CI passes in OPENDECK_VERSION, else the crate version.
pub fn current() -> &'static str {
    option_env!("OPENDECK_VERSION").filter(|v| !v.is_empty()).map(|v| v.trim_start_matches('v')).unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// "v1.2.10-beta" -> [1, 2, 10]
fn parse(v: &str) -> Vec<u64> {
    v.trim_start_matches('v').split('.').map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)).collect()
}

fn cmd(name: &str) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(name);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashes from a GUI app
    }
    c
}

fn run(c: &mut Command) -> Result<Vec<u8>, String> {
    let out = c.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Where the running app is installed: the .app bundle on macOS, the folder of "OpenDeck OS.exe" on Windows.
/// None for dev builds (cargo run), which must never replace themselves.
fn install_target() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    #[cfg(target_os = "macos")]
    {
        let app = exe.parent()?.parent()?.parent()?;
        (app.extension()? == "app").then(|| app.to_path_buf())
    }
    #[cfg(windows)]
    {
        (exe.file_name()? == "OpenDeck OS.exe").then(|| exe.parent().map(Path::to_path_buf)).flatten()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = exe;
        None
    }
}

/// The latest release if it is newer than this build and has an asset for this platform. Blocking.
#[cfg(any(target_os = "macos", windows))]
pub fn check() -> Option<Release> {
    install_target()?;
    let body = run(cmd("curl").args(["-fsSL", "-H", "Accept: application/vnd.github+json", API])).ok()?;
    let j: serde_json::Value = serde_json::from_slice(&body).ok()?;
    let tag = j["tag_name"].as_str()?;
    if j["draft"].as_bool() == Some(true) || j["prerelease"].as_bool() == Some(true) || parse(tag) <= parse(current()) {
        return None;
    }
    let url = j["assets"].as_array()?.iter().find(|a| a["name"] == ASSET)?["browser_download_url"].as_str()?;
    Some(Release { version: tag.trim_start_matches('v').to_string(), url: url.to_string() })
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn check() -> Option<Release> {
    None
}

/// Download and stage the release, then start the swap-and-relaunch script.
/// On Ok the caller must quit promptly: the script waits for this process to exit. Blocking.
pub fn install(rel: &Release) -> Result<(), String> {
    let target = install_target().ok_or("not running from an installed app")?;
    let tmp = std::env::temp_dir().join(format!("opendeckos-update-{}", rel.version));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let file = tmp.join(ASSET);
    run(cmd("curl").arg("-fsSL").arg("-o").arg(&file).arg(&rel.url)).map_err(|e| format!("download failed: {e}"))?;
    stage_and_swap(&file, &tmp, &target)
}

#[cfg(target_os = "macos")]
fn stage_and_swap(dmg: &Path, tmp: &Path, app: &Path) -> Result<(), String> {
    let mnt = tmp.join("mnt");
    let staged = app.with_extension("app.new");
    run(cmd("hdiutil").arg("attach").args(["-nobrowse", "-readonly", "-mountpoint"]).arg(&mnt).arg(dmg))?;
    let _ = std::fs::remove_dir_all(&staged);
    let copied = run(cmd("ditto").arg(mnt.join("OpenDeck OS.app")).arg(&staged));
    let _ = run(cmd("hdiutil").args(["detach", "-quiet"]).arg(&mnt));
    copied.map_err(|e| format!("could not copy the new app (is {} writable?): {e}", app.parent().unwrap_or(app).display()))?;
    // The download is only trusted if it is intact and, when this build is Developer ID signed, from the same team.
    let verified = run(cmd("codesign").args(["--verify", "--deep", "--strict"]).arg(&staged)).map_err(|e| format!("signature check failed: {e}"));
    let verified = verified.and_then(|_| match team(app) {
        Some(t) if team(&staged).as_deref() != Some(&t) => Err("the new app is signed by a different team".to_string()),
        _ => Ok(()),
    });
    if let Err(e) = verified {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(e);
    }
    let script = r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; rm -rf "$2" && mv "$3" "$2"; open "$2""#;
    cmd("/bin/sh").args(["-c", script, "sh", &std::process::id().to_string()]).arg(app).arg(&staged).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// Developer ID team of a signed app; None when ad hoc signed.
#[cfg(target_os = "macos")]
fn team(app: &Path) -> Option<String> {
    let out = cmd("codesign").args(["-dv", "--verbose=2"]).arg(app).output().ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    let t = text.lines().find_map(|l| l.strip_prefix("TeamIdentifier="))?.trim().to_string();
    (t != "not set").then_some(t)
}

#[cfg(windows)]
fn stage_and_swap(zip: &Path, tmp: &Path, dir: &Path) -> Result<(), String> {
    // Windows 10+ ships bsdtar, which reads zip files.
    run(cmd("tar").arg("-xf").arg(zip).arg("-C").arg(tmp)).map_err(|e| format!("unpack failed: {e}"))?;
    let src = tmp.join("OpenDeck OS");
    if !src.join("OpenDeck OS.exe").exists() {
        return Err("the download does not contain OpenDeck OS.exe".into());
    }
    let q = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "''"));
    let script = format!(
        "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; Copy-Item -Path {src} -Destination {dir} -Recurse -Force; Start-Process {exe}",
        pid = std::process::id(),
        src = q(&src.join("*")),
        dir = q(dir),
        exe = q(&dir.join("OpenDeck OS.exe")),
    );
    cmd("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn stage_and_swap(_: &Path, _: &Path, _: &Path) -> Result<(), String> {
    Err("self-update is not supported on this platform".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions_compare() {
        use super::parse;
        assert!(parse("v0.2.0") > parse("0.1.9"));
        assert!(parse("0.10.0") > parse("0.9.3"));
        assert!(parse("v1.0.0-beta") == parse("1.0.0"));
        assert!(parse("0.1.0") <= parse("0.1.0"));
    }
}
