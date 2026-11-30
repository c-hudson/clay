//! Pictures a game sends (Pueblo's `<img src>`, src/pueblo.rs), drawn in the output.
//!
//! The server puts a picture on a line of its own, its address in a link mark
//! (src/linkmark.rs). This GUI fetches it itself, from the address the game gave, the
//! first time its line is drawn - never for a line only counted or scrolled past - and
//! keeps the [`MAX_KEPT`] shown last. The shape is emoji.rs's: one fetch per address on
//! the tokio runtime, the decoding on a blocking thread, a generation that says when a
//! picture's look changed.
//!
//! What an address may be is `audio::picture_url_allowed`, the rule the server made the
//! mark by, asked again here; a redirect is followed only to an address the same rule
//! passes (`next_hop`), [`MAX_REDIRECTS`] times at most.
//!
//! How big a picture is drawn is `linkmark::picture_box`, the one rule every interface
//! has ([`place`]): until it is here the most rows it can take are kept for it, and one
//! that can't be had is its link, as on the console.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::RenderImage;

use crate::linkmark::{PICTURE_MAX_ROWS, PictureBox, picture_box};

/// The most pictures kept. Past it the one shown longest ago goes, and is fetched again
/// if its line is drawn again. One on screen is never dropped, so more than this stay
/// only while more than this are being drawn.
pub const MAX_KEPT: usize = 64;
/// A picture drawn this recently is on screen.
const IN_USE: Duration = Duration::from_secs(2);
/// Larger answers are refused.
const MAX_BYTES: usize = 8 << 20;
/// For the whole fetch, redirects included.
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REDIRECTS: usize = 5;
/// Decoder limits: a hostile or broken file must not exhaust memory.
const MAX_SIDE: u32 = 8192;
const MAX_DECODED: u64 = 128 << 20;
/// A picture is kept no bigger than it can be drawn: the widest pane and the tallest
/// sixteen rows any window has laid out, in device pixels, and this much again (a zoom
/// step or two, a wider window, without fetching it anew) - within these bounds, so the
/// GPU atlas never takes a huge texture. Drawn larger than it is kept, it is only softer.
const KEPT_HEADROOM: f32 = 1.5;
const KEPT_MIN: (u32, u32) = (1024, 512);
const KEPT_MAX: (u32, u32) = (4096, 2048);
/// A dropped picture waits this long, among at most this many, for the windows that drew
/// it to let go of their copies (its pixels are held meanwhile); a window that draws
/// nothing for longer keeps its copy until it closes.
const DROPPED_FOR: Duration = Duration::from_secs(10);
const DROPPED_KEPT: usize = 16;

/// A fetched picture, ready to paint.
pub struct Loaded {
    pub image: Arc<RenderImage>,
    /// The picture's own size, before it was reduced to what is kept: what the size rule
    /// goes by.
    pub natural: (u32, u32),
}

#[derive(Clone)]
pub enum Look {
    Loading,
    Ready(Arc<Loaded>),
    Failed,
}

/// Where a picture line stands in the output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// Not here yet: the rows a picture takes at most are kept for it, so a full-size
    /// one moves nothing when it arrives.
    Reserved,
    /// Drawn at this size, over these rows.
    Box(PictureBox),
}

impl Place {
    pub fn rows(&self) -> usize {
        match self {
            Place::Reserved => PICTURE_MAX_ROWS,
            Place::Box(b) => b.rows,
        }
    }
}

/// How a picture that stands as `look` (`None`: never drawn yet) is placed in
/// `avail_width` of a pane whose rows are `row_height`. `None`: it is drawn as its link,
/// an ordinary line - it failed, or there is no room for it at all.
pub fn place(look: Option<&Look>, avail_width: f32, row_height: f32) -> Option<Place> {
    if !(avail_width > 0.0 && row_height > 0.0) {
        return None;
    }
    match look {
        None | Some(Look::Loading) => Some(Place::Reserved),
        Some(Look::Ready(l)) => picture_box((l.natural.0 as f32, l.natural.1 as f32), avail_width, row_height).map(Place::Box),
        Some(Look::Failed) => None,
    }
}

struct Entry {
    look: Look,
    /// When it was last drawn (`shown`).
    used: Instant,
}

static CACHE: LazyLock<Mutex<HashMap<String, Entry>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Bumped whenever a picture's look changes (it arrived, it failed, it was dropped): a
/// picture line's rows and layout are only as good as the generation they were taken at
/// (`output::RowCount`, `Scroll::laid_line`) - read it before the look, never after.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

