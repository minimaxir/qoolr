import {
  CONDITIONS,
  Engine,
  SIDES,
  duration,
  latestOnly,
  mosaicProtection,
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

/** Tiles that the margin adds to a side of the image. */
const MARGIN = 2;

const $ = (id) => document.getElementById(id);
/** Value of the chosen radio button. */
const chosen = (name) => document.querySelector(`[name="${name}"]:checked`).value;
const startWorker = () =>
  new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
const encoding = new Engine(startWorker);
// Reading a poor photo can take seconds, during which the code on the left stays live.
const decoding = new Engine(startWorker);

/** Photos of the stress test are taken side by side, with one processor left for the page. */
const testers = Array.from(
  { length: Math.max(1, Math.min(4, navigator.hardwareConcurrency - 1)) },
  () => new Engine(startWorker),
);

/** Files behind the outline and the picture, numbered so that the worker knows new ones. */
const images = { outline: undefined, picture: undefined };
let lastImage = 0;
const numbered = (file) => file && { id: ++lastImage, file };

/* ---------- Theme ---------- */

const systemTheme = matchMedia("(prefers-color-scheme: dark)");

function showTheme() {
  const { theme } = document.documentElement.dataset;
  const isDark = theme ? theme === "dark" : systemTheme.matches;
  const label = `Switch to the ${isDark ? "light" : "dark"} theme`;
  $("theme").setAttribute("aria-pressed", String(isDark));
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

/* ---------- Tooltips ---------- */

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
  const grout = $("grout").value;
  const role = $("picture").value;
  return {
    palette: palette(),
    protection: $("protection").value,
    side: Number($("side").value) || undefined,
    shape: chosen("shape"),
    grout: grout === "custom" ? $("grout-color").value : grout.startsWith("#") ? grout : undefined,
    transparent: grout === "transparent",
    imagePixels: Number($("image-pixels").value),
    outline: $("outline").value ? images.outline : undefined,
    picture: role ? images.picture : undefined,
    pictureRole: role,
  };
}

function setCodeButtons(isReady) {
  for (const button of codeButtons) button.disabled = !isReady;
  describeControls();
}

/** Removes the last code, so that it is never taken for the one of the current text. */
function clearCode(message, isError) {
  $("canvas").hidden = true;
  glaze.clear();
  $("stage-status").hidden = isError;
  $("encode-error").hidden = !isError;
  $(isError ? "encode-error" : "stage-status").textContent = message;
  $("encode-stats").textContent = "";
  $("strip").replaceChildren();
  $("strip-hint").hidden = true;
  $("protection-hint").textContent = "";
  $("image-pixels-hint").textContent = "";
  setCodeButtons(false);
}

function showCode({ rgba, pixels, tilePixels, side, parity, colors, encodeTime, drawTime }) {
  $("canvas").hidden = false;
  glaze.show({ rgba, pixels, cells: side + MARGIN });
  paintPage(colors, rgba.subarray(0, 4));
  $("stage-status").hidden = true;
  $("encode-error").hidden = true;
  $("encode-stats").replaceChildren(
    line(`${side} × ${side} tiles, ${pixels} × ${pixels} px`),
    // Where the line is too long, it breaks after the comma.
    line(`Encoded in ${duration(encodeTime)}, drawn in ${duration(drawTime)}`.replace(/(?<!,) /g, "\u00a0")),
  );
  $("strip").replaceChildren(...colors.map(swatch));
  const listed = customColors().length;
  const isListed = chosen("color-mode") === "custom";
  $("strip").hidden = isListed && listed === colors.length;
  $("strip-hint").hidden = !isListed || listed === colors.length;
  $("strip-hint").textContent =
    `Codes have 2, 4, 8 or 16 colors, so the ${colors.length} most distinct of your ${listed} are used.`;
  $("protection-hint").textContent =
    `${Math.round(parity * 100)}% of this code is error correction. A shorter text or a larger code leaves more room for it.`;
  $("image-pixels-hint").textContent =
    `Each tile gets ${tilePixels} ${tilePixels === 1 ? "pixel" : "pixels"} per side at this image size.`;
  setCodeButtons(true);
}

/** Glazes the page in the colors of the code, and sets the code in a wall of its own grout. */
function paintPage(colors, [red, green, blue, alpha]) {
  const { style } = document.documentElement;
  const [encode, decode] = seeds(colors);
  style.setProperty("--encode-seed", encode);
  style.setProperty("--decode-seed", decode);
  style.setProperty("--grout", `rgb(${red} ${green} ${blue} / ${alpha / 255})`);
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
  const tile = document.createElement("i");
  tile.style.backgroundColor = color;
  return tile;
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

const refresh = latestOnly(async () => {
  adjustProtection();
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
    clearCode(error.message, true);
  } finally {
    clearTimeout(slow);
    $("stage").classList.remove("is-slow");
    $("stage").setAttribute("aria-busy", "false");
  }
});

$("text").addEventListener("input", refresh);

async function openText(file) {
  if (!file) return;
  if (file.size > MAX_TEXT_BYTES) {
    clearCode(
      `${file.name} has ${size(file.size)}, and the limit is ${size(MAX_TEXT_BYTES)}. Choose a shorter file.`,
      true,
    );
    return;
  }
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
    $("text").value = text;
    refresh();
  } catch {
    clearCode(`${file.name} is not a text file in UTF-8. Choose another file.`, true);
  }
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
  }
});

