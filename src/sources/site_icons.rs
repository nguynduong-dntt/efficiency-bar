//! A website's icon, from the browser's own favicon store, for media and
//! notifications that come from a browser without a picture of their own
//! (a Facebook video, a site that sends bare notifications). Otherwise those
//! would show the browser's icon.
//!
//! Chromium browsers (Brave, Chrome, Edge, Opera, Cốc Cốc, Vivaldi, …) keep
//! each profile's favicons, and its history (to find which site a page title
//! belongs to), in SQLite files they lock while running. They're opened
//! read-only without locking, nothing is written, and only the one matching
//! row is read. The browser a toast or media came from is searched first,
//! then every other Chromium profile on the PC, so browsers missing from the
//! list below still get their sites' icons.

use super::media::{Art, decode_bytes};
use super::sqlite::Db;
use crate::theme::color::Rgba;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Where a browser keeps its data.
#[derive(Clone, Copy)]
enum Base {
    /// %LOCALAPPDATA%
    Local,
    /// %APPDATA% (Opera)
    Roaming,
}

/// A word in the browser's app ID (lowercase, letters and digits only) →
/// its data folder. First match wins, so "operagx" comes before "opera".
const BROWSERS: &[(&str, Base, &str)] = &[
    ("brave", Base::Local, r"BraveSoftware\Brave-Browser\User Data"),
    ("msedge", Base::Local, r"Microsoft\Edge\User Data"),
    // Edge's per-site app IDs: "Microsoft.MicrosoftEdge.Stable_…!https://…".
    ("microsoftedge", Base::Local, r"Microsoft\Edge\User Data"),
    ("coccoc", Base::Local, r"CocCoc\Browser\User Data"),
    ("vivaldi", Base::Local, r"Vivaldi\User Data"),
    ("operagx", Base::Roaming, r"Opera Software\Opera GX Stable"),
    ("opera", Base::Roaming, r"Opera Software\Opera Stable"),
    ("chrome", Base::Local, r"Google\Chrome\User Data"),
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

/// Whether `aumid` is a browser we recognize.
pub fn is_browser(aumid: &str) -> bool {
    known_root(aumid).is_some()
}

/// The icon of the site at `host` ("www.facebook.com"), looking in
/// `profile` ("Default", "Profile 1") first when known.
pub fn for_host(aumid: &str, host: &str, profile: Option<&str>) -> Option<SiteArt> {
    cached(format!("host\u{1}{aumid}\u{1}{host}"), || {
        search_order(aumid, profile).iter().find_map(|p| icon_in(p, host))
    })
}

/// The icon of the site whose page has this title, e.g. "Facebook": what a
/// browser reports as the title of media from a page without media info.
pub fn for_title(aumid: &str, title: &str) -> Option<SiteArt> {
    if title.trim().is_empty() {
        return None;
    }
    cached(format!("title\u{1}{aumid}\u{1}{title}"), || {
        search_order(aumid, None).iter().find_map(|p| {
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

/// The sending browser's profiles (`preferred` first), then every other
/// Chromium profile on this PC.
fn search_order(aumid: &str, preferred: Option<&str>) -> Vec<PathBuf> {
    let mut order = known_root(aumid).map(|root| profiles(&root, preferred)).unwrap_or_default();
    for root in all_roots() {
        for p in profiles(&root, None) {
            if !order.contains(&p) {
                order.push(p);
            }
        }
    }
    order
}

fn known_root(aumid: &str) -> Option<PathBuf> {
    let id: String = aumid.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    let (_, base, dir) = BROWSERS.iter().find(|(word, _, _)| id.contains(word))?;
    let var = match base {
        Base::Local => "LOCALAPPDATA",
        Base::Roaming => "APPDATA",
    };
    Some(PathBuf::from(std::env::var_os(var)?).join(dir))
}

/// Folders that may hold Chromium profiles: `<app>\User Data` and
/// `<vendor>\<app>\User Data` under %LOCALAPPDATA%, and Opera-style
/// `<vendor>\<app>` under %APPDATA%.
fn all_roots() -> Vec<PathBuf> {
    let subdirs = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
    };
    let mut roots = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        // Packages holds thousands of Store app folders, none of them browsers.
        for app in subdirs(&local).into_iter().filter(|p| !p.ends_with("Packages")) {
            roots.push(app.join("User Data"));
            roots.extend(subdirs(&app).into_iter().map(|p| p.join("User Data")));
        }
    }
    if let Some(roaming) = std::env::var_os("APPDATA").map(PathBuf::from) {
        for vendor in subdirs(&roaming) {
            roots.extend(subdirs(&vendor).into_iter().filter(|p| p.join("Favicons").is_file()));
        }
    }
    roots.retain(|r| r.is_dir());
    roots.sort();
    roots
}

/// A browser's profile folders, `preferred` first: subfolders with a
/// favicon store ("Default", "Profile 1", …), or the folder itself (Opera).
fn profiles(root: &Path, preferred: Option<&str>) -> Vec<PathBuf> {
    let has_icons = |p: &Path| p.join("Favicons").is_file();
    let mut found = Vec::new();
    // Only a plain folder name: a toast can't point the search elsewhere.
    if let Some(p) = preferred.filter(|p| !p.is_empty() && !p.contains(['\\', '/', ':', '.'])) {
        found.push(root.join(p));
    }
    found.push(root.to_path_buf());
    let mut subs: Vec<PathBuf> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).collect();
    subs.sort(); // "Default" before "Profile 1", …
    for p in subs {
        if !found.contains(&p) {
            found.push(p);
        }
    }
    found.retain(|p| has_icons(p));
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
    fn recognizes_browsers_by_their_app_ids() {
        assert!(is_browser("Brave"));
        assert!(is_browser("MSEdge"));
        assert!(is_browser("Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!http://localhost:8765/"));
        assert!(is_browser("Chrome"));
        assert!(is_browser("CocCoc"));
        assert!(!is_browser("308046B0AF4A39CB")); // Firefox: no favicon store we read
        assert!(!is_browser("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"));
        // Opera GX isn't mistaken for Opera.
        let gx = known_root("Opera GX Stable").unwrap();
        assert!(gx.ends_with(r"Opera Software\Opera GX Stable"), "{gx:?}");
    }

    #[test]
    fn profiles_are_folders_with_a_favicon_store() {
        let dir = std::env::temp_dir().join(format!("island-profiles-{}", std::process::id()));
        for p in ["Default", "Profile 2", "Profile 1", "Crashpad", "System Profile"] {
            std::fs::create_dir_all(dir.join(p)).unwrap();
        }
        for p in ["Default", "Profile 2", "Profile 1"] {
            std::fs::write(dir.join(p).join("Favicons"), b"").unwrap();
        }
        let names = |v: Vec<PathBuf>| v.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(profiles(&dir, None)), ["Default", "Profile 1", "Profile 2"]);
        assert_eq!(names(profiles(&dir, Some("Profile 2"))), ["Profile 2", "Default", "Profile 1"]);
        // A made-up "profile" from a toast can't point outside the folder.
        assert_eq!(names(profiles(&dir, Some("..\\..\\Windows"))), ["Default", "Profile 1", "Profile 2"]);
        // Opera keeps its main profile in the folder itself.
        std::fs::write(dir.join("Favicons"), b"").unwrap();
        assert_eq!(profiles(&dir, None).first(), Some(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Manual check against this PC's browsers:
    /// `cargo test live_site_icons -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_site_icons() {
        let host = for_host("Brave", "www.facebook.com", Some("Default")).map(|(a, _)| (a.0.width(), a.0.data()[..4].to_vec()));
        let title = for_title("Brave", "Facebook").map(|(a, _)| (a.0.width(), a.0.data()[..4].to_vec()));
        // A browser this module doesn't know: found in another browser's profile.
        let unknown = for_host("Some.Unknown.Browser", "www.facebook.com", None).is_some();
        println!("LIVE: by host {host:?}, by title {title:?}, unknown browser found it: {unknown}");
        assert!(host.is_some() && title.is_some() && unknown);
    }
}
