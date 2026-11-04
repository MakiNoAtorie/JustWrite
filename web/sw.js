// The page with no server: its shell comes from the cache, and the server refreshes the cache
// whenever it answers. Every api/ call goes to the network and is never cached.
const CACHE = "justwrite-1"; // bump to drop every copy cached before
const SHELL = ["./", "manifest.json", "icon.png",
  ...["Regular", "Italic", "Bold", "BoldItalic"].map((style) => `fonts/LibertinusSerif-${style}.otf`)]
  .map((path) => new URL(path, self.registration.scope).href);

self.addEventListener("install", (event) => {
  event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll(SHELL)).then(() => self.skipWaiting()));
});
self.addEventListener("activate", (event) => {
  event.waitUntil(caches.keys().then((keys) => Promise.all(keys.filter((key) => key !== CACHE).map((key) => caches.delete(key))))
    .then(() => self.clients.claim()));
});
self.addEventListener("fetch", (event) => {
  const url = event.request.url.split("?")[0];
  if (event.request.method !== "GET" || !SHELL.includes(url)) return;
  event.respondWith(caches.open(CACHE).then(async (cache) => {
    const fresh = fetch(event.request).then((response) => {
      if (response.ok) cache.put(url, response.clone());
      return response;
    });
    const cached = await cache.match(url);
    if (!cached) return fresh;
    // The copy now, the server's for the next start.
    event.waitUntil(fresh.catch(() => {}));
    return cached;
  }));
});