function confirmCopy(label) {
  label.textContent = "Copied";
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
  refresh();
});

async function chooseOutline() {
  const name = $("outline").value;
  $("outline-custom").hidden = name !== "custom";
  if (name === "custom") {
    images.outline = numbered($("outline-file").files[0]);
  } else if (name) {
    const response = await fetch(`outlines/${name}.webp`).catch(() => undefined);
    if ($("outline").value !== name) return;
    if (!response?.ok) {
      $("outline").value = "";
      clearCode("The outline could not be loaded. Check the connection and choose it again.", true);
      return;
    }
    images.outline = numbered(await response.blob());
  }
  refresh();
}

function choosePicture() {
  const role = $("picture").value;
  images.picture = numbered($("picture-file").files[0]);
  $("picture-custom").hidden = !role;
  const isUsable = Boolean(role && images.picture);
  const fromPicture = $("color-mode").querySelector('[value="picture"]');
  fromPicture.disabled = !isUsable;
  if (!isUsable && fromPicture.checked) {
    $("color-mode").querySelector('[value="gradient"]').checked = true;
  }
  showColorMode();
  describeControls();
  refresh();
}

/** The chosen protection while a stronger one takes its place. */
let replacedProtection;

/** Raises a protection that is too weak for a picture built from the tiles, for as long as it is. */
function adjustProtection() {
  const menu = $("protection");
  const level = replacedProtection ?? menu.value;
  const isMosaic = $("picture").value === "mosaic" && images.picture;
  const colors = chosen("color-mode") === "custom" ? customColors().length : Number(chosen("count"));
  const needed = isMosaic ? mosaicProtection(level, colors) : level;
  const isRaised = needed !== level;
  replacedProtection = isRaised ? level : undefined;
  if (menu.value !== needed) menu.value = needed;
  const name = (value) => menu.querySelector(`[value="${value}"]`).textContent.trim();
  const note = isRaised
    ? `${name(level)} is too weak for a picture built from the tiles, so this is now ${name(needed)}.`
    : "";
  // Screen readers announce every change, even to the same text.
  if ($("protection-raised").textContent !== note) $("protection-raised").textContent = note;
}

function showGroutColor() {
  $("grout-color").hidden = $("grout").value !== "custom";
}

function showImagePixels() {
  const range = $("image-pixels");
  $("image-pixels-value").textContent = `${range.value} px`;
  range.setAttribute("aria-valuetext", `${range.value} pixels`);
  range.style.setProperty("--fill", (range.value - range.min) / (range.max - range.min));
}

$("side").append(...SIDES.map((side) => new Option(`${side} × ${side} tiles`, side)));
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

/** Offers the reset only while there is something to reset. */
function showReset() {
  const areDefault =
    [...$("settings-form").elements].every(hasDefault) &&
    customColors().join() === FIRST_CUSTOM_COLORS.join();
  $("reset-settings").disabled = areDefault;
  describeControls();
}

$("reset-settings").addEventListener("click", () => {
  // Resetting the form alone leaves the old choice on show in a closed menu.
  for (const option of $("settings-form").querySelectorAll("option[selected]")) option.selected = true;
  $("settings-form").reset();
  replacedProtection = undefined;
  $("custom-colors").querySelectorAll("input").forEach((input) => input.remove());
  FIRST_CUSTOM_COLORS.forEach(addColor);
  showCounts();
  showGroutColor();
  showImagePixels();
  chooseOutline();
  choosePicture();
});
$("settings").addEventListener("input", (event) => {
  switch (event.target.id || event.target.name) {
    case "outline":
    case "outline-file":
      chooseOutline();
      return;
    case "picture":
    case "picture-file":
      choosePicture();
      return;
    case "color-mode":
      showColorMode();
      showCounts();
      break;
    case "gradient":
    case "color-set":
      showCounts();
      break;
    case "grout":
      showGroutColor();
      break;
    case "image-pixels":
      showImagePixels();
      break;
    case "protection":
      replacedProtection = undefined;
      break;
  }
  refresh();
});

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

