/** Runs tasks in a worker, which is started when it is first needed. */
export class Engine {
  #start;
  #worker;
  #waiting = new Map();
  #lastId = 0;

  /** @param {() => Worker} start Creates the worker. */
  constructor(start) {
    this.#start = start;
  }

  /**
   * @param {string} task Name of a task in worker.js.
   * @param {object} input What it needs. Must be cloneable.
   * @param {Transferable[]} [transfer] Parts of it to move instead of copy.
   * @returns {Promise<any>} The result, or an error whose message can be shown.
   */
  run(task, input, transfer = []) {
    this.#worker ??= this.#connect();
    const id = ++this.#lastId;
    return new Promise((resolve, reject) => {
      this.#waiting.set(id, { resolve, reject });
      this.#worker.postMessage({ id, task, input }, transfer);
    });
  }

  /** Ends running and waiting tasks at once with an error. The next one starts a new worker. */
  stop() {
    if (this.#waiting.size > 0) this.#fail("This was stopped.");
  }

  #connect() {
    const worker = this.#start();
    worker.addEventListener("message", ({ data }) => {
      if (data.failed) {
        this.#fail(`This page could not load completely: ${data.failed}. Reload it.`);
        return;
      }
      const { id, result, error, isFatal } = data;
      if (isFatal) {
        this.#fail("The image or text needs more memory than the browser provides. Use a smaller one.");
        return;
      }
      const { resolve, reject } = this.#waiting.get(id);
      this.#waiting.delete(id);
      if (error === undefined) resolve(result);
      else reject(new Error(error));
    });
    worker.addEventListener("error", () => {
      this.#fail("This page could not load completely. Check the connection and reload it.");
    });
    return worker;
  }

  #fail(message) {
    this.#worker?.terminate();
    this.#worker = undefined;
    for (const { reject } of this.#waiting.values()) reject(new Error(message));
    this.#waiting.clear();
  }
}

/**
 * Wraps `run` so that calls never overlap. Of the calls that arrive while one is running, only the
 * latest is kept.
 *
 * @param {(input: any) => Promise<void>} run Handles its own errors.
 * @returns {(input: any) => Promise<void>} Resolves when nothing is left to do.
 */
export function latestOnly(run) {
  let next;
  let running;
  const drain = async () => {
    while (next) {
      const { input } = next;
      next = undefined;
      await run(input);
    }
    running = undefined;
  };
  return (input) => {
    next = { input };
    running ??= drain();
    return running;
  };
}

/**
 * Damage protection for a picture built from the tiles. The picture takes the place of extra error
 * correction, so weak levels leave a code that cannot be read.
 *
 * @param {string} level The chosen protection.
 * @param {number} colors Colors of the code.
 * @returns {string} The same level, or a stronger one if it is too weak.
 */
export function mosaicProtection(level, colors) {
  return level === "low" || (level === "medium" && colors < 4) ? "high" : level;
}

/** Milliseconds for people, for example `<0.1 ms`, `3.4 ms` or `128 ms`. */
export function duration(milliseconds) {
  if (milliseconds < 0.05) return "<0.1 ms";
  return `${milliseconds.toFixed(milliseconds < 10 ? 1 : 0)} ms`;
}

/** Bytes for people, for example `640 bytes` or `12.5 KB`. */
export function size(bytes) {
  if (bytes < 1000) return `${bytes} ${bytes === 1 ? "byte" : "bytes"}`;
  if (bytes < 1e6) return `${(bytes / 1e3).toFixed(1)} KB`;
  return `${(bytes / 1e6).toFixed(1)} MB`;
}

/**
 * Compares a text with the predicted most, for example `191 bytes of about 420 KB`. A prediction has
 * two digits, unless they would hide on which side of it the text is.
 */
export function room(bytes, limit) {
  const digits = 10 ** Math.max(0, Math.floor(Math.log10(limit)) - 1);
  const rough = Math.floor(limit / digits) * digits;
  const most = rough < bytes && bytes <= limit ? limit : rough;
  const [value, unit] = size(most).split(" ");
  return `${size(bytes)} of about ${value.replace(".0", "")} ${unit}`;
}

/**
 * Picks two vivid colors with hues far apart, for the two halves of the page. Light colors come
 * last, because they turn muddy when the page darkens them for white text.
 *
 * @param {string[]} colors Such as `#14183c`.
 * @returns {[string, string]} Both the same if there is only one hue.
 */
export function seeds(colors) {
  const glazes = colors.map((color) => {
    const [r, g, b] = [1, 3, 5].map((start) => parseInt(color.slice(start, start + 2), 16) / 255);
    const top = Math.max(r, g, b);
    const chroma = top - Math.min(r, g, b);
    let sector = 0;
    if (chroma > 0) {
      if (top === r) sector = (g - b) / chroma;
      else if (top === g) sector = 2 + (b - r) / chroma;
      else sector = 4 + (r - g) / chroma;
    }
    const luma = 0.3 * r + 0.59 * g + 0.11 * b;
    return { color, vigor: chroma * (1.1 - luma), hue: (60 * sector + 360) % 360 };
  });
  const best = (rate) => glazes.reduce((a, b) => (rate(b) > rate(a) ? b : a));
  const first = best(({ vigor }) => vigor);
  const distance = (hue) => 180 - Math.abs(180 - Math.abs(hue - first.hue));
  const second = best(({ vigor, hue }) => vigor * distance(hue));
  return [first.color, second.color];
}

/** Tiles per side that the menu offers, from the smallest to the largest code. */
export const SIDES = [
  22, 28, 34, 40, 58, 76, 94, 112, 130, 148, 184, 220, 256, 292, 364, 436, 508, 580,
];

/** What the stress test does to a code: the name in WebAssembly, the title and what happened. */
export const CONDITIONS = [
  ["DimRoom", "Dim room", "There is little light, so the photo is grainy and too orange."],
  ["HardShadow", "Hard shadow", "The sun throws the shadow of a hand and phone on the code."],
  ["SteepAngle", "Steep angle", "The photo was taken from the side."],
  ["FarAway", "Far away", "The code is only a small part of the photo."],
  ["VeryFarAway", "Very far away", "The code hangs on a wall across the room."],
  ["OutOfFocus", "Out of focus", "The camera focused on something else."],
  ["ShakyHand", "Shaky hand", "The phone moved while it took the photo."],
  ["Crumpled", "Crumpled", "The paper was crumpled and smoothed out again."],
  ["Bottle", "On a bottle", "The code is on a label that bends around a bottle."],
  ["Coffee", "Coffee", "Someone spilled coffee on the print."],
  ["Torn", "Torn", "A corner was torn off."],
  ["Faded", "Faded", "Months of sun have bleached the ink."],
  ["Marker", "Marker", "Someone scribbled on the code."],
  ["Screen", "On a screen", "The photo of a screen shows its pixels too."],
  ["ChatApp", "Chat app", "The image was forwarded as a small, compressed copy."],
];
