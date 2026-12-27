import { wasm } from "#wasm";
import start, {
  Encoder,
  decode as read,
  decodePixels,
} from "./pkg/qoolr.js";

const FORMATS = ["png", "svg", "rgba"];

/** Methods of the encoder for the options that it takes as they are. */
const SETTERS = {
  palette: "setPalette",
  protection: "setProtection",
  side: "setSide",
  shape: "setShape",
  grout: "setGrout",
  transparent: "setTransparent",
  tilePixels: "setTilePixels",
  mediaType: "setMediaType",
};

let ready;

async function bytes(file) {
  if (file instanceof Blob) return new Uint8Array(await file.arrayBuffer());
  if (file instanceof ArrayBuffer) return new Uint8Array(file);
  if (file instanceof Uint8Array) return file;
  throw new TypeError("Files must be a Blob, an ArrayBuffer or a Uint8Array.");
}

export async function init(source) {
  ready ??= start({ module_or_path: source ?? wasm() }).catch((error) => {
    ready = undefined;
    throw error;
  });
  await ready;
}

export async function encode(
  content,
  { format = "png", fileName = content?.name, outline, picture, pictureRole = "mosaic", ...settings } = {},
) {
  if (!FORMATS.includes(format)) throw new TypeError(`There is no format named ${format}.`);
  const unknown = Object.keys(settings).find((name) => !Object.hasOwn(SETTERS, name));
  if (unknown) throw new TypeError(`There is no option named ${unknown}.`);
  const [message, outlineFile, pictureFile] = await Promise.all([
    typeof content === "string" ? new TextEncoder().encode(content) : bytes(content),
    outline && bytes(outline),
    picture && bytes(picture),
    init(),
  ]);

  const encoder = new Encoder();
  for (const [name, value] of Object.entries(settings)) {
    if (value !== undefined) encoder[SETTERS[name]](value);
  }
  encoder.setFileName(fileName);
  encoder.setOutline(outlineFile);
  encoder.setPicture(pictureFile, pictureRole);
  encoder.encode(message);
  encoder.draw();
  encoder.check(message);
  const { pixels, tilePixels, side, parity, colors } = encoder;
  const image = encoder[format]();
  // After an error the garbage collector does this, because freeing an encoder that ran out of
  // memory throws another error that would hide the first.
  encoder.free();
  return { image, pixels, tilePixels, side, parity, colors };
}

export async function decode(photo, { quick = false } = {}) {
  const { data, width: columns, height: rows } = photo;
  const isPixels = data instanceof Uint8ClampedArray;
  const [file] = await Promise.all([isPixels || bytes(photo), init()]);
  const reading = isPixels ? decodePixels(data, columns, rows, quick) : read(file, quick);
  const { width, height, problems } = reading;
  const codes = reading.takeCodes().map((code) => {
    const { bytes, text, fileName, mediaType, corners: values } = code;
    code.free();
    const corners = [0, 2, 4, 6].map((start) => [...values.subarray(start, start + 2)]);
    return { bytes, text, fileName, mediaType, corners };
  });
  reading.free();
  return { width, height, codes, problems };
}