fn changed() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
    super::emoji::repaint();
}

/// How many pictures are kept (loaded, loading or failed), for `/info`.
pub fn cached_count() -> usize {
    CACHE.lock().map(|c| c.len()).unwrap_or(0)
}

/// How many pictures are still on their way (the offscreen snapshot waits for them).
#[cfg(feature = "native-gui-snapshot")]
pub fn pending() -> usize {
    CACHE.lock().unwrap().values().filter(|e| matches!(e.look, Look::Loading)).count()
}

/// How the picture at `url` stands, if it was ever drawn. Never starts a fetch: for
/// laying a line out and counting its rows.
pub fn peek(url: &str) -> Option<Look> {
    CACHE.lock().unwrap().get(url).map(|e| e.look.clone())
}

/// The picture at `url` is being drawn now: how it stands, its fetch started if this is
/// the first time (or it was dropped since).
pub fn shown(url: &str) -> Look {
    let now = Instant::now();
    let mut cache = CACHE.lock().unwrap();
    if let Some(e) = cache.get_mut(url) {
        e.used = now;
        return e.look.clone();
    }
    make_room(&mut cache, now);
    let runtime = super::emoji::runtime().filter(|_| crate::audio::picture_url_allowed(url));
    let Some(rt) = runtime else {
        // Its line was laid out with room kept for it: lay it out again, as its link.
        cache.insert(url.to_string(), Entry { look: Look::Failed, used: now });
        drop(cache);
        changed();
        return Look::Failed;
    };
    cache.insert(url.to_string(), Entry { look: Look::Loading, used: now });
    drop(cache);
    let url = url.to_string();
    let limit = kept_limit();
    rt.spawn(async move {
        let look = match fetch(&url).await {
            Ok(bytes) => match tokio::task::spawn_blocking(move || decode(&bytes, limit)).await {
                Ok(Ok(loaded)) => Look::Ready(Arc::new(loaded)),
                Ok(Err(e)) => {
                    crate::debug_log(crate::is_debug_enabled(), &format!("native-gui: picture {url}: {e}"));
                    Look::Failed
                }
                Err(_) => Look::Failed,
            },
            Err(e) => {
                crate::debug_log(crate::is_debug_enabled(), &format!("native-gui: picture {url}: {e}"));
                Look::Failed
            }
        };
        if let Some(e) = CACHE.lock().unwrap().get_mut(&url) {
            e.look = look;
        }
        changed();
    });
    Look::Loading
}

/// [`MAX_KEPT`] - or, in the offscreen harness's build, `CLAY_SNAPSHOT_PICTURES_KEPT`, so a
/// run with two pictures can see one dropped and fetched again.
fn max_kept() -> usize {
    #[cfg(feature = "native-gui-snapshot")]
    if let Some(n) = std::env::var("CLAY_SNAPSHOT_PICTURES_KEPT").ok().and_then(|n| n.parse().ok()) {
        return n;
    }
    MAX_KEPT
}

