import { cleanup } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach } from "vitest";
import { setupI18n } from "@/i18n";
import { fakeUpdater } from "@/test/updater";

// jsdom lacks the browser APIs Radix measures and scrolls with.
globalThis.ResizeObserver = class {
  observe() {}
  unobserve() {}
  disconnect() {}
};
Element.prototype.hasPointerCapture = () => false;
Element.prototype.setPointerCapture = () => {};
Element.prototype.releasePointerCapture = () => {};
Element.prototype.scrollIntoView = () => {};

await setupI18n();

// No test reaches a real release server: every test starts with an updater that finds nothing.
beforeEach(() => {
  fakeUpdater(null);
});

afterEach(() => {
  cleanup();
  clearMocks();
});
