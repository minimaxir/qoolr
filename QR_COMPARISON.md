# qoolr compared with QR codes

> _**Disclosure: Most of this was written by Claude Opus 5.6, with cleanup for readability/deClauding.**

At the size of a postage stamp, an 8-color `qoolr` code holds about 3 times as many bytes as a QR code: between 2.8 and 3.6 times in simulated photos. The largest 8-color code holds 104,167 bytes, 35 times the 2,953 bytes of the largest QR code, but most of that comes from allowing a much bigger grid.

`qoolr` compresses text before storing it, which widens the gap: in the same photos, a stamp-sized code holds 10 to 16 times as much English prose as a QR code, or 3.8 to 4.9 times as much if the text is compressed with Brotli before it goes into the QR code.

Small codes keep that lead: the smallest `qoolr` code is 22 squares wide, one more than the smallest QR code, and holds 5 times as many bytes. For a short link, a QR code is still the better choice, because phone cameras can already read it.

Two terms are used throughout: A _square_ is one cell of the grid, which the QR standard calls a module. A _tile_ is the block of squares between four position markers, and it is 18 squares wide in all but the smallest codes.

## Capacity at everyday sizes

These pairs have nearly the same width and similar error correction (`medium` for `qoolr`, level M for QR codes). The printed width assumes 4 printer dots per square at 600 dpi, which is the smallest size that the README recommends for `qoolr`:

| Printed width | qoolr squares | qoolr bytes, 8 colors | QR squares | QR bytes | Ratio |
| ------------: | ------------: | --------------------: | ---------: | -------: | ----: |
|        3.7 mm |            22 |                    71 |         21 |       14 |   5.1 |
|        4.7 mm |            28 |                   135 |         29 |       42 |   3.2 |
|        5.8 mm |            34 |                   219 |         33 |       62 |   3.5 |
|        6.8 mm |            40 |                   347 |         41 |      106 |   3.3 |
|         10 mm |            58 |                   751 |         57 |      213 |   3.5 |
|         13 mm |            76 |                 1,303 |         77 |      412 |   3.2 |
|         16 mm |            94 |                 2,003 |         93 |      624 |   3.2 |
|         19 mm |           112 |                 2,851 |        113 |      911 |   3.1 |
|         25 mm |           148 |                 5,003 |        149 |    1,628 |   3.1 |

With 4 colors, the smallest code still holds 3.1 times as much as the QR code, and the others hold 2.1 to 2.3 times as much.

That table assumes that every square can be read. In a photo of a small code, the camera's resolution is the limit instead, and the best code is the one with the most squares that are still legible. The next table shows the largest message of random bytes that was read in at least 44 of 48 simulated photos, for codes that are 150, 200, or 270 camera pixels wide. For scale, a 12-megapixel phone camera with a 26 mm-equivalent lens sees a 25 mm stamp at about 270 pixels from 27 cm away.

All sizes are in bytes, and both ratios compare with the sharpened QR column:

|  Width | Photo    | QR code | QR code, sharpened | qoolr, 8 colors | Ratio | qoolr, 4-color gradient | Ratio |
| -----: | -------- | ------: | -----------------: | --------------: | ----: | ----------------------: | ----: |
| 150 px | Ordinary |     321 |                520 |           1,752 |   3.4 |                   1,332 |   2.6 |
| 150 px | Poor     |     154 |                321 |             892 |   2.8 |                     656 |   2.0 |
| 200 px | Ordinary |     586 |              1,003 |           3,386 |   3.4 |                   2,374 |   2.4 |
| 200 px | Poor     |     321 |                586 |           1,752 |   3.0 |                   1,332 |   2.3 |
| 270 px | Ordinary |   1,091 |              1,732 |           6,254 |   3.6 |                   4,593 |   2.7 |
| 270 px | Poor     |     644 |              1,091 |           3,297 |   3.0 |                   2,407 |   2.2 |

The first QR column is what the ZXing-C++ 3.2.2 reader manages with the photo at its original size or enlarged up to 4 times. For the second one, it also got 32 sharpened versions of the photo, and one success was enough. `qoolr` undoes blur as part of decoding, so the second column is the fairer comparison. Against the first, the 8-color codes hold 5.1 to 5.8 times as much.