/// Before a picture is added: while there are [`MAX_KEPT`], the one drawn longest ago
/// goes - never one on its way, never one on screen.
fn make_room(cache: &mut HashMap<String, Entry>, now: Instant) {
    let mut dropped = false;
    let most = max_kept();
    while cache.len() >= most {
        let oldest = cache
            .iter()
            .filter(|(_, e)| !matches!(e.look, Look::Loading) && now.saturating_duration_since(e.used) > IN_USE)
            .min_by_key(|(_, e)| e.used)
            .map(|(url, _)| url.clone());
        let Some(url) = oldest else { break };
        if let Some(Entry { look: Look::Ready(l), .. }) = cache.remove(&url) {
            let serial = DROP_SERIAL.fetch_add(1, Ordering::Relaxed) + 1;
            let mut list = DROPPED.lock().unwrap();
            list.retain(|(_, at, _)| now.saturating_duration_since(*at) <= DROPPED_FOR);
            list.push((serial, now, l.image.clone()));
            let over = list.len().saturating_sub(DROPPED_KEPT);
            list.drain(..over);
        }
        dropped = true;
    }
    if dropped {
        // A line laid out with one of them keeps its room; drawn again, it asks again.
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

/// Pictures dropped from memory, each with its number and when: a window that drew one
/// still has it in its GPU atlas until it lets go (`forget_dropped`).
static DROPPED: Mutex<Vec<(u64, Instant, Arc<RenderImage>)>> = Mutex::new(Vec::new());
static DROP_SERIAL: AtomicU64 = AtomicU64::new(0);

/// Let go of this window's atlas tiles for the pictures dropped since `mark` (the last
/// number this pane saw; each output pane keeps its own). Costs one load when nothing
/// was dropped.
pub fn forget_dropped(window: &mut gpui::Window, mark: &mut u64) {
    let latest = DROP_SERIAL.load(Ordering::Relaxed);
    if latest == *mark {
        return;
    }
    let gone: Vec<Arc<RenderImage>> = {
        let mut list = DROPPED.lock().unwrap();
        let gone = list.iter().filter(|(n, ..)| *n > *mark).map(|(.., image)| image.clone()).collect();
        let now = Instant::now();
        list.retain(|(_, at, _)| now.saturating_duration_since(*at) <= DROPPED_FOR);
        gone
    };
    *mark = latest;
    for image in gone {
        let _ = window.drop_image(image);
    }
}

static NEED_W: AtomicU32 = AtomicU32::new(0);
static NEED_H: AtomicU32 = AtomicU32::new(0);

/// A pane was laid out `width` wide with rows `row_height` tall, at the window's `scale`:
/// the most a picture has to be kept at grows to it (`kept_limit`).
pub fn note_view(width: f32, row_height: f32, scale: f32) {
    let w = (width * scale).ceil().max(0.0) as u32;
    let h = (row_height * PICTURE_MAX_ROWS as f32 * scale).ceil().max(0.0) as u32;
    NEED_W.fetch_max(w, Ordering::Relaxed);
    NEED_H.fetch_max(h, Ordering::Relaxed);
}

/// The size a fetched picture is reduced to fit, in its own pixels.
fn kept_limit() -> (u32, u32) {
    let grow = |need: &AtomicU32, min: u32, max: u32| ((need.load(Ordering::Relaxed) as f32 * KEPT_HEADROOM) as u32).clamp(min, max);
    (grow(&NEED_W, KEPT_MIN.0, KEPT_MAX.0), grow(&NEED_H, KEPT_MIN.1, KEPT_MAX.1))
}

/// The first address: one the game may name.
fn first_hop(url: &str) -> Result<url::Url, String> {
    if !crate::audio::picture_url_allowed(url) {
        return Err("not an address a picture may come from".into());
    }
    url::Url::parse(url).map_err(|e| e.to_string())
}

/// Where a redirect from `from` goes, when `taken` were followed before it: nowhere past
/// [`MAX_REDIRECTS`], and nowhere the first address could not have been - a public host
/// must not send the fetch on to one inside the user's own network.
fn next_hop(from: &url::Url, location: &str, taken: usize) -> Result<url::Url, String> {
    if taken >= MAX_REDIRECTS {
        return Err("too many redirects".into());
    }
    let to = from.join(location).map_err(|e| e.to_string())?;
    crate::audio::media_url_host_allowed(&to).map_err(|why| format!("redirected to {}: {why}", to.host_str().unwrap_or("?")))?;
    Ok(to)
}

async fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let first = first_hop(url)?;
    #[cfg(feature = "native-gui-snapshot")]
    if let Some(found) = stand_in(&first).await {
        return found;
    }
    tokio::time::timeout(FETCH_TIMEOUT, fetch_hops(first)).await.map_err(|_| "timed out".to_string())?
}

/// `CLAY_SNAPSHOT_PICTURES=<dir>`, in the offscreen harness's build only: a picture at
/// the host `pictures.test` is the file of that name in `<dir>`, read in place of the
/// network (a missing file is a picture that can't be had), after
/// `CLAY_SNAPSHOT_PICTURE_DELAY` milliseconds if that is set (to see the room kept for one
/// on its way). The address is checked first as any is, and everything after the fetch -
/// the size cap, the decoder's limits, the reduction - is the real path's.
#[cfg(feature = "native-gui-snapshot")]
async fn stand_in(url: &url::Url) -> Option<Result<Vec<u8>, String>> {
    let dir = std::env::var_os("CLAY_SNAPSHOT_PICTURES")?;
    if url.host_str() != Some("pictures.test") {
        return None;
    }
    if let Some(ms) = std::env::var("CLAY_SNAPSHOT_PICTURE_DELAY").ok().and_then(|ms| ms.parse().ok()) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
    let name = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or("");
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return Some(Err("no such stand-in picture".into()));
    }
    Some(match std::fs::read(std::path::Path::new(&dir).join(name)) {
        Ok(bytes) if bytes.len() > MAX_BYTES => Err("too large".into()),
        Ok(bytes) => Ok(bytes),
        Err(e) => Err(e.to_string()),
    })
}

