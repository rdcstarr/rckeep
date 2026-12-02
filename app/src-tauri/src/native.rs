//! Native macOS artwork: Finder's own icons and SF Symbols, rendered by AppKit and sent as PNG data URLs.
//!
//! Off macOS every call answers `None`, and the frontend keeps its own drawings.

#[cfg(target_os = "macos")]
pub mod appkit;

#[cfg(target_os = "macos")]
use std::collections::HashMap;
#[cfg(target_os = "macos")]
use std::sync::{Mutex, OnceLock};

use tauri::{AppHandle, Runtime};

/// The weights an SF Symbol can be drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    /// The regular weight.
    Regular,
    /// The medium weight.
    Medium,
    /// The semibold weight.
    Semibold,
}

impl Weight {
    /// Reads the weight named by the frontend.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "regular" => Some(Self::Regular),
            "medium" => Some(Self::Medium),
            "semibold" => Some(Self::Semibold),
            _ => None,
        }
    }

    /// The name the frontend and the cache use for this weight.
    pub fn name(self) -> &'static str {
        match self {
            Self::Regular => "regular",
            Self::Medium => "medium",
            Self::Semibold => "semibold",
        }
    }
}

/// Opens `address` in the default browser without ever putting it in the argument list of a process, where every local process could read it.
///
/// On macOS it goes through the workspace, on the main thread, and fails when the workspace opened nothing. Elsewhere there is only the development build, which has no such
/// call and starts `xdg-open`, so an address opened there is visible to the other processes of that machine.
pub fn open_url<R: Runtime>(app: &AppHandle<R>, address: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        /// The longest the main thread is given to say whether the workspace opened the address.
        const PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);
        let address = address.to_string();
        let (opened, answer) = std::sync::mpsc::channel();
        app.run_on_main_thread(move || {
            let done =
                objc2::MainThreadMarker::new().is_some_and(|main| appkit::open_url(main, &address));
            let _ = opened.send(done);
        })
        .map_err(|_| std::io::Error::other("the main thread is gone"))?;
        match answer.recv_timeout(PATIENCE) {
            Ok(true) => Ok(()),
            _ => Err(std::io::Error::other("the browser did not open")),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        let mut child = std::process::Command::new("xdg-open")
            .arg(address)
            .spawn()?;
        // Reaped on a thread so the opener never lingers as a zombie.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

/// The largest picture, in points, that is drawn.
const MAX_POINTS: u32 = 512;

/// Whether a size in points is one worth drawing.
fn valid_size(size: u32) -> bool {
    (1..=MAX_POINTS).contains(&size)
}

/// Whether `kind` is `"folder"`, empty, or a plain file extension.
fn valid_kind(kind: &str) -> bool {
    kind == "folder" || (kind.len() <= 32 && kind.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

/// The cache key of a file icon.
pub fn icon_key(kind: &str, size: u32) -> String {
    format!("icon|{}|{size}", kind.to_lowercase())
}

/// The cache key of a symbol.
pub fn symbol_key(name: &str, size: u32, weight: Weight) -> String {
    format!("symbol|{name}|{size}|{}", weight.name())
}

/// What has been drawn so far, by cache key; a name that is not a symbol is remembered as `None` too.
#[cfg(target_os = "macos")]
fn cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

/// Finder's icon for a folder (`"folder"`) or a file extension, as a PNG data URL at `size` points drawn at 2x.
pub async fn file_icon<R: Runtime>(app: &AppHandle<R>, kind: &str, size: u32) -> Option<String> {
    if !valid_size(size) || !valid_kind(kind) {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        let kind = kind.to_lowercase();
        draw(app, icon_key(&kind, size), move |main| {
            appkit::file_icon(main, &kind, size)
        })
        .await
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        None
    }
}

/// An SF Symbol as a black-on-transparent PNG data URL at `size` points drawn at 2x, `None` for an unknown name or weight.
pub async fn symbol<R: Runtime>(
    app: &AppHandle<R>,
    name: &str,
    size: u32,
    weight: &str,
) -> Option<String> {
    let weight = Weight::parse(weight)?;
    if !valid_size(size) || name.is_empty() || name.len() > 96 {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        let name = name.to_string();
        draw(app, symbol_key(&name, size, weight), move |main| {
            appkit::symbol(main, &name, size, weight)
        })
        .await
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, weight);
        None
    }
}

/// Draws on the main thread, where AppKit wants it, unless the answer is already cached.
#[cfg(target_os = "macos")]
async fn draw<R: Runtime>(
    app: &AppHandle<R>,
    key: String,
    job: impl FnOnce(objc2::MainThreadMarker) -> Option<String> + Send + 'static,
) -> Option<String> {
    if let Some(hit) = cache().lock().expect("never held across a panic").get(&key) {
        return hit.clone();
    }
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = sender.send(objc2::MainThreadMarker::new().and_then(job));
    })
    .ok()?;
    let art = receiver.await.ok()?;
    cache()
        .lock()
        .expect("never held across a panic")
        .insert(key, art.clone());
    art
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_are_read_by_name_and_keep_it() {
        for weight in [Weight::Regular, Weight::Medium, Weight::Semibold] {
            assert_eq!(Weight::parse(weight.name()), Some(weight));
        }
        assert_eq!(Weight::parse("bold"), None);
        assert_eq!(Weight::parse(""), None);
    }

    #[test]
    fn cache_keys_separate_everything_that_changes_the_picture() {
        assert_eq!(
            icon_key("PDF", 16),
            icon_key("pdf", 16),
            "an extension is case-insensitive"
        );
        assert_ne!(icon_key("pdf", 16), icon_key("pdf", 32));
        assert_ne!(icon_key("pdf", 16), icon_key("zip", 16));
        assert_ne!(
            icon_key("folder", 16),
            symbol_key("folder", 16, Weight::Regular)
        );
        assert_ne!(
            symbol_key("trash", 17, Weight::Regular),
            symbol_key("trash", 17, Weight::Medium)
        );
        assert_ne!(
            symbol_key("trash", 17, Weight::Regular),
            symbol_key("trash", 18, Weight::Regular)
        );
    }

    #[test]
    fn only_sensible_sizes_and_kinds_are_drawn() {
        assert!(valid_size(1) && valid_size(512));
        assert!(!valid_size(0) && !valid_size(513));
        for kind in ["folder", "", "pdf", "mp4", "7z"] {
            assert!(valid_kind(kind), "{kind}");
        }
        for kind in ["../x", "a b", "pdf.zip", &"a".repeat(33)] {
            assert!(!valid_kind(kind), "{kind}");
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn off_macos_nothing_is_drawn() {
        let app = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        assert_eq!(file_icon(app.handle(), "pdf", 16).await, None);
        assert_eq!(file_icon(app.handle(), "folder", 16).await, None);
        assert_eq!(symbol(app.handle(), "trash", 17, "regular").await, None);
    }
}
