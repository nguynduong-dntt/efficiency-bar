//! Notifications from other apps (browsers' web-push, chat apps, …), read
//! from Windows' own notification database:
//! `%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db`.
//!
//! That's a file in your own profile, opened read-only, so this needs no
//! package identity, no Developer Mode and no permission prompt. It also
//! holds each toast's full XML, which the WinRT listener API doesn't expose.
//! That XML includes the picture a toast shows: for a browser, the icon of
//! the site that sent it (Facebook, Gmail, …) instead of the browser's own.
//!
//! A worker thread sleeps on a change notification for the database's
//! folder (re-checking once a second in case one is missed), and forwards
//! toasts newer than the last one it saw.

use super::media::{Art, decode_bytes};
use super::sqlite::Db;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};
use tiny_skia::{IntSize, Pixmap};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP,
    ReleaseDC,
};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::Shell::{
    IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY, SIIGBF_ICONONLY,
    SIIGBF_RESIZETOFIT,
};
use windows::core::HSTRING;

/// The database, relative to `%LOCALAPPDATA%`.
const DB_DIR: &str = r"Microsoft\Windows\Notifications";
const DB_FILE: &str = "wpndatabase.db";
/// Re-check this often even without a change notification.
const CHECK_MS: u32 = 1000;
/// App icons are fetched at this size (physical pixels).
const ICON_PX: i32 = 96;
/// A site's toasts this close together are one event (see [`Bursts`]).
const BURST: Duration = Duration::from_secs(2);
/// Toast pictures bigger than this aren't icons; skip them.
const MAX_ICON_BYTES: u64 = 4 * 1024 * 1024;

/// The newest notification's position. `Order` only grows, so anything
/// above the last value we saw is new.
const LAST_ORDER: &str = "SELECT IFNULL(MAX([Order]), 0) FROM Notification";
const NEW_TOASTS: &str = "SELECT n.[Order], h.PrimaryId, n.Payload \
     FROM Notification n JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
     WHERE n.[Order] > ?1 AND n.Type = 'toast' ORDER BY n.[Order]";

/// One notification, ready to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// Source app, e.g. "Google Chrome", "Discord".
    pub app: String,
    /// The app's AppUserModelID, used to open it when the banner is clicked.
    pub aumid: String,
    pub title: String,
    pub body: String,
    pub icon: Option<Art>,
    /// When it arrived (wall clock, to match files it may refer to).
    pub received: SystemTime,
    /// How many notifications from this app this banner stands for (a fast
    /// chat shows its newest message with a count, instead of queueing).
    pub count: u32,
}

/// Start listening; each new notification is queued and `notify` is called.
pub fn spawn(notify: impl Fn() + Send + 'static) -> Receiver<Notice> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("island-notifications".into())
        .spawn(move || {
            if let Err(e) = worker(&tx, &notify) {
                crate::diag::log(&format!("notifications are off: {e}"));
            }
        })
        .expect("spawn notification thread");
    rx
}

