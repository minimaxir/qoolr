// Runs the WebAssembly module off the main thread, so that typing never waits for it.
import init, {
  Condition,
  Encoder,
  Severity,
  StressTest,
  decode,
  decodePixels,
  paletteSamples,
} from "./pkg/qoolr_web.js";

const utf8 = new TextEncoder();

/**
 * After a failure, the file does not come from the cache of the browser. There a new request would
 * wait for the one that has stalled.
 */
const source =
  location.search
    ? fetch(new URL("./pkg/qoolr_web_bg.wasm", import.meta.url), { cache: "no-store" })
    : undefined;

/**
 * The first text that a process handles takes longer, because the compression has to learn its
 * built-in text. That belongs to loading, not to the times shown for one code.
 */
const ready = init(source).then(() => {
  const encoder = new Encoder();
  encoder.encode(utf8.encode(" "));
  return encoder;
});
/**
 * Images that the encoder holds, by the number the page gave them, or `null` after one could not be
 * opened, when the encoder still holds the one before.
 */
const applied = { shape: undefined, picture: undefined, logo: undefined };

/** About the most bytes that a text like the latest one may have. */
let limit;

/** Where frames of the camera are turned into pixels. */
let canvas;

/** The codes under test, and the number that the page gave their image. */
let tested;

const bytes = async (file) => new Uint8Array(await file.arrayBuffer());

function timed(work) {
  const start = performance.now();
  const value = work();
  return [value, performance.now() - start];
}

async function applyImages(encoder, { shape, picture, logo }) {
  if (applied.shape !== shape?.id) {
    applied.shape = null;
    encoder.setShape(shape && (await bytes(shape.file)));
    applied.shape = shape?.id;
  }
  if (applied.picture !== picture?.id) {
    applied.picture = null;
    encoder.setPicture(picture && (await bytes(picture.file)));
    applied.picture = picture?.id;
  }
  if (applied.logo !== logo?.id) {
    applied.logo = null;
    encoder.setLogo(logo && (await bytes(logo.file)));
    applied.logo = logo?.id;
  }
}

const tasks = {
  samples({ names, count }) {
    return { result: names.map((name) => paletteSamples(name, count)) };
  },

  async encode({ text, settings }) {
    const encoder = await ready;
    limit = undefined;
    await applyImages(encoder, settings);
    encoder.setPalette(settings.palette);
    encoder.setErrorCorrection(settings.errorCorrection);
    encoder.setSide(settings.side);
    encoder.setSquareStyle(settings.squareStyle);
    encoder.setOutlineColor(settings.outlineColor);
    encoder.setOutlineWidth(settings.outlineWidth);
    encoder.setBackground(settings.background);
    encoder.setTransparent(settings.transparent);
    encoder.setImagePixels(settings.imagePixels);
    const message = utf8.encode(text);
    try {
      const [, encodeTime] = timed(() => encoder.encode(message));
      return { result: encodeTime };
    } finally {
      limit = encoder.limit;
    }
  },

  /** Draws the code of the latest text and makes sure that it gives `text` back. */
  async draw({ text }) {
    const encoder = await ready;
    const [, drawTime] = timed(() => encoder.draw());
    encoder.check(utf8.encode(text));
    const rgba = encoder.rgba();
    const { pixels, squarePixels, side, errorCorrectionShare, colors } = encoder;
    return {
      result: { rgba, pixels, squarePixels, side, errorCorrectionShare, colors, drawTime },
      transfer: [rgba.buffer],
    };
  },

  limit() {
    return { result: limit };
  },

  async save({ format }) {
    const data = (await ready)[format]();
    return { result: data, transfer: data.buffer ? [data.buffer] : [] };
  },

  async decode({ file }) {
    const photo = await bytes(file);
    const [reading, decodeTime] = timed(() => decode(photo));
    const { width, height, errors, unreadableCorners } = reading;
    const codes = reading.takeCodes().map((code) => {
      const { text, fileName, corners } = code;
      code.free();
      return { text, fileName, corners };
    });
    reading.free();
    return { result: { width, height, codes, errors, unreadableCorners, decodeTime } };
  },

  /** Looks for codes in a frame of the camera, and saves it as a file if one was read. */
  async scan({ frame, isQuick }) {
    const { width, height } = frame;
    canvas ??= new OffscreenCanvas(width, height);
    if (canvas.width !== width || canvas.height !== height) Object.assign(canvas, { width, height });
    const context = canvas.getContext("2d", { willReadFrequently: true });
    context.drawImage(frame, 0, 0);
    frame.close();
    const { data } = context.getImageData(0, 0, width, height);
    const reading = decodePixels(data, width, height, isQuick);
    const codes = reading.takeCodes();
    const isRead = codes.length > 0;
    const isSeen = reading.unreadableCorners.length > 0;
    for (const code of codes) code.free();
    reading.free();
    return { result: { isSeen, photo: isRead ? await canvas.convertToBlob() : undefined } };
  },

  async trial({ image: { id, file }, condition, severity }) {
    if (tested?.id !== id) {
      tested?.test.free();
      tested = undefined;
      tested = { id, test: new StressTest(await bytes(file)) };
    }
    const trial = tested.test.run(Condition[condition], Severity[severity]);
    const { photo, corners, missed, problem } = trial;
    trial.free();
    return { result: { photo, corners, missed, problem }, transfer: [photo.buffer] };
  },
};

let queue = Promise.resolve();
self.addEventListener("message", ({ data: { id, task, input } }) => {
  queue = queue.then(async () => {
    try {
      await ready;
      const { result, transfer } = await tasks[task](input);
      self.postMessage({ id, result }, transfer ?? []);
    } catch (error) {
      // After a trap the module's memory cannot be trusted, so the page starts a new worker.
      const isFatal = error instanceof WebAssembly.RuntimeError;
      self.postMessage({ id, error: error.message, isFatal });
    }
  });
});
ready.then(
  () => self.postMessage({ isReady: true }),
  (error) => self.postMessage({ failed: error.message }),
);
