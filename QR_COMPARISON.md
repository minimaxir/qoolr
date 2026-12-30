# qoolr compared with QR codes

> _**Disclosure: Most of this was written by Claude Opus 5.6, with cleanup for readability/deClauding.**_

An 8-color `qoolr` code holds about 3 times as many bytes as a QR code of the same size, and at least 10 times as much English prose because `qoolr` compresses text before storing it. The largest `qoolr` code holds 35 times as many bytes as the largest QR code, but most of that comes from allowing a much bigger grid. For a short link, a QR code is still the better choice, because phone cameras can already read it.

Two terms are used throughout: A _square_ is one cell of the grid, which the QR standard calls a module. A _tile_ is the block of squares between four position markers, and it is 18 squares wide in all but the smallest codes.

## Capacity at everyday sizes

These pairs have nearly the same width and similar error correction: the default `high` for `qoolr` (50% of the code) and level Q for QR codes (55%). The printed width assumes 4 printer dots per square at 600 dpi:

| Printed width | qoolr squares | qoolr bytes, 8 colors | QR squares | QR bytes | Ratio |
| ------------: | ------------: | --------------------: | ---------: | -------: | ----: |
|        3.7 mm |            22 |                    52 |         21 |       11 |  4.7x |
|        6.8 mm |            40 |                   259 |         41 |       74 |  3.5x |
|         10 mm |            58 |                   562 |         57 |      151 |  3.7x |
|         13 mm |            76 |                   976 |         77 |      292 |  3.3x |
|         19 mm |           112 |                 2,137 |        113 |      661 |  3.2x |
|         25 mm |           148 |                 3,751 |        149 |    1,168 |  3.2x |

The last row is about the size of a postage stamp. Its 3,751 bytes are enough for about 16 KB of English prose after compression.

Color and the increased information it allows accounts for the gain. These are the capacities of a `qoolr` code that is 166 squares wide, compared with the 1,663 bytes of the largest QR code, which is 177 squares wide:

| Colors | qoolr bytes | Ratio |
| -----: | ----------: | ----: |
|      2 |       1,570 |  0.9x |
|      4 |       3,148 |  1.9x |
|      8 |       4,726 |  2.8x |
|     16 |       6,304 |  3.8x |

Those extra bits are only available if the camera can tell the colors apart. 16 colors need a sharp photo, and usually more camera pixels than 8 for the same message. In poor photos, 4 colors work better than 8 when they come from a gradient such as `viridis`.

