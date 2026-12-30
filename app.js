import {
  CONDITIONS,
  Engine,
  SIDES,
  duration,
  latestOnly,
  linked,
  pictureErrorCorrection,
  room,
  seeds,
  size,
} from "./engine.js";
import { Glaze } from "./glaze.js";

/** Longest text in bytes. The largest code holds about 140 KB after compression. */
const MAX_TEXT_BYTES = 1_000_000;
/** Beginning of longer texts that is enough to predict how much of them fits. */
const SAMPLE_LETTERS = 50_000;
/** Colors shown for each palette in the menus. */
const MENU_SWATCHES = 8;
/** Shown with the colors that stand for printing inks. */
const INK_HINT =
  "4 colors suit most packaging: each is one solid ink or the bare paper, so the print needs less ink and no ink has to line up on top of another. 8 colors fit more text into the same size. For print, save an SVG and ask the print shop to assign solid inks instead of converting the colors.";
const FIRST_CUSTOM_COLORS = [
  "#101820",
  "#1b4b94",
  "#0f6a4c",
  "#b5342b",
  "#6fb7c9",
  "#e98a5b",
  "#e2a92b",
  "#f3f5f4",
];
/** Colors that the add button proposes in turn. */
const MORE_COLORS = ["#7a3b1d", "#8fb84a", "#5a6b75", "#d977a5"];
const MAX_CUSTOM_COLORS = 16;

/** Squares that the margin adds to a side of the image. */
const MARGIN = 2;

const $ = (id) => document.getElementById(id);
/** Value of the chosen radio button. */
const chosen = (name) => document.querySelector(`[name="${name}"]:checked`).value;
/** A new address after a failure, because one that has stalled would block it for a while. */
const startWorker = (isRetry) =>
  new Worker(new URL(`./worker.js${isRetry ? `?retry=${Date.now()}` : ""}`, import.meta.url), {
    type: "module",
  });
const encoding = new Engine(startWorker);
// Reading a poor photo can take seconds, during which the code on the left stays live.
const decoding = new Engine(startWorker);

/** Photos of the stress test are taken side by side, with one processor left for the page. */
const testers = Array.from(
  { length: Math.max(1, Math.min(4, navigator.hardwareConcurrency - 1)) },
  () => new Engine(startWorker),
);

/** Files behind the shape and the picture, numbered so that the worker knows new ones. */
const images = { shape: undefined, picture: undefined };
let lastImage = 0;
const numbered = (file) => file && { id: ++lastImage, file };

/* ---------- Theme ---------- */

const isStill = matchMedia("(prefers-reduced-motion: reduce)");
const systemTheme = matchMedia("(prefers-color-scheme: dark)");

function showTheme() {
  const { theme } = document.documentElement.dataset;
  const isDark = theme ? theme === "dark" : systemTheme.matches;
  const label = `Switch to the ${isDark ? "light" : "dark"} theme`;
  $("theme").setAttribute("aria-label", label);
  $("theme").dataset.tooltip = label;
  return isDark;
}

$("theme").addEventListener("click", () => {
  const theme = showTheme() ? "light" : "dark";
  document.documentElement.dataset.theme = theme;
  try {
    localStorage.setItem("qoolr-theme", theme);
  } catch {
    /* The choice then lasts until the page is closed. */
  }
  showTheme();
});
systemTheme.addEventListener("change", showTheme);
showTheme();

/* ---------- Announcements ---------- */

/** Milliseconds without another change before screen readers hear of the last one. */
const PAUSE = 1000;

/**
 * Returns a function that tells screen readers what happened through `region`, once nothing else
 * follows. They hear the same message again only if it `isNews`.
 */
function announcer(region) {
  let announcement;
  return (message, isNews = false) => {
    clearTimeout(announcement);
    announcement = setTimeout(() => {
      const isSame = region.textContent === message;
      if (isSame && !isNews) return;
      // They notice only changes, and do not read the space.
      region.textContent = isSame ? `${message}\u00a0` : message;
    }, PAUSE);
  };
}

const announce = announcer($("announcer"));
const announceReading = announcer($("reading-announcer"));

/* ---------- Tooltips ---------- */

/** Escape hides the tooltip in the way, until the pointer or the focus moves on. */
addEventListener("keydown", ({ key }) => {
  if (key === "Escape") document.documentElement.dataset.tooltips = "off";
});
for (const type of ["pointerover", "focusin"]) {
  addEventListener(type, () => delete document.documentElement.dataset.tooltips);
}

/** Gives screen readers the tooltips, which are only drawn, as descriptions of their controls. */
function describeControls() {
  for (const host of document.querySelectorAll("[data-tooltip]")) {
    const control = host.closest("label")?.control ?? host;
    const { tooltip, disabledTooltip } = host.dataset;
    const text = (control.disabled && disabledTooltip) || tooltip;
    const isName = text === control.getAttribute("aria-label");
    control.setAttribute("aria-description", isName ? "" : text);
  }
}

/* ---------- Encode ---------- */

/** Buttons that need a code. */
const codeButtons = document.querySelectorAll(".downloads button, #read-own");
const utf8 = new TextEncoder();
const glaze = new Glaze($("canvas"));

function customColors() {
  return [...$("custom-colors").querySelectorAll("input")].map((input) => input.value);
}

function palette() {
  switch (chosen("color-mode")) {
    case "set":
      return $("color-set").value + chosen("count");
    case "custom":
      return customColors().join(",");
    case "picture":
      return `picture${chosen("count")}`;
    default:
      return $("gradient").value + chosen("count");
  }
}

function settings() {
  const background = $("background").value;
  const role = $("picture").value;
  const outline = $("outline").value;
  return {
    palette: palette(),
    errorCorrection: $("error-correction").value,
    side: Number($("side").value) || undefined,
    squareStyle: chosen("square-style"),
    outlineColor: outline === "custom" ? $("outline-color").value : undefined,
    outlineWidth: outline ? 1 : 0,
    background:
      background === "custom"
        ? $("background-color").value
        : background.startsWith("#") ? background : undefined,
    transparent: background === "transparent",
    imagePixels: Number($("image-pixels").value),
    shape: $("shape").value ? images.shape : undefined,
    picture: role === "picture" ? images.picture : undefined,
    logo: role === "logo" ? images.picture : undefined,
  };
}

function setCodeButtons(isReady) {
  for (const button of codeButtons) button.disabled = !isReady;
  describeControls();
}

function offerRetry(isOffered) {
  // The focus would go away with the button.
  if (!isOffered && document.activeElement === $("retry")) $("text").focus();
  $("retry").hidden = !isOffered;
}

