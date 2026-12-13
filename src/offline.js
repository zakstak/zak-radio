// Only the public app shell goes in this cache. Songs live in IndexedDB.
const shell = "zak-radio-shell";
const pages = new Set(["/", "/library", "/library/", "/reader", "/reader/"]);
const assets = new Set([
  "/static/boot.js",
  "/static/downloads.js",
  "/static/wasm/radio.js",
  "/static/wasm/radio_bg.wasm",
  "/static/styles.css",
  "/static/signal-stack.css",
  "/static/radio-braille.svg",
  "/static/fonts/noto-sans-400.woff2",
  "/static/fonts/noto-sans-500.woff2",
  "/static/fonts/noto-sans-700.woff2",
  "/static/fonts/noto-serif-400.woff2",
  "/static/fonts/jetbrains-mono-400.woff2",
  "/static/fonts/jetbrains-mono-700.woff2",
]);

self.addEventListener("install", (event) => {
  // addAll replaces the entire set atomically. Reject sign-in redirects.
  event.waitUntil(
    (async () => {
      const cache = await caches.open(shell);
      await cache.addAll(
        ["/library", ...assets].map(
          (path) => new Request(path, { cache: "reload", redirect: "error" }),
        ),
      );
      await self.skipWaiting();
    })(),
  );
});

self.addEventListener("fetch", (event) => {
  const request = event.request;
  const url = new URL(request.url);
  if (request.method !== "GET" || url.origin !== self.location.origin) return;
  const page = request.mode === "navigate" && pages.has(url.pathname);
  if (!page && !assets.has(url.pathname)) return;
  // Keep the network authoritative, including for sign-in and HTTP errors.
  event.respondWith(
    fetch(request).catch(async () => {
      const cache = await caches.open(shell);
      return (
        (await cache.match(page ? "/library" : url.pathname)) ||
        Response.error()
      );
    }),
  );
});
