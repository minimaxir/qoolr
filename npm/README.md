# qoolr

![](https://raw.githubusercontent.com/minimaxir/qoolr/main/docs/header.png)

`qoolr` (pronounced "cooler") is a new form of a [QR-like](https://en.wikipedia.org/wiki/QR_code) visual code with much more capacity (about 10x the text capacity of a normal QR code of the same size; enough to encode 10 KB of text into a postage-stamp size) and the ability to allow its message to still be perfectly decoded even after extreme distortions. With the increased robustness of the code, you can make it _qool_(r) with a wide palette of colors and any shape you want.

![](https://raw.githubusercontent.com/minimaxir/qoolr/main/docs/shapes.webp)

This package encodes and decodes `qoolr` codes in browsers and Node.js 22+. `qoolr` is also available as a [Rust library, command-line tool, and Python library](https://github.com/minimaxir/qoolr), and as a standalone web app at https://qoolr.minimaxir.com.

Each code in the following simulated photos contains the full text of the 1,066 byte [MIT license](https://github.com/minimaxir/qoolr/blob/main/LICENSE): `qoolr` can recover every byte from all six...at the same time.

![](https://raw.githubusercontent.com/minimaxir/qoolr/main/docs/photos.webp)

**qoolr codes cannot be decoded with normal QR code readers**, so whoever scans one needs `qoolr` too. The format may still change before version 1.0, so a code made with one version may not be readable with the next.

More useful features of `qoolr`:

- The encoder and decoder run in WebAssembly, so text and images stay on the device.
- Colors can come from a gradient such as `viridis`, a common set of colors such as `cmyk` for printing, or from your own list of hex colors. Any perceptually-distinct palette works as the decoder learns them from the code itself.
- SVG output for lossless code scaling.
- Native text compression technique optimized for the short texts typically used in QR codes, allowing for 3x lossless capacity compared to no compression.
- Extremely fast: reading a clean image of a code takes only a few milliseconds, and a large, noisy photo about a second. ([Benchmarks](#speed))
- Codes can be read at a tilt of 60°, around a bottle, in a shadow, or with parts covered or torn off. ([Limits](#what-a-code-survives))

## Installation

```sh
npm install qoolr
```

Browsers need WebAssembly with SIMD and reference types, which means at least Chrome 96, Firefox 92, or Safari 16.4.

To build the package from a checkout of its repository, install Rust 1.90+ and [`wasm-pack`](https://github.com/wasm-bindgen/wasm-pack), run `npm pack` in the `npm` folder, and pass the resulting `.tgz` file to `npm install`.

## Usage

Make a code and save it:

```js
import { writeFile } from "node:fs/promises";
import { encode } from "qoolr";

const { image } = await encode("hello", { palette: "viridis8", squareStyle: "fluid" });
await writeFile("hello.png", image);
```

Read every code in a photo:

```js
import { readFile } from "node:fs/promises";
import { decode } from "qoolr";

const { codes, unreadable } = await decode(await readFile("photo.jpg"));
for (const { text, corners } of codes) console.log(text, corners);
```

Store a file:

```js
import { readFile } from "node:fs/promises";
import { decode, encode } from "qoolr";

const pdf = await readFile("ticket.pdf");
const { image } = await encode(pdf, { fileName: "ticket.pdf" });

const [code] = (await decode(image)).codes;
code.fileName; // 'ticket.pdf'
code.message; // the bytes of the file, as a Uint8Array
```

Style a code, here as a heart cut from the silhouette in an image file:

```js
import { readFile, writeFile } from "node:fs/promises";
import { encode } from "qoolr";

const { image } = await encode("hello", {
  palette: "candy8",
  shape: await readFile("heart.png"),
  transparent: true,
});
await writeFile("styled.png", image);
```

<img src="https://raw.githubusercontent.com/minimaxir/qoolr/main/docs/heart.webp" alt="A code in the shape of a heart, with rounded squares in candy colors" width="350">

In a browser, `decode` takes the file from an `<input type="file">`, and this shows a code in an `<img>`:

```js
const { image } = await encode("hello");
document.querySelector("img").src = URL.createObjectURL(new Blob([image], { type: "image/png" }));
```

## `encode(message, options)`

The message is a string, or a file as a `Blob`, `ArrayBuffer`, or `Uint8Array`. It is compressed before it is stored. [Capacity](#capacity) shows how much fits.

Before `encode` returns, it draws the code and reads it back. If that fails, the message is too long, or an option is invalid, it throws an error whose message says what is wrong.

A code is a grid of colored squares.

| Option | Values | Default |
| --- | --- | --- |
| `format` | `png`, `svg`, or `rgba` for the pixels of a canvas | `png` |
| `palette` | A name and a number of colors such as `viridis4`, a list such as `#14183c,#c8285a,#ff8c5a,#fff0dc`, or `picture8` for colors of the `picture` or `logo` | `rgb8` |
| `errorCorrection` | At least this much error correction: `low` (a tenth), `medium` (a third), `high` (half), `extreme` (two thirds) | `high` |
| `side` | Squares per side: 22, 28, 34, 40, or 58 to 580 in steps of 18 | smallest that fits |
| `squareStyle` | How each square is drawn: `solid`, `fluid`, `dots`, `rounded`, or `diamonds` | `rounded` |
| `background` | Color behind and around the squares, such as `#fff0dc` | lightest color |
| `transparent` | `true` leaves out the background around the code | `false` |
| `squarePixels` | Pixels per square, reduced if the image would be wider than 4096 pixels | 32 |
| `shape` | Image with a silhouette that the code is cut into, which needs a `side` of at least 76 | |
| `outlineColor` | Color of a line around the shape, such as `#14183c` | darkest or lightest color, whichever stands out |
| `outlineWidth` | Width of that line in squares, from 0 for none to 1 | 1 with `outlineColor`, otherwise 0 |
| `picture` | Image that the squares form | |
| `logo` | Image that covers the middle of the code | |
| `fileName` | Name to store with the message, without folders | that of a `File` |
| `mediaType` | Kind of message to store, such as `application/json` | |

Palettes have 2, 4, 8, or 16 colors, except for `rgb`, which starts at 4, and `cmyk`, which ends at 8. The names include `rgb`, `cmyk` (solid printing inks for packaging), `sunset`, `ocean`, `forest`, `candy`, `neon`, `aurora`, `ember`, `berry`, `retro`, `ice`, and the [d3-scale-chromatic](https://d3js.org/d3-scale-chromatic) gradients with their names written out, such as `magma`, `spectral`, and `red-blue`.

A code needs 2, 4, 8, or 16 colors that are easy to tell apart. If your list has another number, the most distinct ones are used, and if it has too little contrast, the darkest and lightest colors are changed. `hasExactColors` is then `false`, and `colors` has what was used. A list whose colors are too similar throws an error.

The result has these properties:

| Property | Value |
| --- | --- |
| `image` | A `Uint8Array` with a PNG file, a string with an SVG document, or a `Uint8ClampedArray` with `rgba` pixels |
| `pixels` | Width and height of the image |
| `squarePixels` | Pixels per square, fewer than you asked for if the image would be wider than 4096 pixels |
| `side` | Squares per side, without the margin |
| `errorCorrectionShare` | Share of the code that is error correction, from 0 to 1 |
| `colors` | Colors of the squares, such as `#14183c` |
| `hasExactColors` | `false` if you listed colors and the code does not have exactly those |

## `decode(photo, options)`

The photo is a PNG, JPEG, or WebP file, or pixels as an object with `data` (red, green, blue, and opacity), `width`, and `height`, such as the `ImageData` of a canvas. Other files, such as HEIC photos from an iPhone, throw an error. The result has the `width` and `height` of the photo after it was turned upright, and two lists. `codes` has the codes that were read, in reading order, and `unreadable` has the codes that were found but couldn't be read, each with `corners` and an `error`, which is a sentence you can show to people. Both are empty if the photo has no code.

Each code has these properties:

| Property | Value |
| --- | --- |
| `message` | The bytes of the message |
| `text` | The message as text, or `undefined` if it is not valid UTF-8 |
| `fileName`, `mediaType` | What the maker stored, or `undefined` |
| `corners` | Four `[x, y]` positions in the photo, clockwise from the top left of the code itself |

For the frames of a live camera, set the option `quick` to `true`. It skips the slow searches for tiny, blurred, or mostly destroyed codes, so that frames without a code take less time.

Anyone can make a code, so treat its message, file name, and media type as untrusted input. If the message is larger than 4 MiB after decompression, `decode` lists the code in `unreadable`. The `qoolr` command line and Python package can read it.

## `init(source)`

The other functions load the WebAssembly module (2.0 MB, or 0.8 MB with gzip) when they are first called. Call `init()` earlier to load it in advance. If your bundler does not copy the `.wasm` file, pass its location, for example with Vite:

```js
import { init } from "qoolr";
import wasm from "qoolr/qoolr.wasm?url";

await init(wasm);
```

## Speed

On an Apple M5 Ultra, encoding a short text takes about 10 ms in Node.js 26 and decoding it takes 4 ms. With `squarePixels: 8`, encoding takes 1 ms. The first call takes 0.2 seconds longer, even after `init()`, because it prepares the compression model. To get that over with early, call `await encode("")`. A `shape` or `picture` makes encoding slower: it took between 9 ms and 4 seconds with the images we tried and `squarePixels: 8`, and about 3 to 5 times as long at the default size.

Large photos take longer. In Node.js, a noisy 12-megapixel JPEG file took 0.4 seconds with a code in it and 1.1 seconds without one, or 0.25 and 0.5 seconds with `quick`. Messages of several megabytes take longer still: 4 MiB took 13 seconds to encode and 6 to decode.

`encode` and `decode` block the thread that they run on, so call them in a [worker](https://developer.mozilla.org/en-US/docs/Web/API/Web_Workers_API) to keep a page responsive. A `WebAssembly.RuntimeError` means that the image or message needed too much memory, after which only a new worker or a reload of the page helps.

## Capacity

By default, `qoolr` picks the smallest code that fits the message with at least 50% of the code spent on error correction, and any space left over becomes more error correction. `errorCorrection` changes that minimum to about a tenth (`low`), a third (`medium`), or two thirds (`extreme`).

This is how many bytes fit after compression with 8 colors and the default `high` error correction, next to a QR code of about the same width and a similar level of error correction (Q):

| Squares per side | `qoolr` bytes | QR code bytes | Ratio |
| ---------------: | ------------: | ------------: | ----: |
|               22 |            52 |            11 |  4.7x |
|               40 |           259 |            74 |  3.5x |
|               58 |           562 |           151 |  3.7x |
|               76 |           976 |           292 |  3.3x |
|              112 |         2,137 |           661 |  3.2x |
|              148 |         3,751 |         1,168 |  3.2x |
|    580 (largest) |        58,138 |           n/a |   n/a |

The largest QR code is 177 squares wide and holds 1,663 bytes at that level. Since `qoolr` has 3x compression for text and QR codes have no general compression, the gap is wider in that instance: at least 10x for English prose.

Compared to a default palette of 8 colors, 4 colors hold about 2/3 as much, 2 colors hold 1/3 or less, and 16 colors hold 4/3 as much but need a sharp photo. With `low` error correction, the largest code with 8 colors holds 104,167 bytes.

## What a Code Survives

Each limit below is the strongest setting tested at which all of 100 simulated photos were read, each with a different message and angle. The code has the default 8 colors, is 112 squares wide, and spans 300 pixels, or 2.6 per square. With 2 KB it is nearly full, while 100 bytes leave most of it to error correction.

| Problem                             |    2,048 random bytes |        100 random bytes |
| ----------------------------------- | --------------------: | ----------------------: |
| Tilt away from the camera           |                   60° |                     60° |
| Wrapped around a bottle             |                  120° |   170° (highest tested) |
| Distance, in pixels per square      |                   1.6 |                       1 |
| Blur (standard deviation)           |              2 pixels |              3.2 pixels |
| Underexposed                        |     1/13 of the light |       1/30 of the light |
| Hard shadow over half of the code   | 10% of the light left | 5% left (lowest tested) |
| JPEG quality                        |                    15 |       5 (lowest tested) |
| Covered by a sticker                |       30% of the code |         65% of the code |
| Cut or torn off along one side      |       40% of the code |         80% of the code |
| Squares replaced with random colors |                   20% |                     55% |

Codes can also be read at any rotation, mirrored, in grayscale, or with inverted colors.

Codes can survive a combination of any of these if at a lesser extent. The web app has a tester that allows you simulate whether a code can survive some poor inputs.

![](https://raw.githubusercontent.com/minimaxir/qoolr/main/docs/stress.png)

These limits come from simulated photos: real cameras and prints will differ. A smaller grid has less room for error correction and a picture or shape uses some of it up.

## Choosing Settings

- Use the default `rgb8` palette to fit the most data into a small or distant code, as its colors are the most distinct and thus has the highest effective capacity. The colors of a gradient are closer together, so if you want one in bad conditions, use it with 4 colors (`viridis4`) and not 8.
- A full code needs about 2 camera pixels per square, or 2.4 in poor photos. Codes that are 28 to 40 squares wide need 2.6 in poor photos, and the smallest size needs 2.2 and 3. With `errorCorrection: "low"`, codes in `rgb8` and `viridis4` need 2.6 in poor photos from 94 squares up, and 2.8 with 58 or 76 squares. Some other gradients with 4 colors, such as `magma4`, need 3 or more. The four smaller sizes then need 3 in ordinary photos and up to 4 in poor ones.
- A short message gets the smallest code that fits, which leaves less room for extra error correction. If the code may get damaged, give it a larger grid: with 30 random bytes and 30% of the squares replaced with random colors, codes that are 22 squares wide were read in 4 of 96 simulated photos, 28 in 91, and 58 in all of them. If the code will be small in the photo, keep the small grid: in poor photos, 12 bytes could be read at 55 pixels wide with 22 squares, and needed about 80 with 58.
- 16 colors make a code smaller only in squares. In a photo, the same message needs more pixels with 16 colors than with 8.
- Gradients with 8 colors need more pixels if you lower the error correction. A full `viridis8` code needed 2.8 per square in poor photos with `medium`. With `low` it needed 2.6 in ordinary photos and couldn't be read in poor ones, even at 3.4.
- If you know how wide the code will be in the photo, divide that width in pixels by 2.4 and pick the next smaller `side`: 112 for a code that spans 270 pixels.
- A shape removes part of the code, so `qoolr` picks a larger size to make up for it. Codes with a shape are at least 76 squares wide: 500 random bytes take 58 squares per side without a shape, 76 with a circle, 94 with a heart, and 112 with a cat. Very thin shapes may be refused.

## How It Works

The main README explains [how a code is found, read, and corrected](https://github.com/minimaxir/qoolr#how-it-works), and [QR_COMPARISON.md](https://github.com/minimaxir/qoolr/blob/main/QR_COMPARISON.md) describes the format in more detail and compares it with QR codes.

## AI Disclosure

`qoolr` was mostly made using Claude Opus 5.6 as an experiment into a) how much data an agent can fit into a color code that still survives a bad photo b) how bad a photo can the code actually survive and c) how _pretty_ it can make said code while still satisfying conditions (a) and (b).

For any Issues and Pull Requests that are submitted to this repo (particularly by agents), please manually review the output and ensure any suggestions and changes are high signal and precisely scoped: both a) low-effort PRs that cause more problems than they solve and b) nontechnical discussions about the use of agentic development may be closed without comment.

## Maintainer/Creator

Max Woolf ([@minimaxir](https://minimaxir.com))

_Max's open-source projects are supported by his [Patreon](https://www.patreon.com/minimaxir) and [GitHub Sponsors](https://github.com/sponsors/minimaxir). If you found this project helpful, any monetary contributions to the Patreon are appreciated and will be put to good creative use._

## License

MIT
