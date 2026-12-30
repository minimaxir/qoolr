/**
 * Something that happens to codes in daily life.
 * @enum {0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14}
 */
export const Condition = Object.freeze({
    /**
     * Little and warm light, which makes the photo grainy.
     */
    DimRoom: 0, "0": "DimRoom",
    /**
     * Sunlight, with the shadow of a hand and phone on the code.
     */
    HardShadow: 1, "1": "HardShadow",
    /**
     * A photo from the side.
     */
    SteepAngle: 2, "2": "SteepAngle",
    /**
     * A photo from too far away.
     */
    FarAway: 3, "3": "FarAway",
    /**
     * A code on a wall across the room.
     */
    VeryFarAway: 4, "4": "VeryFarAway",
    /**
     * A camera that focused on something else.
     */
    OutOfFocus: 5, "5": "OutOfFocus",
    /**
     * A hand that moved during the photo.
     */
    ShakyHand: 6, "6": "ShakyHand",
    /**
     * Paper that was crumpled and flattened again.
     */
    Crumpled: 7, "7": "Crumpled",
    /**
     * A label around a bottle.
     */
    Bottle: 8, "8": "Bottle",
    /**
     * Coffee on the print.
     */
    Coffee: 9, "9": "Coffee",
    /**
     * A missing corner.
     */
    Torn: 10, "10": "Torn",
    /**
     * Ink bleached by the sun.
     */
    Faded: 11, "11": "Faded",
    /**
     * Scribbles with a marker.
     */
    Marker: 12, "12": "Marker",
    /**
     * A photo of a screen, with its pixels and reflections.
     */
    Screen: 13, "13": "Screen",
    /**
     * A small and strongly compressed copy, forwarded by a chat app.
     */
    ChatApp: 14, "14": "ChatApp",
});

/**
 * A code that was read.
 */
export class DecodedCode {
    static __wrap(ptr) {
        const obj = Object.create(DecodedCode.prototype);
        obj.__wbg_ptr = ptr;
        DecodedCodeFinalization.register(obj, obj.__wbg_ptr, obj);
        return obj;
    }
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        DecodedCodeFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_decodedcode_free(ptr, 0);
    }
    /**
     * Four pairs of x and y, clockwise from the top left of the code itself.
     * @returns {Float32Array}
     */
    get corners() {
        const ret = wasm.decodedcode_corners(this.__wbg_ptr);
        var v1 = getArrayF32FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * Name of the file that the message holds.
     * @returns {string | undefined}
     */
    get fileName() {
        const ret = wasm.decodedcode_fileName(this.__wbg_ptr);
        let v1;
        if (ret[0] !== 0) {
            v1 = getStringFromWasm0(ret[0], ret[1]);
            wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
        }
        return v1;
    }
    /**
     * What the maker says the message is, such as `application/json`.
     * @returns {string | undefined}
     */
    get mediaType() {
        const ret = wasm.decodedcode_mediaType(this.__wbg_ptr);
        let v1;
        if (ret[0] !== 0) {
            v1 = getStringFromWasm0(ret[0], ret[1]);
            wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
        }
        return v1;
    }
    /**
     * The message.
     * @returns {Uint8Array}
     */
    get message() {
        const ret = wasm.decodedcode_message(this.__wbg_ptr);
        var v1 = getArrayU8FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
        return v1;
    }
    /**
     * The message as text, unless it is not valid UTF-8.
     * @returns {string | undefined}
     */
    get text() {
        const ret = wasm.decodedcode_text(this.__wbg_ptr);
        let v1;
        if (ret[0] !== 0) {
            v1 = getStringFromWasm0(ret[0], ret[1]);
            wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
        }
        return v1;
    }
}
if (Symbol.dispose) DecodedCode.prototype[Symbol.dispose] = DecodedCode.prototype.free;

/**
 * Everything found in one photo.
 */
