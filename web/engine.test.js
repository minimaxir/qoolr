import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import { test } from "node:test";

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
import {
  Condition,
  Encoder,
  Severity,
  StressTest,
  decode,
  initSync,
  paletteSamples,
} from "./pkg/qoolr_web.js";

const utf8 = new TextEncoder();
const texts = (file) => decode(file).takeCodes().map(({ text }) => text);

/** Worker that keeps what it is sent, so that a test decides when and what it answers. */
class FakeWorker extends EventTarget {
  sent = [];
  isTerminated = false;

  postMessage(message) {
    this.sent.push(message);
  }

  answer(data) {
    this.dispatchEvent(new MessageEvent("message", { data }));
  }

  terminate() {
    this.isTerminated = true;
  }
}

function engineWithWorkers() {
  const workers = [];
  const engine = new Engine((isRetry) => {
    workers.push(Object.assign(new FakeWorker(), { isRetry }));
    return workers.at(-1);
  });
  return { engine, workers };
}

test("answers reach their own calls in any order", async () => {
  const { engine, workers } = engineWithWorkers();
  const first = engine.run("encode", 1);
  const second = engine.run("save", 2);
  const [one, two] = workers[0].sent;
  workers[0].answer({ id: two.id, result: "saved" });
  workers[0].answer({ id: one.id, error: "The text is too long." });
  assert.equal(await second, "saved");
  await assert.rejects(first, { message: "The text is too long." });
  assert.equal(workers.length, 1);
});

test("a crash fails all calls and the next call gets a new worker", async () => {
  const { engine, workers } = engineWithWorkers();
  const calls = [engine.run("encode", 1), engine.run("encode", 2)];
  workers[0].answer({ id: 1, isFatal: true });
  for (const call of calls) await assert.rejects(call, /more memory/);
  assert.ok(workers[0].isTerminated);

  const retried = engine.run("encode", 3);
  workers[1].answer({ id: workers[1].sent[0].id, result: "drawn" });
  assert.equal(await retried, "drawn");
});

test("stopping ends all calls, and an idle worker is kept", async () => {
  const { engine, workers } = engineWithWorkers();
  engine.stop();
  const calls = [engine.run("trial", 1), engine.run("trial", 2)];
  engine.stop();
  for (const call of calls) await assert.rejects(call, { isStopped: true });
  assert.ok(workers[0].isTerminated);

  const next = engine.run("trial", 3);
  workers[1].answer({ id: workers[1].sent[0].id, result: "read" });
  assert.equal(await next, "read");
  engine.stop();
  assert.ok(!workers[1].isTerminated);
});

test("a module that does not load is reported", async () => {
  const { engine, workers } = engineWithWorkers();
  const call = engine.run("encode", 1);
  workers[0].answer({ failed: "no network" });
  await assert.rejects(call, { message: /Check the connection/, canRetry: true });
  engine.run("encode", 2);
  assert.deepEqual(workers.map(({ isRetry }) => isRetry), [false, true]);
});

test("an engine is loading until its worker says otherwise", async () => {
  const { engine, workers } = engineWithWorkers();
  assert.ok(!engine.isLoading);
  const call = engine.run("encode", 1);
  assert.ok(engine.isLoading);
  workers[0].answer({ isReady: true });
  assert.ok(!engine.isLoading);
  engine.stop();
  await assert.rejects(call, /stopped/);
  engine.run("encode", 2);
  assert.ok(engine.isLoading);
});

test("only the latest of the waiting changes is drawn", async () => {
  const drawn = [];
  const refresh = latestOnly(async (text) => {
    await Promise.resolve();
    drawn.push(text);
  });
  await Promise.all(["a", "ab", "abc", "abcd"].map(refresh));
  assert.deepEqual(drawn, ["a", "abcd"]);
  await refresh("abcde");
  assert.deepEqual(drawn, ["a", "abcd", "abcde"]);
});