/** Removes the last code, so that it is never taken for the one of the current text. */
function clearCode(message, isError, canRetry = false) {
  announce(message, canRetry);
  offerRetry(canRetry);
  $("canvas").hidden = true;
  $("enlarge").hidden = true;
  glaze.clear();
  $("stage-status").hidden = isError;
  $("encode-error").hidden = !isError;
  $(isError ? "encode-error" : "stage-status").textContent = message;
  $("encode-stats").textContent = "";
  $("strip").replaceChildren();
  $("strip-hint").hidden = true;
  $("error-correction-hint").textContent = "";
  $("image-pixels-hint").textContent = "";
  setCodeButtons(false);
}

function showCode({ rgba, pixels, squarePixels, side, errorCorrectionShare, colors, encodeTime, drawTime }) {
  $("canvas").hidden = false;
  $("enlarge").hidden = false;
  glaze.show({ rgba, pixels, cells: side + MARGIN });
  paintPage(colors);
  $("stage-status").hidden = true;
  $("encode-error").hidden = true;
  offerRetry(false);
  announce(`The code is ready. It has ${side} by ${side} squares.`);
  $("encode-stats").replaceChildren(
    line(`${side} × ${side} squares, ${pixels} × ${pixels} px`),
    // Where the line is too long, it breaks after the comma.
    line(`Encoded in ${duration(encodeTime)}, drawn in ${duration(drawTime)}`.replace(/(?<!,) /g, "\u00a0")),
  );
  $("strip").replaceChildren(...colors.map(swatch));
  const mode = chosen("color-mode");
  const difference = mode === "custom" ? otherColors(colors) : "";
  const hint = usesInks() ? INK_HINT : difference;
  $("strip").hidden = mode === "custom" && !difference;
  $("strip-hint").hidden = !hint;
  $("strip-hint").textContent = hint;
  $("error-correction-hint").textContent =
    `${Math.round(errorCorrectionShare * 100)}% of this code is error correction. A shorter text or a larger code leaves more room for it.`;
  $("image-pixels-hint").textContent =
    `Each square gets ${squarePixels} ${squarePixels === 1 ? "pixel" : "pixels"} per side at this image size.`;
  setCodeButtons(true);
}

/** Says why the code has other `colors` than those on the list, if it does. */
function otherColors(colors) {
  const listed = customColors();
  const changed = colors.filter((color) => !listed.includes(color)).length;
  const isShorter = colors.length < listed.length;
  if (changed === 0 && !isShorter) return "";
  const reasons = [];
  if (isShorter) {
    reasons.push(
      `Codes have 2, 4, 8 or 16 colors, so ${colors.length} of your ${listed.length} are used.`,
    );
  }
  if (changed > 0) {
    reasons.push(
      `${changed === 1 ? "One was" : `${changed} were`} changed, because cameras need a darkest and a lightest color that differ more.`,
    );
  }
  const enough = 2 ** Math.floor(Math.log2(listed.length) + 1);
  const range = changed > 0 ? " One of them must be darker or lighter than yours, such as black or white." : "";
  if (changed > 0 && listed.length > 2) {
    reasons.push("To keep the others exact, replace one of yours with black or white.");
  } else if (enough <= MAX_CUSTOM_COLORS) {
    reasons.push(`To keep all of yours, add colors until there are ${enough}.${range}`);
  }
  return `The code has the colors in the row above. ${reasons.join(" ")}`;
}

/** Glazes the page in the colors of the code. */
function paintPage(colors) {
  const { style } = document.documentElement;
  const [encode, decode] = seeds(colors);
  style.setProperty("--encode-seed", encode);
  style.setProperty("--decode-seed", decode);
  const letters = document.querySelectorAll(".name span");
  letters.forEach((letter, index) => {
    const color = colors[Math.round((index * (colors.length - 1)) / (letters.length - 1))];
    letter.style.setProperty("--tile", color);
  });
}

function line(text) {
  const span = document.createElement("span");
  span.textContent = text;
  return span;
}

function swatch(color) {
  const square = document.createElement("i");
  square.style.backgroundColor = color;
  return square;
}

/** Bytes that fit into the present code, for a text like the latest one. */
let limit;

/** Shows how much of the predicted room the text takes. */
function showRoom(bytes) {
  const isFull = bytes > limit;
  $("text-size").textContent = limit ? room(bytes, limit) : size(bytes);
  $("room").classList.toggle("is-full", isFull);
  $("room-bar").hidden = !limit;
  $("room-bar").style.setProperty("--share", limit ? Math.min(bytes / limit, 1) : 0);
}

/**
 * Encodes `text`, which begins a text of `bytes` bytes. Shows the new room at once, also if the text
 * does not fit, because drawing can take much longer.
 */
async function encode(text, bytes, settings) {
  try {
    return await encoding.run("encode", { text, settings });
  } finally {
    const most = await encoding.run("limit").catch(() => undefined);
    limit = most && Math.min(most, MAX_TEXT_BYTES);
    showRoom(bytes);
  }
}

/** Milliseconds that a code may take before the page says that it is being drawn. */
const PATIENCE = 500;

/** Milliseconds after which a visitor should know that the page is still loading. */
const LOADING_PATIENCE = 8000;
const STILL_LOADING = $("encode-error").textContent;

/** Says so if loading takes suspiciously long. It goes on, because the connection may be slow. */
function watchLoading() {
  setTimeout(() => encoding.isLoading && clearCode(STILL_LOADING, true, true), LOADING_PATIENCE);
}

const draw = latestOnly(async () => {
  adjustErrorCorrection();
  const text = $("text").value;
  const bytes = utf8.encode(text).length;
  showReset();
  showRoom(bytes);
  if (bytes > MAX_TEXT_BYTES) {
    clearCode(`The text has ${size(bytes)}, and the limit is ${size(MAX_TEXT_BYTES)}. Shorten it.`, true);
    // Not even the largest code holds this text, so the sample must not pick a smaller one.
    const largest = { ...settings(), side: settings().side ?? SIDES.at(-1) };
    await encode(text.slice(0, SAMPLE_LETTERS), bytes, largest).catch(() => {
      /* The text is too long in any case. */
    });
    return;
  }
  $("stage").setAttribute("aria-busy", "true");
  // A delay in CSS would add up over codes that follow each other without a pause.
  const slow = setTimeout(() => $("stage").classList.add("is-slow"), PATIENCE);
  try {
    const encodeTime = await encode(text, bytes, settings());
    if (bytes === 0) clearCode("Type some text to get a code.", false);
    else showCode({ encodeTime, ...(await encoding.run("draw", { text })) });
  } catch (error) {
    if (!error.isStopped) clearCode(error.message, true, error.canRetry);
  } finally {
    clearTimeout(slow);
    $("stage").classList.remove("is-slow");
    $("stage").setAttribute("aria-busy", "false");
  }
});

/** Draws the code again. The work is kept at once, also while the page is still loading. */
function refresh() {
  remember();
  draw();
}

