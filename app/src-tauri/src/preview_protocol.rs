//! The `preview:` protocol, by which the window is served the file of an open preview and nothing else, and where the window may go.
//!
//! What a preview shows was written by anybody, and a protocol of the app counts as a part of the app: so a file is served with a type
//! that is fixed by how it is shown, never as a page, and under a policy that lets nothing in it run.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use tauri::http::{Method, Request, Response, StatusCode, header};
use tauri::{Config, Manager, Runtime, Url};

use crate::backend::Backend;
use crate::preview::PreviewKind;

/// The scheme previews are served under.
pub const SCHEME: &str = "preview";

/// The most bytes one answer to a range request holds.
const MOST: u64 = 1_000 * 1024;

/// What is allowed to a previewed file that is opened as a document: nothing. A PDF goes without, because the system's viewer draws nothing in a sandbox.
const POLICY: &str = "default-src 'none'; sandbox";

/// The type a file called `name` that is shown as `kind` is served with; `None` when it is not shown.
fn type_of(kind: PreviewKind, name: &str) -> Option<&'static str> {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase())
        .unwrap_or_default();
    match kind {
        PreviewKind::Image => Some(match extension.as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "heic" => "image/heic",
            "heif" => "image/heif",
            "bmp" => "image/bmp",
            "tiff" => "image/tiff",
            "svg" => "image/svg+xml",
            _ => "image/png",
        }),
        PreviewKind::Pdf => Some("application/pdf"),
        PreviewKind::Text => Some("text/plain; charset=utf-8"),
        PreviewKind::Audio => Some(match extension.as_str() {
            "m4a" => "audio/mp4",
            "aac" => "audio/aac",
            "wav" => "audio/wav",
            "flac" => "audio/flac",
            _ => "audio/mpeg",
        }),
        PreviewKind::Video => Some(match extension.as_str() {
            "mov" => "video/quicktime",
            _ => "video/mp4",
        }),
        PreviewKind::Other => None,
    }
}

/// The first and last byte that the `Range` header `value` asks of a file of `size` bytes, cut to `MOST`; `None` when it asks for none of them.
fn range_of(value: &str, size: u64) -> Option<(u64, u64)> {
    let (from, to) = value.strip_prefix("bytes=")?.split_once('-')?;
    let last = size.checked_sub(1)?;
    let (from, to) = match (from, to) {
        ("", count) => (size.saturating_sub(count.parse().ok()?), last),
        (from, "") => (from.parse().ok()?, last),
        (from, to) => (from.parse().ok()?, to.parse::<u64>().ok()?.min(last)),
    };
    (from <= to && from <= last).then(|| (from, to.min(from.saturating_add(MOST - 1))))
}

/// The bytes `from` to `to` of the file at `path`.
fn read(path: &Path, from: u64, to: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.take(to - from + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Answers `request` for the preview it names, for the window whose pages come from `own`.
pub fn answer(backend: &Backend, request: &Request<Vec<u8>>, own: &Url) -> Response<Vec<u8>> {
    let refused = |status| {
        Response::builder()
            .status(status)
            .body(Vec::new())
            .expect("a status alone is a valid answer")
    };
    let shown = backend
        .shown_preview(request.uri().path().trim_start_matches('/'))
        .and_then(|(path, kind)| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some((type_of(kind, &name)?, path, kind))
        });
    let Some((content_type, path, kind)) = shown else {
        return refused(StatusCode::NOT_FOUND);
    };
    let Ok(size) = std::fs::metadata(&path).map(|metadata| metadata.len()) else {
        return refused(StatusCode::NOT_FOUND);
    };
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            format!("{}://{}", own.scheme(), own.authority()),
        );
    if kind != PreviewKind::Pdf {
        response = response.header(header::CONTENT_SECURITY_POLICY, POLICY);
    }
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|range| range.to_str().ok());
    let (status, from, to) = match range {
        None => (StatusCode::OK, 0, size.saturating_sub(1)),
        Some(range) => match range_of(range, size) {
            Some((from, to)) => (StatusCode::PARTIAL_CONTENT, from, to),
            None => return refused(StatusCode::RANGE_NOT_SATISFIABLE),
        },
    };
    let length = if size == 0 { 0 } else { to - from + 1 };
    let body = if request.method() == Method::HEAD || size == 0 {
        Vec::new()
    } else {
        match read(&path, from, to) {
            Ok(bytes) => bytes,
            Err(_) => return refused(StatusCode::NOT_FOUND),
        }
    };
    if status == StatusCode::PARTIAL_CONTENT {
        response = response.header(header::CONTENT_RANGE, format!("bytes {from}-{to}/{size}"));
    }
    response
        .status(status)
        .header(header::CONTENT_LENGTH, length)
        .body(body)
        .expect("every header is made of plain text")
}

/// The address of the window's own pages: the dev server's while developing, the app's own protocol otherwise.
pub fn own_address(config: &Config) -> Url {
    config
        .build
        .dev_url
        .clone()
        .filter(|_| tauri::is_dev())
        .unwrap_or_else(|| {
            "tauri://localhost"
                .parse()
                .expect("a fixed address always parses")
        })
}

/// Whether the window, or a frame in it, may go to `url`: the app's own pages and previews, and nowhere else.
pub fn may_go(url: &Url, own: &Url) -> bool {
    url.scheme() == SCHEME
        || (url.scheme() == own.scheme()
            && url.host_str() == own.host_str()
            && url.port() == own.port())
}