fn worker(out: &Sender<Notice>, notify: &dyn Fn()) -> Result<(), String> {
    unsafe {
        // For the shell calls that look up app names and icons.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let dir = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(DB_DIR)).ok_or("LOCALAPPDATA isn't set")?;
    let db = Db::open_read_only(&dir.join(DB_FILE)).map_err(|e| format!("can't open the notification database: {e}"))?;
    // Don't replay what's already in the notification center at startup.
    let mut last = last_order(&db)?;

    let flags = FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
    let watch = unsafe { FindFirstChangeNotificationW(&HSTRING::from(dir.as_os_str()), false, flags) }.ok();
    crate::diag::log(if watch.is_some() {
        "listening for notifications"
    } else {
        "listening for notifications (checking once a second)"
    });

    let mut names = HashMap::new();
    let mut bursts = Bursts::default();
    let mut failing = false;
    loop {
        match watch {
            Some(handle) => unsafe {
                WaitForSingleObject(handle, CHECK_MS);
                let _ = FindNextChangeNotification(handle);
            },
            None => std::thread::sleep(Duration::from_millis(CHECK_MS as u64)),
        }
        // Windows may be mid-write, or the database may be rebuilt; a failed
        // check is retried on the next pass rather than ending the thread.
        match check(&db, &mut last, &mut names, &mut bursts, out, notify) {
            Ok(true) => failing = false,
            Ok(false) => return Ok(()), // the window is gone
            Err(e) if !failing => {
                crate::diag::log(&format!("couldn't read notifications ({e}); retrying"));
                failing = true;
            }
            Err(_) => {}
        }
    }
}

fn last_order(db: &Db) -> Result<i64, String> {
    let mut last = 0;
    db.query(LAST_ORDER, None, |r| last = r.int(0))?;
    Ok(last)
}

/// Forward toasts that arrived since `last`. `Ok(false)` once nobody is
/// listening any more.
fn check(
    db: &Db,
    last: &mut i64,
    names: &mut HashMap<String, String>,
    bursts: &mut Bursts,
    out: &Sender<Notice>,
    notify: &dyn Fn(),
) -> Result<bool, String> {
    let newest = last_order(db)?;
    if newest <= *last {
        // Nothing new (or the database was cleared and started over).
        *last = newest;
        return Ok(true);
    }
    let mut rows = Vec::new();
    db.query(NEW_TOASTS, Some(*last), |r| {
        rows.push((r.int(0), String::from_utf8_lossy(r.bytes(1)).into_owned(), r.bytes(2).to_vec()))
    })?;
    *last = newest;
    for (_, aumid, payload) in rows {
        let Some(toast) = parse_toast(&String::from_utf8_lossy(&payload)) else { continue };
        let id = shown_id(&aumid, toast.browser.as_deref());
        let app = names.entry(id.clone()).or_insert_with(|| app_name(&id)).clone();
        if let Some(site) = &toast.site {
            if bursts.repeat(&aumid, site, Instant::now()) {
                crate::diag::log(&format!("folded a second notification from {site} into the one just before it"));
                continue;
            }
        }
        let Some(notice) = read(&id, app, toast) else { continue };
        if out.send(notice).is_err() {
            return Ok(false);
        }
        notify();
    }
    Ok(true)
}

/// Sites often send two toasts at once for one event: Instagram follows a
/// message (with the sender's photo) with a generic "You have unseen
/// notifications". Keep the first of a site's toasts and drop any that
/// follow within [`BURST`]. Only browser toasts name a site, so separate
/// messages from chat apps are never merged.
#[derive(Default)]
struct Bursts {
    last: Option<(String, String, Instant)>,
}

impl Bursts {
    /// Whether this toast continues the previous one's burst.
    fn repeat(&mut self, aumid: &str, site: &str, now: Instant) -> bool {
        let repeat = self
            .last
            .as_ref()
            .is_some_and(|(a, s, at)| a == aumid && s == site && now.duration_since(*at) < BURST);
        if !repeat {
            self.last = Some((aumid.to_string(), site.to_string(), now));
        }
        repeat
    }
}

/// What a toast's XML says.
#[derive(Debug, PartialEq)]
struct Toast {
    /// The text lines to show. The site line is left out: the title
    /// already names the site.
    texts: Vec<String>,
    /// The site a browser toast came from ("www.instagram.com"): the line
    /// browsers mark as its attribution.
    site: Option<String>,
    /// The small picture next to the text, if it's a local file.
    icon: Option<PathBuf>,
    /// For a browser toast, the sending site's host and the browser profile
    /// it came from, to find the site's icon when the toast has none.
    host: Option<String>,
    profile: Option<String>,
    /// The sending browser's own app ID, from the same launch argument
    /// ("Brave", "MSEdge").
    browser: Option<String>,
}

fn parse_toast(xml: &str) -> Option<Toast> {
    let doc = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')).ok()?;
    let bindings: Vec<_> = doc.descendants().filter(|n| n.has_tag_name("binding")).collect();
    let binding = bindings
        .iter()
        .find(|b| b.attribute("template") == Some("ToastGeneric"))
        .or(bindings.first())?;
    let text_nodes: Vec<_> = binding.descendants().filter(|n| n.has_tag_name("text")).collect();
    let is_site = |n: &&roxmltree::Node| n.attribute("placement") == Some("attribution");
    let texts = text_nodes.iter().filter(|n| !is_site(n)).map(|n| n.text().unwrap_or_default().to_string()).collect();
    let site = text_nodes
        .iter()
        .find(is_site)
        .and_then(|n| n.text())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    let images: Vec<_> = binding.descendants().filter(|n| n.has_tag_name("image")).collect();
    // Modern toasts mark the icon; the old templates ("ToastImageAndText02",
    // …) have just the one picture.
    let legacy = binding.attribute("template").is_some_and(|t| t.starts_with("ToastImage"));
    let icon = images
        .iter()
        .find(|i| i.attribute("placement") == Some("appLogoOverride"))
        .or(if legacy { images.first() } else { None })
        .and_then(|i| local_path(i.attribute("src")?));
    // Chromium browsers put the profile and the site's address in the launch
    // argument: "0|0|Default|Brave|0|https://www.instagram.com/|…".
    let launch: Vec<&str> = doc.root_element().attribute("launch").unwrap_or_default().split('|').collect();
    let host = launch
        .iter()
        .find_map(|f| super::site_icons::host_of(f))
        .map(str::to_string)
        .or_else(|| site.clone());
    let field = |i: usize| launch.get(i).filter(|f| launch.len() > 5 && !f.is_empty()).map(|f| f.to_string());
    let (profile, browser) = (field(2), field(3));
    Some(Toast { texts, site, icon, host, profile, browser })
}

/// A toast image's `src` as a local file path. Web and package (`ms-appx:`)
/// images are skipped: there's nothing to fetch them from.
fn local_path(src: &str) -> Option<PathBuf> {
    let path = match src.strip_prefix("file:///") {
        Some(rest) => percent_decode(rest)?.replace('/', "\\"),
        None => src.to_string(),
    };
    let b = path.as_bytes();
    let absolute = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    absolute.then(|| PathBuf::from(path))
}

fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

fn read(aumid: &str, app: String, toast: Toast) -> Option<Notice> {
    let (title, body) = split_texts(&toast.texts, &app);
    // Browsers delete a toast's picture a few seconds after showing it, so
    // read it now. Without one, a browser toast gets its site's icon, and
    // anything else the app's own icon.
    let picture = toast.icon.as_deref().and_then(load_icon).or_else(|| {
        let host = toast.host.as_deref()?;
        super::site_icons::for_host(aumid, host, toast.profile.as_deref()).map(|(art, _)| art)
    });
    let icon = picture.clone().or_else(|| shell_icon(aumid));
    crate::diag::log(&format!(
        "notification from {app:?} ({aumid}): {} text line(s), {}",
        toast.texts.len(),
        match (&picture, &icon) {
            (Some(_), _) => "its own icon",
            (None, Some(_)) => "the app's icon",
            (None, None) => "no icon",
        }
    ));
    Some(Notice { app, aumid: aumid.to_string(), title, body, icon, received: SystemTime::now(), count: 1 })
}

fn load_icon(path: &Path) -> Option<Art> {
    if std::fs::metadata(path).ok()?.len() > MAX_ICON_BYTES {
        return None;
    }
    decode_bytes(&std::fs::read(path).ok()?).map(|(art, _)| art)
}

/// An app's name as the Start menu shows it ("Brave", "Discord"), or else
/// its ID.
fn app_name(aumid: &str) -> String {
    start_menu_name(aumid).unwrap_or_else(|| aumid.to_string())
}

/// The ID to name, draw and open a notification's app by. Usually its own,
/// but the Start menu doesn't list Edge's per-site IDs
/// ("Microsoft.MicrosoftEdge.Stable_…!https://…"), and Windows then hands
/// back a blank-page icon rather than failing. For those, use the browser ID
/// the toast's launch argument names ("MSEdge"), or the package's main app.
fn shown_id(aumid: &str, browser: Option<&str>) -> String {
    if start_menu_name(aumid).is_some() {
        return aumid.to_string();
    }
    browser
        .map(str::to_string)
        .into_iter()
        .chain(package_main_app(aumid))
        .find(|id| start_menu_name(id).is_some())
        .unwrap_or_else(|| aumid.to_string())
}

/// For a packaged app's ID ("<package family>!<app>"), the package's usual
/// main app, "<package family>!App".
fn package_main_app(aumid: &str) -> Option<String> {
    let (family, app) = aumid.split_once('!')?;
    (app != "App" && !family.is_empty()).then(|| format!("{family}!App"))
}

fn start_menu_name(aumid: &str) -> Option<String> {
    let name = unsafe {
        let path = HSTRING::from(format!("shell:AppsFolder\\{aumid}"));
        SHCreateItemFromParsingName::<_, _, IShellItem>(&path, None)
            .and_then(|item| item.GetDisplayName(SIGDN_NORMALDISPLAY))
            .ok()
            .map(|raw| {
                let name = raw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(raw.0 as *const _));
                name
            })
    };
    name.filter(|n| !n.is_empty())
}

