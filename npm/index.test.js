import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFile } from "node:fs/promises";
import { test } from "node:test";

import { decode, encode, init } from "qoolr";

const TEXT = "Meet at the clock, 7 pm. Zürich, 東京";
const outline = await readFile(new URL("../web/outlines/heart.webp", import.meta.url));

test("a failed start can be repeated", async () => {
  await assert.rejects(init(new Uint8Array(8)), WebAssembly.CompileError);
  await init();
});

test("codes give the text back", async () => {
  const { image, pixels, side, tilePixels, parity, colors } = await encode(TEXT);
  assert.deepEqual([side, tilePixels, colors.length], [22, 32, 8]);
  assert.ok(parity > 0.5 && parity < 1);

  const { width, height, codes, problems } = await decode(image);
  assert.deepEqual([width, height, problems], [pixels, pixels, []]);
  assert.deepEqual(codes.map(({ text }) => text), [TEXT]);
  const [topLeft, , bottomRight] = codes[0].corners;
  const margin = (pixels - side * tilePixels) / 2;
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
  for (const content of [file, file.buffer, new Blob([file]), Buffer.from(file)]) {
    const { image } = await encode(content, { fileName, mediaType: "application/x-test" });
    const [code] = (await decode(image)).codes;
    assert.deepEqual(code.bytes, file);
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
    protection: "low",
    side: 148,
    shape: "square",
    grout: "#000000",
    transparent: true,
    tilePixels: 4,
    outline,
    picture: outline,
    pictureRole: "logo",
  };
  const { image, pixels, side, tilePixels, colors } = await encode(TEXT, {
    ...options,
    format: "rgba",
  });
  assert.deepEqual([side, tilePixels, colors.length], [148, 4, 4]);
  assert.equal(image.length, 4 * pixels ** 2);
  assert.equal(image[3], 0);

  const invalid = {
    palette: "beige",
    protection: "none",
    side: 99,
    shape: "round",
    grout: "red",
    outline: new Uint8Array(3),
    picture: new Uint8Array(3),
  };
  for (const [name, value] of Object.entries(invalid)) {
    await assert.rejects(encode(TEXT, { [name]: value }), Error, name);
  }
  await assert.rejects(encode(TEXT, { picture: outline, pictureRole: "frame" }), /named frame/);
});

test("options that are undefined keep their defaults", async () => {
  const { side, colors } = await encode(TEXT, { palette: undefined, side: undefined });
  assert.deepEqual([side, colors.length], [22, 8]);
});

test("SVG is a document", async () => {
  assert.match((await encode(TEXT, { format: "svg" })).image, /^<svg/);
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