/** Puts a few tiles of its colors next to every name in the palette menus. */
async function fillMenus() {
  const options = [...document.querySelectorAll(".swatched option")];
  const names = options.map((option) => option.value);
  const samples = await encoding.run("samples", { names, count: MENU_SWATCHES });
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

illustrate("outline", "silhouette", (image, name) => {
  if (name === "custom") image.classList.add("own");
  else if (name) image.style.setProperty("--image", `url("outlines/${name}.webp")`);
});
illustrate("grout", "chip", (chip, value) => {
  if (value.startsWith("#")) chip.style.background = value;
  else chip.classList.add(value || "lightest");
});
illustrate("protection", "level", (level, _, index) => {
  level.append(...Array.from({ length: 4 }, () => document.createElement("i")));
  for (const tile of [...level.children].slice(0, index + 1)) tile.className = "on";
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

const read = latestOnly(async (file) => {
  $("decode-error").hidden = true;
  $("texts").replaceChildren();
  $("decode-stats").textContent = "Reading…";
  clearTrials();
  try {
    const reading = await decoding.run("decode", { file });
    showReading(reading);
    const count = reading.codes.length;
    testable = count > 0 ? { ...numbered(file), count } : undefined;
    $("run-trials").disabled = !testable;
    describeControls();
  } catch (error) {
    $("photo").hidden = true;
    $("decode-stats").textContent = "";
    showProblems([error.message]);
  }
});

function showReading(reading) {
  const { width, height, codes, problems, unreadCorners, decodeTime } = reading;
  const read = codes.map(({ corners }) => ({ corners, isRead: true }));
  const unread = quads(unreadCorners).map((corners) => ({ corners, isRead: false }));
  const count = read.length + unread.length;
  $("photo").append(...places(width, height, [...read, ...unread]));
  if (count === 0) {
    $("decode-stats").textContent = "";
    showProblems([
      "No code was found in this image. Choose a sharp one with at least 2 pixels per tile.",
    ]);
    return;
  }
  const share = codes.length === count ? count : `${codes.length} of ${count}`;
  $("decode-stats").textContent =
    `${share} ${count === 1 ? "code" : "codes"} read in ${duration(decodeTime)}`;
  $("texts").replaceChildren(
    ...codes.map((code, index) => codeBlock(code, count > 1 ? `Code ${index + 1}` : undefined)),
  );
  showProblems(problems);
}

function showProblems(problems) {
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
    const name = isRead ? "read" : "unread";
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
  content.textContent = text;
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
  row.append(copy, download, length);
  block.append(content, row);
  return block;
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
  const image = new Image();
  image.alt = "The chosen image";
  image.src = URL.createObjectURL(file);
  image.addEventListener("load", () => URL.revokeObjectURL(image.src));
  $("photo").replaceChildren(image);
  $("photo").hidden = false;
  read(file);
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
}

function turnOff(stream) {
  for (const track of stream?.getTracks() ?? []) track.stop();
}

/** Reads frames of the camera, one after another, until one shows a code. */
async function scan() {
  setScanning(true);
  const thisScan = lastScan;
  const isOver = () => thisScan !== lastScan;
  $("decode-error").hidden = true;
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
    let due = performance.now();
    while (!isOver()) {
      await new Promise((resolve) => setTimeout(resolve, due - performance.now()));
      await new Promise((resolve) => viewfinder.requestVideoFrameCallback(resolve));
      // Counting from the due time makes up for the wait for a frame.
      due = Math.max(due + SCAN_INTERVAL, performance.now());
      const frame = await createImageBitmap(viewfinder);
      const { isSeen, photo } = await decoding.run("scan", { frame }, [frame]);
      if (isOver()) return;
      openPhoto(photo);
      $("scan-hint").textContent = isSeen ? "Hold still or move closer." : "Point the camera at a code.";
    }
  } catch (error) {
    if (isOver()) return;
    stopCamera();
    showProblems([CAMERA_PROBLEMS[error.name] ?? error.message]);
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
  const advice = line("Stronger damage protection or fewer colors can help.");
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
$("trial").addEventListener("click", ({ target }) => {
  if (target === $("trial")) $("trial").close();
});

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
showColorMode();
showCounts();
showImagePixels();
refresh();
fillMenus()
  .catch(() => {
    /* The names alone are enough, and the code shows the same error. */
  })
  .finally(() => document.querySelectorAll(".swatched").forEach(dressMenu));
