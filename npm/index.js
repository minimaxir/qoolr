import { wasm } from "#wasm";
import start, {
  Encoder,
  decode as read,
  decodePixels,
} from "./pkg/qoolr.js";

const FORMATS = ["png", "svg", "rgba"];

/** Tests of option types, by what they ask for. */
const KINDS = {
  "a string": (value) => typeof value === "string",
  "true or false": (value) => typeof value === "boolean",
  "a number from 0 to 1": (value) => value >= 0 && value <= 1 && typeof value === "number",
  "a whole number above 0": (value) => Number.isInteger(value) && value > 0 && value < 2 ** 31,
};

/** Kinds of the options that the encoder takes as they are, and its methods for them. */
const SETTERS = {
  palette: ["a string", "setPalette"],
  errorCorrection: ["a string", "setErrorCorrection"],
  side: ["a whole number above 0", "setSide"],
  squareStyle: ["a string", "setSquareStyle"],
  background: ["a string", "setBackground"],
  transparent: ["true or false", "setTransparent"],
  squarePixels: ["a whole number above 0", "setSquarePixels"],
  outlineColor: ["a string", "setOutlineColor"],
  outlineWidth: ["a number from 0 to 1", "setOutlineWidth"],
  fileName: ["a string", "setFileName"],
  mediaType: ["a string", "setMediaType"],
};

let ready;

async function bytes(file, name) {
  if (file instanceof Blob) return new Uint8Array(await file.arrayBuffer());
  if (file instanceof ArrayBuffer) return new Uint8Array(file);
  if (file instanceof Uint8Array) return file;
  throw new TypeError(`The ${name} must be a Blob, an ArrayBuffer or a Uint8Array.`);
}

/** Makes sure that `value` is of the right kind, because WebAssembly would crash or convert it. */
function expect(name, value, kind) {
  if (!KINDS[kind](value)) throw new TypeError(`The option ${name} must be ${kind}.`);
}

/** Whether a list of colors was used as it is. Other palettes never make promises about theirs. */
function isExact(palette, colors) {
  if (!palette?.includes(",")) return true;
  const listed = new Set(palette.split(",").map((c) => `#${c.trim().replace("#", "").toLowerCase()}`));
  return listed.size === colors.length && colors.every((color) => listed.has(color));
}

/** Pairs up the eight coordinates of four corners. */
function points(values) {
  return [0, 2, 4, 6].map((start) => [...values.subarray(start, start + 2)]);
}

export async function init(source) {
  ready ??= start({ module_or_path: source ?? wasm() }).catch((error) => {
    ready = undefined;
    throw error;
  });
  await ready;
}

export async function encode(
  message,
  { format = "png", shape, picture, logo, ...others } = {},
) {
  const settings = { ...others, fileName: others.fileName ?? message?.name };
  if (!FORMATS.includes(format)) throw new TypeError(`There is no format named ${format}.`);
  const unknown = Object.keys(settings).find((name) => !Object.hasOwn(SETTERS, name));
  if (unknown) throw new TypeError(`There is no option named ${unknown}.`);
  const chosen = Object.entries(settings).filter(([, value]) => value != null);
  for (const [name, value] of chosen) expect(name, value, SETTERS[name][0]);
  const [messageBytes, shapeFile, pictureFile, logoFile] = await Promise.all([
    typeof message === "string" ? new TextEncoder().encode(message) : bytes(message, "message, unless it is a string,"),
    shape && bytes(shape, "shape"),
    picture && bytes(picture, "picture"),
    logo && bytes(logo, "logo"),
    init(),
  ]);

  const encoder = new Encoder();
  for (const [name, value] of chosen) encoder[SETTERS[name][1]](value);
  encoder.setShape(shapeFile);
  encoder.setPicture(pictureFile);
  encoder.setLogo(logoFile);
  encoder.encode(messageBytes);
  encoder.draw();
  encoder.check(messageBytes);
  const { pixels, squarePixels, side, errorCorrectionShare, colors } = encoder;
  const image = encoder[format]();
  // After an error the garbage collector does this, because freeing an encoder that ran out of
  // memory throws another error that would hide the first.
  encoder.free();
  const hasExactColors = isExact(settings.palette, colors);
  return { image, pixels, squarePixels, side, errorCorrectionShare, colors, hasExactColors };
}

export async function decode(photo, { quick = false, ...others } = {}) {
  const [unknown] = Object.keys(others);
  if (unknown) throw new TypeError(`There is no option named ${unknown}.`);
  expect("quick", quick, "true or false");
  const { data, width: columns, height: rows } = photo ?? {};
  const isPixels = data instanceof Uint8ClampedArray || data instanceof Uint8Array;
  const [file] = await Promise.all([isPixels || bytes(photo, "photo"), init()]);
  const reading = isPixels ? decodePixels(data, columns, rows, quick) : read(file, quick);
  const { width, height, errors, unreadableCorners } = reading;
  const codes = reading.takeCodes().map((code) => {
    const { message, text, fileName, mediaType, corners } = code;
    code.free();
    return { message, text, fileName, mediaType, corners: points(corners) };
  });
  const unreadable = errors.map((error, index) => {
    return { error, corners: points(unreadableCorners.subarray(8 * index, 8 * index + 8)) };
  });
  reading.free();
  return { width, height, codes, unreadable };
}
