use crate::profile::Action;

/// Outcome of running an action.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done,
    SwitchPage(usize),
    NextPage,
    PrevPage,
}

/// Only these schemes may be opened from a deck key.
pub fn url_allowed(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u.starts_with("https://") || u.starts_with("http://") || u.starts_with("mailto:")
}

pub fn run(action: &Action) -> anyhow::Result<Outcome> {
    match action {
        Action::OpenUrl { url: s } | Action::Hotkey { keys: s } | Action::Discord { keys: s, .. } | Action::Run { command: s } | Action::OpenApp { app: s } if s.trim().is_empty() => Ok(Outcome::Done),
        Action::OpenApp { app } => {
            open_app(app.trim())?;
            Ok(Outcome::Done)
        }
        Action::OpenUrl { url } => {
            anyhow::ensure!(url_allowed(url), "blocked URL scheme: {url}");
            open::that(url)?;
            Ok(Outcome::Done)
        }
        Action::Run { command } => {
            #[cfg(windows)]
            let mut c = std::process::Command::new("cmd");
            #[cfg(windows)]
            c.args(["/C", command]);
            #[cfg(not(windows))]
            let mut c = std::process::Command::new("sh");
            #[cfg(not(windows))]
            c.args(["-c", command]);
            c.spawn()?;
            Ok(Outcome::Done)
        }
        Action::Hotkey { keys } | Action::Discord { keys, .. } => {
            crate::hotkey::send(&crate::hotkey::parse(keys).map_err(anyhow::Error::msg)?)?;
            Ok(Outcome::Done)
        }
        Action::Page { page } => Ok(Outcome::SwitchPage(*page)),
        Action::NextPage | Action::PageIndicator => Ok(Outcome::NextPage),
        Action::PrevPage => Ok(Outcome::PrevPage),
        // Plugin actions are delivered to the plugin process by `Host::press`/`release`.
        // Profile switches, dials and brightness are done by `Host::press`, which knows the deck.
        Action::Plugin { .. } | Action::Brightness { .. } | Action::Dial { .. } | Action::SwitchProfile { .. } | Action::Clock | Action::Date | Action::None => Ok(Outcome::Done),
    }
}

fn open_app(app: &str) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    let mut c = {
        let mut c = std::process::Command::new("open");
        // A path or bundle name; "-a" finds apps by name like Spotlight does.
        if app.contains('/') { c.arg(app) } else { c.args(["-a", app]) };
        c
    };
    #[cfg(windows)]
    let mut c = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", app]);
        c
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut c = std::process::Command::new(app);
    c.spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn url_filter() {
        assert!(url_allowed("https://a.b"));
        assert!(url_allowed("mailto:x@y"));
        assert!(!url_allowed("file:///etc/passwd"));
        assert!(!url_allowed("javascript:alert(1)"));
    }
    #[test]
    fn page_switch() {
        assert_eq!(run(&Action::Page { page: 2 }).unwrap(), Outcome::SwitchPage(2));
    }
}
