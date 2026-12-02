//! AppKit drawing: Finder's own icons and SF Symbols rendered to PNG; it runs on the main thread, where AppKit expects it.

use base64::Engine as _;
use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker, Message as _};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSCalibratedRGBColorSpace, NSColor,
    NSCompositingOperation, NSGraphicsContext, NSImage, NSImageSymbolConfiguration, NSPasteboard,
    NSPasteboardContentsOptions, NSPasteboardTypeString, NSRectFillUsingOperation, NSWorkspace,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString, NSURL};
use objc2_uniform_type_identifiers::{UTType, UTTypeData, UTTypeFolder};

use super::Weight;

/// Opens `address` in the default browser through the workspace, so that it is no argument of any process; false when it is not an address.
pub fn open_url(_main: MainThreadMarker, address: &str) -> bool {
    NSURL::URLWithString(&NSString::from_str(address))
        .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url))
}

/// The types that tell clipboard managers a secret or a one-off value is on the pasteboard, which they skip.
const HISTORY_SKIP_TYPES: [&str; 2] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
];

/// Replaces the general pasteboard with `text` for this Mac only and marked to stay out of clipboard histories; returns the change count the write left, or none when it did not take the text.
pub fn write_secret(_main: MainThreadMarker, text: &str) -> Option<isize> {
    let pasteboard = NSPasteboard::generalPasteboard();
    // Clears the pasteboard and bumps its change count, so that what was there before is gone and nothing is offered to other devices.
    pasteboard.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
    // SAFETY: the constant is always defined by the framework.
    let taken =
        pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    for marker in HISTORY_SKIP_TYPES {
        pasteboard.setString_forType(&NSString::new(), &NSString::from_str(marker));
    }
    taken.then(|| pasteboard.changeCount())
}

/// The general pasteboard's change count, which grows with every change of it.
pub fn change_count(_main: MainThreadMarker) -> isize {
    NSPasteboard::generalPasteboard().changeCount()
}

/// Empties the general pasteboard.
pub fn clear(_main: MainThreadMarker) {
    NSPasteboard::generalPasteboard().clearContents();
}

/// The pixels drawn per point, so the picture is sharp on a Retina display.
const SCALE: f64 = 2.0;

/// Finder's icon for a folder (`"folder"`) or a file extension (`""` or an unknown one gives a plain document), as a PNG data URL.
pub fn file_icon(_main: MainThreadMarker, kind: &str, size: u32) -> Option<String> {
    let content_type: Retained<UTType> = if kind == "folder" {
        // SAFETY: the constants are always defined by the framework.
        unsafe { UTTypeFolder }.retain()
    } else if kind.is_empty() {
        unsafe { UTTypeData }.retain()
    } else {
        UTType::typeWithFilenameExtension(&NSString::from_str(kind))
            .unwrap_or_else(|| unsafe { UTTypeData }.retain())
    };
    let image = NSWorkspace::sharedWorkspace().iconForContentType(&content_type);
    let points = f64::from(size);
    render(&image, NSSize::new(points, points), false)
}

/// An SF Symbol as a black-on-transparent PNG data URL, `None` when the name is not a symbol.
pub fn symbol(_main: MainThreadMarker, name: &str, size: u32, weight: Weight) -> Option<String> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        None,
    )?;
    let weight = match weight {
        Weight::Regular => 0.0,
        Weight::Medium => 0.23,
        Weight::Semibold => 0.3,
    };
    let configuration =
        NSImageSymbolConfiguration::configurationWithPointSize_weight(f64::from(size), weight);
    let image = image.imageWithSymbolConfiguration(&configuration)?;
    let natural = image.size();
    render(
        &image,
        NSSize::new(natural.width.ceil(), natural.height.ceil()),
        true,
    )
}

/// Draws `image` into a bitmap of `points` at twice the pixels and encodes it as a PNG data URL.
///
/// With `black`, everything drawn is turned black and keeps only its alpha, which is what a CSS mask wants.
fn render(image: &NSImage, points: NSSize, black: bool) -> Option<String> {
    let pixels_wide = (points.width * SCALE) as isize;
    let pixels_high = (points.height * SCALE) as isize;
    // SAFETY: no plane buffers are passed, so the representation allocates its own.
    let representation = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            pixels_wide,
            pixels_high,
            8,
            4,
            true,
            false,
            NSCalibratedRGBColorSpace,
            0,
            0,
        )
    }?;
    // Points, not pixels: the picture stays `points` wide and carries twice the pixels.
    representation.setSize(points);
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&representation)?;
    let rectangle = NSRect::new(NSPoint::new(0.0, 0.0), points);
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    image.drawInRect(rectangle);
    if black {
        NSColor::blackColor().set();
        NSRectFillUsingOperation(rectangle, NSCompositingOperation::SourceIn);
    }
    NSGraphicsContext::restoreGraphicsState_class();
    // SAFETY: the properties dictionary is empty and the file type is a valid one.
    let data = unsafe {
        representation
            .representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(data.to_vec());
    Some(format!("data:image/png;base64,{encoded}"))
}
