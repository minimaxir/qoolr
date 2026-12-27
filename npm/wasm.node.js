import { readFile } from "node:fs/promises";

/** Contents of the module, because `fetch` in Node.js does not open files. */
export const wasm = () => readFile(new URL("./pkg/qoolr_bg.wasm", import.meta.url));