async fn fetch_hops(first: url::Url) -> Result<Vec<u8>, String> {
    // reqwest follows nothing by itself: every hop is checked here before it is asked
    // for. No client at all rather than one with the default policy.
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(FETCH_TIMEOUT).build().ok())
        .as_ref()
        .ok_or("no HTTP client")?;
    let mut at = first;
    for taken in 0..=MAX_REDIRECTS {
        let mut resp = client.get(at.clone()).send().await.map_err(|e| e.to_string())?;
        let status = resp.status();
        if status.is_redirection() {
            let location = resp.headers().get(reqwest::header::LOCATION).and_then(|l| l.to_str().ok()).ok_or("a redirect to nowhere")?;
            at = next_hop(&at, location, taken)?;
            continue;
        }
        if !status.is_success() {
            return Err(format!("HTTP {status}"));
        }
        if resp.content_length().is_some_and(|n| n > MAX_BYTES as u64) {
            return Err("too large".into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
            if bytes.len() + chunk.len() > MAX_BYTES {
                return Err("too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        return Ok(bytes);
    }
    Err("too many redirects".into())
}

/// PNG, JPEG, GIF or WebP (by content, not by the address's ending) into one of GPUI's
/// BGRA frames, turned as its Exif says and reduced to fit `limit`. An animated picture
/// is its first frame.
fn decode(bytes: &[u8], limit: (u32, u32)) -> Result<Loaded, String> {
    use image::{DynamicImage, ImageDecoder, ImageFormat, Limits};
    let format = image::guess_format(bytes).map_err(|e| e.to_string())?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP) {
        return Err(format!("{format:?} pictures are not drawn"));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODED);
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err("empty image".into());
    }
    if w > MAX_SIDE || h > MAX_SIDE || decoder.total_bytes() > MAX_DECODED {
        return Err(format!("{w}x{h} is too large"));
    }
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    image.apply_orientation(orientation);
    let natural = (image.width(), image.height());
    if natural.0 > limit.0 || natural.1 > limit.1 {
        image = image.resize(limit.0.max(1), limit.1.max(1), image::imageops::FilterType::Triangle);
    }
    let mut pixels = image.into_rgba8();
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2); // RGBA -> BGRA, as GPUI's atlas takes it
    }
    Ok(Loaded { image: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])), natural })
}