/// Serves previews on `builder` and keeps its windows where they are.
pub fn with_previews<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    let stay = tauri::plugin::Builder::<R, ()>::new("stay")
        .on_navigation(|webview, url| may_go(url, &own_address(webview.app_handle().config())))
        .build();
    builder
        .plugin(stay)
        .register_asynchronous_uri_scheme_protocol(SCHEME, |context, request, responder| {
            let app = context.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let Some(backend) = app.try_state::<Backend>() else {
                    return;
                };
                responder.respond(answer(
                    backend.inner(),
                    &request,
                    &own_address(app.config()),
                ));
            });
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_what_was_asked_cut_to_the_file_and_to_the_most_one_answer_holds() {
        assert_eq!(range_of("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(range_of("bytes=100-", 1000), Some((100, 999)));
        assert_eq!(range_of("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(range_of("bytes=-5000", 1000), Some((0, 999)));
        assert_eq!(range_of("bytes=990-5000", 1000), Some((990, 999)));
        assert_eq!(range_of("bytes=999-999", 1000), Some((999, 999)));
        assert_eq!(
            range_of("bytes=10-", MOST * 2),
            Some((10, 10 + MOST - 1)),
            "no more than one answer holds"
        );
        for refused in [
            "bytes=1000-",
            "bytes=5-4",
            "bytes=-0",
            "bytes=a-b",
            "bytes=",
            "items=0-1",
            "bytes=0-1,5-6",
            "bytes=-",
        ] {
            assert_eq!(range_of(refused, 1000), None, "{refused}");
        }
        assert_eq!(range_of("bytes=0-", 0), None);
    }

    #[test]
    fn no_kind_is_ever_served_as_a_page_whatever_the_file_is_called() {
        use PreviewKind::{Audio, Image, Other, Pdf, Text, Video};
        for name in ["a.html", "a.xhtml", "a.xml", "a.svg", "a.pdf", "a.js", "a"] {
            for (kind, allowed) in [
                (Image, "image/"),
                (Pdf, "application/pdf"),
                (Text, "text/plain"),
                (Audio, "audio/"),
                (Video, "video/"),
            ] {
                let served = type_of(kind, name).unwrap();
                assert!(served.starts_with(allowed), "{name}: {served}");
            }
            assert_eq!(type_of(Other, name), None);
        }
    }

    #[test]
    fn every_extension_that_is_shown_has_its_own_type() {
        for (name, served) in [
            ("a.JPG", "image/jpeg"),
            ("a.jpeg", "image/jpeg"),
            ("a.png", "image/png"),
            ("a.gif", "image/gif"),
            ("a.webp", "image/webp"),
            ("a.heic", "image/heic"),
            ("a.heif", "image/heif"),
            ("a.bmp", "image/bmp"),
            ("a.tiff", "image/tiff"),
            ("a.svg", "image/svg+xml"),
            ("a.pdf", "application/pdf"),
            ("a.html", "text/plain; charset=utf-8"),
            ("a.mp3", "audio/mpeg"),
            ("a.m4a", "audio/mp4"),
            ("a.aac", "audio/aac"),
            ("a.wav", "audio/wav"),
            ("a.flac", "audio/flac"),
            ("a.mp4", "video/mp4"),
            ("a.m4v", "video/mp4"),
            ("a.mov", "video/quicktime"),
        ] {
            assert_eq!(type_of(PreviewKind::of(name), name), Some(served), "{name}");
        }
    }

    #[test]
    fn the_window_stays_at_the_app_and_at_previews() {
        let go = |url: &str, own: &str| may_go(&url.parse().unwrap(), &own.parse().unwrap());
        let app = "tauri://localhost";
        for url in [
            "tauri://localhost",
            "tauri://localhost/index.html",
            "preview://localhost/x",
        ] {
            assert!(go(url, app), "{url}");
        }
        for url in [
            "https://example.com/",
            "http://localhost/",
            "http://localhost:1420/",
            "tauri://elsewhere/",
            "asset://localhost/x",
            "file:///etc/passwd",
            "data:text/html,x",
            "about:blank",
            "javascript:alert(1)",
        ] {
            assert!(!go(url, app), "{url}");
        }
        let dev = "http://localhost:1420";
        assert!(go("http://localhost:1420/index.html", dev));
        assert!(!go("http://localhost:1421/", dev));
        assert!(!go("https://localhost:1420/", dev));
        assert!(!go("tauri://localhost/", dev));
    }

    #[test]
    fn the_window_is_given_previews_and_no_folder_of_the_mac() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let security = &config["app"]["security"];
        // The asset protocol serves whatever the dialog chose and whatever was dropped on the window.
        assert!(security.get("assetProtocol").is_none());
        for policy in ["csp", "devCsp"] {
            let policy = security[policy].as_str().unwrap();
            assert!(!policy.contains("asset"), "{policy}");
            for what in ["img-src", "media-src", "frame-src", "connect-src"] {
                let rule = policy
                    .split(';')
                    .find(|rule| rule.trim().starts_with(what))
                    .unwrap();
                assert!(rule.split_whitespace().any(|part| part == "preview:"));
            }
        }
        let manifest = include_str!("../Cargo.toml");
        assert!(!manifest.contains("protocol-asset"));
    }
}