test("addresses in a text become links without the punctuation around them", () => {
  const links = (text) => linked(text).filter(({ url }) => url).map(({ text }) => text);
  assert.deepEqual(links("See https://a.org/x_(y), or (http://b.org/z?q=1)."), [
    "https://a.org/x_(y)",
    "http://b.org/z?q=1",
  ]);
  assert.deepEqual(links("(https://a.org/x_(y)). www.a.org/z, awww.b.org"), [
    "https://a.org/x_(y)",
    "www.a.org/z",
  ]);
  assert.deepEqual(links("mailto:me@a.org tel:+1555"), ["mailto:me@a.org", "tel:+1555"]);
  assert.deepEqual(links("javascript:alert(1) data:text/html,x https://"), []);
  for (const text of ["", "no link", "https://a.org", "a https://a.org\nb\u00e9 https://b.org. c"]) {
    assert.equal(linked(text).map(({ text }) => text).join(""), text);
  }
  assert.deepEqual(links("https://a.com\u3092\u3054\u89a7\u3002 https://a.org/\u65e5\u672c\u3002 https://www.a\u65e5\u672c.com"), [
    "https://a.com",
    "https://a.org/\u65e5\u672c",
    "https://www.a\u65e5\u672c.com",
  ]);
  assert.deepEqual(links("\u8a73\u7d30\u306fhttps://a.com/menu\u3092\u3054\u89a7 https://a.com\u3068https://b.org\u3092\u3069\u3046\u305e https://a.org/?u=https://b.org"), [
    "https://a.com/menu",
    "https://a.com",
    "https://b.org",
    "https://a.org/?u=https://b.org",
  ]);
  const names = ["https://ja.a.org/wiki/JR\u6771\u65e5\u672c", "https://a.com/2027\u5e74", "https://ko.a.org/K\ud31d"];
  assert.deepEqual(links(names.join(" ")), names);
  // The part before the @ is a user name, and the page that opens is on b.org.
  assert.equal(linked("https://a.org@b.org/")[0].url.hostname, "b.org");
});

test("addresses that look like another site are marked", () => {
  const isPlain = (text) => linked(text).find(({ url }) => url).isPlain;
  for (const text of ["https://A.org/b", "www.a.org", "tel:+1555", "mailto:me@a.org", "http://a.org:80"]) {
    assert.ok(isPlain(text), text);
  }
  for (const text of ["https://a.org@b.org/", "https://\u0430pple.com/id", "https://a.org%40b.org@c.org", "https://a.org@a.org.b.org/", "https://a.co@a.com"]) {
    assert.ok(!isPlain(text), text);
  }
  // Turned around, this would read as a link to google.com.
  const [{ text }, { url }] = linked("See \u202ehttps://evil.example/moc.elgoog");
  assert.deepEqual([text, url.hostname], ["See \u202e", "evil.example"]);
  assert.equal(linked("https://a.org\u202e/b")[0].text, "https://a.org");
});

test("durations and sizes are short", () => {
  assert.deepEqual([0.01, 3.44, 128.4].map(duration), ["<0.1 ms", "3.4 ms", "128 ms"]);
  assert.deepEqual(
    [0, 1, 640, 12_500, 2_000_000].map(size),
    ["0 bytes", "1 byte", "640 bytes", "12.5 KB", "2.0 MB"],
  );
});

test("predictions have two digits unless the text comes close", () => {
  assert.equal(room(191, 423_456), "191 bytes of about 420 KB");
  assert.equal(room(0, 1_000_000), "0 bytes of about 1 MB");
  assert.equal(room(1650, 1687), "1.6 KB of about 1.7 KB");
  assert.equal(room(1200, 1687), "1.2 KB of about 1.6 KB");
  assert.equal(room(2500, 1687), "2.5 KB of about 1.6 KB");
});

test("the page takes two vivid colors with different hues", () => {
  const retro = ["#1f2a38", "#26626b", "#cc6b5a", "#e3b05a", "#94c2ba", "#fdf6e3"];
  assert.deepEqual(seeds(retro), ["#cc6b5a", "#26626b"]);
  assert.deepEqual(seeds(["#000000", "#777777", "#ffffff"]), ["#000000", "#000000"]);
  assert.deepEqual(seeds(["#ffff00", "#c81e1e"]), ["#c81e1e", "#ffff00"]);
});