$("text").addEventListener("input", () => {
  $("text-problem").textContent = "";
  refresh();
});
$("retry").addEventListener("click", () => {
  encoding.stop();
  $("encode-error").textContent = "Loading…";
  refresh();
  fillMenus();
  watchLoading();
});
addEventListener("online", () => $("retry").hidden || refresh());

async function openText(file) {
  if (!file) return;
  if (file.size > MAX_TEXT_BYTES) {
    $("text-problem").textContent =
      `${file.name} has ${size(file.size)}, and the limit is ${size(MAX_TEXT_BYTES)}. Choose a shorter file.`;
    return;
  }
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
    replaceText(text);
  } catch {
    $("text-problem").textContent =
      `${file.name} was not opened, because it is not a text file in UTF-8. Save it as UTF-8, or paste its text.`;
  }
}

/** Replaces the text like typing does, so that the undo of the browser brings the old one back. */
function replaceText(text) {
  const field = $("text");
  field.focus();
  field.select();
  // Although this is deprecated, nothing else reaches the undo history. As HTML the text goes in at
  // once, while `insertText` takes seconds for long ones, because it inserts line by line.
  const normal = text.replace(/\r\n?/g, "\n");
  const html = normal.replaceAll("&", "&amp;").replaceAll("<", "&lt;");
  // Otherwise Chrome looks for the direction of the text again after each line.
  field.removeAttribute("dir");
  document.execCommand("insertHTML", false, html);
  field.dir = "auto";
  if (field.value !== normal) {
    // Not every browser takes HTML here.
    field.select();
    if (!document.execCommand("insertText", false, normal)) field.value = normal;
  }
  field.setSelectionRange(0, 0);
  field.scrollTop = 0;
  $("text-problem").textContent = "";
  refresh();
}

onFile($("text-file"), openText);
acceptDrops($("text"), openText);

for (const button of document.querySelectorAll("[data-format]")) {
  button.addEventListener("click", async () => {
    const { format } = button.dataset;
    const types = { png: "image/png", svg: "image/svg+xml" };
    try {
      const data = await encoding.run("save", { format });
      save(new Blob([data], { type: types[format] }), `qoolr.${format}`);
    } catch (error) {
      clearCode(error.message, true);
    }
  });
}

// The data is passed as a promise, because Safari allows copying only at once after a click.
$("copy-code").hidden = typeof ClipboardItem === "undefined";
$("copy-code").addEventListener("click", async () => {
  const image = encoding
    .run("save", { format: "png" })
    .then((data) => new Blob([data], { type: "image/png" }));
  try {
    await navigator.clipboard.write([new ClipboardItem({ "image/png": image })]);
    confirmCopy($("copy-code").querySelector("span"));
  } catch {
    $("encode-stats").textContent = "The browser did not allow copying. Download the PNG.";
    announce($("encode-stats").textContent, true);
  }
});

/** Whether to offer the menu that phones have for passing things on. */
const canShare = "share" in navigator && matchMedia("(pointer: coarse)").matches;

/** Opens the menu of the phone. People often close it again, which is not an error. */
async function share(content, showProblem) {
  try {
    await navigator.share(content);
  } catch (error) {
    if (error.name !== "AbortError") showProblem("The browser did not allow sharing.");
  }
}

$("enlarge").addEventListener("click", async () => {
  try {
    const data = await encoding.run("save", { format: "png" });
    URL.revokeObjectURL($("poster-image").src);
    $("poster-image").src = URL.createObjectURL(new Blob([data], { type: "image/png" }));
    $("poster").showModal();
  } catch (error) {
    clearCode(error.message, true);
  }
});

$("share-code").hidden = !canShare;
$("share-code").addEventListener("click", async () => {
  const showProblem = (message) => ($("encode-stats").textContent = message);
  try {
    const data = await encoding.run("save", { format: "png" });
    share({ files: [new File([data], "qoolr.png", { type: "image/png" })] }, showProblem);
  } catch (error) {
    showProblem(error.message);
  }
});

function confirmCopy(label) {
  label.textContent = "Copied";
  announce("Copied", true);
  setTimeout(() => (label.textContent = "Copy"), 2000);
}

function save(blob, name) {
  const link = document.createElement("a");
  link.href = URL.createObjectURL(blob);
  link.download = name;
  link.click();
  URL.revokeObjectURL(link.href);
}

/* ---------- Settings ---------- */

function showColorMode() {
  const mode = chosen("color-mode");
  for (const field of document.querySelectorAll("[data-mode]")) {
    field.hidden = field.dataset.mode !== mode;
  }
  $("counts").hidden = mode === "custom";
}

function showCustomColorButtons() {
  const { length } = customColors();
  $("add-color").disabled = length >= MAX_CUSTOM_COLORS;
  $("remove-color").disabled = length <= 2;
  describeControls();
}

function addColor(color) {
  const input = document.createElement("input");
  input.type = "color";
  input.defaultValue = color;
  input.setAttribute("aria-label", `Color ${customColors().length + 1}`);
  $("add-color").before(input);
  showCustomColorButtons();
}

$("add-color").addEventListener("click", () => {
  addColor(MORE_COLORS[customColors().length % MORE_COLORS.length]);
  refresh();
});
$("remove-color").addEventListener("click", () => {
  $("add-color").previousElementSibling.remove();
  showCustomColorButtons();
  if ($("remove-color").disabled) $("add-color").focus();
  refresh();
});

/** The last choice in the menu that could be loaded. */
let lastShape = "";

/** Names of the images that a reload of the page dropped, by their purpose, and whether the colors
    came from the picture. */
let dropped = {};

/** The name of the image for `purpose`, or what to do if a reload dropped it. */
function imageName(purpose) {
  const [file] = $(`${purpose}-file`).files;
  if (file) return file.name;
  return dropped[purpose]
    ? `Choose ${dropped[purpose]} again. Images are not kept when the page is reloaded.`
    : "";
}

/** Shapes whose download failed. A stalled one would block another request for its address. */
const failedShapes = new Set();

/** The image of a built-in shape. Fails if there is none after a while. */
async function loadShape(name) {
  const signal = AbortSignal.timeout(LOADING_PATIENCE);
  const address = `shapes/${name}.webp`;
  const isRetry = failedShapes.has(name);
  failedShapes.add(name);
  const response = await fetch(isRetry ? `${address}?retry=${Date.now()}` : address, { signal });
  if (!response.ok) throw new Error(response.statusText);
  const image = await response.blob();
  failedShapes.delete(name);
  return image;
}