QR codes also require a [margin of four squares](https://www.qrcode.com/en/howto/code.html) on every side, which none of these widths include. `qoolr` draws a margin of one square by default and can be read without any.

## Capacity in photos

In a photo of a small code, the camera's resolution is the limit and the best code is the one with the most squares that are still legible. This table shows the largest message of random bytes that was read in at least 44 of 48 simulated photos. For scale, a 12-megapixel phone camera with a 26 mm-equivalent lens sees a 25 mm stamp at about 270 pixels from 27 cm away.

| Code width | Photo    | QR bytes | qoolr bytes, 8 colors | Ratio |
| ---------: | -------- | -------: | --------------------: | ----: |
|     150 px | Ordinary |      520 |                 1,752 |  3.4x |
|     150 px | Poor     |      321 |                   892 |  2.8x |
|     270 px | Ordinary |    1,732 |                 6,254 |  3.6x |
|     270 px | Poor     |    1,091 |                 3,297 |  3.0x |

Unlike in the other tables, both formats use their lowest error correction here: `low` for `qoolr` and level L for QR codes, whose best results all came from it. The QR codes were read with ZXing-C++ 3.2.2, which also got enlarged and sharpened versions of each photo because `qoolr` undoes blur as part of decoding. Without the sharpening, `qoolr` holds 5.1 to 5.8 times as much.

Both formats need squares of about the same size: 1.8 to 2.0 camera pixels in ordinary photos and 2.4 to 2.6 in poor ones. The photos were made with the [camera simulator](tests/support/camera.rs) of this repo's tests, whose two presets, "ordinary" and "poor", differ in blur, noise, and JPEG quality.

## Capacity with compression counted

This table shows how much original content fits into the codes from the 270-pixel "ordinary" row above:

| Content, in bytes | QR code | QR code, Brotli |  qoolr | Ratio to plain QR | Ratio to Brotli |
| ----------------- | ------: | --------------: | -----: | ----------------: | --------------: |
| English prose     |   1,732 |           5,598 | 27,525 |             15.9x |            4.9x |
| Rust source code  |   1,732 |           6,417 | 41,452 |             23.9x |            6.5x |
| JPEG photo        |   1,732 |           1,732 |  6,410 |              3.7x |            3.7x |

For prose, the lead is smallest at 150 pixels in a poor photo: 10.1 times as much as a plain QR code and 3.8 times as much as one with Brotli.

The QR standard has no general compression, so the Brotli column needs an app that unpacks the result, and an ordinary scanner would show gibberish. Every number is the median of six excerpts, and none of the content comes from this repo.

The compressor beats Brotli by the most on short messages, because its model has already been trained on a [built-in sample](#compression) of links, contacts, and notes. The sizes are averages over six examples each, most of them made up:

| Message                | Original bytes | Brotli | qoolr's compressor |
| ---------------------- | -------------: | -----: | -----------------: |
| Link                   |             46 |     46 |                 15 |
| Contact (vCard)        |            111 |    102 |                 28 |
| Two or three sentences |            130 |     88 |                 40 |

All three fit into the smallest `qoolr` code, which has room for 52 bytes with the default error correction.

## Where the 35x comes from

The largest `qoolr` code is 580 squares wide and holds 58,138 bytes. The largest QR code, version 40, is [177 squares wide](https://www.qrcode.com/en/about/version.html) and holds 1,663 bytes at level Q. Three factors multiply to 35:

| Factor                                            | QR code (version 40-Q) | qoolr (580 squares wide, 8 colors, `high`) |  Ratio |
| ------------------------------------------------- | ---------------------: | -----------------------------------------: | -----: |
| Squares                                           |                 31,329 |                                    336,400 | 10.74x |
| Stored bits per square, error correction included |                  0.946 |                                      2.765 |  2.92x |
| Share of those bits left for data                 |                  44.9% |                                      50.0% |  1.11x |

The first factor has a price in camera pixels. A full `qoolr` code needs about 2 of them per square, so the largest code has to span about 1,160 pixels of the photo. In print, at 4 printer dots per square, it is 98 mm wide at 600 dpi.

With the lowest error correction, the largest codes hold 104,167 and 2,953 bytes, which is also a factor of 35.

## Short messages

The smallest `qoolr` code is 22 squares wide, and QR codes start at 21. Compression decides which one ends up smaller:

| Message                                 |   Bytes | QR code (level Q)            | qoolr (default settings, no file name) |
| --------------------------------------- | ------: | ---------------------------- | -------------------------------------- |
| `https://github.com/minimaxir/byteseek` |      37 | 33 squares wide              | 22 squares wide, 82% error correction  |
| This repo's [license](LICENSE)          |   1,066 | 145 squares wide             | 58 squares wide, 65% error correction  |
| This repo's [README](README.md)         | ~18,869 | At least 12 version 40 codes | 184 squares wide, 56% error correction |

`qoolr` compresses the license to 396 bytes and the README to ~5,072. QR codes have [compact modes](https://en.wikipedia.org/wiki/QR_code) for digits, uppercase text, and kanji, but a lowercase letter always takes a full byte.

A code with 22 squares per side has only nine position markers and little error correction to spare. If it may get damaged, a larger size (`--side 58`) stores the same link with 98% error correction.

## Other differences

|                           | QR code                             | qoolr                                                        |
| ------------------------- | ----------------------------------- | ------------------------------------------------------------ |
| Readers                   | Phone cameras and existing scanners | Only `qoolr` itself (CLI, Rust, Python, JavaScript, web app) |
| Status                    | ISO/IEC 18004                       | Version 0.1.0, and the format may still change               |
| Colors                    | Dark and light                      | 2, 4, 8, or 16, in almost any palette                        |
| Widths                    | 21 to 177 squares                   | 22 to 580 squares                                            |
| Found by                  | Three large squares in the corners  | Small markers all over the code                              |
| Share of error correction | 20% to 66% (version 40)             | 10% to 98%, as unused space becomes error correction         |
| Compression               | None beyond the compact modes       | Context mixing with arithmetic coding                        |

## What a code contains

A code with `T` tiles per side is `18T + 4` squares wide. The three smallest sizes have 2 tiles per side that are only 9, 12, or 15 squares wide, which makes them 22, 28, and 34 squares wide. All squares have three roles, defined in [`layout.rs`](src/layout.rs):

- Anchors are markers of 4x4 squares at every tile corner, each with two dark and two light quadrants. A code that is 112 squares wide has 49 of them, and the four smallest sizes have nine.
- Pilots are single squares whose color index is known in advance. Each 6x6 block has one at a pseudo-random spot, unless that spot falls on an anchor. In codes narrower than 40 squares the blocks are 3x3, so that every color is still shown at least twice.
- All other squares hold data: 91% of a code that is 112 squares wide.

Which two quadrants of an anchor are dark carries one bit. Together, these bits tell the decoder the size, the number of colors, the orientation, and most of what it needs to know about the share of error correction. A QR code keeps its error correction level in two copies of a 15-bit field and, from version 7 on, its size in [two copies of an 18-bit field](https://www.thonky.com/qr-code-tutorial/format-version-information). Here the information is spread over every anchor, so no single spot has to survive.

## The message

The bytes that get protected by error correction are called a frame ([`frame.rs`](src/frame.rs)):

```text
variable  message, usually compressed
1 byte    tag
variable  zeros
4 bytes   CRC-32 of everything above
```

The overhead is 5 bytes. For example, a code with 8 colors that is 112 squares wide has 11,438 data squares with 3 bits each, which the error correction divides into 48 columns of 714 bits. At the default `high`, 24 of these columns are data: 17,136 bits, or 2,142 bytes. Subtracting the tag and the checksum leaves the 2,137 bytes in the first table.

There is no length field. The tag is never zero so the message ends just before the last nonzero byte ahead of the checksum.

### The tag

| Bits   | Meaning                                                                                                                                                  |
| ------ | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 0 to 5 | 1: stored without compression. 2: compressed in blocks. 3 to 63: compressed as one piece, with the last digit of the compressed data in the value itself |
| 6      | Always 0                                                                                                                                                 |
| 7      | The message starts with a file name or media type                                                                                                        |

Hiding the last digit in the tag saves up to a byte, which is noticeable when a whole link takes 12.

### Compression

Messages of up to 128 KiB are compressed as one arithmetic code ([`codec.rs`](src/codec.rs)). Its probabilities come from a model ([`mixing.rs`](src/mixing.rs)) that predicts the next bit from 15 different contexts and from earlier repetitions, then weights those predictions with small networks that keep learning during the message. Before the first byte, the model has already been trained on a built-in 110 KB sample of links, contacts, notes, and data ([`primer.txt`](src/primer.txt)). That is why a 96-byte vCard shrinks to 19 bytes even though it is too short to contain much repetition of its own.

Longer messages are split into blocks of 1 MiB. Data that looks random, such as encrypted or already compressed files, is stored as it is, and so is anything that compression would make longer.

The decoder has to reproduce every prediction exactly, so the model uses only integer arithmetic. Any change to the model or its sample text changes the format.

### From frame to colors

The frame is extended with parity bits, which are the error correction, and the resulting bits are shuffled over the entire grid and flipped in a fixed pseudo-random pattern ([`layout.rs`](src/layout.rs)). Each data square takes 1 to 4 of these bits as its color index. Shuffling matters most for damage: neighboring squares hold unrelated bits, so a coffee stain weakens every part of the message slightly.

With `--picture`, freely chosen filler replaces the zeros and is picked so that the squares resemble the image ([`mosaic.rs`](src/mosaic.rs)). The checksum then skips the filler, and a length is stored next to it.

## How a photo is decoded

### 1. Find the anchors

The decoder makes a series of half-size copies of the photo and searches the smallest first ([`detect.rs`](src/detect.rs)). Around every pixel it compares a ring of 16 brightness samples. At the center of an anchor the ring goes bright, dark, bright, dark, at any rotation, while edges and spots don't produce that pattern.

Anchors at regular distances are then joined into a lattice. The first search needs 7 of them, from any part of the code. It tries the regular tile width at every resolution before the smaller ones, which rarely occur and take about as long to rule out. A second search starts from more places and allows for more distortion, which finds codes with a logo, beside others, or at a steep angle. A slower one then bridges gaps between anchors, which finds thin shapes and damaged codes. If nothing was read by then, others enlarge the photo or look for the grid of squares itself with Fourier transforms ([`grid.rs`](src/grid.rs)).

### 2. Work out which code it is

A lattice alone could be any part of a code of any size, in 8 orientations (four rotations, each possibly mirrored). For each candidate ([`locate.rs`](src/locate.rs)), the decoder checks whether the anchor bits match and whether pilots with the same index have the same color ([`evidence.rs`](src/evidence.rs)).

For the promising candidates, it measures the position of each anchor again and fits an elastic surface through them ([`geometry.rs`](src/geometry.rs)), which follows bottles and crumpled paper. Then it repeats the check at the corrected positions. The normal search continues only if the evidence is so strong that chance would produce it about once in 500 million tries (20 nats). One photo can produce thousands of lattices with hundreds of candidates each, so a weaker limit would let false ones through. The four smallest sizes have too few pilots to reach that limit. They need only 8 nats, but the lattice also has to show exactly nine anchors. If it runs through several codes on a sheet, each part of that size is checked, and one of its nine may be missing. The last fallback search, for codes with hardly any intact anchors, has limits of its own, which are lower for small codes and higher for large ones.

### 3. Learn the colors

The decoder has no list of palettes. The anchors show how the lighting varies over the code ([`sample.rs`](src/sample.rs)), and the pilots show what each color index looks like in this photo. This is also why tinted and inverted photos work.

The known squares also reveal the blur. From the pilots and anchors, the decoder derives a linear filter that recovers each square's color from itself and its 8 neighbors ([`glance.rs`](src/glance.rs)). The output for each bit is a probability, so a square that could be either of two colors is passed on as uncertain.

### 4. Correct the errors

The error correction is a low-density parity-check (LDPC) code ([`ldpc.rs`](src/ldpc.rs)). Each of its checks says that a small group of bits must have an even sum. The decoder passes probabilities back and forth between bits and checks until every check holds.

Covered squares are handled separately ([`trust.rs`](src/trust.rs)). A sticker produces clear colors that happen to be wrong, and confident errors do more harm than gaps. Areas of a single color are therefore ignored, and areas that disagree with the pilots and the checks count for less. A logo is usually too small and colorful for that, but it sits in the middle or in a corner. The decoder compares the few areas it could cover and ignores the one that fits best ([`cover.rs`](src/cover.rs)).

Zero padding helps too: the decoder estimates where the zeros begin and treats them as known bits.

### 5. Read the photo again

If the checksum fails, the photo is read again with a larger filter ([`equalize.rs`](src/equalize.rs)). It uses 36 samples around each square and the probable colors of the 24 nearest squares, whose blur it can then subtract. Every bit that error correction has settled makes the neighboring squares easier to read, and those in turn settle more bits.

This alternates for up to 32 rounds of 12 correction steps each ([`decode.rs`](src/decode.rs)). It stops early after 3 rounds without progress and then makes a second attempt, which assumes that many squares show a wrong color. For a clear photo none of this is needed, and decoding 2,048 bytes takes about 1.5 ms on an Apple M5 Ultra.

### 6. Unpack the message

Once the CRC-32 matches, the decoder reads the tag, decompresses the message, and splits off the file name.

## How much damage it survives

QR codes can restore [about 7% to 30% of their codewords](https://en.wikipedia.org/wiki/QR_code), depending on the level. There is no such fixed number for `qoolr`, since a short message in a large code is mostly error correction. The README lists [the limits for each kind of damage](README.md#what-a-code-survives). These are its six simulated photos, each with the license in a code that is 58 squares wide (65% error correction):

![](docs/photos.webp)

| Photo        | Bits misread | Rounds |
| ------------ | -----------: | -----: |
| Coffee stain |           1% |      1 |
| Crumpled     |           6% |      9 |
| Torn         |          20% |      1 |
| Marker       |          13% |      1 |
| Bottle       |          15% |      4 |
| Shadow       |           9% |      1 |

All six returned the exact license, both from the whole sheet as a single image (the numbers above) and one at a time. A single round means that the small filter from step 3 or the first use of the larger one was enough. "Misread" compares the bits before and after error correction, and about half of the bits in a missing area count as misread.

Cropping has a limit as well. From undistorted images of codes that are 112 squares wide and hold 100 random bytes, the rightmost 20% was enough to recover all 40 messages that were tried, the rightmost 10% was enough for 37, and the rightmost 8% was enough for none.

## What hasn't been measured

All photos in this comparison are simulated, for both formats. The QR codes were tested for how much they hold, not for how well they survive stains, tears, or cropping. The scanners built into phones were not tested at all, and one that handles blur better than sharpened ZXing-C++ would raise the QR numbers.

Printers and cameras reproduce color less predictably than black and white, so test a real print at its final size before relying on it.
