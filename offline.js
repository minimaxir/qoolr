// Lets the page work without a connection. With one, everything comes from the network, so that no
// visitor is left with an old version.
const CACHE = "qoolr";
const FILES = [
  "./",
  "app.js",
  "engine.js",
  "glaze.js",
  "worker.js",
  "styles.css",
  "manifest.webmanifest",
  "icon.svg",
  "pkg/qoolr_web.js",
  "pkg/qoolr_web_bg.wasm",
  "vendor/blades.min.css",
  "vendor/mona-sans-latin.woff2",
  "vendor/mona-sans-latin-ext.woff2",
  ...["apple", "cat", "cloud", "dove", "frog", "github", "heart", "house", "key", "leaf", "moon", "star"]
    .map((name) => `shapes/${name}.webp`),
];

self.addEventListener("install", (event) => {
  event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll(FILES)));
});

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET" || new URL(request.url).origin !== location.origin) return;
  event.respondWith(answer(request));
});

/** Milliseconds without any data after which a connection counts as stalled. */
const PATIENCE = 5000;
/** The same after another file has stalled, so that the waits do not add up. */
const LITTLE_PATIENCE = 500;
/** Milliseconds for which that applies. */
const MEMORY = 30_000;
let lastStall = -Infinity;

/** Passes on what `step` of a download gives, or fails if that takes too long. */
async function unstalled(step) {
  let timer;
  const isRecent = performance.now() - lastStall < MEMORY;
  const stall = new Promise((_, reject) => {
    timer = setTimeout(() => {
      lastStall = performance.now();
      reject(new Error("The connection has stalled."));
    }, isRecent ? LITTLE_PATIENCE : PATIENCE);
  });
  try {
    return await Promise.race([step, stall]);
  } finally {
    clearTimeout(timer);
  }
}

/** Downloads a file completely, however slowly, as long as data arrives. */
async function download(request) {
  const response = await unstalled(fetch(request));
  if (response.status >= 500) throw new Error("The server has a problem.");
  if (!response.ok) return response;
  const reader = response.body.getReader();
  const chunks = [];
  for (;;) {
    const { done, value } = await unstalled(reader.read());
    if (done) break;
    chunks.push(value);
  }
  const { status, statusText, headers } = response;
  return new Response(new Blob(chunks), { status, statusText, headers });
}

async function answer(request) {
  const cache = await caches.open(CACHE);
  const stored = await cache.match(request, { ignoreSearch: true });
  // Without a stored file, the page itself says that it is waiting.
  if (!stored) return fetch(request);
  try {
    const response = await download(request);
    // One copy per file, whatever follows its name.
    if (response.ok) await cache.put(request.url.split("?")[0], response.clone());
    return response;
  } catch {
    return stored;
  }
}
