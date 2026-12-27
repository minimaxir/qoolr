# qoolr

> [!WARNING]
> The format may still change before version 1.0, so a code made with one version may not be readable with the next. All the photos below are simulated: test a real print before you rely on one.

`qoolr` makes and reads square color codes that hold much more than a QR code. At the size of a postage stamp, one holds about 3 times as many bytes, or 10 to 16 times as much English text because the text is compressed first. With 8 colors, the largest code holds 104 KB with the least error correction, or 58 KB by default. ([Comparison with QR codes](QR_COMPARISON.md))

It is a Rust library, a command-line tool, a Python and a JavaScript package, and a web app. Your phone's camera app can't read these codes, so whoever scans one needs `qoolr` too.

![](docs/photos.webp)

Each code in these simulated photos of stained, crumpled, torn, and scribbled-on paper, a bottle, and a shadow contains the full text of this repo's [MIT license](LICENSE), and `qoolr` recovered every byte of it from all six.

Codes can take the shape of a [Font Awesome Free](https://fontawesome.com/search?ic=free) icon or of your own silhouette:

![](docs/shapes.webp)

The colored squares can also form a picture. The two codes on the right contain the same license text as above:

![](docs/pictures.webp)

More useful features of `qoolr`:

- Colors can come from a gradient such as `viridis` or from your own list of hex colors. The decoder learns them from each photo, so you never have to tell it which ones were used.
- A photo of several codes returns all of them in reading order. If no single photo is good enough, `--burst` combines several photos of the same scene.
- A file keeps its name, so the reader gets `notes.pdf` back.
- The compression is built for short text: `https://github.com/minimaxir/byteseek` is 37 bytes and is stored in 12.
- The Python package has full type hints and releases the GIL while it encodes and decodes.
- Short messages make small codes: that same link takes 22 squares per side, and a QR code for it takes 29.
- Reading a photo of a code with 2 KB of data takes about 1.4 ms on an Apple M5 Ultra. ([Benchmarks](#performance))
- Codes can be read at a tilt of 60°, around a bottle, in a shadow, or with parts covered or torn off. ([Limits](#what-a-code-survives))

## Installation

All packages are built from a checkout of this repository, which requires Rust 1.90+. The CLI and the Python package also need a C compiler.

To install the CLI with Cargo:

```sh
cargo install --path .
```

To install the Python package (Python 3.11+) into the current environment:

```sh
uv pip install .
```

This also installs the `qoolr` command, so you need only one of the two.

To build the JavaScript package (Node.js 22+), install [`wasm-pack`](https://github.com/wasm-bindgen/wasm-pack) and run this in the [`npm`](npm) folder. It runs the tests too, and leaves a `.tgz` file that you can pass to `npm install`:

```sh
npm pack
```

## Usage

| Command | What it does |
| --- | --- |
| `qoolr encode` | Turns a file or text into a code |
| `qoolr decode` | Reads every code in one or more photos |
| `qoolr palettes` | Lists the names for `encode --palette` |
| `qoolr icons` | Lists the icon names for `encode --shape` |
| `qoolr capacity` | Shows how many bytes fit into each size |

`qoolr help encode` lists every option of a command, here `encode`.

Without an output file, `encode` draws the code in the terminal, which needs support for 24-bit color:

```sh
qoolr encode --text 'https://github.com/minimaxir/qoolr'
```

![A terminal with a color code of 22 by 22 squares below the command](docs/terminal.png)

You can try the decoder on that screenshot: `qoolr decode docs/terminal.png` prints the link.

To save the code, name a file with `-o`. Its extension picks PNG, WebP, or SVG. If the output is redirected instead, it is a PNG. `decode` then reads the message back:

```sh
qoolr encode note.txt -o note.png --palette viridis8
qoolr decode note.png
```

![A terminal in which a note is saved as a code and then read back](docs/roundtrip.png)

`decode` takes PNG, JPEG, and WebP photos, so convert HEIC photos from an iPhone and PDF scans first. With `-o` it writes the message to a file. An existing file is replaced, except if it is one of the inputs:

```sh
qoolr decode photo.jpg -o notes.txt
```

If there are several messages, they are printed one after the other in a terminal. Redirected output and `-o` take only one, because nothing would show where each message ends. To save every message under its stored file name, pass a folder that already exists. If it has a `notes.txt`, the new file becomes `notes_1.txt`. Hidden files such as `.env` become `_env`. Permissions are not stored, so run `chmod 600` on a restored private key:

```sh
qoolr decode photo.jpg -d downloads
```

When encoding, `--file-name` stores another name, `--no-file-name` stores none, and `--media-type` adds a type such as `application/json`. All of this counts toward the size of the message.

`-` reads from stdin or writes to stdout. For scripts, `qoolr decode --json` reports the position and content of every code. Messages that are not text are in its `base64` field. The exit code is 0 if every message was recovered, 3 if a photo has no code, 4 if a code was found but its message is damaged, and 1 for other errors, such as a file that is not an image.

### Styling

`--palette` sets the colors, `--square-style` sets how each square is drawn (`solid`, `fluid`, `dots`, `rounded`, or `diamonds`), and `--shape` cuts the code into an icon or the silhouette in an image file. `qoolr palettes` lists the names of the palettes, and `qoolr icons cat` the icons with "cat" in their name.

```sh
qoolr encode notes.txt -o heart.png --shape heart --palette candy --square-style rounded --transparent
```

`--outline-color "#c8285a"` draws a line around the shape, and `--outline-width` sets how many squares wide it is.

A code needs 2, 4, 8, or 16 colors that are easy to tell apart. If your own list has another number or too little contrast, `qoolr` picks or changes some of them, and a warning lists the colors it used.

```sh
qoolr encode notes.txt -o custom.svg --palette "#14183c,#c8285a,#ff8c5a,#fff0dc" --square-style dots
```

`cmyk2`, `cmyk4`, and `cmyk8` are made for packaging. Each color is bare paper, one solid ink, or two solid inks on top of each other, so nothing needs a halftone:

```sh
qoolr encode notes.txt -o label.svg --palette cmyk4
```

| Palette | Colors | Inks | Average ink coverage |
| --- | --- | --- | ---: |
| `cmyk2` | white (paper), black `#000000` | K | 50% |
| `cmyk4` | also cyan `#00aeef`, magenta `#ec008c` | C, M, K | 75% |
| `cmyk8` | also yellow `#fff200`, red `#ed1c24` (M+Y), green `#00a651` (C+Y), blue `#2e3192` (C+M) | C, M, Y, K | 125% |

The files store these colors as RGB. Send the print shop the SVG, in which each color is a single shape, and ask them to assign the inks from this table. An automatic conversion undoes the savings: with the CMYK profile that comes with macOS, black alone becomes 294% ink from all four plates.

`--logo` puts an image on top of the code and `--watermark` blends one into all of it:

```sh
qoolr encode notes.txt -o branded.png --palette magma8 --square-style fluid --logo logo.png
```

`--picture` makes the squares form an image. `--palette picture` takes the colors from that image, and a larger grid (`--side`, see [Capacity](#capacity)) gives it more detail:

```sh
qoolr encode notes.txt -o sunset.png --picture sunset.jpg --palette picture --side 220
```

Before it saves an image with a shape, logo, watermark, or picture, `qoolr` decodes the result itself and returns an error if that fails.

## APIs

### Python

`decode` takes a path, the bytes of an image file, a NumPy array, or a Pillow image:

```py3
import qoolr

config = qoolr.QoolrConfig(palette="viridis8", error_correction="medium")
code = qoolr.encode("hello", config)
code.save("hello.png", qoolr.Style(square_style="fluid", square_pixels=6))

qoolr.decode("hello.png").text  # 'hello'

for found in qoolr.decode_all("hello.png").codes:
    print(found.text, found.corners)
```

Files on disk are turned upright as their EXIF data says, and arrays and Pillow images are used as they are. To store a file, pass its bytes and name:

```py3
code = qoolr.encode(b"%PDF-1.7 ...", file_name="ticket.pdf")
found = qoolr.decode(code.to_png())
found.file_name, found.message  # ('ticket.pdf', b'%PDF-1.7 ...')
```

If a list of your own colors has to be changed, as described in [Styling](#styling), Python issues a `UserWarning`.

The [Jupyter Notebook](notebooks/qoolr_demo.ipynb) has more examples, including how to exchange typed data with Pydantic and check codes from strangers.

### JavaScript

```js
import { decode, encode } from "qoolr";

const { image } = await encode("hello", { palette: "viridis8", squareStyle: "fluid" });
const { codes } = await decode(image);
codes[0].text; // 'hello'
```

`encode` also takes files, and `decode` also takes the pixels of a canvas. [The package's README](npm/README.md) lists the options.

### Rust

```rust
use qoolr::{QoolrConfig, QoolrError, Shape, SquareStyle, decode_image, encode_bytes};

fn main() -> Result<(), QoolrError> {
    let config = QoolrConfig::new()
        .with_palette("sunset".parse()?)
        .with_shape(Shape::from_icon("cat")?);
    let code = encode_bytes("meow", &config)?;
    let drawing = code.drawing().with_square_style(SquareStyle::Rounded);
    let image = drawing.to_image()?;

    let decoded = decode_image(&image.into())?;
    assert_eq!(decoded.message_text(), Some("meow"));
    Ok(())
}
```

`decode_all` reads every code in a photo, `decode_burst` combines photos, and `encode_picture` makes the squares form an image. `Message` adds a file name to a message, and `open_image` opens photos upright.

Turning off the default `cli` feature leaves out the command-line tool's dependencies. Add `icons` for `Shape::from_icon` and `webp` for `Drawing::to_webp`, which needs a C compiler:

```toml
[dependencies]
qoolr = { path = "../qoolr", default-features = false, features = ["icons"] }
```

## Capacity

A code is a grid of colored squares. It is 22, 28, 34, 40, or 58 squares wide, and from there up to 580 in steps of 18. By default, `qoolr` picks the smallest code that fits the message with at least half of the code spent on error correction, and any space left over becomes more error correction. `--error-correction` changes that minimum to about a tenth (`low`), a third (`medium`), or two thirds (`extreme`).

This is how many bytes fit after compression with 8 colors:

| Squares per side | Low | Medium | High (default) | Extreme |
| ---: | ---: | ---: | ---: | ---: |
| 22 | 97 | 71 | 52 | 33 |
| 28 | 183 | 135 | 100 | 65 |
| 34 | 296 | 219 | 163 | 107 |
| 40 | 468 | 347 | 259 | 171 |
| 58 | 1,010 | 751 | 562 | 373 |
| 76 | 1,752 | 1,303 | 976 | 649 |
| 112 | 3,832 | 2,851 | 2,137 | 1,423 |
| 148 | 6,724 | 5,003 | 3,751 | 2,499 |
| 220 | 14,921 | 11,103 | 8,326 | 5,549 |
| 292 | 26,332 | 19,595 | 14,695 | 9,795 |
| 580 | 104,167 | 77,519 | 58,138 | 38,757 |

4 colors hold about two thirds as much, 2 colors hold a third or less, and 16 colors hold four thirds but need a sharp photo. `qoolr capacity --palette viridis4` prints every size for a palette.

In a photo, the limit is how many camera pixels the code covers. These are the largest messages of random bytes that could be read in at least 44 of 48 simulated photos when the code was 270 pixels wide, with `--error-correction low` and the best size for each:

| Photo | 8 colors (`rgb8`) | 4-color gradient (`viridis4`) |
| --- | ---: | ---: |
| Ordinary (slight blur and noise, JPEG quality 85) | 6,254 | 4,593 |
| Poor (more blur, 2.5x the noise, JPEG quality 70) | 3,297 | 2,407 |

## What a Code Survives

Each limit below is the strongest setting tested at which all of 100 simulated photos were read, each with a different message and angle. The photos are ordinary apart from the problem in that row. The code has the default 8 colors, is 112 squares wide, and spans 300 pixels, or 2.6 per square. With 2 KB it is nearly full, while 100 bytes leave most of it to error correction.

| Problem | 2,048 random bytes | 100 random bytes |
| --- | ---: | ---: |
| **Angle and surface** | | |
| Rotation | any angle | any angle |
| Tilt away from the camera | 60° | 60° |
| Wrapped around a bottle, in degrees of its circumference | 120° | 170° (highest tested) |
| Barrel distortion of the lens | 30% (highest tested) | 30% (highest tested) |
| **Distance and focus** | | |
| Distance, in pixels per square | 1.6 | 1 |
| Blur (standard deviation) | 2 pixels | 3.2 pixels |
| Motion blur | 6 pixels | 6 pixels |
| **Light and color** | | |
| Underexposed | 1/13 of the light | 1/30 of the light |
| Overexposed | 4.4x the light | 8.9x the light |
| Hard shadow over half of the code | 10% of the light left | 5% left (lowest tested) |
| Warm light | 5% of the blue left (lowest tested) | 5% of the blue left (lowest tested) |
| Faded print | 10% of the contrast left | 10% of the contrast left |
| Grayscale, inverted, or red and blue swapped | yes | yes |
| **Image quality** | | |
| Sensor noise | 20x (highest tested) | 20x (highest tested) |
| JPEG quality | 15 | 5 (lowest tested) |
| Mirrored | yes | yes |
| **Damage** | | |
| Covered by a sticker anywhere on the code | 30% of the code | 65% of the code |
| Cut or torn off along one side | 40% of the code | 80% of the code |
| Squares replaced with random colors | 20% | 55% |

Problems can also add up: with 2.5 pixels of blur, 2.5 pixels of motion, 6x the noise, and JPEG quality 28 all at once, 100 bytes were read in 400 of 400 photos.

- **Styles and logos:** all five square styles were read in every photo up to a tilt of 55°, with and without a logo in the middle. At 60°, `diamonds` with 2 KB failed in about half of the photos, and in most of them with a logo. The decoder finds the area that a logo hides and ignores it.
- **Uneven paper:** the tests also read codes on wavy, folded, and skewed paper.
- **Edited copies:** the tests include 26 everyday edits, such as screenshots, thumbnails, captions, filters, document scanners, and forwarding in messaging apps.
- **Busy photos:** a code can be a small part of a large, cluttered photo, and damaged codes don't hide the others beside them.

These limits come from simulated photos, so real cameras and prints will differ. A smaller grid has less room for error correction, and a picture or shape uses some of it up. If one photo isn't enough, `--burst` combines several.

## Choosing Settings

- Use the default `rgb8` palette to fit the most data into a small or distant code. The colors of a gradient are closer together, so if you want one in bad conditions, use it with 4 colors (`viridis4`) and not 8.
- A full code needs about 2 camera pixels per square, or 2.4 in poor photos. Codes that are 28 to 40 squares wide need 2.6 in poor photos, and the smallest size needs 2.2 and 3. With `--error-correction low`, codes in `rgb8` and `viridis4` need 2.6 in poor photos from 94 squares up, and 2.8 with 58 or 76 squares. Some other gradients with 4 colors, such as `magma4`, need 3 or more. The four smaller sizes then need 3 in ordinary photos and up to 4 in poor ones.
- A short message gets the smallest code that fits, which leaves less room for extra error correction. If the code may get damaged, give it a larger grid: with 30 random bytes and 30% of the squares replaced with random colors, codes that are 22 squares wide were read in 4 of 96 simulated photos, 28 in 91, and 58 in all of them. If the code will be small in the photo, keep the small grid: in poor photos, 12 bytes could be read at 55 pixels wide with 22 squares, and needed about 80 with 58.
- For packaging, use `cmyk4`. In simulated poor photos, 1 KB in 112 squares per side needed 1.8 camera pixels per square, the same as `rgb4`, and 2.3 when printed on brown cardboard. `cmyk8` with 2 KB needed 2.1, the same as `rgb8`, and 2.9 on cardboard. On white paper, printing plates that were off by 0.3 of a square cost 0.1 more.
- 16 colors make a code smaller only in squares. In a photo, the same message needs more pixels with 16 colors than with 8.
- Gradients with 8 colors need more pixels if you lower the error correction. A full `viridis8` code needed 2.8 per square in poor photos with `medium`. With `low` it needed 2.6 in ordinary photos and couldn't be read in poor ones, even at 3.4.
- If you know how wide the code will be in the photo, `--footprint 270` picks the largest code that has at least 2.4 pixels per square at a width of 270 pixels.
- A code with `--picture` turns its leftover space into the picture instead of extra error correction, so make it larger in the photo: 2.2 pixels per square with `rgb8` and 2.4 with a gradient, or 2.8 and 3.1 in poor photos.
- A shape removes part of the code, so `qoolr` picks a larger size to make up for it. Codes with a shape are at least 76 squares wide, and icons that fill most of their square need the smallest ones: 500 random bytes take 58 squares per side without a shape, 76 with `circle`, 94 with `heart`, and 112 with `cat`. Very thin icons such as `slash` may be refused.
- A logo uses a tenth of the error correction by default. `--logo-percent` can raise that for codes that will only be seen up close.
- Save as PNG, WebP, or SVG, because JPEG blurs the colors. In print, make each square at least 4 printer dots wide (0.17 mm at 600 dpi).

## Web App

The [`web`](web) folder contains a page that encodes and decodes text in the browser, from image files or the camera. Text, images, and video stay on your device. It offers the same sizes as the command line, starting at 22 squares per side, and picks the smallest that fits. You choose the size of the image, and the squares get as many whole pixels as fit. Its stress test takes 15 simulated photos of your code and shows which ones can still be read, and which codes were missed if your image has several. Your text and settings survive a reload until you close the tab, and after the first visit the page also works offline. The photos at the top of this README come from the same simulator.

To build the page, install [`wasm-pack`](https://github.com/wasm-bindgen/wasm-pack) and run these from the root of the repository:

```sh
wasm-pack build web --target web --out-dir pkg
```

```sh
python3 -m http.server --directory web
```

Then open `http://localhost:8000`. Browsers allow the camera only on `localhost` and on sites with HTTPS.

## Performance

These are the [criterion](https://github.com/criterion-rs/criterion.rs) results of `cargo bench` on an Apple M5 Ultra, for 2,048 bytes in a code that is 112 squares wide. In the simulated photos the code is 270 pixels wide.

| Task | Time |
| --- | ---: |
| Encode random bytes | 0.012 ms |
| Compress and encode text | 1.0 ms |
| Draw at 32 pixels per square | 0.36 ms |
| Decode an ordinary photo, `rgb8` | 1.4 ms |
| Decode an ordinary photo, `viridis8` | 1.8 ms |
| Decode a poor photo, `rgb8` | 7.2 ms |
| Decode the original image, `rgb8` | 2.8 ms |

## How It Works

A QR code is located by the three large squares in its corners. `qoolr` instead puts a small marker every 18 squares in both directions, or every 9, 12, or 15 in the three smallest sizes. Seven of them are normally enough to find the code, so it can be cropped or torn on any side.

One square in 36 has a color that is known in advance, or one in 9 in codes narrower than 40 squares. By comparing those squares with what the camera saw, the decoder learns how this photo changed the colors and how much neighboring squares blur into each other. Tinted and inverted photos therefore work too.

The message is compressed with a context-mixing model that has already been trained on a built-in sample of links, contacts, notes, and data. An LDPC code, the family of error correction used in Wi-Fi and 5G, then protects it, and the result is scattered over the whole grid so that a stain costs every part of the message a little instead of destroying one part. The decoder alternates between estimating colors and correcting errors, since each corrected bit improves the color estimate for the squares around it, and a checksum confirms the result.

[QR_COMPARISON.md](QR_COMPARISON.md) describes the format and each decoding step in more detail.

## AI Disclosure

`qoolr` was mostly made using Claude Opus 5.6 as an experiment into how much data an agent can fit into a color code that still survives a bad photo.

For any Issues and Pull Requests that are submitted to this repo (particularly by agents), please manually review the output and ensure any suggestions and changes are high signal and precisely scoped: both a) low-effort PRs that cause more problems than they solve and b) nontechnical discussions about the use of agentic development may be closed without comment.

## Miscellaneous Notes

- Anyone can make a code, so treat decoded content, file names, and media types as untrusted input. In Python, `max_message_bytes` limits how large a decompressed message can get.
- The first message that a process encodes or decodes takes about 0.1 seconds longer, because the compression model has to go through its sample text first.
- The terminal screenshots were made with [vhs](https://github.com/charmbracelet/vhs) and then cropped to their text. The tapes are in the [`demo`](demo) folder.
- `uv sync` creates a `.venv` with everything needed to run the notebook and the Python tests.
- The tests for the web app run with `wasm-pack test --node --release web`, and `node --test web/engine.test.js` tests its JavaScript after the page is built. Its benchmarks run with `cargo bench -p qoolr-web --target wasm32-unknown-unknown`, which requires `wasm-bindgen-cli` 0.2.130 and `CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner`.

## Maintainer/Creator

Max Woolf ([@minimaxir](https://minimaxir.com))

_Max's open-source projects are supported by his [Patreon](https://www.patreon.com/minimaxir) and [GitHub Sponsors](https://github.com/sponsors/minimaxir). If you found this project helpful, any monetary contributions to the Patreon are appreciated and will be put to good creative use._

## License

MIT

Programs built with the `icons` feature (on by default for the CLI) and the Python package include the Font Awesome Free fonts, which are under the [SIL Open Font License 1.1](https://scripts.sil.org/OFL). The [shapes](web/shapes) in the web app are Font Awesome Free icons under the same license. The web app also includes the [Mona Sans](https://github.com/github/mona-sans) font, under the SIL Open Font License 1.1, and [Blades CSS](https://github.com/anyblades/blades), under the MIT license. Brand icons are trademarks of their owners.
