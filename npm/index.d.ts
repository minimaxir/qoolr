/** Contents of a file. */
export type FileContent = Blob | ArrayBuffer | Uint8Array;

/** Contents of a PNG, JPEG or WebP file. */
export type ImageFile = FileContent;

/** What {@link encode} can return as image. */
export interface Images {
  /** A PNG file. */
  png: Uint8Array<ArrayBuffer>;
  /** An SVG document. */
  svg: string;
  /** Red, green, blue and opacity of every pixel, for `new ImageData(image, pixels)`. */
  rgba: Uint8ClampedArray<ArrayBuffer>;
}

export interface EncodeOptions<Format extends keyof Images = "png"> {
  /** Kind of image to return, `png` by default. */
  format?: Format;
  /**
   * A palette with its number of colors such as `viridis8`, a list such as `#14183c,#fff0dc`, or
   * `picture8` for colors of the picture. The default is `rgb8`. Codes need 2, 4, 8 or 16 colors
   * that are easy to tell apart, so those of a list may be left out or changed, see
   * {@link Code.hasExactColors}.
   */
  palette?: string;
  /** Minimum share of error correction, `high` by default. */
  errorCorrection?: "low" | "medium" | "high" | "extreme";
  /**
   * Squares per side: 22, 28, 34, 40, or 58 to 580 in steps of 18. By default the smallest number
   * that fits.
   */
  side?: number;
  /** How each square is drawn, `rounded` by default. */
  squareStyle?: "solid" | "fluid" | "dots" | "rounded" | "diamonds";
  /** Color behind and around the squares, such as `#fff0dc`. By default the lightest one. */
  background?: string;
  /** Leaves the surroundings of the code transparent. */
  transparent?: boolean;
  /** Pixels per square, 32 by default. Images have at most 4096 per side, so large codes get fewer. */
  squarePixels?: number;
  /** Image with a silhouette that the code is cut into. */
  shape?: ImageFile;
  /**
   * Color of a line around the shape, such as `#14183c`. By default the darkest or lightest one,
   * whichever is less like the background.
   */
  outlineColor?: string;
  /** Width of that line in squares, at most 1. By default 1 with `outlineColor`, otherwise 0. */
  outlineWidth?: number;
  /** Image that the squares form. */
  picture?: ImageFile;
  /** Image that covers the middle of the code. */
  logo?: ImageFile;
  /** Name that readers save the message under. By default that of a `File`. */
  fileName?: string;
  /** Kind of message, such as `application/json`. */
  mediaType?: string;
}

export interface Code<Format extends keyof Images = "png"> {
  image: Images[Format];
  /** Width and height of the image, except for SVG, which scales. */
  pixels: number;
  /** Pixels per square, which is less than requested if the image would be too large. */
  squarePixels: number;
  /** Squares per side, without the margin. */
  side: number;
  /** Share of the code that is error correction, from 0 to 1. */
  errorCorrectionShare: number;
  /** Colors of the squares, such as `#14183c`. */
  colors: string[];
  /** `false` if the palette was a list of colors and `colors` are not exactly those. */
  hasExactColors: boolean;
}

/** Pixels like those of a canvas, with red, green, blue and opacity for each. */
export interface Pixels {
  data: Uint8ClampedArray | Uint8Array;
  width: number;
  height: number;
}

/** A pair of x and y in pixels of the upright photo. */
export type Point = [x: number, y: number];

/** A code that was read. */
export interface DecodedCode {
  message: Uint8Array<ArrayBuffer>;
  /** The message as text, or `undefined` if it is not valid UTF-8. */
  text: string | undefined;
  /**
   * Name of the file, if there is one. It contains no folders, but anyone can choose it, so do not
   * let it replace an existing file.
   */
  fileName: string | undefined;
  /** What the maker says the message is, if anything. Do not let a browser open it as HTML. */
  mediaType: string | undefined;
  /** Clockwise from the top left of the code itself, which can be anywhere in the photo. */
  corners: [Point, Point, Point, Point];
}

/** A place where a code was found but could not be read. */
export interface UnreadableCode {
  /** Why it could not be read. A sentence that can be shown to people. */
  error: string;
  /** Clockwise from the top left. */
  corners: [Point, Point, Point, Point];
}

/** Everything found in one photo. */
export interface DecodedImage {
  /** Width of the photo after it was turned upright. */
  width: number;
  /** Height of the photo after it was turned upright. */
  height: number;
  /** Codes that were read, in reading order. */
  codes: DecodedCode[];
  /** Codes that were found but could not be read. */
  unreadable: UnreadableCode[];
}

/**
 * Loads the WebAssembly module, which the other functions otherwise do when they are first called.
 *
 * @param source Where to load it from, if the bundler moved or dropped the file. Only the first
 * successful call has an effect.
 */
export function init(
  source?: string | URL | Request | Response | BufferSource | WebAssembly.Module,
): Promise<void>;

/**
 * Puts text or a file into a code, and reads the image to make sure that it gives it back.
 *
 * @throws If the message does not fit, an option is invalid, or the image cannot be read. The message
 * says what to change.
 */
export function encode<Format extends keyof Images = "png">(
  message: string | FileContent,
  options?: EncodeOptions<Format>,
): Promise<Code<Format>>;

export interface DecodeOptions {
  /**
   * Skips the slow searches for tiny, blurred or mostly destroyed codes. This suits the frames of
   * a live camera, where the next one may be better.
   */
  quick?: boolean;
}

/**
 * Reads every code in an image. If there are none, `codes` and `unreadable` are both empty.
 *
 * @param photo An image file, or pixels such as the `ImageData` of a canvas.
 * @throws If the file is not a PNG, JPEG or WebP image, or an option is invalid.
 */
export function decode(photo: ImageFile | Pixels, options?: DecodeOptions): Promise<DecodedImage>;
