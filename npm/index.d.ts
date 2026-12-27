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
   * `picture8` for colors of the picture. The default is `rgb8`.
   */
  palette?: string;
  /** Share of error correction, `high` by default. */
  protection?: "low" | "medium" | "high" | "extreme";
  /**
   * Tiles per side: 22, 28, 34, 40, or 58 to 580 in steps of 18. By default the smallest number
   * that fits.
   */
  side?: number;
  /** Shape of the tiles, `tiles` by default. */
  shape?: "tiles" | "square" | "fluid" | "dots" | "diamonds";
  /** Color between and around the tiles, such as `#fff0dc`. By default the lightest one. */
  grout?: string;
  /** Leaves the surroundings of the code transparent, except in SVG. */
  transparent?: boolean;
  /** Pixels per tile, 32 by default. Images have at most 4096 per side, so large codes get fewer. */
  tilePixels?: number;
  /** Image with a silhouette that the code is cut into. */
  outline?: ImageFile;
  /** Image to show in the code. */
  picture?: ImageFile;
  /** `mosaic` if the tiles form the picture (default), `logo` if it covers the middle. */
  pictureRole?: "mosaic" | "logo";
  /** Name that readers save the content under. By default that of a `File`. */
  fileName?: string;
  /** Kind of content, such as `application/json`. */
  mediaType?: string;
}

export interface Code<Format extends keyof Images = "png"> {
  image: Images[Format];
  /** Width and height of the image, except for SVG, which scales. */
  pixels: number;
  /** Pixels per tile, which is less than requested if the image would be too large. */
  tilePixels: number;
  /** Tiles per side, without the margin. */
  side: number;
  /** Share of the code that is error correction, from 0 to 1. */
  parity: number;
  /** Colors of the tiles, such as `#14183c`. */
  colors: string[];
}

/** A pair of x and y in pixels of the upright photo. */
export type Point = [x: number, y: number];

export interface FoundCode {
  /** The content as text, or `undefined` if it is not valid UTF-8. */
  text: string | undefined;
  bytes: Uint8Array<ArrayBuffer>;
  /**
   * Name of the file, if there is one. It contains no folders, but anyone can choose it, so do not
   * let it replace an existing file.
   */
  fileName: string | undefined;
  /** What the maker says the content is, if anything. Do not let a browser open it as HTML. */
  mediaType: string | undefined;
  /** Clockwise from the top left of the code itself, which can be anywhere in the photo. */
  corners: [Point, Point, Point, Point];
}

export interface Reading {
  /** Width of the photo after it was turned upright. */
  width: number;
  /** Height of the photo after it was turned upright. */
  height: number;
  /** Codes that were read, in reading order. */
  codes: FoundCode[];
  /** Why other codes in the photo could not be read. Sentences that can be shown to people. */
  problems: string[];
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
 * @throws If the content does not fit, an option is invalid, or the image cannot be read. The message
 * says what to change.
 */
export function encode<Format extends keyof Images = "png">(
  content: string | FileContent,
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
 * Reads every code in an image. If there are none, `codes` and `problems` are both empty.
 *
 * @param photo An image file, or the pixels of a canvas, for instance with a frame of a camera.
 * @throws If the file is not a PNG, JPEG or WebP image.
 */
export function decode(photo: ImageFile | ImageData, options?: DecodeOptions): Promise<Reading>;