async function chooseShape() {
  $("shape-problem").textContent = "";
  const name = $("shape").value;
  $("shape-custom").hidden = name !== "custom";
  $("outline-field").hidden = !name;
  $("shape-name").textContent = imageName("shape");
  if (name === "custom") {
    images.shape = numbered($("shape-file").files[0]);
  } else if (name) {
    const image = await loadShape(name).catch(() => undefined);
    if ($("shape").value !== name) return;
    if (!image) {
      $("shape").value = lastShape;
      $("shape-custom").hidden = lastShape !== "custom";
      $("outline-field").hidden = !lastShape;
      $("shape-problem").textContent =
        "This shape could not be loaded. Check the connection and choose it again.";
      return;
    }
    images.shape = numbered(image);
  }
  lastShape = name;
  refresh();
}

function choosePicture() {
  const role = $("picture").value;
  images.picture = numbered($("picture-file").files[0]);
  $("picture-custom").hidden = !role;
  $("picture-name").textContent = imageName("picture");
  const isUsable = Boolean(role && images.picture);
  const fromPicture = $("color-mode").querySelector('[value="picture"]');
  fromPicture.disabled = !isUsable;
  if (isUsable && dropped.hasColors) {
    fromPicture.checked = true;
    dropped.hasColors = false;
  }
  if (!isUsable && fromPicture.checked) {
    $("color-mode").querySelector('[value="gradient"]').checked = true;
  }
  showColorMode();
  describeControls();
  refresh();
}

/** The chosen error correction while a higher one takes its place. */
let replacedErrorCorrection;

/** Raises error correction that is too low for a picture that the squares form, for as long as it is. */
function adjustErrorCorrection() {
  const menu = $("error-correction");
  const level = replacedErrorCorrection ?? menu.value;
  const isPicture = $("picture").value === "picture" && images.picture;
  const colors = chosen("color-mode") === "custom" ? customColors().length : Number(chosen("count"));
  const needed = isPicture ? pictureErrorCorrection(level, colors) : level;
  const isRaised = needed !== level;
  replacedErrorCorrection = isRaised ? level : undefined;
  if (menu.value !== needed) menu.value = needed;
  const name = (value) => menu.querySelector(`[value="${value}"]`).textContent.trim();
  const note = isRaised
    ? `${name(level)} is too low for a picture made of squares, so this is now ${name(needed)}.`
    : "";
  // Screen readers announce every change, even to the same text.
  if ($("error-correction-raised").textContent !== note) $("error-correction-raised").textContent = note;
}

/** Shows the color of the background and of the outline where it is the visitor's own. */
function showOwnColors() {
  for (const id of ["background", "outline"]) $(`${id}-color`).hidden = $(id).value !== "custom";
}

function showImagePixels() {
  const range = $("image-pixels");
  $("image-pixels-value").textContent = `${range.value} px`;
  range.setAttribute("aria-valuetext", `${range.value} pixels`);
  range.style.setProperty("--fill", (range.value - range.min) / (range.max - range.min));
}

$("side").append(...SIDES.map((side) => new Option(`${side} × ${side} squares`, side)));
FIRST_CUSTOM_COLORS.forEach(addColor);

function hasDefault(control) {
  switch (control.type) {
    case "radio":
      return control.checked === control.defaultChecked;
    case "select-one":
      return control.selectedOptions[0].defaultSelected;
    case "file":
      return control.files.length === 0;
    case "color":
    case "range":
      return control.value === control.defaultValue;
    default:
      return true;
  }
}

/** Settings that can be written down, which images cannot. */
const writable = () =>
  [...$("settings-form").elements].filter(({ type, id, name }) => type !== "file" && (id || name));

/** The settings as plain data, without the images. */
function writtenSettings() {
  const chosenOnes = writable().filter(({ type, checked }) => type !== "radio" || checked);
  const values = Object.fromEntries(chosenOnes.map(({ id, name, value }) => [id || name, value]));
  // The choice of the visitor, not the higher one that stands in for it.
  if (replacedErrorCorrection) values["error-correction"] = replacedErrorCorrection;
  return { colors: customColors(), values };
}

/** Keeps the text and the settings until the tab is closed, in case the page is reloaded. */
function remember() {
  const nameOf = (purpose) => $(`${purpose}-file`).files[0]?.name ?? dropped[purpose];
  const names = {
    shape: $("shape").value === "custom" ? nameOf("shape") : undefined,
    picture: $("picture").value ? nameOf("picture") : undefined,
    hasColors: chosen("color-mode") === "picture" || dropped.hasColors,
  };
  const work = { text: $("text").value, ...writtenSettings(), names };
  try {
    sessionStorage.setItem("qoolr-session", JSON.stringify(work));
  } catch {
    /* The work then lasts until the page is reloaded. */
  }
}

/** Brings back the settings that were remembered, after the page did so for the text, and asks for the images, which it is without. */
function recall() {
  let work;
  try {
    work = JSON.parse(sessionStorage.getItem("qoolr-session"));
  } catch {
    /* Without storage there is nothing to bring back. */
  }
  // Without settings, the page was left before they could be written down.
  if (!work?.values) return;
  const { values, names } = work;
  dropped = names;
  if (!names.shape && values.shape === "custom") values.shape = "";
  if (!names.picture) values.picture = "";
  // On phones the settings are folded, which would hide that an image is missing.
  if (values.shape === "custom" || values.picture) $("settings").open = true;
  if (values["color-mode"] === "picture") values["color-mode"] = "gradient";
  chooseSettings(work);
}

/** Puts settings from {@link writtenSettings} into the form. */
function chooseSettings({ colors, values }) {
  setCustomColors(colors);
  for (const control of writable()) {
    const value = values[control.id || control.name];
    if (value === undefined) continue;
    if (control.type === "radio") control.checked = control.value === value;
    else control.value = value;
  }
}

function setCustomColors(colors) {
  $("custom-colors").querySelectorAll("input").forEach((input) => input.remove());
  colors.forEach(addColor);
}

/** The settings and images before the latest reset, until another setting changes. */
let beforeReset;

/** The list that a file input has for `files`. */
function fileList(files) {
  const transfer = new DataTransfer();
  for (const file of files) transfer.items.add(file);
  return transfer.files;
}

/** Offers the reset only while there is something to reset, and then its undoing. */
function showReset() {
  const areDefault =
    [...$("settings-form").elements].every(hasDefault) &&
    customColors().join() === FIRST_CUSTOM_COLORS.join();
  const button = $("reset-settings");
  if (!areDefault) beforeReset = undefined;
  button.disabled = areDefault && !beforeReset;
  button.textContent = beforeReset ? "Undo the reset" : "Reset settings";
  button.dataset.tooltip = beforeReset
    ? "Brings back the settings from before."
    : "Returns every setting to its default. Your text stays.";
  describeControls();
}