test("the menus offer only colors that can be read back and shapes that exist", async () => {
  const here = (path) => new URL(path, import.meta.url);
  const page = await readFile(here("index.html"), "utf8");
  const values = (id) => {
    const [, menu] = page.match(new RegExp(`<select id="${id}"[^>]*>(.*?)</select>`, "s"));
    return [...menu.matchAll(/<option value="([^"]*)"/g)].map(([, value]) => value);
  };
  initSync({ module: await readFile(here("pkg/qoolr_web_bg.wasm")) });
  const attribute = (tag) => tag.match(/data-counts="([^"]*)"/)?.[1].split(" ").map(Number);
  const text = "Meet at the clock, 7 pm.";
  for (const id of ["gradient", "color-set"]) {
    const ofMenu = attribute(page.match(new RegExp(`<select id="${id}"[^>]*>`))[0]);
    for (const name of values(id)) {
      const ofOption = attribute(page.match(new RegExp(`<option value="${name}"[^>]*>`))[0]);
      assert.ok(paletteSamples(name, 8).length >= 8, name);
      const readable = [2, 4, 8, 16].filter((count) => {
        const encoder = new Encoder();
        try {
          encoder.setPalette(`${name}${count}`);
          encoder.encode(utf8.encode(text));
          encoder.draw();
          return texts(encoder.png())[0] === text;
        } catch {
          return false;
        } finally {
          encoder.free();
        }
      });
      assert.deepEqual(ofOption ?? ofMenu ?? [2, 4, 8, 16], readable, name);
    }
  }
  const shapes = values("shape").filter((name) => name && name !== "custom");
  const files = (await readdir(here("shapes"))).map((file) => file.replace(".webp", ""));
  assert.deepEqual(shapes.sort(), files.sort());
});

test("codes of every size in the menu can be read, and the smallest is the default", async () => {
  initSync({ module: await readFile(new URL("pkg/qoolr_web_bg.wasm", import.meta.url)) });
  const text = "Meet at 7 pm";
  for (const side of [undefined, ...SIDES]) {
    const encoder = new Encoder();
    encoder.setSide(side);
    encoder.setImagePixels(768);
    encoder.encode(utf8.encode(text));
    encoder.draw();
    assert.equal(encoder.side, side ?? SIDES[0]);
    assert.ok(encoder.pixels <= 768 && encoder.pixels > 768 - (encoder.side + 2));
    assert.deepEqual(texts(encoder.png()), [text], `${side}`);
    encoder.free();
  }
});

test("pictures that the squares form can be read at every error correction", async () => {
  assert.equal(pictureErrorCorrection("medium", 4), "medium");
  assert.equal(pictureErrorCorrection("extreme", 2), "extreme");
  const here = (path) => new URL(path, import.meta.url);
  initSync({ module: await readFile(here("pkg/qoolr_web_bg.wasm")) });
  const picture = await readFile(here("shapes/cat.webp"));
  const text = "Meet at the clock, 7 pm.";
  for (const level of ["low", "medium", "high", "extreme"]) {
    for (const colors of [2, 4, 8, 16]) {
      const encoder = new Encoder();
      encoder.setPalette(`retro${colors}`);
      encoder.setPicture(picture);
      encoder.setErrorCorrection(pictureErrorCorrection(level, colors));
      encoder.encode(utf8.encode(text));
      encoder.draw();
      assert.deepEqual(texts(encoder.png()), [text], `${level} ${colors}`);
      encoder.free();
    }
  }
});

test("the stress test knows every condition and severity of the page", async () => {
  const here = (path) => new URL(path, import.meta.url);
  const names = (type) => Object.keys(type).filter((key) => Number.isNaN(Number(key)));
  assert.deepEqual(CONDITIONS.map(([condition]) => condition), names(Condition));
  const page = await readFile(here("index.html"), "utf8");
  const severities = [...page.matchAll(/name="severity" value="([^"]*)"/g)].map(([, value]) => value);
  assert.deepEqual(severities, names(Severity));

  initSync({ module: await readFile(here("pkg/qoolr_web_bg.wasm")) });
  const encoder = new Encoder();
  encoder.encode(utf8.encode("Meet at the clock, 7 pm."));
  encoder.draw();
  const trial = new StressTest(encoder.png()).run(Condition.Coffee, Severity.Everyday);
  assert.equal(trial.missed.length, 0);
  assert.equal(trial.corners.length, 8);
  assert.deepEqual(texts(trial.photo), ["Meet at the clock, 7 pm."]);
});