export class DecodedImage {
    static __wrap(ptr) {
        const obj = Object.create(DecodedImage.prototype);
        obj.__wbg_ptr = ptr;
        DecodedImageFinalization.register(obj, obj.__wbg_ptr, obj);
        return obj;
    }
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        DecodedImageFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_decodedimage_free(ptr, 0);
    }
    /**
     * Why other codes could not be read. If the photo shows several codes, each error starts
     * with a number that goes on after those that were read.
     * @returns {string[]}
     */
    get errors() {
        const ret = wasm.decodedimage_errors(this.__wbg_ptr);
        var v1 = getArrayJsValueFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * Height of the upright photo in pixels.
     * @returns {number}
     */
    get height() {
        const ret = wasm.decodedimage_height(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Moves the codes that were read to JavaScript, in reading order.
     * @returns {DecodedCode[]}
     */
    takeCodes() {
        const ret = wasm.decodedimage_takeCodes(this.__wbg_ptr);
        var v1 = getArrayJsValueFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * Corners of the codes that were found but not read: four pairs of x and y for each.
     * @returns {Float32Array}
     */
    get unreadableCorners() {
        const ret = wasm.decodedimage_unreadableCorners(this.__wbg_ptr);
        var v1 = getArrayF32FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * Width of the upright photo in pixels.
     * @returns {number}
     */
    get width() {
        const ret = wasm.decodedimage_width(this.__wbg_ptr);
        return ret >>> 0;
    }
}
if (Symbol.dispose) DecodedImage.prototype[Symbol.dispose] = DecodedImage.prototype.free;

/**
 * Makes codes from text and files.
 *
 * Settings stay until they are changed. [`encode`](Self::encode) puts a message into a code and
 * [`draw`](Self::draw) turns that into an image, so that each of them can be timed.
 */
export class Encoder {
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        EncoderFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_encoder_free(ptr, 0);
    }
    /**
     * Reads the image like a photo and makes sure that it gives `message` back.
     *
     * # Errors
     *
     * Fails if the image is not valid, and says why.
     * @param {Uint8Array | number[]} message
     */
    check(message) {
        const ptr0 = passArray8ToWasm0(message, wasm.__wbindgen_malloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.encoder_check(this.__wbg_ptr, ptr0, len0);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Colors of the latest code, in the order of the gradient or from dark to light.
     * @returns {string[]}
     */
    get colors() {
        const ret = wasm.encoder_colors(this.__wbg_ptr);
        var v1 = getArrayJsValueFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * Draws the latest code.
     *
     * # Errors
     *
     * Fails if there is none, or if too little of it is left by its shape or picture.
     */
    draw() {
        const ret = wasm.encoder_draw(this.__wbg_ptr);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Compresses `message` and puts it into a code.
     *
     * # Errors
     *
     * Fails if the message does not fit, the settings contradict each other, or the file name or
     * media type is not valid.
     * @param {Uint8Array | number[]} message
     */
    encode(message) {
        const ptr0 = passArray8ToWasm0(message, wasm.__wbindgen_malloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.encoder_encode(this.__wbg_ptr, ptr0, len0);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Share of the latest code that is error correction, from 0 to 1.
     * @returns {number}
     */
    get errorCorrectionShare() {
        const ret = wasm.encoder_errorCorrectionShare(this.__wbg_ptr);
        return ret;
    }
    /**
     * About the most bytes that a text like the latest one may have in a code of the same size, or
     * in the largest one if it was too long. Compression decides, so this gets better the longer
     * the text is.
     * @returns {number | undefined}
     */
    get limit() {
        const ret = wasm.encoder_limit(this.__wbg_ptr);
        return ret === Number.MAX_SAFE_INTEGER ? undefined : ret;
    }
    /**
     * Starts with eight RGB colors, rounded squares and the smallest size that fits.
     */
    constructor() {
        const ret = wasm.encoder_new();
        this.__wbg_ptr = ret;
        EncoderFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
    /**
     * Width and height of the image in pixels.
     * @returns {number}
     */
    get pixels() {
        const ret = wasm.encoder_pixels(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * The image as PNG file.
     *
     * # Errors
     *
     * Fails if nothing was drawn.
     * @returns {Uint8Array}
     */
    png() {
        const ret = wasm.encoder_png(this.__wbg_ptr);
        if (ret[3]) {
            throw takeFromExternrefTable0(ret[2]);
        }
        var v1 = getArrayU8FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
        return v1;
    }
    /**
     * Red, green, blue and opacity of every pixel, for a canvas.
     * @returns {Uint8ClampedArray}
     */
    rgba() {
        const ret = wasm.encoder_rgba(this.__wbg_ptr);
        var v1 = getClampedArrayU8FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
        return v1;
    }
    /**
     * Sets the color between and around the squares, such as `#fff0dc`. Without one it is the
     * lightest color of the palette.
     *
     * # Errors
     *
     * Fails if the color is not written like that.
     * @param {string | null} [color]
     */
    setBackground(color) {
        var ptr0 = isLikeNone(color) ? 0 : passStringToWasm0(color, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        const ret = wasm.encoder_setBackground(this.__wbg_ptr, ptr0, len0);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Sets the minimum share of error correction: `low`, `medium`, `high` or `extreme`.
     *
     * # Errors
     *
     * Fails for other names.
     * @param {string} name
     */
    setErrorCorrection(name) {
        const ptr0 = passStringToWasm0(name, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.encoder_setErrorCorrection(this.__wbg_ptr, ptr0, len0);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Sets the name that readers save the message under, or none.
     * @param {string | null} [name]
     */
    setFileName(name) {
        var ptr0 = isLikeNone(name) ? 0 : passStringToWasm0(name, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        wasm.encoder_setFileName(this.__wbg_ptr, ptr0, len0);
    }
    /**
     * Draws with the most pixels per square that keep the sides of the image, margin included,
     * within `pixels`, instead of a fixed number. Squares always get at least 1, and images have at
     * most 4096 per side.
     * @param {number} pixels
     */
    setImagePixels(pixels) {
        wasm.encoder_setImagePixels(this.__wbg_ptr, pixels);
    }
    /**
     * Covers the middle of the code with the logo in an image file, or removes it.
     *
     * # Errors
     *
     * Fails if the file is no image.
     * @param {Uint8Array | number[] | null} [file]
     */
    setLogo(file) {
        var ptr0 = isLikeNone(file) ? 0 : passArray8ToWasm0(file, wasm.__wbindgen_malloc);
        var len0 = WASM_VECTOR_LEN;
        const ret = wasm.encoder_setLogo(this.__wbg_ptr, ptr0, len0);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Sets the kind of the message, such as `application/json`, or none.
     * @param {string | null} [media_type]
     */
    setMediaType(media_type) {
        var ptr0 = isLikeNone(media_type) ? 0 : passStringToWasm0(media_type, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        wasm.encoder_setMediaType(this.__wbg_ptr, ptr0, len0);
    }
    /**
     * Sets the color of a line around the shape, such as `#fff0dc`. Without one it is the darkest
     * or the lightest color of the palette, whichever is less like the background.
     *
     * # Errors
     *
     * Fails if the color is not written like that.
     * @param {string | null} [color]
     */
    setOutlineColor(color) {
        var ptr0 = isLikeNone(color) ? 0 : passStringToWasm0(color, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        const ret = wasm.encoder_setOutlineColor(this.__wbg_ptr, ptr0, len0);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Sets the width in squares of the line around the shape, at most 1 because the margin has no
     * room for more. By default it is 1 if the line has a color, or else 0, which leaves it out.
     * @param {number} squares
     */
    setOutlineWidth(squares) {
        wasm.encoder_setOutlineWidth(this.__wbg_ptr, squares);
    }
    /**
     * Sets the colors.
     *
     * # Arguments
     *
     * * `name` - A palette with its number of colors such as `viridis8`, a list such as
     *   `#14183c,#fff0dc`, or `picture8` for colors of the picture.
     *
     * # Errors
     *
     * Fails if there is no such palette or its colors are too similar.
     * @param {string} name
     */
    setPalette(name) {
        const ptr0 = passStringToWasm0(name, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.encoder_setPalette(this.__wbg_ptr, ptr0, len0);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Lets the squares form the picture in an image file, or removes it.
     *
     * # Errors
     *
     * Fails if the file is no image.
     * @param {Uint8Array | number[] | null} [file]
     */
    setPicture(file) {
        var ptr0 = isLikeNone(file) ? 0 : passArray8ToWasm0(file, wasm.__wbindgen_malloc);
        var len0 = WASM_VECTOR_LEN;
        const ret = wasm.encoder_setPicture(this.__wbg_ptr, ptr0, len0);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Cuts the code into the silhouette in an image file, or makes it square again.
     *
     * # Errors
     *
     * Fails if the file is no image or shows no silhouette.
     * @param {Uint8Array | number[] | null} [file]
     */
    setShape(file) {
        var ptr0 = isLikeNone(file) ? 0 : passArray8ToWasm0(file, wasm.__wbindgen_malloc);
        var len0 = WASM_VECTOR_LEN;
        const ret = wasm.encoder_setShape(this.__wbg_ptr, ptr0, len0);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Sets the number of squares per side, without margin, or the smallest that fits.
     * @param {number | null} [side]
     */
    setSide(side) {
        wasm.encoder_setSide(this.__wbg_ptr, isLikeNone(side) ? Number.MAX_SAFE_INTEGER : (side) >>> 0);
    }
    /**
     * Sets the pixels per square, at least 1. Images have at most 4096 pixels per side, so large
     * codes get fewer.
     * @param {number} pixels
     */
    setSquarePixels(pixels) {
        wasm.encoder_setSquarePixels(this.__wbg_ptr, pixels);
    }
    /**
     * Sets how each square is drawn: `solid`, `fluid`, `dots`, `rounded` or `diamonds`.
     *
     * # Errors
     *
     * Fails for other names.
     * @param {string} name
     */
    setSquareStyle(name) {
        const ptr0 = passStringToWasm0(name, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.encoder_setSquareStyle(this.__wbg_ptr, ptr0, len0);
        if (ret[1]) {
            throw takeFromExternrefTable0(ret[0]);
        }
    }
    /**
     * Leaves the surroundings of the code transparent.
     * @param {boolean} is_transparent
     */
    setTransparent(is_transparent) {
        wasm.encoder_setTransparent(this.__wbg_ptr, is_transparent);
    }
    /**
     * Squares per side of the latest code.
     * @returns {number}
     */
    get side() {
        const ret = wasm.encoder_side(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Pixels per square of the image.
     * @returns {number}
     */
    get squarePixels() {
        const ret = wasm.encoder_squarePixels(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * The latest code as SVG document.
     *
     * # Errors
     *
     * Fails under the same conditions as [`draw`](Self::draw).
     * @returns {string}
     */
    svg() {
        let deferred2_0;
        let deferred2_1;
        try {
            const ret = wasm.encoder_svg(this.__wbg_ptr);
            var ptr1 = ret[0];
            var len1 = ret[1];
            if (ret[3]) {
                ptr1 = 0; len1 = 0;
                throw takeFromExternrefTable0(ret[2]);
            }
            deferred2_0 = ptr1;
            deferred2_1 = len1;
            return getStringFromWasm0(ptr1, len1);
        } finally {
            wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
        }
    }
}
if (Symbol.dispose) Encoder.prototype[Symbol.dispose] = Encoder.prototype.free;

/**
 * How bad a [`Condition`] is.
 * @enum {0 | 1 | 2}
 */
export const Severity = Object.freeze({
    /**
     * Happens every day.
     */
    Everyday: 0, "0": "Everyday",
    /**
     * Happens now and then.
     */
    Rough: 1, "1": "Rough",
    /**
     * Hardly happens.
     */
    Extreme: 2, "2": "Extreme",
});

/**
 * The codes of an image, ready to be photographed again.
 */
export class StressTest {
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        StressTestFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_stresstest_free(ptr, 0);
    }
    /**
     * Finds the codes to test.
     *
     * # Arguments
     *
     * * `file` - PNG, JPEG or WebP with at least one code that can be read.
     *
     * # Errors
     *
     * Fails if the file is no image or no code can be read in it.
     * @param {Uint8Array | number[]} file
     */
    constructor(file) {
        const ptr0 = passArray8ToWasm0(file, wasm.__wbindgen_malloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.stresstest_new(ptr0, len0);
        if (ret[2]) {
            throw takeFromExternrefTable0(ret[1]);
        }
        this.__wbg_ptr = ret[0];
        StressTestFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
    /**
     * Takes a photo under `condition` and reads it. The same input gives the same photo.
     *
     * # Errors
     *
     * Fails if the photo cannot be saved.
     * @param {Condition} condition
     * @param {Severity} severity
     * @returns {Trial}
     */
    run(condition, severity) {
        const ret = wasm.stresstest_run(this.__wbg_ptr, condition, severity);
        if (ret[2]) {
            throw takeFromExternrefTable0(ret[1]);
        }
        return Trial.__wrap(ret[0]);
    }
}
if (Symbol.dispose) StressTest.prototype[Symbol.dispose] = StressTest.prototype.free;

/**
 * One simulated photo, and what was read in it.
 */
export class Trial {
    static __wrap(ptr) {
        const obj = Object.create(Trial.prototype);
        obj.__wbg_ptr = ptr;
        TrialFinalization.register(obj, obj.__wbg_ptr, obj);
        return obj;
    }
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        TrialFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_trial_free(ptr, 0);
    }
    /**
     * Where all codes of the image are in the photo: four pairs of x and y for each.
     * @returns {Float32Array}
     */
    get corners() {
        const ret = wasm.trial_corners(this.__wbg_ptr);
        var v1 = getArrayF32FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * Codes that were not read, as ascending positions among all codes of the image.
     * @returns {Uint32Array}
     */
    get missed() {
        const ret = wasm.trial_missed(this.__wbg_ptr);
        var v1 = getArrayU32FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * The photo as JPEG file, exactly as it was read.
     * @returns {Uint8Array}
     */
    get photo() {
        const ret = wasm.trial_photo(this.__wbg_ptr);
        var v1 = getArrayU8FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
        return v1;
    }
    /**
     * Why codes were missed, if any were.
     * @returns {string | undefined}
     */
    get problem() {
        const ret = wasm.trial_problem(this.__wbg_ptr);
        let v1;
        if (ret[0] !== 0) {
            v1 = getStringFromWasm0(ret[0], ret[1]);
            wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
        }
        return v1;
    }
}
if (Symbol.dispose) Trial.prototype[Symbol.dispose] = Trial.prototype.free;

/**
 * Reads every code in an image file.
 *
 * # Arguments
 *
 * * `file` - PNG, JPEG or WebP.
 * * `is_quick` - Whether to skip the slow searches for tiny, blurred or mostly destroyed codes.
 *
 * # Returns
 *
 * The codes, and what is known about others that could not be read. Both are empty if the image
 * shows no code.
 *
 * # Errors
 *
 * Fails if the file is no image or too large for the memory.
 * @param {Uint8Array | number[]} file
 * @param {boolean | null} [is_quick]
 * @returns {DecodedImage}
 */
export function decode(file, is_quick) {
    const ptr0 = passArray8ToWasm0(file, wasm.__wbindgen_malloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.decode(ptr0, len0, isLikeNone(is_quick) ? 0xFFFFFF : is_quick ? 1 : 0);
    if (ret[2]) {
        throw takeFromExternrefTable0(ret[1]);
    }
    return DecodedImage.__wrap(ret[0]);
}

/**
 * Reads every code in the pixels of a canvas, for instance a frame of a camera.
 *
 * # Arguments
 *
 * * `pixels` - Red, green, blue and opacity of every pixel, row by row.
 * * `width` - Pixels per row.
 * * `height` - Number of rows.
 * * `is_quick` - The same as for [`decode`].
 *
 * # Returns
 *
 * The same as [`decode`].
 *
 * # Errors
 *
 * Fails if the number of pixels does not match the size.
 * @param {Uint8Array | number[]} pixels
 * @param {number} width
 * @param {number} height
 * @param {boolean | null} [is_quick]
 * @returns {DecodedImage}
 */
export function decodePixels(pixels, width, height, is_quick) {
    const val2 = +width;
    const val3 = +height;
    const ptr0 = passArray8ToWasm0(pixels, wasm.__wbindgen_malloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.decodePixels(ptr0, len0, val2, val3, isLikeNone(is_quick) ? 0xFFFFFF : is_quick ? 1 : 0);
    if (ret[2]) {
        throw takeFromExternrefTable0(ret[1]);
    }
    return DecodedImage.__wrap(ret[0]);
}

/**
 * Colors that codes with a palette have, for menus.
 *
 * # Arguments
 *
 * * `name` - Name of a gradient, theme or categorical palette.
 * * `count` - Number of colors: 2, 4, 8 or 16.
 *
 * # Returns
 *
 * Colors such as `#14183c`, or nothing if there is no such palette.
 * @param {string} name
 * @param {number} count
 * @returns {string[]}
 */
export function paletteSamples(name, count) {
    const val2 = +count;
    const ptr0 = passStringToWasm0(name, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.paletteSamples(ptr0, len0, val2);
    var v3 = getArrayJsValueFromWasm0(ret[0], ret[1]);
    wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
    return v3;
}

/**
 * Shows the reason in the browser console if the module ever panics.
 */
export function start() {
    wasm.start();
}
function __wbg_get_imports() {
    const import0 = {
        __proto__: null,
        __wbg_Error_208446807d0d1e30: function(arg0, arg1) {
            const ret = Error(getStringFromWasm0(arg0, arg1));
            return ret;
        },
        __wbg___wbindgen_throw_4c88d8bf264fd984: function(arg0, arg1) {
            throw new Error(getStringFromWasm0(arg0, arg1));
        },
        __wbg_decodedcode_new: function(arg0) {
            const ret = DecodedCode.__wrap(arg0);
            return ret;
        },
        __wbg_error_757e9472f8410341: function(arg0, arg1) {
            let deferred0_0;
            let deferred0_1;
            try {
                deferred0_0 = arg0;
                deferred0_1 = arg1;
                console.error(getStringFromWasm0(arg0, arg1));
            } finally {
                wasm.__wbindgen_free(deferred0_0, deferred0_1, 1);
            }
        },
        __wbg_new_bb74001155cb8ca8: function() {
            const ret = new Error();
            return ret;
        },
        __wbg_stack_575c4e0918581b9c: function(arg0, arg1) {
            const ret = arg1.stack;
            const ptr1 = passStringToWasm0(ret, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
            const len1 = WASM_VECTOR_LEN;
            getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 1, len1, true);
            getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 0, ptr1, true);
        },
        __wbindgen_generic_0000000000000001: function(arg0, arg1) {
            // Cast intrinsic for `Ref(String) -> Externref`.
            const ret = getStringFromWasm0(arg0, arg1);
            return ret;
        },
        __wbindgen_init_externref_table: function() {
            const table = wasm.__wbindgen_externrefs;
            table.set(0, undefined);
            table.set(1024, undefined);
            table.set(1025, null);
            table.set(1026, true);
            table.set(1027, false);
        },
    };
    return {
        __proto__: null,
        "./qoolr_web_bg.js": import0,
    };
}

const DecodedCodeFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_decodedcode_free(ptr, 1));
const DecodedImageFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_decodedimage_free(ptr, 1));
const EncoderFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_encoder_free(ptr, 1));
const StressTestFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_stresstest_free(ptr, 1));
const TrialFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_trial_free(ptr, 1));

function getArrayF32FromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return getFloat32ArrayMemory0().subarray(ptr / 4, ptr / 4 + len);
}

function getArrayJsValueFromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    const mem = getDataViewMemory0();
    const result = [];
    for (let i = ptr; i < ptr + 4 * len; i += 4) {
        result.push(wasm.__wbindgen_externrefs.get(mem.getUint32(i, true)));
    }
    wasm.__externref_drop_slice(ptr, len);
    return result;
}

function getArrayU32FromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return getUint32ArrayMemory0().subarray(ptr / 4, ptr / 4 + len);
}

function getArrayU8FromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return getUint8ArrayMemory0().subarray(ptr / 1, ptr / 1 + len);
}

function getClampedArrayU8FromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return getUint8ClampedArrayMemory0().subarray(ptr / 1, ptr / 1 + len);
}

let cachedDataViewMemory0 = null;
function getDataViewMemory0() {
    if (cachedDataViewMemory0 === null || cachedDataViewMemory0.buffer.detached === true || (cachedDataViewMemory0.buffer.detached === undefined && cachedDataViewMemory0.buffer !== wasm.memory.buffer)) {
        cachedDataViewMemory0 = new DataView(wasm.memory.buffer);
    }
    return cachedDataViewMemory0;
}

let cachedFloat32ArrayMemory0 = null;
function getFloat32ArrayMemory0() {
    if (cachedFloat32ArrayMemory0 === null || cachedFloat32ArrayMemory0.byteLength === 0) {
        cachedFloat32ArrayMemory0 = new Float32Array(wasm.memory.buffer);
    }
    return cachedFloat32ArrayMemory0;
}

function getStringFromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return decodeText(getUint8ArrayMemory0().subarray(ptr, ptr + len));
}

let cachedUint32ArrayMemory0 = null;
function getUint32ArrayMemory0() {
    if (cachedUint32ArrayMemory0 === null || cachedUint32ArrayMemory0.byteLength === 0) {
        cachedUint32ArrayMemory0 = new Uint32Array(wasm.memory.buffer);
    }
    return cachedUint32ArrayMemory0;
}

let cachedUint8ArrayMemory0 = null;
function getUint8ArrayMemory0() {
    if (cachedUint8ArrayMemory0 === null || cachedUint8ArrayMemory0.byteLength === 0) {
        cachedUint8ArrayMemory0 = new Uint8Array(wasm.memory.buffer);
    }
    return cachedUint8ArrayMemory0;
}

let cachedUint8ClampedArrayMemory0 = null;
function getUint8ClampedArrayMemory0() {
    if (cachedUint8ClampedArrayMemory0 === null || cachedUint8ClampedArrayMemory0.byteLength === 0) {
        cachedUint8ClampedArrayMemory0 = new Uint8ClampedArray(wasm.memory.buffer);
    }
    return cachedUint8ClampedArrayMemory0;
}

function isLikeNone(x) {
    return x === undefined || x === null;
}

function passArray8ToWasm0(arg, malloc) {
    const ptr = malloc(arg.length * 1, 1) >>> 0;
    getUint8ArrayMemory0().set(arg, ptr / 1);
    WASM_VECTOR_LEN = arg.length;
    return ptr;
}

function passStringToWasm0(arg, malloc, realloc) {
    if (realloc === undefined) {
        const buf = cachedTextEncoder.encode(arg);
        const ptr = malloc(buf.length, 1) >>> 0;
        getUint8ArrayMemory0().subarray(ptr, ptr + buf.length).set(buf);
        WASM_VECTOR_LEN = buf.length;
        return ptr;
    }

    let len = arg.length;
    let ptr = malloc(len, 1) >>> 0;

    const mem = getUint8ArrayMemory0();

    let offset = 0;

    for (; offset < len; offset++) {
        const code = arg.charCodeAt(offset);
        if (code > 0x7F) break;
        mem[ptr + offset] = code;
    }
    if (offset !== len) {
        if (offset !== 0) {
            arg = arg.slice(offset);
        }
        ptr = realloc(ptr, len, len = offset + arg.length * 3, 1) >>> 0;
        const view = getUint8ArrayMemory0().subarray(ptr + offset, ptr + len);
        const ret = cachedTextEncoder.encodeInto(arg, view);

        offset += ret.written;
        ptr = realloc(ptr, len, offset, 1) >>> 0;
    }

    WASM_VECTOR_LEN = offset;
    return ptr;
}

function takeFromExternrefTable0(idx) {
    const value = wasm.__wbindgen_externrefs.get(idx);
    wasm.__externref_table_dealloc(idx);
    return value;
}

let cachedTextDecoder = new TextDecoder('utf-8', { ignoreBOM: true });
cachedTextDecoder.decode();
const MAX_SAFARI_DECODE_BYTES = 2146435072;
let numBytesDecoded = 0;
function decodeText(bytes) {
    numBytesDecoded += bytes.length;
    if (numBytesDecoded >= MAX_SAFARI_DECODE_BYTES) {
        cachedTextDecoder = new TextDecoder('utf-8', { ignoreBOM: true });
        cachedTextDecoder.decode();
        numBytesDecoded = bytes.length;
    }
    return cachedTextDecoder.decode(bytes);
}

const cachedTextEncoder = new TextEncoder();

if (!('encodeInto' in cachedTextEncoder)) {
    cachedTextEncoder.encodeInto = function (arg, view) {
        const buf = cachedTextEncoder.encode(arg);
        view.set(buf);
        return {
            read: arg.length,
            written: buf.length
        };
    };
}

let WASM_VECTOR_LEN = 0;

let wasmModule, wasmInstance, wasm;
function __wbg_finalize_init(instance, module) {
    wasmInstance = instance;
    wasm = instance.exports;
    wasmModule = module;
    cachedDataViewMemory0 = null;
    cachedFloat32ArrayMemory0 = null;
    cachedUint32ArrayMemory0 = null;
    cachedUint8ArrayMemory0 = null;
    cachedUint8ClampedArrayMemory0 = null;
    wasm.__wbindgen_start();
    return wasm;
}

async function __wbg_load(module, imports) {
    if (typeof Response === 'function' && module instanceof Response) {
        if (!module.ok) {
            throw new Error(`failed to fetch Wasm: ${module.status} ${module.statusText} fetching '${module.url}'`);
        }

        if (typeof WebAssembly.instantiateStreaming === 'function') {
            try {
                return await WebAssembly.instantiateStreaming(module, imports);
            } catch (e) {
                const validResponse = expectedResponseType(module.type);

                if (validResponse && module.headers.get('Content-Type') !== 'application/wasm') {
                    console.warn("`WebAssembly.instantiateStreaming` failed because your server does not serve Wasm with `application/wasm` MIME type. Falling back to `WebAssembly.instantiate` which is slower. Original error:\n", e);

                } else { throw e; }
            }
        }

        const bytes = await module.arrayBuffer();
        return await WebAssembly.instantiate(bytes, imports);
    } else {
        const instance = await WebAssembly.instantiate(module, imports);

        if (instance instanceof WebAssembly.Instance) {
            return { instance, module };
        } else {
            return instance;
        }
    }

    function expectedResponseType(type) {
        switch (type) {
            case 'basic': case 'cors': case 'default': return true;
        }
        return false;
    }
}

function initSync(module) {
    if (wasm !== undefined) return wasm;


    if (module !== undefined) {
        if (Object.getPrototypeOf(module) === Object.prototype) {
            ({module} = module)
        } else {
            console.warn('using deprecated parameters for `initSync()`; pass a single object instead')
        }
    }

    const imports = __wbg_get_imports();
    if (!(module instanceof WebAssembly.Module)) {
        module = new WebAssembly.Module(module);
    }
    const instance = new WebAssembly.Instance(module, imports);
    return __wbg_finalize_init(instance, module);
}

let __wbg_init_promise;
async function __wbg_init(module_or_path) {
    if (wasm !== undefined) return wasm;
    if (__wbg_init_promise === undefined) {
        __wbg_init_promise = __wbg_init_once(module_or_path);
        __wbg_init_promise.catch(() => { __wbg_init_promise = undefined; });
    }
    return __wbg_init_promise;
}

async function __wbg_init_once(module_or_path) {

    if (module_or_path !== undefined) {
        if (Object.getPrototypeOf(module_or_path) === Object.prototype) {
            ({module_or_path} = module_or_path)
        } else {
            console.warn('using deprecated parameters for the initialization function; pass a single object instead')
        }
    }

    if (module_or_path === undefined) {
        module_or_path = new URL('qoolr_web_bg.wasm', import.meta.url);
    }
    const imports = __wbg_get_imports();

    if (typeof module_or_path === 'string' || (typeof Request === 'function' && module_or_path instanceof Request) || (typeof URL === 'function' && module_or_path instanceof URL)) {
        module_or_path = fetch(module_or_path);
    }

    const { instance, module } = await __wbg_load(await module_or_path, imports);

    return __wbg_finalize_init(instance, module);
}

export { initSync, __wbg_init as default };