$("reset-settings").addEventListener("click", () => {
  if (beforeReset) {
    const { files, names, ...settings } = beforeReset;
    dropped = names;
    beforeReset = undefined;
    [$("shape-file").files, $("picture-file").files] = files.map(fileList);
    // The colors of the picture can be chosen only while there is one.
    $("color-mode").querySelector('[value="picture"]').disabled = false;
    chooseSettings(settings);
    showAllSettings();
    return;
  }
  // The reset empties the lists of the inputs.
  const files = [[...$("shape-file").files], [...$("picture-file").files]];
  const settings = { ...writtenSettings(), files, names: dropped };
  // Resetting the form alone leaves the old choice on show in a closed menu.
  for (const option of $("settings-form").querySelectorAll("option[selected]")) option.selected = true;
  $("settings-form").reset();
  replacedErrorCorrection = undefined;
  countBeforeInks = undefined;
  dropped = {};
  setCustomColors(FIRST_CUSTOM_COLORS);
  beforeReset = settings;
  showAllSettings();
});

/** Brings the page in line with a form that was filled in at once. */
function showAllSettings() {
  showCounts();
  showOwnColors();
  showImagePixels();
  chooseShape();
  choosePicture();
}

$("settings").addEventListener("input", (event) => {
  $("text-problem").textContent = "";
  switch (event.target.id || event.target.name) {
    case "shape":
    case "shape-file":
      chooseShape();
      return;
    case "picture":
    case "picture-file":
      choosePicture();
      return;
    case "color-mode":
      dropped.hasColors = false;
      showColorMode();
      suggestCount();
      showCounts();
      break;
    case "gradient":
    case "color-set":
      suggestCount();
      showCounts();
      break;
    case "count":
      countBeforeInks = undefined;
      break;
    case "background":
    case "outline":
      showOwnColors();
      break;
    case "image-pixels":
      showImagePixels();
      break;
    case "error-correction":
      replacedErrorCorrection = undefined;
      break;
  }
  refresh();
});

/** Number of colors that CMYK replaced, until the visitor chooses one. */
let countBeforeInks;

function usesInks() {
  return chosen("color-mode") === "set" && $("color-set").value === "cmyk";
}

/** Switches to 4 colors for CMYK, and back when other colors are chosen. */
function suggestCount() {
  const count = usesInks() ? "4" : countBeforeInks;
  if (!count) return;
  countBeforeInks = usesInks() ? (countBeforeInks ?? chosen("count")) : undefined;
  document.querySelector(`[name="count"][value="${count}"]`).checked = true;
}

/**
 * Hides the numbers of colors that the chosen palette does not come in. If the present one is among
 * them, the nearest takes its place.
 */
function showCounts() {
  const menus = { gradient: $("gradient"), set: $("color-set") };
  const option = menus[chosen("color-mode")]?.selectedOptions[0];
  const offered = option?.closest("[data-counts]")?.dataset.counts.split(" ");
  const radios = [...document.querySelectorAll('[name="count"]')];
  for (const radio of radios) {
    radio.parentElement.hidden = Boolean(offered) && !offered.includes(radio.value);
  }
  const index = radios.findIndex((radio) => radio.checked);
  if (!radios[index].parentElement.hidden) return;
  const usable = radios.filter((radio) => !radio.parentElement.hidden);
  const steps = (radio) => Math.abs(radios.indexOf(radio) - index);
  usable.reduce((a, b) => (steps(b) < steps(a) ? b : a)).checked = true;
}

/**
 * Stores the page, so that later visits need no connection. This starts once everything has loaded,
 * because it would compete for the connection.
 */
function workOffline() {
  navigator.serviceWorker?.register("offline.js").catch(() => {
    /* Then later visits need one. */
  });
}

/** Puts a few squares of its colors next to every name in the palette menus. */
async function fillMenus() {
  const options = [...document.querySelectorAll(".swatched option:not(:has(.swatches))")];
  const names = options.map((option) => option.value);
  const samples = await encoding.run("samples", { names, count: MENU_SWATCHES }).catch(() => {
    // The names alone are enough, and the code shows the same error.
    return names.map(() => []);
  });
  if (samples[0]?.length > 0) workOffline();
  options.forEach((option, index) => {
    if (samples[index].length === 0) return;
    const strip = document.createElement("span");
    strip.className = "swatches";
    strip.append(...samples[index].slice(0, MENU_SWATCHES).map(swatch));
    option.append(strip);
  });
}

/** Puts a small picture of what it stands for before every option of a menu. */
function illustrate(id, className, draw) {
  for (const [index, option] of [...$(id).options].entries()) {
    const image = document.createElement("span");
    image.className = className;
    draw(image, option.value, index);
    option.prepend(image);
  }
}

illustrate("shape", "silhouette", (image, name) => {
  if (name === "custom") image.classList.add("own");
  else if (name) image.style.setProperty("--image", `url("shapes/${name}.webp")`);
});
illustrate("background", "chip", (chip, value) => {
  if (value.startsWith("#")) chip.style.background = value;
  else chip.classList.add(value || "lightest");
});
illustrate("error-correction", "level", (level, _, index) => {
  level.append(...Array.from({ length: 4 }, () => document.createElement("i")));
  for (const square of [...level.children].slice(0, index + 1)) square.className = "on";
});

/**
 * Shows the chosen option, colors included, on the closed menu. The browser copies the option as it
 * is at this moment. Browsers that cannot style menus show its name.
 */
function dressMenu(select) {
  if (!CSS.supports("appearance: base-select")) return;
  const face = document.createElement("button");
  face.append(document.createElement("selectedcontent"));
  select.prepend(face);
}

document.querySelectorAll("select:not(.swatched)").forEach(dressMenu);

/* ---------- Decode ---------- */

/** Longest side of an image that the browser opens for the decoder. */
const MAX_CONVERTED_PIXELS = 5000;

/** Opens what only the browser can, such as SVG, AVIF, HEIC in Safari or a huge photo. */
async function converted(image) {
  await image.decode();
  const { naturalWidth: width, naturalHeight: height } = image;
  const scale = Math.min(1, MAX_CONVERTED_PIXELS / Math.max(width, height));
  const canvas = new OffscreenCanvas(Math.ceil(width * scale), Math.ceil(height * scale));
  canvas.getContext("2d").drawImage(image, 0, 0, canvas.width, canvas.height);
  return canvas.convertToBlob();
}

/** Reads `file`, and returns it with the result, or a copy of `image` that took its place. */
async function decode(file, image) {
  try {
    return [file, await decoding.run("decode", { file })];
  } catch (error) {
    if (error.canRetry || error.isStopped) throw error;
    const copy = await converted(image).catch(async () => {
      throw (await isHeic(file)) ? new Error(HEIC_PROBLEM) : error;
    });
    return [copy, await decoding.run("decode", { file: copy })];
  }
}

