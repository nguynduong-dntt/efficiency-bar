//! A website's icon, from the browser's own favicon store, for media and
//! notifications that come from a browser without a picture of their own
//! (a Facebook video, a site that sends bare notifications). Otherwise those
//! would show the browser's icon.
//!
//! Chromium browsers (Brave, Chrome, Edge, Vivaldi) keep each profile's
//! favicons, and its history (to find which site a page title belongs to),
//! in SQLite files they lock while running. They're opened read-only without
//! locking, nothing is written, and only the one matching row is read.

use super::media::{Art, decode_bytes};
use super::sqlite::Db;
use crate::theme::color::Rgba;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// AppUserModelID prefix → the browser's data folder under %LOCALAPPDATA%.
const BROWSERS: &[(&str, &str)] = &[
    ("brave", r"BraveSoftware\Brave-Browser\User Data"),
    ("chrome", r"Google\Chrome\User Data"),
    ("msedge", r"Microsoft\Edge\User Data"),
    ("vivaldi", r"Vivaldi\User Data"),
];

/// The biggest icon stored for any page of a site.
const ICON_FOR_HOST: &str = "SELECT b.image_data FROM icon_mapping m \
     JOIN favicon_bitmaps b ON b.icon_id = m.icon_id \
     WHERE m.page_url LIKE 'https://' || ?1 || '/%' OR m.page_url LIKE 'http://' || ?1 || '/%' \
     ORDER BY b.width DESC LIMIT 1";
/// The page most recently visited with this title.
const URL_FOR_TITLE: &str = "SELECT url FROM urls WHERE title = ?1 ORDER BY last_visit_time DESC LIMIT 1";

/// Found icons, so repeated media updates don't re-read the browser's files.
const CACHE_MAX: usize = 64;

pub type SiteArt = (Art, Rgba);

/// Whether `aumid` is a browser whose favicons we know where to find.
pub fn is_browser(aumid: &str) -> bool {
    user_data(aumid).is_some()
}

/// The icon of the site at `host` ("www.facebook.com"), looking in
/// `profile` ("Default", "Profile 1") first when known.
pub fn for_host(aumid: &str, host: &str, profile: Option<&str>) -> Option<SiteArt> {
    cached(format!("host\u{1}{aumid}\u{1}{host}"), || {
        profiles(&user_data(aumid)?, profile).iter().find_map(|p| icon_in(p, host))
    })
}

/// The icon of the site whose page has this title, e.g. "Facebook": what a
/// browser reports as the title of media from a page without media info.
pub fn for_title(aumid: &str, title: &str) -> Option<SiteArt> {
    if title.trim().is_empty() {
        return None;
    }
    cached(format!("title\u{1}{aumid}\u{1}{title}"), || {
        profiles(&user_data(aumid)?, None).iter().find_map(|p| {
            let db = Db::open_unlocked(&p.join("History")).ok()?;
            let mut url = String::new();
            db.query_text(URL_FOR_TITLE, title, |r| url = String::from_utf8_lossy(r.bytes(0)).into_owned()).ok()?;
            icon_in(p, host_of(&url)?)
        })
    })
}

/// A URL's host: "https://www.facebook.com/watch?v=1" → "www.facebook.com".
pub fn host_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then_some(host)
}

fn icon_in(profile: &Path, host: &str) -> Option<SiteArt> {
    let db = Db::open_unlocked(&profile.join("Favicons")).ok()?;
    let mut png = Vec::new();
    db.query_text(ICON_FOR_HOST, host, |r| png = r.bytes(0).to_vec()).ok()?;
    decode_bytes(&png)
}

fn user_data(aumid: &str) -> Option<PathBuf> {
    let lower = aumid.to_ascii_lowercase();
    let (_, dir) = BROWSERS.iter().find(|(prefix, _)| lower.starts_with(prefix))?;
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(dir))
}

/// A browser's profile folders, `preferred` first.
fn profiles(user_data: &Path, preferred: Option<&str>) -> Vec<PathBuf> {
    let is_profile = |name: &str| name == "Default" || name.starts_with("Profile ");
    let mut found: Vec<PathBuf> = preferred.filter(|p| is_profile(p)).map(|p| user_data.join(p)).into_iter().collect();
    let mut others: Vec<PathBuf> = std::fs::read_dir(user_data)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(is_profile))
        .map(|e| e.path())
        .collect();
    others.sort(); // "Default" before "Profile 1", …
    for p in others {
        if !found.contains(&p) {
            found.push(p);
        }
    }
    found.retain(|p| p.is_dir());
    found
}

/// Only hits are kept: a site visited later should still be found then.
fn cached(key: String, find: impl FnOnce() -> Option<SiteArt>) -> Option<SiteArt> {
    static CACHE: OnceLock<Mutex<HashMap<String, SiteArt>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().ok()?.get(&key) {
        return Some(hit.clone());
    }
    let art = find()?;
    if let Ok(mut map) = cache.lock() {
        if map.len() >= CACHE_MAX {
            map.clear();
        }
        map.insert(key, art.clone());
    }
    Some(art)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_from_urls() {
        assert_eq!(host_of("https://www.facebook.com/watch?v=1"), Some("www.facebook.com"));
        assert_eq!(host_of("http://example.com"), Some("example.com"));
        assert_eq!(host_of("https://www.instagram.com/#x"), Some("www.instagram.com"));
        assert_eq!(host_of("chrome://settings"), None);
        assert_eq!(host_of("https:///"), None);
    }

    #[test]
    fn knows_chromium_browsers_only() {
        assert!(is_browser("Brave"));
        assert!(is_browser("MSEdge"));
        assert!(is_browser("Chrome"));
        assert!(!is_browser("308046B0AF4A39CB")); // Firefox: no favicon store we read
        assert!(!is_browser("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"));
    }

    #[test]
    fn profiles_in_order_with_the_preferred_one_first() {
        let dir = std::env::temp_dir().join(format!("island-profiles-{}", std::process::id()));
        for p in ["Default", "Profile 2", "Profile 1", "System Profile", "Crashpad"] {
            std::fs::create_dir_all(dir.join(p)).unwrap();
        }
        let names = |v: Vec<PathBuf>| v.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(profiles(&dir, None)), ["Default", "Profile 1", "Profile 2"]);
        assert_eq!(names(profiles(&dir, Some("Profile 2"))), ["Profile 2", "Default", "Profile 1"]);
        // A made-up "profile" from a toast can't point outside the folder.
        assert_eq!(names(profiles(&dir, Some("..\\..\\Windows"))), ["Default", "Profile 1", "Profile 2"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Manual check against this PC's browsers:
    /// `cargo test live_site_icons -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_site_icons() {
        let host = for_host("Brave", "www.facebook.com", Some("Default")).map(|(a, _)| (a.0.width(), a.0.data()[..4].to_vec()));
        let title = for_title("Brave", "Facebook").map(|(a, _)| (a.0.width(), a.0.data()[..4].to_vec()));
        println!("LIVE: by host {host:?}, by title {title:?}");
        assert!(host.is_some() && title.is_some());
    }
}
