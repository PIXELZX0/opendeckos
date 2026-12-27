//! Elgato Marketplace: search its plugins, and pick up the file the user downloads from it.
//! Downloading needs the user's Marketplace account, so that part happens in their browser.
use anyhow::Context;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

const API: &str = "https://mp-gateway.elgato.com/products";
const PAGE: &str = "https://marketplace.elgato.com/product/";
const CDN: &str = "https://mp-cdn.elgato.com/";
/// Products per search page.
pub const LIMIT: usize = 24;

#[derive(Debug, Clone, PartialEq)]
pub struct Product {
    pub id: String,
    pub name: String,
    pub author: String,
    pub summary: String,
    /// "Free" or "4.95 EUR".
    pub price: String,
    /// "Mac", "Windows"; empty if not given.
    pub os: Vec<String>,
    /// Published when Elgato already required new plugins and updates to support its copy protection.
    pub likely_protected: bool,
    /// Its page on the Marketplace.
    pub url: String,
    icon: Option<String>,
}

#[derive(Deserialize)]
struct Results {
    count: usize,
    results: Vec<Raw>,
}

#[derive(Deserialize)]
struct Raw {
    id: String,
    name: String,
    slug: String,
    org_name: Option<String>,
    seo: Option<String>,
    app_icon_cdn: Option<String>,
    thumbnail_cdn: Option<String>,
    created_at: Option<String>,
    last_published: Option<String>,
    #[serde(default)]
    tagsets: Vec<Tags>,
    #[serde(default)]
    variants: Vec<Variant>,
}

#[derive(Deserialize)]
struct Tags {
    name: String,
    tags: Vec<String>,
}

#[derive(Deserialize)]
struct Variant {
    #[serde(default)]
    is_default: bool,
    #[serde(default)]
    is_free: bool,
    price: Option<Price>,
}

#[derive(Deserialize)]
struct Price {
    currency: String,
    unit_amount: i64,
    unit_amount_discounted: Option<i64>,
}

impl From<Raw> for Product {
    fn from(r: Raw) -> Product {
        let v = r.variants.iter().find(|v| v.is_default).or(r.variants.first());
        let price = match v {
            Some(v) if v.is_free => "Free".into(),
            Some(Variant { price: Some(p), .. }) => format!("{:.2} {}", p.unit_amount_discounted.unwrap_or(p.unit_amount) as f64 / 100., p.currency),
            _ => String::new(),
        };
        // Elgato requires this of new plugins since 2026-01-19 and of updates since 2026-02-19 (ISO dates sort as text).
        let likely_protected = r.created_at.as_deref() >= Some("2026-01-19") || r.last_published.as_deref() >= Some("2026-02-19");
        Product {
            price,
            likely_protected,
            url: format!("{PAGE}{}", percent_encoding::utf8_percent_encode(&r.slug, percent_encoding::CONTROLS)),
            os: r.tagsets.into_iter().find(|t| t.name == "OS").map(|t| t.tags).unwrap_or_default(),
            author: r.org_name.unwrap_or_default(),
            summary: r.seo.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" "),
            icon: r.app_icon_cdn.or(r.thumbnail_cdn).filter(|u| u.starts_with(CDN)),
            id: r.id,
            name: r.name,
        }
    }
}

impl Product {
    /// False when the plugin is only made for other systems.
    pub fn for_this_os(&self) -> bool {
        let here = if cfg!(target_os = "macos") { "Mac" } else if cfg!(windows) { "Windows" } else { "Linux" };
        self.os.is_empty() || self.os.iter().any(|o| o == here)
    }
}

fn curl() -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new("curl");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c.args(["-fsSL", "--globoff", "--proto", "=https", "--max-time", "20", "--max-filesize", "10000000"]);
    c
}

/// Plugins matching `query` (all if empty), most downloaded first, from number `offset` on; and how
/// many there are in all. Blocking.
pub fn search(query: &str, free_only: bool, offset: usize) -> anyhow::Result<(Vec<Product>, usize)> {
    let q = percent_encoding::utf8_percent_encode(query.trim(), percent_encoding::NON_ALPHANUMERIC);
    let mut url = format!("{API}?extension=plugins&ordering=-download_count&limit={LIMIT}&offset={offset}&search={q}");
    if free_only {
        url.push_str("&is_free=true");
    }
    let out = curl().arg("--url").arg(url).output().context("could not start curl")?;
    anyhow::ensure!(out.status.success(), "could not reach the Marketplace: {}", String::from_utf8_lossy(&out.stderr).trim());
    parse(&out.stdout)
}

fn parse(body: &[u8]) -> anyhow::Result<(Vec<Product>, usize)> {
    let r: Results = serde_json::from_slice(body).context("the Marketplace answered in an unknown format")?;
    Ok((r.results.into_iter().map(Into::into).collect(), r.count))
}