/** Whether the content of `file` is a photo of an iPhone, whatever its name is. */
async function isHeic(file) {
  return /^ftyp(hei|hev|mif1|msf1)/.test(await file.slice(4, 12).text());
}

const HEIC_PROBLEM =
  "This browser cannot open HEIC photos. Take a screenshot of the photo, or save it as JPEG.";

/** Calls `warn` if the decoder is still loading after a while. */
const watchDecoder = (warn) =>
  setTimeout(() => decoding.isLoading && warn(), LOADING_PATIENCE);

const read = latestOnly(async ({ file, image }) => {
  $("decode-error").hidden = true;
  $("texts").replaceChildren();
  $("decode-stats").textContent = "Reading…";
  announceReading("Reading…");
  clearTrials();
  const slow = watchDecoder(() => {
    const message = "Still loading. The image is read as soon as that is done. If this takes much longer, check the connection and choose it again.";
    $("decode-stats").textContent = message;
    announceReading(message);
  });
  try {
    const [readable, reading] = await decode(file, image);
    showReading(reading);
    const count = reading.codes.length;
    testable = count > 0 ? { ...numbered(readable), count } : undefined;
    $("run-trials").disabled = !testable;
    describeControls();
  } catch (error) {
    if (error.isStopped) return;
    $("photo").hidden = true;
    $("decode-stats").textContent = "";
    showProblems([error.message]);
  } finally {
    clearTimeout(slow);
  }
  // The place of the result is settled once the image above has its size.
  await image.decode().catch(() => {});
  await new Promise((resolve) => setTimeout(resolve));
  reveal($("readout"));
});

/** Scrolls as little as possible to show `element`, or its beginning if it is too high. */
function reveal(element) {
  const { top, height } = element.getBoundingClientRect();
  const block = top < 0 || height > innerHeight ? "start" : "nearest";
  element.scrollIntoView({ block, behavior: isStill.matches ? "instant" : "smooth" });
}

/** Letters of a text that are enough to recognize it. */
const EXCERPT = 60;

function showReading(reading) {
  const { width, height, codes, errors, unreadableCorners, decodeTime } = reading;
  const read = codes.map(({ corners }) => ({ corners, isRead: true }));
  const unreadable = quads(unreadableCorners).map((corners) => ({ corners, isRead: false }));
  const count = read.length + unreadable.length;
  $("photo").append(...places(width, height, [...read, ...unreadable]));
  if (count === 0) {
    $("decode-stats").textContent = "";
    showProblems([
      "No qoolr code was found in this image. Ordinary QR codes cannot be read here. If there is a qoolr code, choose a sharper image or one from closer.",
    ]);
    return;
  }
  const share = codes.length === count ? count : `${codes.length} of ${count}`;
  const result = `${share} ${count === 1 ? "code" : "codes"} read`;
  $("decode-stats").textContent = `${result} in ${duration(decodeTime)}`;
  showProblems(errors);
  const excerpt = [...(codes[0]?.text ?? "").slice(0, 2 * EXCERPT)].slice(0, EXCERPT).join("");
  announceReading(excerpt ? `${result}: ${excerpt}` : result, true);
  $("texts").replaceChildren(
    ...codes.map((code, index) => codeBlock(code, count > 1 ? `Code ${index + 1}` : undefined)),
  );
}

function showProblems(problems) {
  // An alert says them at once, so that nothing older may follow.
  if (problems.length > 0) announceReading("");
  $("decode-error").replaceChildren(...problems.map(line));
  $("decode-error").hidden = problems.length === 0;
}

/** Splits the corners of several codes into those of each. */
function quads(corners) {
  return Array.from({ length: corners.length / 8 }, (_, code) =>
    corners.slice(8 * code, 8 * code + 8),
  );
}

/** Outlines of all codes to draw over the photo, and if there are several, a number in each. */
function places(width, height, codes) {
  const namespace = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(namespace, "svg");
  svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
  svg.setAttribute("aria-hidden", "true");
  const numbers = codes.map(({ corners, isRead }, index) => {
    const name = isRead ? "read" : "unreadable";
    const polygon = document.createElementNS(namespace, "polygon");
    polygon.setAttribute("points", corners.join(" "));
    polygon.setAttribute("class", name);
    svg.append(polygon);

    const number = document.createElement("span");
    number.className = `number ${name}`;
    number.textContent = index + 1;
    const middle = (axis) =>
      (corners[axis] + corners[axis + 2] + corners[axis + 4] + corners[axis + 6]) / 4;
    number.style.left = `${(100 * middle(0)) / width}%`;
    number.style.top = `${(100 * middle(1)) / height}%`;
    return number;
  });
  return codes.length > 1 ? [svg, ...numbers] : [svg];
}

/** Shows the text of a code and what else it says. */
function codeBlock({ text, fileName }, source) {
  const block = document.createElement("div");
  block.className = "text";
  if (source) {
    const title = document.createElement("h3");
    title.textContent = source;
    block.append(title);
  }
  if (text === undefined) {
    const file = fileName ? `the file ${fileName}` : "a file";
    block.append(note(`This code holds ${file} instead of text. Save it with the qoolr command line.`));
    return block;
  }
  const content = document.createElement("pre");
  content.tabIndex = 0;
  content.dir = "auto";
  const parts = linked(text);
  // Some content blockers for Safari wrap `append` such that it fails with a string.
  content.replaceChildren(
    ...parts.map((part) => (part.url ? link(part.url, part.text, !part.isPlain) : part.text)),
  );
  const row = document.createElement("div");
  row.className = "row";
  const copy = document.createElement("button");
  copy.type = "button";
  copy.textContent = "Copy";
  copy.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(text);
      confirmCopy(copy);
    } catch {
      showProblems(["The browser did not allow copying. Select the text and copy it yourself."]);
    }
  });
  const download = document.createElement("button");
  download.type = "button";
  download.textContent = fileName ? `Save ${fileName}` : "Save as .txt";
  download.addEventListener("click", () =>
    save(new Blob([text], { type: "text/plain" }), fileName ?? "qoolr.txt"));
  const length = document.createElement("span");
  length.className = "hint";
  length.textContent = size(utf8.encode(text).length);
  // A code with a single address is most likely there for it.
  const addresses = parts.filter(({ url }) => url);
  if (addresses.length === 1) {
    const [{ url }] = addresses;
    const open = link(url, purpose(url));
    open.className = "button";
    row.append(open);
  }
  row.append(copy);
  if (canShare) {
    const pass = document.createElement("button");
    pass.type = "button";
    pass.textContent = "Share";
    pass.addEventListener("click", () => share({ text }, (message) => showProblems([message])));
    row.append(pass);
  }
  row.append(download, length);
  block.append(content, row);
  return block;
}