With sharpening, both formats need squares of about the same size: 1.8 to 2.0 camera pixels in ordinary photos and 2.4 to 2.6 in poor ones, for QR codes and 8-color codes alike. The advantage at stamp size is therefore the same threefold one as in the first table, and it comes from the colors.

The four sizes below 58 squares are close to that too. With 3 times the bytes of a level M QR code of about the same width, they needed 2.0 to 2.2 pixels per square in ordinary photos and 2.6 to 2.8 in poor ones, and the smallest size needed the most. Small QR codes needed 2.0 to 2.2 and 2.6 with sharpening. Completely full codes with `low` error correction need more: 3 pixels in ordinary photos and up to 4 in poor ones.

The photos were made with the [camera simulator](tests/support/camera.rs) of this repo's tests, whose two presets, "ordinary" and "poor", differ in blur, noise, and JPEG quality. Both formats were photographed head-on at the same 48 rotations, and margins are not part of the stated widths. The `qoolr` codes used `low` error correction with the best size for each row (`rgb8` for 8 colors, `viridis4` for the gradient). The best QR codes were all level L.

## Capacity with compression counted

A code that is 270 pixels wide in an ordinary photo stores 6,254 bytes with `qoolr` and 1,732 with a sharpened QR code. This table shows how much original content those bytes can represent:

| Content, in bytes  | QR code | QR code, Brotli | QR code, qoolr's compressor |  qoolr | Ratio to plain QR | Ratio to Brotli |
| ------------------ | ------: | --------------: | --------------------------: | -----: | ----------------: | --------------: |
| English prose      |   1,732 |           5,598 |                       6,812 | 27,525 |              15.9 |             4.9 |
| Rust source code   |   1,732 |           6,417 |                       9,788 | 41,452 |              23.9 |             6.5 |
| CSV list of cities |   1,732 |           3,585 |                       4,758 | 19,148 |              11.1 |             5.3 |
| JPEG photo         |   1,732 |           1,732 |                       1,751 |  6,410 |               3.7 |             3.7 |

The QR standard has no general compression, so the Brotli column needs an app that unpacks the result, and an ordinary scanner would show gibberish. The third column goes one step further and puts the output of `qoolr`'s compressor into a QR code. Against that, `qoolr` holds 3.7 to 4.2 times as much. The code itself accounts for 3.6 of that, as with random bytes. The rest comes mostly from longer texts compressing better.

Every number is the median of six excerpts, and none of the content comes from this repo: the prose is from _The Rust Programming Language_, the source code from six published crates, and the CSV file and the photo from the test data of two others. Brotli ran at its highest quality. The `qoolr` codes were decoded again from clean images, and all excerpts came back intact.

For prose, the lead is smallest at 150 pixels in a poor photo. `qoolr` then holds 3,228 bytes, 10.1 times as much as a plain QR code and 3.8 times as much as one with Brotli.

The largest 8-color code holds 557,242 bytes of the same prose. The largest QR code holds 2,953 bytes of it, or 9,643 with Brotli.

