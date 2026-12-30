const NOT_LOADED = "Part of this page could not be loaded. Check the connection and try again.";

/** Runs tasks in a worker, which is started when it is first needed. */
export class Engine {
  #start;
  #worker;
  #isReady = false;
  #isRetry = false;
  #waiting = new Map();
  #lastId = 0;

  /**
   * @param {(isRetry: boolean) => Worker} start Creates the worker. It is a retry if the one before
   *   did not get as far as loading the WebAssembly module.
   */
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

  /** Whether a worker was started and has not loaded the WebAssembly module yet. */
  get isLoading() {
    return this.#worker !== undefined && !this.#isReady;
  }

  /**
   * Ends running and waiting tasks at once with an error that has `isStopped`. The next one starts a
   * new worker.
   */
  stop() {
    if (this.#waiting.size > 0) this.#fail("This was stopped.", { isStopped: true });
  }

  #connect() {
    const worker = this.#start(this.#isRetry);
    worker.addEventListener("message", ({ data }) => {
      if (data.failed) {
        this.#fail(NOT_LOADED, { canRetry: true });
        return;
      }
      if (data.isReady) {
        this.#isReady = true;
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
      this.#fail(NOT_LOADED, { canRetry: true });
    });
    return worker;
  }

  /**
   * @param {string} message
   * @param {{canRetry?: boolean, isStopped?: boolean}} [cause] Whether the same task may work a
   *   moment later, and whether it was ended on purpose.
   */
  #fail(message, cause) {
    this.#isRetry = this.isLoading;
    this.#worker?.terminate();
    this.#worker = undefined;
    this.#isReady = false;
    for (const { reject } of this.#waiting.values()) {
      reject(Object.assign(new Error(message), cause));
    }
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
 * Error correction for a picture that the squares form. The picture takes the place of what would
 * be added otherwise, so low levels leave a code that cannot be read.
 *
 * @param {string} level The chosen error correction.
 * @param {number} colors Colors of the code.
 * @returns {string} The same level, or a higher one if it is too low.
 */
export function pictureErrorCorrection(level, colors) {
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
 * Addresses that a tap may open. Others, such as `javascript:`, stay plain text. Characters that
 * change the direction of a text end an address, because they could make it look like another one.
 * So does the punctuation of Chinese and Japanese, which has no space before or after it.
 */
const ADDRESS =
  /\b(?:https?:\/\/|mailto:|tel:|www\.)(?:(?!(?<=[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af])https?:\/\/)[^\s<>"\u061c\u200b-\u200f\u202a-\u202e\u2060-\u2069\ufeff\u3001-\u3011\uff01\uff08\uff09\uff0c\uff1b\uff1f])+/gi;

/**
 * An address that goes over into Chinese, Japanese or Korean words without a space. After a path,
 * only the grammar of Japanese ends it, because names such as `/wiki/JR東日本` belong to it.
 */
const BEFORE_WORDS =
  /^((?:https?:\/\/|www\.)[\w.-]+\.[a-z]{2,}(?:(?=[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af][^./]*$)|[/?#:][\x21-\x7e]*\w(?=[\u3040-\u309f])))/i;

/** What people see as the site of an address. */
const SHOWN_SITE = /^https?:\/\/([^/?#\\]*?)(?::\d*)?(?:[/?#\\]|$)/;

/** Leaves out punctuation that belongs to the sentence around an address. */
function trimmed(address) {
  let end = address.length;
  for (; end > 0; end -= 1) {
    const last = address[end - 1];
    const count = (bracket) => address.slice(0, end).split(bracket).length;
    const isUnopened = last === ")" && count(")") > count("(");
    if (!isUnopened && !".,;:!?'\u2019\u201d]}".includes(last)) break;
  }
  return address.slice(0, end);
}

/**
 * Splits a text at the addresses in it.
 *
 * @param {string} text
 * @returns {{text: string, url?: URL, isPlain?: boolean}[]} The whole text in order. Addresses have
 *   a `url`, and are plain if people can see in the text which site that leads to.
 */
export function linked(text) {
  const parts = [];
  let end = 0;
  for (const { 0: match, index } of text.matchAll(ADDRESS)) {
    const address = trimmed(match.match(BEFORE_WORDS)?.[1] ?? match);
    const target = /^www\./i.test(address) ? `https://${address}` : address;
    if (!URL.canParse(target)) continue;
    const url = new URL(target);
    const isPlain = !url.hostname || target.toLowerCase().match(SHOWN_SITE)?.[1] === url.hostname;
    if (index > end) parts.push({ text: text.slice(end, index) });
    parts.push({ text: address, url, isPlain });
    end = index + address.length;
  }
  if (end < text.length) parts.push({ text: text.slice(end) });
  return parts;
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

/** Squares per side that the menu offers, from the smallest to the largest code. */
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