/** What a tap on the address does. */
function purpose({ protocol, hostname, pathname }) {
  if (protocol === "mailto:") return `Email ${pathname}`;
  if (protocol === "tel:") return `Call ${pathname}`;
  return `Open ${hostname}`;
}

/** Leads out of the page, which stays open. Names the site if `isUnclear` where that is. */
function link(url, text, isUnclear = false) {
  const anchor = document.createElement("a");
  if (isUnclear) anchor.dataset.site = url.hostname;
  anchor.href = url.href;
  anchor.target = "_blank";
  anchor.rel = "noopener noreferrer";
  anchor.textContent = text;
  return anchor;
}

function note(text) {
  const paragraph = document.createElement("p");
  paragraph.className = "hint";
  paragraph.textContent = text;
  return paragraph;
}

function openPhoto(file) {
  if (!file) return;
  stopCamera();
  // Nobody waits for the last image anymore. This also tries again after the connection has stalled.
  decoding.stop();
  const image = new Image();
  image.alt = "The chosen image";
  image.src = URL.createObjectURL(file);
  image.addEventListener("load", () => {
    const { naturalWidth: width, naturalHeight: height } = image;
    $("photo").style.setProperty("--ratio", width / height);
    $("photo").style.setProperty("--width", `${width}px`);
  });
  $("photo").replaceChildren(image);
  $("photo").hidden = false;
  // The decoder may still need the image after it has loaded.
  read({ file, image }).then(() => URL.revokeObjectURL(image.src));
}

onFile($("photo-file"), openPhoto);
acceptDrops($("drop"), openPhoto);
document.addEventListener("paste", (event) => {
  const image = [...event.clipboardData.files].find((file) => file.type.startsWith("image/"));
  if (!image) return;
  event.preventDefault();
  openPhoto(image);
});
$("read-own").addEventListener("click", async () => {
  try {
    openPhoto(new Blob([await encoding.run("save", { format: "png" })], { type: "image/png" }));
  } catch (error) {
    showProblems([error.message]);
  }
});

/* ---------- Camera ---------- */

const CAMERA_PROBLEMS = {
  NotAllowedError:
    "The browser does not let this page use the camera. Allow it in the site settings, or choose an image.",
  NotFoundError: "This device has no camera. Choose an image instead.",
  NotReadableError: "Another app is using the camera. Close it and try again.",
};
/** Milliseconds from one scan to the next, on average. More would only drain the battery. */
const SCAN_INTERVAL = 100;
/** Milliseconds without a result until a frame is searched as thoroughly as a photo. */
const THOROUGH_INTERVAL = 1000;
/** Searches these frames. It can take long, and meanwhile the quick scans go on. */
const scrutinizing = new Engine(startWorker);
const viewfinder = $("viewfinder");
let isScanning = false;
/** Counts the scans, so that what is left of a stopped one is ignored. */
let lastScan = 0;

function setScanning(isRunning) {
  lastScan += 1;
  isScanning = isRunning;
  $("scanner").hidden = !isScanning;
  $("drop").hidden = isScanning;
  $("camera-label").textContent = isScanning ? "Stop the camera" : "Scan with the camera";
  $("scan-hint").textContent = "Starting the camera…";
}

function stopCamera() {
  if (!isScanning) return;
  setScanning(false);
  turnOff(viewfinder.srcObject);
  viewfinder.srcObject = null;
  scrutinizing.stop();
}

function turnOff(stream) {
  for (const track of stream?.getTracks() ?? []) track.stop();
}

/** Shows the picture of the camera together with the button that stops it. */
function revealScanner() {
  $("scanner").scrollIntoView({ block: "nearest" });
  $("use-camera").scrollIntoView({ block: "nearest" });
}

/** Looks for codes in what the camera shows now. */
async function scanFrame(engine, isQuick) {
  const frame = await createImageBitmap(viewfinder);
  return engine.run("scan", { frame, isQuick }, [frame]);
}

/** Searches a frame thoroughly now and then, which finds codes that are tilted a lot or damaged. */
async function scrutinize(isOver, onSeen) {
  while (!isOver()) {
    await new Promise((resolve) => setTimeout(resolve, THOROUGH_INTERVAL));
    if (isOver()) return;
    // A second download would slow down the first.
    if (decoding.isLoading) continue;
    const { isSeen, photo } = await scanFrame(scrutinizing, false);
    if (isOver()) return;
    openPhoto(photo);
    onSeen(isSeen);
  }
}

/** Reads frames of the camera, one after another, until one shows a code. */
async function scan() {
  setScanning(true);
  revealScanner();
  const thisScan = lastScan;
  const isOver = () => thisScan !== lastScan;
  $("decode-error").hidden = true;
  const slow = watchDecoder(() => {
    if (!isOver()) $("scan-hint").textContent = "Still loading. Scanning starts as soon as that is done.";
  });
  try {
    const stream = await navigator.mediaDevices.getUserMedia({
      video: { facingMode: "environment", width: { ideal: 1920 }, height: { ideal: 1080 } },
    });
    if (isOver()) return turnOff(stream);
    const [track] = stream.getVideoTracks();
    track.addEventListener("ended", () => isOver() || stopCamera());
    // People expect to see themselves as in a mirror.
    viewfinder.classList.toggle("mirrored", track.getSettings().facingMode !== "environment");
    viewfinder.srcObject = stream;
    await viewfinder.play();
    revealScanner();
    let wasSeen = false;
    scrutinize(isOver, (isSeen) => (wasSeen = isSeen)).catch(() => {
      /* The quick scans go on, and report problems. */
    });
    let due = performance.now();
    while (!isOver()) {
      await new Promise((resolve) => setTimeout(resolve, due - performance.now()));
      await new Promise((resolve) => viewfinder.requestVideoFrameCallback(resolve));
      // Counting from the due time makes up for the wait for a frame.
      due = Math.max(due + SCAN_INTERVAL, performance.now());
      const { isSeen, photo } = await scanFrame(decoding, true);
      if (isOver()) return;
      openPhoto(photo);
      $("scan-hint").textContent = isSeen || wasSeen ? "Hold still or move closer." : "Point the camera straight at a qoolr code. QR codes do not work here.";
    }
  } catch (error) {
    if (isOver()) return;
    stopCamera();
    showProblems([CAMERA_PROBLEMS[error.name] ?? error.message]);
    reveal($("readout"));
  } finally {
    clearTimeout(slow);
  }
}

$("use-camera").hidden =
  !navigator.mediaDevices?.getUserMedia || !("requestVideoFrameCallback" in viewfinder);
$("use-camera").addEventListener("click", () => (isScanning ? stopCamera() : scan()));
document.addEventListener("visibilitychange", () => document.hidden && stopCamera());

/* ---------- Stress test ---------- */

/** The image that was read last, if it has a text. */
let testable;
/** Counts the tests, so that what is left of a stopped one is ignored. */
let lastTest = 0;
let isTesting = false;