On its own, the compressor beats Brotli by the most on short messages, because its model has already been trained on a [built-in sample](#compression) of links, contacts, and notes. In the table above, it fits at most 1.5 times as much into a QR code as Brotli does. For the short messages below, Brotli's output is 2.2 to 4.2 times as long. The sizes are averages over six examples each, most of them made up:

| Message                | Original bytes | Brotli | qoolr's compressor |
| ---------------------- | -------------: | -----: | -----------------: |
| Link                   |             46 |     46 |                 15 |
| Wi-Fi login            |             41 |     45 |                 16 |
| Contact (vCard)        |            111 |    102 |                 28 |
| Calendar event         |            158 |    114 |                 27 |
| Two or three sentences |            130 |     88 |                 40 |

All five fit into the smallest `qoolr` code after compression, which has room for 52 bytes with the default error correction. A QR code would shrink as well: with 12 bytes in place of 37, the link in the [section on short messages](#short-messages) would need 21 squares and not 29.

## Where the 35x comes from

A version 40 QR code, the largest, is [177 squares wide](https://www.qrcode.com/en/about/version.html). The largest `qoolr` code is 580 squares wide. Three factors multiply to 35:

| Factor                                            | QR code (version 40-L) | qoolr (580 squares wide, 8 colors, `low`) | Ratio |
| ------------------------------------------------- | ---------------------: | ----------------------------------------: | ----: |
| Squares                                           |                 31,329 |                                   336,400 | 10.74 |
| Stored bits per square, error correction included |                  0.946 |                                     2.765 |  2.92 |
| Share of those bits left for data                 |                  79.8% |                                     89.6% |  1.12 |

The first factor has a price in camera pixels. A full `qoolr` code needs about 2 of them per square, so the largest code has to span about 1,160 pixels of the photo. In print, at the recommended 4 printer dots per square, it is 98 mm wide at 600 dpi.

The third factor is a choice of settings, and the default (`high`) reverses it: half of the code is then error correction, and the maximum with 8 colors drops to 58,138 bytes.

## Error correction levels and colors

The closest match to version 40 is a `qoolr` code that is 166 squares wide, which is 12% less area than the QR code, before counting the [margin of four squares](https://www.qrcode.com/en/howto/code.html) that QR codes require on every side. `qoolr` draws a margin of one square by default and can be read without any.

Both formats have four levels of error correction. This table pairs the most similar ones:

| QR level | Error correction | Bytes | qoolr level | Error correction | 2 colors | 4 colors | 8 colors | 16 colors |
| -------- | ---------------: | ----: | ----------- | ---------------: | -------: | -------: | -------: | --------: |
| L        |              20% | 2,953 | `low`       |              10% |    2,816 |    5,644 |    8,471 |    11,298 |
| M        |              37% | 2,331 | `medium`    |              33% |    2,095 |    4,199 |    6,303 |     8,407 |
| Q        |              55% | 1,663 | `high`      |              50% |    1,570 |    3,148 |    4,726 |     6,304 |
| H        |              66% | 1,273 | `extreme`   |              67% |    1,045 |    2,097 |    3,149 |     4,201 |

QR capacities are for [byte mode](https://www.thonky.com/qr-code-tutorial/character-capacities), and their share of error correction follows from the [codeword counts](https://www.thonky.com/qr-code-tutorial/error-correction-table) of version 40. The `qoolr` numbers are the output of `qoolr capacity` for `viridis2`, `viridis4`, `rgb8`, and `rgb16`.

Color accounts for the whole gain. With two colors, a code of this size stores 0.91 bits per square, a little below the 0.95 of a QR code, because 8% of its squares are position markers and reference colors. Every doubling of the number of colors adds about as much again.

Those extra bits are only available if the camera can tell the colors apart. 16 colors work at every size but need a sharp photo. For the same message, they make a code with fewer squares, but each square has to be so much larger that the code usually needs more camera pixels than one with 8 colors. In poor photos, 4 colors work better than 8 when they come from a gradient such as `viridis`.

## Short messages

The smallest `qoolr` code is 22 squares wide, and QR codes start at 21. Compression decides which one ends up smaller:

| Message                                 |  Bytes | QR code                     | qoolr (default settings, no file name) |
| --------------------------------------- | -----: | --------------------------- | -------------------------------------- |
| `https://github.com/minimaxir/byteseek` |     37 | 29 squares wide at level M  | 22 squares wide, 82% error correction  |
| This repo's [license](LICENSE)          |  1,066 | 109 squares wide at level L | 58 squares wide, 65% error correction  |
| This repo's [README](README.md)         | 19,361 | At least 7 version 40 codes | 184 squares wide, 54% error correction |

With the default error correction, the smallest code has room for 52 bytes after compression, about as many as a QR code that is 29 squares wide at level L (53). A code this small has only nine position markers and little error correction to spare. If it may get damaged, a larger size (`--side 58`) stores the same link with 98% error correction.

The license and the README fit because `qoolr` compresses them first, to 396 and 5,325 bytes. QR codes have [compact modes](https://en.wikipedia.org/wiki/QR_code) for digits, uppercase text, and kanji, but a lowercase letter always takes a full byte.

## Other differences

|                           | QR code                                   | qoolr                                                        |
| ------------------------- | ----------------------------------------- | ------------------------------------------------------------ |
| Readers                   | Phone cameras and existing scanners       | Only `qoolr` itself (CLI, Rust, Python, JavaScript, web app) |
| Status                    | ISO/IEC 18004                             | Version 0.1.0, and the format may still change               |
| Colors                    | Dark and light                            | 2, 4, 8, or 16, in almost any palette                        |
| Widths                    | 21 to 177 squares, in steps of 4          | 22, 28, 34 and 40 squares, then 58 to 580 in steps of 18     |
| Found by                  | Three large squares in the corners        | Small markers all over the code                              |
| Error correction          | Reed-Solomon, in up to 81 separate blocks | One LDPC code over the entire code                           |
| Share of error correction | 20% to 66% (version 40)                   | 10% to 98%                                                   |
| Unused space              | Filler                                    | Extra error correction                                       |
| Compression               | None beyond the compact modes             | Context mixing with arithmetic coding                        |
| File name, media type     | Not part of the format                    | Optional                                                     |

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

The overhead is 5 bytes. For example, a code with 8 colors that is 112 squares wide has 11,438 data squares with 3 bits each, which the error correction divides into 48 columns of 714 bits. At `low`, 43 of these columns are data: 30,702 bits, or 3,837 whole bytes. Subtracting the tag and the checksum leaves the 3,832 bytes that `qoolr capacity` prints.

There is no length field. The tag is never zero, so the message ends just before the last nonzero byte ahead of the checksum.

### The tag

| Bits   | Meaning                                                                                                                                                  |
| ------ | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 0 to 5 | 1: stored without compression. 2: compressed in blocks. 3 to 63: compressed as one piece, with the last digit of the compressed data in the value itself |
| 6      | Always 0                                                                                                                                                 |
| 7      | The message starts with a file name or media type                                                                                                        |

Hiding the last digit in the tag saves up to a byte, which is noticeable when a whole link takes 12.

### Compression

Messages of up to 128 KiB are compressed as one arithmetic code ([`codec.rs`](src/codec.rs)). Its probabilities come from a model ([`mixing.rs`](src/mixing.rs)) that predicts the next bit from 15 different contexts and from earlier repetitions, then weights those predictions with small networks that keep learning during the message. Before the first byte, the model has already been trained on a built-in 110 KB sample of links, contacts, notes, and data. That is why a 96-byte vCard shrinks to 19 bytes even though it is too short to contain much repetition of its own.

Longer messages are split into blocks of 1 MiB. Data that looks random, such as encrypted or already compressed files, is stored as it is, and so is anything that compression would make longer.

The decoder has to reproduce every prediction exactly, so the model uses only integer arithmetic. Any change to the model or its sample text changes the format.

### From frame to colors

The frame is extended with parity bits, which are the error correction, and the resulting bits are shuffled over the entire grid and flipped in a fixed pseudo-random pattern. Each data square takes 1 to 4 of these bits as its color index. Shuffling matters most for damage: neighboring squares hold unrelated bits, so a coffee stain weakens every part of the message slightly.

With `--picture`, freely chosen filler replaces the zeros and is picked so that the squares resemble the image. The checksum then skips the filler, and a length is stored next to it.

## How a photo is decoded

### 1. Find the anchors

The decoder makes a series of half-size copies of the photo and searches the smallest first ([`detect.rs`](src/detect.rs)). Around every pixel it compares a ring of 16 brightness samples. At the center of an anchor the ring goes bright, dark, bright, dark, at any rotation, while edges and spots don't produce that pattern.

Anchors at regular distances are then joined into a lattice. The first search needs 7 of them, from any part of the code. It tries the regular tile width at every resolution before the smaller ones, which rarely occur and take about as long to rule out. A second search starts from more places and allows for more distortion, which finds codes with a logo, beside others, or at a steep angle. A slower one then bridges gaps between anchors, which finds thin shapes and damaged codes. If nothing was read by then, others enlarge the photo or look for the grid of squares itself with Fourier transforms.

### 2. Work out which code it is

A lattice alone could be any part of a code of any size, in 8 orientations (four rotations, each possibly mirrored). For each candidate ([`locate.rs`](src/locate.rs)), the decoder checks whether the anchor bits match and whether pilots with the same index have the same color.

For the promising candidates, it measures the position of each anchor again and fits an elastic surface through them, which follows bottles and crumpled paper. Then it repeats the check at the corrected positions. The normal search continues only if the evidence is so strong that chance would produce it about once in 500 million tries (20 nats). One photo can produce thousands of lattices with hundreds of candidates each, so a weaker limit would let false ones through. The four smallest sizes have too few pilots to reach that limit. They need only 8 nats, but the lattice also has to show exactly nine anchors. If it runs through several codes on a sheet, each part of that size is checked, and one of its nine may be missing. The last fallback search, for codes with hardly any intact anchors, has limits of its own, which are lower for small codes and higher for large ones.

### 3. Learn the colors

The decoder has no list of palettes. The anchors show how the lighting varies over the code, and the pilots show what each color index looks like in this photo. This is also why tinted and inverted photos work.

The known squares also reveal the blur. From the pilots and anchors, the decoder derives a linear filter that recovers each square's color from itself and its 8 neighbors ([`glance.rs`](src/glance.rs)). The output for each bit is a probability, so a square that could be either of two colors is passed on as uncertain.

### 4. Correct the errors

The error correction is a low-density parity-check (LDPC) code ([`ldpc.rs`](src/ldpc.rs)). Each of its checks says that a small group of bits must have an even sum. The decoder passes probabilities back and forth between bits and checks until every check holds.

Covered squares are handled separately ([`trust.rs`](src/trust.rs)). A sticker produces clear colors that happen to be wrong, and confident errors do more harm than gaps. Areas of a single color are therefore ignored, and areas that disagree with the pilots and the checks count for less. A logo is usually too small and colorful for that, but it sits in the middle or in a corner. The decoder compares the few areas it could cover and ignores the one that fits best ([`cover.rs`](src/cover.rs)).

Zero padding helps too: the decoder estimates where the zeros begin and treats them as known bits.

### 5. Read the photo again

If the checksum fails, the photo is read again with a larger filter ([`equalize.rs`](src/equalize.rs)). It uses 36 samples around each square and the probable colors of the 24 nearest squares, whose blur it can then subtract. Every bit that error correction has settled makes the neighboring squares easier to read, and those in turn settle more bits.

This alternates for up to 32 rounds of 12 correction steps each. It stops early after 3 rounds without progress and then makes a second attempt, which assumes that many squares show a wrong color. For a clear photo none of this is needed, and decoding 2,048 bytes takes about 1.5 ms on an Apple M5 Ultra.

### 6. Unpack the message

Once the CRC-32 matches, the decoder reads the tag, decompresses the message, and splits off the file name.

## How much damage it survives

QR codes can restore [about 7% to 30% of their codewords](https://en.wikipedia.org/wiki/QR_code), depending on the level. There is no such fixed number for `qoolr`, since a short message in a large code is mostly error correction. These are the six simulated photos from the README, each with the license in a code that is 112 squares wide (90% error correction):

![](docs/photos.webp)

| Photo        | Bits misread | Rounds |
| ------------ | -----------: | -----: |
| Coffee stain |           2% |      1 |
| Crumpled     |          31% |      4 |
| Torn         |          17% |      1 |
| Marker       |          14% |      1 |
| Bottle       |          33% |      1 |
| Shadow       |           7% |      1 |

All six returned the exact license when decoded one at a time. (Given the whole sheet as a single image, the decoder finds every code except the crumpled one, whose numbers also change with how the photo is cropped.) A single round means that the small filter from step 3 or the first use of the larger one was enough. "Misread" compares the bits before and after error correction, and about half of the bits in a missing area count as misread.

Cropping has a limit as well. From undistorted images of codes that are 112 squares wide and hold 100 random bytes, the rightmost 20% was enough to recover all 40 messages that were tried, the rightmost 10% was enough for 37, and the rightmost 8% was enough for none.

## What hasn't been measured

All photos in this comparison are simulated, for both formats. The QR codes were tested for how much they hold, not for how well they survive stains, tears, or cropping. The scanners built into phones were not tested at all, and one that handles blur better than sharpened ZXing-C++ would raise the QR numbers.

Printers and cameras reproduce color less predictably than black and white, so test a real print at its final size before relying on it.
