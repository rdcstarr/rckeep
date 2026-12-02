// Draws what macOS shows as the icon of a folder or of a file type, the way the app draws it for its list, and writes it as a PNG.
// Usage: osascript -l JavaScript icon-reference.js <folder|extension> <points> <output.png>
// Prints which of the two ways of drawing gave a picture.
ObjC.import('AppKit');

/** Finder's icon of a folder or of a file extension. */
function iconOf(kind) {
	return $.NSWorkspace.sharedWorkspace.iconForFileType($(kind === 'folder' ? 'public.folder' : kind));
}

/** Whether a bitmap has a visible pixel somewhere on a coarse grid. */
function inked(bitmap) {
	for (let y = 1; y < bitmap.pixelsHigh; y += 3) {
		for (let x = 1; x < bitmap.pixelsWide; x += 3) {
			if (bitmap.colorAtXY(x, y).alphaComponent > 0.1) return true;
		}
	}
	return false;
}

/** Draws into a bitmap of twice the pixels of the points, which stays `points` wide, as app/src-tauri/src/native/appkit.rs does. */
function drawIntoBitmap(image, points) {
	const pixels = points * 2;
	const bitmap = $.NSBitmapImageRep.alloc.initWithBitmapDataPlanesPixelsWidePixelsHighBitsPerSampleSamplesPerPixelHasAlphaIsPlanarColorSpaceNameBytesPerRowBitsPerPixel(
		null, pixels, pixels, 8, 4, true, false, $.NSCalibratedRGBColorSpace, 0, 0);
	bitmap.size = $.NSMakeSize(points, points);
	$.NSGraphicsContext.saveGraphicsState;
	$.NSGraphicsContext.currentContext = $.NSGraphicsContext.graphicsContextWithBitmapImageRep(bitmap);
	image.drawInRect($.NSMakeRect(0, 0, points, points));
	$.NSGraphicsContext.restoreGraphicsState;
	return bitmap;
}

/** Draws into an image that has the focus, at the pixels of the screen. */
function drawIntoFocus(image, points) {
	const canvas = $.NSImage.alloc.initWithSize($.NSMakeSize(points, points));
	canvas.lockFocus;
	image.drawInRect($.NSMakeRect(0, 0, points, points));
	const bitmap = $.NSBitmapImageRep.alloc.initWithFocusedViewRect($.NSMakeRect(0, 0, points, points));
	canvas.unlockFocus;
	return bitmap;
}

/** Writes the icon of a kind as a PNG, drawn the first way that gives a picture. */
function run(argv) {
	const points = Number(argv[1]);
	const image = iconOf(argv[0]);
	if (!image) throw new Error('macOS has no icon for ' + argv[0]);
	let way = 'bitmap';
	let bitmap = drawIntoBitmap(image, points);
	if (!inked(bitmap)) {
		way = 'focus';
		bitmap = drawIntoFocus(image, points);
		if (!inked(bitmap)) throw new Error('the icon of ' + argv[0] + ' drew nothing either way');
	}
	// 4 is NSBitmapImageFileTypePNG.
	const data = bitmap.representationUsingTypeProperties(4, $({}));
	if (!data.writeToFileAtomically($(argv[2]), true)) throw new Error('the picture could not be written');
	return way;
}
