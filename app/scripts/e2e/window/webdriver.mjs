// A small W3C WebDriver client: the calls the window flows need, over Node's own fetch, with no dependency.

const ELEMENT = "element-6066-11e4-a52e-4f735466cecf";

/** Waits `ms` milliseconds. */
export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** One WebDriver session with the app's window, reached through a tauri-driver that listens on `port`. */
export class Session {
  /** Remembers where the driver listens; `open` makes the session. */
  constructor(port) {
    this.base = `http://127.0.0.1:${port}`;
    this.id = null;
  }

  /** Sends one WebDriver command and returns its value, or throws what the driver said. */
  async call(method, path, body) {
    const response = await fetch(`${this.base}${path}`, {
      method,
      headers: { "content-type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(60_000),
    });
    const text = await response.text();
    let answer;
    try {
      answer = JSON.parse(text);
    } catch {
      throw new Error(`the driver answered ${response.status} with something that is not JSON`);
    }
    if (!response.ok) {
      const value = answer.value ?? {};
      throw new Error(`${value.error ?? response.status}: ${String(value.message ?? "").split("\n")[0]}`);
    }
    return answer.value;
  }

  /** Starts the app named by `application` and makes the session with its window. */
  async open(application) {
    const value = await this.call("POST", "/session", {
      capabilities: {
        alwaysMatch: { browserName: "wry", "tauri:options": { application } },
      },
    });
    this.id = value.sessionId;
  }

  /** Ends the session, which quits the app. */
  async close() {
    if (this.id) await this.call("DELETE", `/session/${this.id}`).catch(() => {});
    this.id = null;
  }

  /** The id of the first element matching `value` under the locator `using` (`css selector` or `xpath`), or null. */
  async find(using, value) {
    try {
      const element = await this.call("POST", `/session/${this.id}/element`, { using, value });
      return element[ELEMENT];
    } catch (error) {
      if (String(error.message).startsWith("no such element")) return null;
      throw error;
    }
  }

  /** Waits up to `seconds` for an element matching the XPath, and returns its id; throws saying what it waited for. */
  async waitFor(xpath, what, seconds = 30) {
    const until = Date.now() + seconds * 1000;
    while (Date.now() < until) {
      const element = await this.find("xpath", xpath);
      if (element) return element;
      await sleep(200);
    }
    throw new Error(`never saw ${what}`);
  }

  /** Whether the XPath matches an element now. */
  async has(xpath) {
    return (await this.find("xpath", xpath)) !== null;
  }

  /** Clicks the element. */
  async click(element) {
    await this.call("POST", `/session/${this.id}/element/${element}/click`, {});
  }

  /** Replaces what the field holds with `text`, typed key by key; the text is never part of an error. */
  async fill(element, text) {
    await this.call("POST", `/session/${this.id}/element/${element}/clear`, {});
    try {
      await this.call("POST", `/session/${this.id}/element/${element}/value`, { text });
    } catch (error) {
      throw new Error(String(error.message).split(":")[0]);
    }
  }

  /** The visible text of the element. */
  async text(element) {
    return this.call("GET", `/session/${this.id}/element/${element}/text`);
  }

  /** Runs `script` in the page with `args` and returns what it returns. */
  async run(script, ...args) {
    return this.call("POST", `/session/${this.id}/execute/sync`, { script, args });
  }

  /** The window as a PNG, base64-encoded. */
  async screenshot() {
    return this.call("GET", `/session/${this.id}/screenshot`);
  }
}