/// Small PNG icons of the products by id; those that fail are left out. Blocking.
pub fn icons(products: &[Product]) -> HashMap<String, Vec<u8>> {
    let mut out = HashMap::new();
    let mut c = curl();
    c.arg("--parallel");
    let dir = std::env::temp_dir().join(format!("opendeckos-market-{}-{:p}", std::process::id(), products));
    if std::fs::create_dir(&dir).is_err() {
        return out;
    }
    for (i, p) in products.iter().enumerate() {
        if let Some(url) = &p.icon {
            c.arg("-o").arg(dir.join(i.to_string())).arg("--url").arg(url);
        }
    }
    let _ = c.output();
    for (i, p) in products.iter().enumerate() {
        let img = std::fs::read(dir.join(i.to_string())).ok().and_then(|b| image::load_from_memory(&b).ok());
        if let Some(img) = img {
            let mut png = std::io::Cursor::new(vec![]);
            if img.resize_to_fill(96, 96, image::imageops::FilterType::Triangle).to_rgba8().write_to(&mut png, image::ImageFormat::Png).is_ok() {
                out.insert(p.id.clone(), png.into_inner());
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    out
}

/// The browser's usual download folder.
pub fn downloads_dir() -> Option<PathBuf> {
    #[cfg(not(any(target_os = "macos", windows)))]
    if let Ok(o) = Command::new("xdg-user-dir").arg("DOWNLOAD").output() {
        let p = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
        // It answers with the home folder when none is set up.
        if p.is_dir() && std::env::var_os("HOME").is_none_or(|h| p != Path::new(&h)) {
            return Some(p);
        }
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    Some(PathBuf::from(home).join("Downloads"))
}

type Stamp = (u64, Option<SystemTime>);

/// Notices plugin files that finish downloading after it was made.
pub struct Downloads {
    dir: PathBuf,
    known: HashMap<PathBuf, Stamp>,
    last: HashMap<PathBuf, Stamp>,
}

impl Downloads {
    pub fn new(dir: PathBuf) -> Self {
        let known = Self::list(&dir);
        Downloads { dir, last: known.clone(), known }
    }

    fn list(dir: &Path) -> HashMap<PathBuf, Stamp> {
        let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
        files
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("streamDeckPlugin")))
            .filter_map(|p| std::fs::metadata(&p).ok().filter(|m| m.is_file()).map(|m| (p, (m.len(), m.modified().ok()))))
            .collect()
    }

    /// Call about once a second: a new file is reported once it stopped growing (browsers may create it
    /// empty first).
    pub fn poll(&mut self) -> Option<PathBuf> {
        let now = Self::list(&self.dir);
        let done = now.iter().find(|(p, s)| s.0 > 0 && self.known.get(*p) != Some(*s) && self.last.get(*p) == Some(*s)).map(|(p, s)| (p.clone(), *s));
        self.last = now;
        let (path, stamp) = done?;
        self.known.insert(path.clone(), stamp);
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_products() {
        let body = r#"{"count":2,"next":null,"results":[
          {"id":"a","name":"Paid","slug":"paid-a","org_name":"Org","seo":"One\n  two","app_icon_cdn":"https://evil.example/x.png","thumbnail_cdn":null,
           "created_at":"2023-01-01T00:00:00Z","last_published":"2026-02-18T23:00:00Z","tagsets":[{"name":"OS","tags":["Mac"]}],
           "variants":[{"is_default":true,"is_free":false,"price":{"currency":"EUR","unit_amount":495,"unit_amount_discounted":null}}]},
          {"id":"b","name":"Free","slug":"free-b","org_name":null,"seo":null,"app_icon_cdn":null,"thumbnail_cdn":null,
           "created_at":"2023-01-01T00:00:00Z","last_published":"2026-02-19T00:00:00Z","variants":[{"is_default":true,"is_free":true,"price":null}]}]}"#;
        let (p, n) = parse(body.as_bytes()).unwrap();
        assert_eq!((n, p[0].price.as_str(), p[0].summary.as_str(), p[0].likely_protected, &p[0].icon), (2, "4.95 EUR", "One two", false, &None));
        assert_eq!((p[1].price.as_str(), p[1].likely_protected, p[1].for_this_os()), ("Free", true, true));
        assert_eq!(p[0].url, "https://marketplace.elgato.com/product/paid-a");
        assert!(parse(b"<html>").is_err());
    }
    #[test]
    fn notices_downloads() {
        let d = std::env::temp_dir().join(format!("opendeckos-dl-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("old.streamDeckPlugin"), "x").unwrap();
        let mut w = Downloads::new(d.clone());
        let new = d.join("new.streamDeckPlugin");
        std::fs::write(&new, "").unwrap();
        std::fs::write(d.join("other.zip"), "x").unwrap();
        assert_eq!((w.poll(), w.poll()), (None, None), "still empty");
        std::fs::write(&new, "abc").unwrap();
        assert_eq!((w.poll(), w.poll(), w.poll()), (None, Some(new), None));
        // The same name again, with other contents.
        std::fs::write(d.join("old.streamDeckPlugin"), "longer").unwrap();
        assert_eq!((w.poll(), w.poll()), (None, Some(d.join("old.streamDeckPlugin"))));
        std::fs::remove_dir_all(&d).unwrap();
    }
    /// Talks to the real Marketplace: cargo test -p opendeck-core -- --ignored live_market
    #[test]
    #[ignore]
    fn live_market() {
        let (p, n) = search("spotify", true, 0).unwrap();
        assert!(n >= p.len() && !p.is_empty() && p.iter().all(|p| p.price == "Free"));
        let i = icons(&p);
        println!("{n} found, {} icons of {}, {:?}", i.len(), p.len(), p[0]);
        assert!(i.len() * 2 > p.len());
        assert_ne!(search("", false, 0).unwrap().0, search("", false, LIMIT).unwrap().0);
    }
}
