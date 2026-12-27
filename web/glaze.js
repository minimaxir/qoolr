/** Seconds that one square takes to turn, and that the last starts after the first. */
const TURN = 0.28;
const SPREAD = 0.3;
/** Where the light rests while no pointer is over the code. */
const RESTING_LIGHT = [0.2, -0.15];

const VERTEX = `#version 300 es
out vec2 at;
void main() {
  vec2 corner = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2.0;
  at = vec2(corner.x, 1.0 - corner.y);
  gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}`;

// Every square is set at a slightly different angle, so that it catches the light on its own.
const FRAGMENT = `#version 300 es
precision highp float;
uniform sampler2D before, after;
uniform vec4 background;
uniform vec2 light;
uniform float cells, time, glow;
in vec2 at;
out vec4 color;

vec2 chance(vec2 cell) {
  vec3 p = fract(cell.xyx * vec3(0.1031, 0.1030, 0.0973));
  p += dot(p, p.yzx + 33.33);
  return fract((p.xx + p.yz) * p.zy);
}

void main() {
  vec2 cell = floor(at * cells);
  vec2 inside = fract(at * cells) - 0.5;
  vec2 middle = (cell + 0.5) / cells;
  vec2 tilt = chance(cell) - 0.5;

  vec4 last = textureLod(before, middle, 0.0);
  vec4 next = textureLod(after, middle, 0.0);
  float start = ${SPREAD} * (0.8 * distance(middle, vec2(0.5)) / 0.7072 + 0.2 * (tilt.x + 0.5));
  float turn = distance(last, next) < 0.02 ? 1.0 : clamp((time - start) / ${TURN}, 0.0, 1.0);
  float width = max(abs(cos(3.14159265 * turn)), 0.001);
  vec2 from = middle + vec2(inside.x / width, inside.y) / cells;
  vec2 dx = dFdx(at), dy = dFdy(at);
  color = turn < 0.5 ? textureGrad(before, from, dx, dy) : textureGrad(after, from, dx, dy);
  if (abs(inside.x) > 0.5 * width) color = background;

  float glazed = smoothstep(0.02, 0.12, distance(color, background)) * color.a;
  vec3 normal = normalize(vec3(0.22 * tilt + 0.16 * inside, 1.0));
  vec3 ray = normalize(vec3(light - at, 0.45));
  float shade = dot(normal.xy, ray.xy);
  float shine = pow(max(dot(normal, normalize(ray + vec3(0.0, 0.0, 1.0))), 0.0), 90.0);
  color.rgb *= 1.0 + glazed * (0.35 + 0.65 * glow) * shade;
  color.rgb += glazed * glow * 0.3 * shine;
}`;

/** Shows a code as glazed squares. Squares that change turn over, and a pointer moves the light. */
export class Glaze {
  #canvas;
  #gl;
  #uniforms;
  #textures;
  #image;
  #isStill = matchMedia("(prefers-reduced-motion: reduce)");
  #light = RESTING_LIGHT;
  #glow = 0;
  #isLit = false;
  #start = 0;
  #lastFrame = 0;
  #frame;

  /** @param {HTMLCanvasElement} canvas Shows plain pixels if there is no WebGL 2. */
  constructor(canvas) {
    this.#canvas = canvas;
    this.#gl = canvas.getContext("webgl2", { antialias: false });
    if (!this.#gl) return;
    this.#prepare();
    canvas.addEventListener("webglcontextlost", (event) => event.preventDefault());
    canvas.addEventListener("webglcontextrestored", () => {
      this.#prepare();
      if (this.#image) this.show(this.#image);
    });
    new ResizeObserver(([{ contentRect }]) => {
      const side = Math.round(contentRect.width * devicePixelRatio);
      if (side === 0 || side === canvas.width) return;
      canvas.width = side;
      canvas.height = side;
      this.#draw(performance.now());
    }).observe(canvas);
    canvas.addEventListener("pointermove", ({ offsetX, offsetY }) => {
      this.#light = [offsetX / canvas.clientWidth, offsetY / canvas.clientHeight];
      this.#isLit = true;
      this.#request();
    });
    canvas.addEventListener("pointerleave", () => {
      this.#isLit = false;
      this.#request();
    });
  }

  /**
   * @param {object} image
   * @param {Uint8ClampedArray} image.rgba
   * @param {number} image.pixels Pixels per side.
   * @param {number} image.cells Squares per side, with the margin.
   */
  show(image) {
    const { rgba, pixels, cells } = image;
    this.#image = image;
    const gl = this.#gl;
    if (!gl) {
      this.#canvas.width = pixels;
      this.#canvas.height = pixels;
      this.#canvas.getContext("2d").putImageData(new ImageData(rgba, pixels, pixels), 0, 0);
      return;
    }
    this.#textures.reverse();
    this.#fill(1, pixels, new Uint8Array(rgba.buffer));
    const alpha = rgba[3] / 255;
    const [red, green, blue] = rgba.subarray(0, 3);
    gl.uniform4f(
      this.#uniforms.background,
      (red / 255) * alpha,
      (green / 255) * alpha,
      (blue / 255) * alpha,
      alpha,
    );
    gl.uniform1f(this.#uniforms.cells, cells);
    this.#start = this.#isStill.matches ? -Infinity : performance.now();
    this.#request();
  }

  /** Forgets the code, so that the next one is laid from the beginning. */
  clear() {
    if (this.#gl) this.#fill(1, 1, new Uint8Array(4));
    this.#image = undefined;
  }

  #prepare() {
    const gl = this.#gl;
    const program = gl.createProgram();
    for (const [type, source] of [
      [gl.VERTEX_SHADER, VERTEX],
      [gl.FRAGMENT_SHADER, FRAGMENT],
    ]) {
      const shader = gl.createShader(type);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
    }
    gl.linkProgram(program);
    gl.useProgram(program);
    this.#uniforms = Object.fromEntries(
      ["before", "after", "background", "light", "cells", "time", "glow"].map((name) => [
        name,
        gl.getUniformLocation(program, name),
      ]),
    );
    gl.uniform1i(this.#uniforms.before, 0);
    gl.uniform1i(this.#uniforms.after, 1);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
    this.#textures = [gl.createTexture(), gl.createTexture()];
    for (const unit of [0, 1]) this.#fill(unit, 1, new Uint8Array(4));
  }

  #fill(unit, side, pixels) {
    const gl = this.#gl;
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, this.#textures[unit]);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, side, side, 0, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  }

  #request() {
    this.#frame ??= requestAnimationFrame((now) => {
      this.#frame = undefined;
      this.#draw(now);
    });
  }

  #draw(now) {
    const gl = this.#gl;
    const { width, height } = this.#canvas;
    const goal = this.#isLit ? 1 : 0;
    // Frames and observers use clocks that differ a little, so time may seem to run backwards.
    const step = Math.max(0, Math.min((now - this.#lastFrame) / 200, 0.1));
    this.#lastFrame = now;
    this.#glow += Math.max(-step, Math.min(step, goal - this.#glow));
    const time = (now - this.#start) / 1000;
    const light = RESTING_LIGHT.map((rest, axis) => rest + this.#glow * (this.#light[axis] - rest));
    for (const unit of [0, 1]) {
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(gl.TEXTURE_2D, this.#textures[unit]);
    }
    gl.viewport(0, 0, width, height);
    gl.uniform1f(this.#uniforms.time, Math.min(time, 10));
    gl.uniform1f(this.#uniforms.glow, this.#glow);
    gl.uniform2f(this.#uniforms.light, ...light);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    if (time < TURN + SPREAD || this.#glow !== goal) this.#request();
  }
}
