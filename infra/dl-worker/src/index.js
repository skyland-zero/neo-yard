// Read-only Cloudflare Worker mirror for Neo Yard GitHub Releases.
// Streams upstream bytes verbatim (Accept-Encoding: identity) so Ed25519
// manifest signatures and SHA-256 checksums stay intact.

const SAFE_FILE_RE = /^[A-Za-z0-9._-]+$/;
const VERSION_RE = /^v\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/;
const PASSTHROUGH_HEADERS = [
  "content-type",
  "content-disposition",
  "content-range",
  "accept-ranges",
  "etag",
  "last-modified",
];

function resolveUpstream(pathname, repo) {
  const base = `https://github.com/${repo}/releases`;
  if (pathname === "/latest.json") {
    return { url: `${base}/latest/download/latest-mirror.json`, ttl: 60, immutable: false };
  }
  if (pathname === "/latest.json.sig") {
    return { url: `${base}/latest/download/latest-mirror.json.sig`, ttl: 60, immutable: false };
  }
  if (pathname === "/SHA256SUMS" || pathname === "/latest/SHA256SUMS") {
    return { url: `${base}/latest/download/SHA256SUMS`, ttl: 60, immutable: false };
  }
  const parts = pathname.split("/").filter(Boolean);
  if (parts.length === 2 && parts[0] === "latest" && SAFE_FILE_RE.test(parts[1])) {
    return { url: `${base}/latest/download/${parts[1]}`, ttl: 60, immutable: false };
  }
  if (parts.length === 2 && VERSION_RE.test(parts[0]) && SAFE_FILE_RE.test(parts[1])) {
    return { url: `${base}/download/${parts[0]}/${parts[1]}`, ttl: 86400, immutable: true };
  }
  return null;
}

export default {
  async fetch(request, env) {
    if (request.method !== "GET" && request.method !== "HEAD") {
      return new Response("Method Not Allowed", { status: 405 });
    }
    const url = new URL(request.url);
    const repo = env.GITHUB_REPO || "skyland-zero/neo-yard";

    if (url.pathname === "/" || url.pathname === "/health") {
      return new Response(
        JSON.stringify({ ok: true, repo, manifest: "/latest.json" }),
        {
          status: 200,
          headers: {
            "content-type": "application/json; charset=utf-8",
            "cache-control": "public, max-age=60",
          },
        },
      );
    }

    const target = resolveUpstream(url.pathname, repo);
    if (!target) {
      return new Response("Not Found", { status: 404 });
    }

    const upstreamHeaders = new Headers({
      "user-agent": "yard-dl-worker/1.0",
      "accept-encoding": "identity",
    });
    for (const name of ["range", "if-none-match", "if-modified-since"]) {
      const val = request.headers.get(name);
      if (val) upstreamHeaders.set(name, val);
    }

    const upstream = await fetch(target.url, {
      method: request.method,
      headers: upstreamHeaders,
      redirect: "follow",
      cf: {
        cacheEverything: target.immutable,
        cacheTtl: target.ttl,
      },
    });

    const headers = new Headers();
    for (const name of PASSTHROUGH_HEADERS) {
      const val = upstream.headers.get(name);
      if (val) headers.set(name, val);
    }
    if (!upstream.headers.has("content-encoding")) {
      const len = upstream.headers.get("content-length");
      if (len) headers.set("content-length", len);
    }
    headers.set(
      "cache-control",
      upstream.ok && target.immutable
        ? "public, max-age=31536000, immutable"
        : upstream.ok
          ? `public, max-age=${target.ttl}, s-maxage=${target.ttl}`
          : "no-store",
    );
    headers.set("x-yard-mirror", "cf-worker");

    return new Response(request.method === "HEAD" ? null : upstream.body, {
      status: upstream.status,
      statusText: upstream.statusText,
      headers,
    });
  },
};
