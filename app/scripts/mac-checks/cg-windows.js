// Lists the windows on screen as the window server knows them, which does not depend on accessibility: one line per
// window, "x y width height layer process-id owner". A dialog that System Events cannot read still shows up here.
// Usage: osascript -l JavaScript cg-windows.js
ObjC.import('CoreGraphics');

/** Every on-screen window, one per line. */
function run() {
	const all = ObjC.deepUnwrap(ObjC.castRefToObject(
		$.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, $.kCGNullWindowID)));
	return all
		.map((window) => {
			const bounds = window.kCGWindowBounds;
			return [bounds.X, bounds.Y, bounds.Width, bounds.Height, window.kCGWindowLayer, window.kCGWindowOwnerPID,
				window.kCGWindowOwnerName].join(' ');
		})
		.join('\n');
}