/// An app's icon as the Start menu shows it, via `shell:AppsFolder\<AUMID>`.
/// Works for desktop apps (Discord, Brave, Chrome) and Store apps alike.
fn shell_icon(aumid: &str) -> Option<Art> {
    if aumid.is_empty() {
        return None;
    }
    unsafe {
        let path = HSTRING::from(format!("shell:AppsFolder\\{aumid}"));
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&path, None).ok()?;
        let size = SIZE { cx: ICON_PX, cy: ICON_PX };
        let bitmap = factory.GetImage(size, SIIGBF_RESIZETOFIT | SIIGBF_ICONONLY).ok()?;
        let pixels = bitmap_pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        let (w, h, bgra) = pixels?;
        Some(Art(Arc::new(bgra_to_pixmap(w, h, bgra)?)))
    }
}

/// Copy an HBITMAP's pixels out as top-down 32-bit BGRA.
unsafe fn bitmap_pixels(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut info as *mut BITMAP as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let rows = GetDIBits(dc, bitmap, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        (rows == h).then_some((w as u32, h as u32, buf))
    }
}

/// Premultiplied BGRA (as the shell returns icons) → a tiny-skia pixmap.
/// Bitmaps without any alpha are treated as opaque.
fn bgra_to_pixmap(w: u32, h: u32, mut px: Vec<u8>) -> Option<Pixmap> {
    let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
        if !has_alpha {
            p[3] = 255;
        }
    }
    Pixmap::from_vec(px, IntSize::from_wh(w, h)?)
}

