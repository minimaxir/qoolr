import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFile } from "node:fs/promises";
import { test } from "node:test";

import { decode, encode, init } from "qoolr";

const TEXT = "Meet at the clock, 7 pm. Zürich, 東京";
const silhouette = await readFile(new URL("../web/shapes/heart.webp", import.meta.url));

test("a failed start can be repeated", async () => {
  await assert.rejects(init(new Uint8Array(8)), WebAssembly.CompileError);
  await init();
});

test("codes give the text back", async () => {
  const { image, pixels, side, squarePixels, errorCorrectionShare, colors } = await encode(TEXT);
  assert.deepEqual([side, squarePixels, colors.length], [22, 32, 8]);
  assert.ok(errorCorrectionShare > 0.5 && errorCorrectionShare < 1);

  const { width, height, codes, unreadable } = await decode(image);
  assert.deepEqual([width, height, unreadable], [pixels, pixels, []]);
  assert.deepEqual(codes.map(({ text }) => text), [TEXT]);
  const [topLeft, , bottomRight] = codes[0].corners;
  const margin = (pixels - side * squarePixels) / 2;
  for (const [corner, expected] of [
    [topLeft, margin],
    [bottomRight, pixels - margin],
  ]) {
    for (const position of corner) assert.ok(Math.abs(position - expected) < 2, `${corner}`);
  }
});

test("files keep their bytes, name and type", async () => {
  const file = Uint8Array.of(0, 159, 146, 150);
  const fileName = "größe.bin";
  for (const message of [file, file.buffer, new Blob([file]), Buffer.from(file)]) {
    const { image } = await encode(message, { fileName, mediaType: "application/x-test" });
    const [code] = (await decode(image)).codes;
    assert.deepEqual(code.message, file);
    assert.deepEqual(
      [code.text, code.fileName, code.mediaType],
      [undefined, fileName, "application/x-test"],
    );
  }
  const { image } = await encode(new File([TEXT], "notes.txt", { type: "text/plain" }));
  const [code] = (await decode(image)).codes;
  assert.deepEqual([code.text, code.fileName, code.mediaType], [TEXT, "notes.txt", undefined]);
  await assert.rejects(encode(file, { fileName: "../a" }), /no slashes/);
  await assert.rejects(encode(file, { mediaType: "pdf" }), /text\/plain/);
});

test("pixels are read like files", async () => {
  const { image: data, pixels } = await encode(TEXT, { format: "rgba" });
  const { width, height, codes } = await decode({ data, width: pixels, height: pixels });
  assert.deepEqual([width, height, codes[0].text], [pixels, pixels, TEXT]);
  const quick = await decode({ data, width: pixels, height: pixels }, { quick: true });
  assert.equal(quick.codes[0].text, TEXT);
  await assert.rejects(decode({ data, width: 1, height: 1 }), /does not match/);
});

test("images can be passed as blobs and buffers", async () => {
  const { image } = await encode(TEXT);
  for (const file of [new Blob([image]), image.buffer, Buffer.from(image)]) {
    assert.equal((await decode(file)).codes[0].text, TEXT);
  }
});

test("every option reaches the encoder", async () => {
  const options = {
    palette: "sunset4",
    errorCorrection: "low",
    side: 148,
    squareStyle: "solid",
    background: "#000000",
    transparent: true,
    squarePixels: 4,
    outlineColor: "#c8285a",
    outlineWidth: 0.5,
    shape: silhouette,
    logo: silhouette,
  };
  const { image, pixels, side, squarePixels, colors } = await encode(TEXT, {
    ...options,
    format: "rgba",
  });
  assert.deepEqual([side, squarePixels, colors.length], [148, 4, 4]);
  assert.equal(image.length, 4 * pixels ** 2);
  assert.equal(image[3], 0);

  const invalid = {
    palette: "beige",
    errorCorrection: "none",
    side: 99,
    squareStyle: "round",
    background: "red",
    outlineColor: "red",
    shape: new Uint8Array(3),
    picture: new Uint8Array(3),
    logo: new Uint8Array(3),
  };
  for (const [name, value] of Object.entries(invalid)) {
    await assert.rejects(encode(TEXT, { [name]: value }), Error, name);
  }
});