/// A picture as it stands, put there by a test.
#[cfg(test)]
pub(super) fn set_for_test(url: &str, look: Look) {
    CACHE.lock().unwrap().insert(url.to_string(), Entry { look, used: Instant::now() });
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// A loaded picture of that size (no pixels), for a test.
#[cfg(test)]
pub(super) fn loaded_for_test(natural: (u32, u32)) -> Look {
    Look::Ready(Arc::new(Loaded { image: Arc::new(RenderImage::new(Vec::<image::Frame>::new())), natural }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(w, h, image::Rgba([255, 0, 0, 255])).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn a_picture_comes_only_from_an_address_the_game_may_name() {
        assert!(first_hop("https://example.com/a.png").is_ok());
        assert!(first_hop("http://example.com/a.png").is_ok());
        for no in [
            "http://127.0.0.1/a.png",
            "http://192.168.1.1/a.png",
            "http://10.0.0.8:8080/a.png",
            "http://169.254.169.254/latest/meta-data",
            "http://[::1]/a.png",
            "http://[fd00::1]/a.png",
            "file:///etc/passwd",
            "ftp://example.com/a.png",
            "data:image/png;base64,AAAA",
            "not an address",
        ] {
            assert!(first_hop(no).is_err(), "{no}");
        }
    }

    #[test]
    fn a_redirect_is_followed_only_where_the_first_address_could_have_been() {
        let from = url::Url::parse("https://example.com/pics/a.png").unwrap();
        assert_eq!(next_hop(&from, "https://cdn.example.net/a.png", 0).unwrap().as_str(), "https://cdn.example.net/a.png");
        // A relative one stays on the host.
        assert_eq!(next_hop(&from, "b.png", 0).unwrap().as_str(), "https://example.com/pics/b.png");
        assert_eq!(next_hop(&from, "/c.png", 4).unwrap().as_str(), "https://example.com/c.png");
        // Into the user's own network, or out of the web: never.
        for no in ["http://127.0.0.1:8080/admin", "http://192.168.0.1/reboot.cgi", "http://169.254.169.254/", "http://[::1]/x", "file:///etc/passwd", "//10.1.2.3/x"] {
            assert!(next_hop(&from, no, 0).is_err(), "{no}");
        }
        // The sixth is one too many, wherever it goes.
        assert!(next_hop(&from, "https://cdn.example.net/a.png", MAX_REDIRECTS).is_err());
    }

    #[test]
    fn pictures_decode_to_bgra_at_their_own_size() {
        let l = decode(&png(6, 3), (1024, 512)).unwrap();
        assert_eq!(l.natural, (6, 3));
        assert_eq!(l.image.frame_count(), 1);
        assert_eq!(l.image.size(0), gpui::size(gpui::DevicePixels(6), gpui::DevicePixels(3)));
        assert_eq!(&l.image.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
        assert!(decode(b"not an image", (1024, 512)).is_err());
        // A JPEG and a WebP too (Clay's own `image` features, not GPUI's).
        for format in [image::ImageFormat::Jpeg, image::ImageFormat::WebP] {
            let mut out = Vec::new();
            image::RgbImage::from_pixel(8, 4, image::Rgb([0, 0, 255])).write_to(&mut Cursor::new(&mut out), format).unwrap();
            let l = decode(&out, (1024, 512)).unwrap_or_else(|e| panic!("{format:?}: {e}"));
            assert_eq!(l.natural, (8, 4), "{format:?}");
        }
    }

    #[test]
    fn an_animated_picture_is_its_first_frame() {
        let mut gif = Vec::new();
        {
            let frame = |rgb: [u8; 3]| image::Frame::new(image::RgbaImage::from_pixel(4, 2, image::Rgba([rgb[0], rgb[1], rgb[2], 255])));
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            encoder.encode_frames([frame([255, 0, 0]), frame([0, 0, 255])]).unwrap();
        }
        let l = decode(&gif, (1024, 512)).unwrap();
        assert_eq!(l.natural, (4, 2));
        assert_eq!(l.image.frame_count(), 1);
        // The red frame, as BGRA.
        let px = &l.image.as_bytes(0).unwrap()[..4];
        assert!(px[0] < 40 && px[2] > 215, "{px:?}");
    }

    /// A loopback HTTP server for one test: each connection gets the next of `answers`
    /// (a whole response, written as it is) once its request has come; `hits` counts them.
    fn serve(answers: Vec<Vec<u8>>, hits: Arc<AtomicU32>) -> u16 {
        use std::io::{Read, Write};
        let port = crate::testserver::free_port();
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        std::thread::spawn(move || {
            for answer in answers {
                let Ok((mut stream, _)) = listener.accept() else { return };
                hits.fetch_add(1, Ordering::Relaxed);
                let (mut request, mut buf) = (Vec::new(), [0u8; 2048]);
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(n) if n > 0 => request.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let _ = stream.write_all(&answer);
            }
        });
        port
    }

    fn answer(head: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n").into_bytes();
        out.extend_from_slice(body);
        out
    }

    /// The fetch itself, against servers on loopback (`fetch_hops` is handed their
    /// addresses directly: `fetch` would refuse them before a byte went out). What matters
    /// most: a redirect is never followed by the HTTP client on its own - the server it
    /// points at hears nothing.
    #[test]
    fn the_fetch_follows_no_redirect_it_has_not_checked_and_takes_no_more_than_its_cap() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let get = |port: u16| rt.block_on(fetch_hops(url::Url::parse(&format!("http://127.0.0.1:{port}/a.png")).unwrap()));
        let none = || Arc::new(AtomicU32::new(0));

        // A picture, as sent.
        let picture = png(5, 4);
        let port = serve(vec![answer(&format!("200 OK\r\nContent-Length: {}", picture.len()), &picture)], none());
        assert_eq!(get(port).unwrap(), picture);

        // A redirect into the user's own network: refused, and never asked for.
        let inside = none();
        let target = serve(vec![answer("200 OK\r\nContent-Length: 2", b"no")], inside.clone());
        let port = serve(vec![answer(&format!("302 Found\r\nLocation: http://127.0.0.1:{target}/admin\r\nContent-Length: 0"), b"")], none());
        let refused = get(port).unwrap_err();
        assert!(refused.contains("redirected to 127.0.0.1"), "{refused}");
        // ...nor one that only names a path on the same (loopback) host.
        let port = serve(vec![answer("301 Moved\r\nLocation: /elsewhere.png\r\nContent-Length: 0", b"")], none());
        assert!(get(port).is_err());
        assert_eq!(inside.load(Ordering::Relaxed), 0, "the redirect's target heard nothing");

        // Not a picture's answer.
        let port = serve(vec![answer("404 Not Found\r\nContent-Length: 0", b"")], none());
        assert_eq!(get(port).unwrap_err(), "HTTP 404 Not Found");

        // Too large: said up front, or only found out as it comes.
        let port = serve(vec![answer(&format!("200 OK\r\nContent-Length: {}", MAX_BYTES + 1), b"x")], none());
        assert_eq!(get(port).unwrap_err(), "too large");
        let port = serve(vec![answer("200 OK", &vec![b'x'; MAX_BYTES + 1])], none());
        assert_eq!(get(port).unwrap_err(), "too large");
    }

    #[test]
    fn a_big_picture_is_kept_reduced_and_placed_by_its_own_size() {
        // 2000x1000 into a 500x500 limit: kept 500x250, its natural size remembered.
        let l = decode(&png(2000, 1000), (500, 500)).unwrap();
        assert_eq!(l.natural, (2000, 1000));
        assert_eq!(l.image.size(0), gpui::size(gpui::DevicePixels(500), gpui::DevicePixels(250)));
        // Placed by the natural size: 800 wide fits it at 800x400, cut to 16 rows of 20.
        let look = Look::Ready(Arc::new(l));
        let Some(Place::Box(b)) = place(Some(&look), 800.0, 20.0) else { panic!("a box") };
        assert_eq!((b.width, b.height, b.rows), (640.0, 320.0, 16));
        // One past the decoder's limits is refused, not decoded.
        assert!(decode(&png(MAX_SIDE + 1, 1), (500, 500)).is_err());
    }

    #[test]
    fn room_is_kept_until_a_picture_is_here_and_a_failed_one_is_its_link() {
        assert_eq!(place(None, 800.0, 16.0), Some(Place::Reserved));
        assert_eq!(place(Some(&Look::Loading), 800.0, 16.0), Some(Place::Reserved));
        assert_eq!(Place::Reserved.rows(), PICTURE_MAX_ROWS);
        assert_eq!(place(Some(&Look::Failed), 800.0, 16.0), None);
        let small = loaded_for_test((64, 40));
        assert_eq!(place(Some(&small), 800.0, 16.0).map(|p| p.rows()), Some(3));
        // No room beside the prefix: the link.
        assert_eq!(place(Some(&small), 0.0, 16.0), None);
        assert_eq!(place(None, -4.0, 16.0), None);
    }

    #[test]
    fn the_oldest_goes_when_there_are_too_many_but_never_one_on_screen() {
        let now = Instant::now();
        let long_ago = now - Duration::from_secs(60);
        let mut cache: HashMap<String, Entry> = HashMap::new();
        for i in 0..MAX_KEPT {
            // Entry 0 was drawn longest ago; entry 1 is still loading; entry 2 is on screen.
            let used = match i {
                2 => now,
                _ => long_ago + Duration::from_millis(i as u64),
            };
            let look = if i == 1 { Look::Loading } else { Look::Failed };
            cache.insert(format!("https://example.com/{i}.png"), Entry { look, used });
        }
        make_room(&mut cache, now);
        assert_eq!(cache.len(), MAX_KEPT - 1);
        assert!(!cache.contains_key("https://example.com/0.png"), "the one drawn longest ago went");
        // All of them on screen: none goes, however many there are.
        for e in cache.values_mut() {
            e.used = now;
        }
        cache.insert("https://example.com/new.png".into(), Entry { look: Look::Failed, used: now });
        make_room(&mut cache, now);
        assert_eq!(cache.len(), MAX_KEPT);
    }

    #[test]
    fn the_kept_size_follows_the_largest_view_within_its_bounds() {
        // (Shared with whatever else lays out in this process: only what always holds.)
        let (w, h) = kept_limit();
        assert!(w >= KEPT_MIN.0 && h >= KEPT_MIN.1 && w <= KEPT_MAX.0 && h <= KEPT_MAX.1);
        note_view(100_000.0, 10_000.0, 2.0);
        assert_eq!(kept_limit(), KEPT_MAX);
    }
}