/// A toast's text lines → (title, body). The first non-empty line is the
/// title (or the app name if there is none); the rest join into the body.
fn split_texts(texts: &[String], app: &str) -> (String, String) {
    let mut lines = texts.iter().map(|t| t.trim()).filter(|t| !t.is_empty());
    let title = lines.next().unwrap_or(app).to_string();
    let body = lines.collect::<Vec<_>>().join(" · ");
    (title, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn title_and_body_from_toast_lines() {
        assert_eq!(
            split_texts(&strings(&["New message", "Hey, are you free?", "discord.com"]), "Chrome"),
            ("New message".into(), "Hey, are you free? · discord.com".into())
        );
        assert_eq!(split_texts(&strings(&["Only a title"]), "Edge"), ("Only a title".into(), String::new()));
    }

    #[test]
    fn empty_toast_uses_app_name() {
        assert_eq!(split_texts(&strings(&["", "  "]), "Slack"), ("Slack".into(), String::new()));
    }

    /// The shape Chromium browsers (Brave, Chrome, Edge) send.
    const BROWSER_TOAST: &str = r#"<toast launch="0|0|Default|Brave|0|https://www.facebook.com/|p#1">
 <visual>
  <binding template="ToastGeneric">
   <text>Facebook</text>
   <text>Quynh Anh: hi &amp; bye</text>
   <text placement="attribution">facebook.com</text>
   <image placement="appLogoOverride" src="C:\Users\me\AppData\Local\Brave\Notification Resources\abc.tmp" hint-crop="none"/>
  </binding>
 </visual>
</toast>"#;

    #[test]
    fn browser_toasts_carry_the_site_icon() {
        let toast = parse_toast(BROWSER_TOAST).unwrap();
        // The site line isn't shown, only used to recognize the site.
        assert_eq!(toast.texts, strings(&["Facebook", "Quynh Anh: hi & bye"]));
        assert_eq!(toast.site.as_deref(), Some("facebook.com"));
        assert_eq!(toast.host.as_deref(), Some("www.facebook.com"));
        assert_eq!(toast.profile.as_deref(), Some("Default"));
        assert_eq!(toast.browser.as_deref(), Some("Brave"));
        assert_eq!(
            toast.icon,
            Some(PathBuf::from(r"C:\Users\me\AppData\Local\Brave\Notification Resources\abc.tmp"))
        );
    }

    #[test]
    fn only_the_icon_counts_and_only_local_files() {
        let hero = r#"<toast><visual><binding template="ToastGeneric"><text>Hi</text>
            <image placement="hero" src="C:\big.png"/></binding></visual></toast>"#;
        assert_eq!(parse_toast(hero).unwrap().icon, None);
        let web = r#"<toast><visual><binding template="ToastGeneric"><text>Hi</text>
            <image placement="appLogoOverride" src="https://example.com/a.png"/></binding></visual></toast>"#;
        assert_eq!(parse_toast(web).unwrap().icon, None);
        let legacy = r#"<toast><visual><binding template="ToastImageAndText02">
            <image id="1" src="file:///C:/Users/me/My%20Pics/a.png"/><text id="1">Hi</text></binding></visual></toast>"#;
        assert_eq!(parse_toast(legacy).unwrap().icon, Some(PathBuf::from(r"C:\Users\me\My Pics\a.png")));
        assert_eq!(parse_toast("not xml"), None);
    }

    #[test]
    fn reads_the_toast_picture_from_disk() {
        let dir = std::env::temp_dir().join(format!("island-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("icon.tmp");
        image::RgbaImage::from_pixel(16, 16, image::Rgba([24, 119, 242, 255])).save_with_format(&png, image::ImageFormat::Png).unwrap();
        let xml = format!(
            r#"<toast><visual><binding template="ToastGeneric"><text>Facebook</text><text>New message</text>
               <image placement="appLogoOverride" src="{}"/></binding></visual></toast>"#,
            png.display()
        );
        let notice = read("NoSuchApp.Test", "Brave".into(), parse_toast(&xml).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((notice.title.as_str(), notice.body.as_str()), ("Facebook", "New message"));
        let icon = notice.icon.expect("the toast's own picture");
        // Facebook blue, not the browser's icon.
        assert_eq!(&icon.0.data()[..3], &[24, 119, 242]);
    }

    #[test]
    fn a_deleted_picture_is_no_icon() {
        let xml = r#"<toast><visual><binding template="ToastGeneric"><text>Hi</text>
            <image placement="appLogoOverride" src="C:\no\such\file.tmp"/></binding></visual></toast>"#;
        assert_eq!(read("NoSuchApp.Test", "X".into(), parse_toast(xml).unwrap()).unwrap().icon, None);
    }

    #[test]
    fn a_sites_second_toast_at_once_is_dropped() {
        let mut b = Bursts::default();
        let t = Instant::now();
        assert!(!b.repeat("Brave", "www.instagram.com", t), "the message itself shows");
        assert!(b.repeat("Brave", "www.instagram.com", t + Duration::from_millis(30)), "the generic follow-up doesn't");
        // Another site, or the same site a while later, is its own event.
        assert!(!b.repeat("Brave", "www.facebook.com", t + Duration::from_millis(60)));
        assert!(!b.repeat("Brave", "www.facebook.com", t + Duration::from_secs(5)));
        // The same site through another browser isn't merged either.
        assert!(!b.repeat("Chrome", "www.facebook.com", t + Duration::from_millis(5100)));
    }

    #[test]
    fn toasts_without_a_site_line_name_no_site() {
        let xml = r#"<toast><visual><binding template="ToastGeneric"><text>Discord</text><text>hey</text></binding></visual></toast>"#;
        assert_eq!(parse_toast(xml).unwrap().site, None);
    }

    /// Manual check against this PC's real notification database: run with
    /// `cargo test live_toast -- --ignored --nocapture`, then show a toast
    /// within 20 seconds. A second toast within 3 seconds is reported too.
    #[test]
    #[ignore]
    fn live_toast() {
        let rx = spawn(|| {});
        let n = rx.recv_timeout(Duration::from_secs(20)).expect("no toast arrived");
        let icon = n.icon.map(|a| (a.0.width(), a.0.height(), a.0.data()[..4].to_vec()));
        println!("LIVE: app={:?} body={:?} icon={:?}", n.app, n.body, icon);
        if let Ok(more) = rx.recv_timeout(Duration::from_secs(3)) {
            println!("LIVE: a second one also arrived: {:?}", more.body);
        }
    }

    #[test]
    fn unlisted_package_ids_fall_back_to_the_main_app() {
        assert_eq!(
            package_main_app("Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!http://localhost:8765/").as_deref(),
            Some("Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!App")
        );
        assert_eq!(package_main_app("Microsoft.ScreenSketch_8wekyb3d8bbwe!App"), None);
        assert_eq!(package_main_app("Brave"), None);
    }

    /// Manual check of app names and icons from this PC's Start menu:
    /// `cargo test live_app_names -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_app_names() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let edge_site = "Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!http://localhost:8765/";
        for (id, browser) in [("Brave", Some("Brave")), (edge_site, Some("MSEdge")), (edge_site, None)] {
            let shown = shown_id(id, browser);
            println!("LIVE: {id} (browser {browser:?}) -> {shown:?}, {:?}, icon {}", app_name(&shown), shell_icon(&shown).is_some());
        }
    }

    #[test]
    fn shell_bitmaps_become_rgba() {
        // One premultiplied BGRA pixel (blue, half alpha) and one transparent.
        let pm = bgra_to_pixmap(2, 1, vec![128, 0, 0, 128, 0, 0, 0, 0]).unwrap();
        assert_eq!(&pm.data()[..4], &[0, 0, 128, 128]);
        // No alpha anywhere: treated as opaque.
        let pm = bgra_to_pixmap(1, 1, vec![10, 20, 30, 0]).unwrap();
        assert_eq!(pm.data(), &[30, 20, 10, 255]);
    }
}