test("options that are undefined keep their defaults", async () => {
  const { side, colors } = await encode(TEXT, { palette: undefined, side: null });
  assert.deepEqual([side, colors.length], [22, 8]);
});

test("shapes have a line only if one is asked for", async () => {
  for (const [options, line] of [
    [{}, 'stroke="#000000" stroke-width="0"'],
    [{ outlineWidth: 1 }, 'stroke="#000000" stroke-width="2"'],
    [{ outlineColor: "#c8285a" }, 'stroke="#c8285a" stroke-width="2"'],
  ]) {
    const { image } = await encode(TEXT, { format: "svg", shape: silhouette, ...options });
    assert.ok(image.includes(line), line);
  }
});

test("SVG is a document", async () => {
  assert.match((await encode(TEXT, { format: "svg" })).image, /^<svg/);
});

test("changed colors are reported", async () => {
  for (const [palette, expected] of [
    ["#e4002b,#003da5", false],
    ["#000000,#ffffff,#ff0000", false],
    [" 000000,#FFFFFF", true],
    ["viridis4", true],
    [undefined, true],
  ]) {
    assert.equal((await encode("a", { palette })).hasExactColors, expected, palette);
  }
});

test("options of the wrong type are refused", async () => {
  const wrong = {
    palette: 8,
    errorCorrection: {},
    side: "58",
    squareStyle: 3,
    background: 0,
    transparent: "no",
    squarePixels: 1.5,
    outlineColor: 0,
    outlineWidth: 2,
    fileName: 7,
    mediaType: [],
    shape: "heart",
    picture: "cat.png",
    logo: "logo.png",
  };
  for (const [name, value] of Object.entries(wrong)) {
    const isNamed = (error) => error instanceof TypeError && error.message.includes(name);
    await assert.rejects(encode(TEXT, { [name]: value }), isNamed, name);
  }
  for (const squarePixels of [0, -1, NaN]) {
    await assert.rejects(encode(TEXT, { squarePixels }), TypeError);
  }
  const { image } = await encode(TEXT);
  await assert.rejects(decode(image, { quik: true }), /option named quik/);
  await assert.rejects(decode(image, { quick: 1 }), TypeError);
  await assert.rejects(decode(), TypeError);
  // None of this breaks the module.
  assert.equal((await decode(image)).codes[0].text, TEXT);
});

test("pixels can come from image libraries", async () => {
  const { image, pixels } = await encode(TEXT, { format: "rgba" });
  const data = Buffer.from(image.buffer);
  assert.equal((await decode({ data, width: pixels, height: pixels })).codes[0].text, TEXT);
});

test("pictures are read back, and codes that cannot be read are listed", async () => {
  const { image, side } = await encode(TEXT, { picture: silhouette, palette: "picture8" });
  assert.ok(side > 100);
  assert.equal((await decode(image)).codes[0].text, TEXT);

  const full = { side: 76, errorCorrection: "low", squarePixels: 4 };
  const { image: data, pixels } = await encode(randomBytes(1700), { ...full, format: "rgba" });
  // Paints the top left of the code gray.
  for (let index = 0; index < data.length; index += 1) {
    const [x, y] = [(index >> 2) % pixels, Math.floor((index >> 2) / pixels)];
    if (Math.max(x, y) < 0.6 * pixels) data[index] = 128;
  }
  const photo = { data, width: pixels, height: pixels };
  const { codes, unreadable } = await decode(photo, { quick: true });
  assert.deepEqual([codes.length, unreadable.length], [0, 1]);
  assert.match(unreadable[0].error, /damaged or blurred/);
  assert.deepEqual(unreadable[0].corners.map((corner) => corner.length), [2, 2, 2, 2]);
});

test("mistakes are explained", async () => {
  await assert.rejects(encode(3), /must be a Blob/);
  await assert.rejects(decode("photo.jpg"), /must be a Blob/);
  await assert.rejects(encode(TEXT, { format: "free" }), /format named free/);
  await assert.rejects(encode(TEXT, { colour: "red" }), /option named colour/);
  const long = randomBytes(1500).toString("base64");
  await assert.rejects(encode(long, { side: 58 }), /too long/);
  await assert.rejects(decode(new Uint8Array(3)), /not a PNG, JPEG or WebP/);
});