/** Makes the button stop the present test or start one. */
function setTesting(isRunning) {
  isTesting = isRunning;
  const button = $("run-trials");
  button.textContent = isTesting ? "Stop" : "Test this code";
  button.classList.toggle("plain", isTesting);
  button.dataset.tooltip = isTesting
    ? "Keeps the photos taken so far."
    : "Photographs the code that was read above.";
  describeControls();
}

function endTest() {
  lastTest += 1;
  for (const tester of testers) tester.stop();
  setTesting(false);
}

function clearTrials() {
  endTest();
  for (const image of $("trials").querySelectorAll("img[src]")) URL.revokeObjectURL(image.src);
  $("trials").replaceChildren();
  $("trial-stats").replaceChildren();
  $("run-trials").disabled = true;
  testable = undefined;
}

async function runTrials() {
  const image = testable;
  clearTrials();
  testable = image;
  $("run-trials").disabled = false;
  setTesting(true);
  const test = lastTest;
  const severity = chosen("severity");
  const cards = CONDITIONS.map(trialCard);
  $("trials").append(...cards.map(({ item }) => item));
  $("trial-stats").textContent = "Taking photos…";

  const waiting = cards.values();
  const work = async (tester) => {
    // All testers take from the same list.
    for (const card of waiting) {
      const trial = await tester
        .run("trial", { image, condition: card.condition, severity })
        .catch(({ message }) => ({ problem: message }));
      if (test !== lastTest) return;
      card.show(trial, image.count);
    }
  };
  await Promise.all(testers.map(work));
  if (test !== lastTest) return;
  setTesting(false);
  $("trial-stats").replaceChildren(...summary());
}

function stopTrials() {
  endTest();
  for (const item of $("trials").querySelectorAll("li:not(:has(.verdict))")) item.remove();
  $("trial-stats").replaceChildren(line("Stopped"), ...summary());
}

/** Lines that say how many of the photos could be read. */
function summary() {
  const photos = $("trials").childElementCount;
  const passed = $("trials").querySelectorAll(".passed").length;
  if (photos === 0) return [];
  const share = passed === photos ? "all" : `${passed} of`;
  const result = line(`Read in ${share} ${photos} ${photos === 1 ? "photo" : "photos"}`);
  const advice = line("More error correction or fewer colors can help.");
  return passed === photos ? [result] : [result, advice];
}

/** A place for one photo and its result, which opens larger. */
function trialCard([condition, name, story]) {
  const item = document.createElement("li");
  const button = document.createElement("button");
  button.type = "button";
  button.disabled = true;
  const image = document.createElement("img");
  image.alt = "";
  const title = document.createElement("span");
  title.textContent = name;
  button.append(image, title);
  item.append(button);

  const show = ({ photo, corners, missed, problem }, count) => {
    if (photo) image.src = URL.createObjectURL(new Blob([photo], { type: "image/jpeg" }));
    const verdict = document.createElement("span");
    const read = photo ? count - missed.length : 0;
    showVerdict(verdict, read, count);
    const note = read > 0 && read < count ? `Missed ${codeNumbers(missed)}` : "";
    button.append(verdict, line(note));
    button.disabled = !photo;
    button.addEventListener("click", () => {
      showTrialPhoto(image, count > 1 ? quads(corners) : [], missed);
      $("trial-name").textContent = name;
      showVerdict($("trial-verdict"), read, count);
      $("trial-story").textContent = story;
      $("trial-problem").textContent = [note && `${note}.`, problem].filter(Boolean).join(" ");
      $("trial").showModal();
    });
  };
  return { condition, item, show };
}

/** Names codes by their numbers in the photo that was read, which start at 1. */
function codeNumbers(codes) {
  return `${codes.length === 1 ? "code" : "codes"} ${Array.from(codes, (code) => code + 1).join(", ")}`;
}

/**
 * Shows the photo of a card in the dialog, with outlines of the codes in `corners`. Numbers would
 * hide codes that are far away.
 */
function showTrialPhoto(image, corners, missed) {
  const { naturalWidth: width, naturalHeight: height } = image;
  const photo = image.cloneNode();
  photo.alt = "The simulated photo";
  const codes = corners.map((corners, index) => ({ corners, isRead: !missed.includes(index) }));
  $("trial-photo").style.setProperty("--ratio", width / height);
  const [outlines, ...numbers] = places(width, height, codes);
  const isLarge = ([left, top, right, low]) => Math.hypot(right - left, low - top) > width / 20;
  $("trial-photo").replaceChildren(photo, outlines, ...(corners.every(isLarge) ? numbers : []));
}

function showVerdict(element, read, count) {
  const isRead = read === count;
  element.className = `verdict ${isRead ? "passed" : "failed"}`;
  const label = isRead ? "Read" : read === 0 ? "Not read" : `${read} of ${count} read`;
  element.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#${isRead ? "check" : "cross"}" /></svg>${label}`;
}

$("run-trials").addEventListener("click", ({ detail }) => {
  // The second click of a double click would stop the test that the first one started.
  if (detail > 1) return;
  if (isTesting) stopTrials();
  else runTrials();
});
$("severities").addEventListener("change", () => {
  if ($("trials").hasChildNodes()) runTrials();
});
for (const dialog of [$("trial"), $("poster")]) {
  dialog.addEventListener("click", ({ target }) => target === dialog && dialog.close());
}

/* ---------- Files ---------- */

/** Calls `open` for every chosen file, also if the same one is chosen twice. */
function onFile(input, open) {
  input.addEventListener("change", () => {
    const [file] = input.files;
    input.value = "";
    open(file);
  });
}

function acceptDrops(target, open) {
  target.addEventListener("dragover", (event) => {
    if (!event.dataTransfer.types.includes("Files")) return;
    event.preventDefault();
    target.classList.add("is-target");
  });
  target.addEventListener("dragleave", () => target.classList.remove("is-target"));
  target.addEventListener("drop", (event) => {
    target.classList.remove("is-target");
    if (event.dataTransfer.files.length === 0) return;
    event.preventDefault();
    open(event.dataTransfer.files[0]);
  });
}

// A file that misses its target would otherwise replace the page.
for (const type of ["dragover", "drop"]) {
  addEventListener(type, (event) => {
    if (event.dataTransfer.types.includes("Files")) event.preventDefault();
  });
}

// On narrow screens the settings would push Decode out of sight. Wide ones have no heading to click.
const wideScreen = matchMedia("(min-width: 48rem)");
const showSettings = () => ($("settings").open = wideScreen.matches);
wideScreen.addEventListener("change", showSettings);
showSettings();
early.stop();
recall();
showAllSettings();
watchLoading();
fillMenus().finally(() => document.querySelectorAll(".swatched").forEach(dressMenu));
