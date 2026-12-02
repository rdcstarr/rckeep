//! Native artwork drawn by the real AppKit; it only exists on macOS (elsewhere the IPC test shows the null answers).
#![cfg(target_os = "macos")]

use base64::Engine as _;
use objc2::MainThreadMarker;
use rckeep_lib::native::{Weight, appkit};

/// Decodes a PNG data URL and returns its pixel width and height.
fn png_size(url: &str) -> (u32, u32) {
    let encoded = url
        .strip_prefix("data:image/png;base64,")
        .expect("a PNG data URL");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    (word(16), word(20))
}

#[test]
fn appkit_draws_a_file_icon_and_a_symbol_at_twice_the_pixels() {
    // SAFETY: drawing into an offscreen bitmap does not touch a window, and a test thread is not the main one.
    let main = unsafe { MainThreadMarker::new_unchecked() };
    for kind in ["pdf", "zip", "folder", "", "no-such-type"] {
        let icon =
            appkit::file_icon(main, kind, 16).unwrap_or_else(|| panic!("an icon for {kind:?}"));
        assert_eq!(png_size(&icon), (32, 32), "{kind:?}");
    }
    let trash = appkit::symbol(main, "trash", 17, Weight::Regular).expect("the trash symbol");
    let (width, height) = png_size(&trash);
    assert!(
        (20..=48).contains(&width) && (20..=48).contains(&height),
        "{width}x{height}"
    );
    assert!(appkit::symbol(main, "definitely.not.a.symbol", 17, Weight::Regular).is_none());
    // A heavier weight is a different picture.
    assert_ne!(
        trash,
        appkit::symbol(main, "trash", 17, Weight::Semibold).unwrap()
    );
}
