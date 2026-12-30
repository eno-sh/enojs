import { createServer } from "node:http";
import fs from "node:fs";
import path from "node:path";
import { Hono } from "hono";
import { serve as honoNodeServe } from "@hono/node-server";

const isEno = Boolean(process?.versions?.eno);
const isBun = !isEno && Boolean(globalThis.Bun && globalThis.Bun.revision !== "eno");
const isDeno = !isEno && Boolean(globalThis.Deno);
const getEnv = (key, fallback = "") =>
  (isDeno ? Deno.env.get(key) : process.env[key]) ?? fallback;

const caseId = getEnv("CASE", "S01");
const track = getEnv("TRACK", "native");
const port = Number(getEnv("PORT", "32000"));
const host = "127.0.0.1";
const products = JSON.parse(fs.readFileSync(getEnv("PRODUCTS_FILE", "products.json"), "utf8"));
const fixturesDir = path.dirname(getEnv("PRODUCTS_FILE", "products.json"));
const downstreamBase = getEnv("DOWNSTREAM_URL", "");

// Pre-build 1000 deterministic routes for S03.
const routeMap = new Map();
for (let i = 0; i < 1000; i++) {
  routeMap.set(`r${i}`, i);
}

// Pre-load S08 static payloads from fixtures if present (warmed cache).
const file4k = fs.existsSync(path.join(fixturesDir, "c05.json"))
  ? Buffer.alloc(4096, 65)
  : Buffer.alloc(4096, 65);
const file1m = fs.existsSync(path.join(fixturesDir, "c05.log"))
  ? fs.readFileSync(path.join(fixturesDir, "c05.log")).subarray(0, 1048576)
  : Buffer.alloc(1048576, 66);

function handleS03(pathname, searchParams) {
  const m = pathname.match(/^\/routes\/([^/]+)\/items\/(\d+)$/);
  if (!m) return null;
  const idx = routeMap.get(m[1]);
  if (idx === undefined) return { status: 404, body: JSON.stringify({ found: false }) };
  return {
    status: 200,
    body: JSON.stringify({
      found: true,
      route: m[1],
      route_idx: idx,
      item_id: Number(m[2]),
      tag: searchParams.get("tag") ?? "",
    }),
  };
}

function validateS04Body(raw) {
  let obj;
  try {
    obj = JSON.parse(raw);
  } catch {
    return null;
  }
  if (
    !obj ||
    typeof obj !== "object" ||
    !Number.isInteger(obj.f01) ||
    typeof obj.f02 !== "string" ||
    typeof obj.f03 !== "number" ||
    typeof obj.f04 !== "boolean" ||
    !Number.isInteger(obj.f05) ||
    typeof obj.f06 !== "string" ||
    typeof obj.f07 !== "number" ||
    typeof obj.f08 !== "boolean" ||
    !Number.isInteger(obj.f09) ||
    typeof obj.f10 !== "string" ||
    typeof obj.f11 !== "number" ||
    typeof obj.f12 !== "string"
  ) {
    return null;
  }
  return JSON.stringify({
    ok: true,
    sum: obj.f01 + obj.f05 + obj.f09,
    tag: `${obj.f02}:${obj.f06}:${obj.f10}`,
    len: obj.f12.length,
  });
}

function parseRangeHeader(rangeHdr, totalLen) {
  if (!rangeHdr) return null;
  const m = /^bytes=(\d+)-(\d*)$/.exec(rangeHdr.trim());
  if (!m) return null;
  const start = Number(m[1]);
  const end = m[2] === "" ? totalLen - 1 : Math.min(totalLen - 1, Number(m[2]));
  if (start > end || start >= totalLen) return null;
  return { start, end };
}

function buildHonoApp() {
  const app = new Hono();
  if (caseId === "S05") {
    const secret = "bench-secret-20261229";
    for (let i = 1; i <= 10; i++) {
      const idx = i;
      app.use("*", async (c, next) => {
        if (idx === 1 && !c.req.header("x-req-id")) return c.text("missing req id", 400);
        if (idx === 4 && c.req.header("x-auth-token") !== secret) return c.text("unauthorized", 401);
        c.header("x-mw-order", (c.res.headers.get("x-mw-order") || "") + idx + ",");
        await next();
      });
    }
    app.get("/mw", (c) => c.json({ ok: true, id: c.req.header("x-req-id") }));
  }
  app.get("/plain", (c) => c.body("Hello, world!", 200, { "content-type": "text/plain; charset=utf-8" }));
  app.get("/json", (c) => c.json({ id: c.req.query("id") ?? "", message: "hello" }));
  app.get("/products", (c) => {
    const page = Math.max(1, Number(c.req.query("page") || 1));
    const limit = Math.max(1, Math.min(100, Number(c.req.query("limit") || 20)));
    return c.json({
      page,
      limit,
      total: products.length,
      items: products.slice((page - 1) * limit, page * limit),
    });
  });
  app.get("/products/:id", (c) => {
    const p = products.find((x) => x.id === Number(c.req.param("id")));
    return p ? c.json(p) : c.json(null, 404);
  });
  app.post("/products", async (c) => {
    try {
      const p = await c.req.json();
      if (!Number.isInteger(p.id) || typeof p.name !== "string" || typeof p.price_cents !== "number") {
        return c.text("bad input", 400);
      }
      return c.json({ ok: true, id: p.id }, 201);
    } catch {
      return c.text("bad input", 400);
    }
  });
  app.get("/routes/:name/items/:itemId", (c) => {
    const idx = routeMap.get(c.req.param("name"));
    if (idx === undefined) return c.json({ found: false }, 404);
    return c.json({
      found: true,
      route: c.req.param("name"),
      route_idx: idx,
      item_id: Number(c.req.param("itemId")),
      tag: c.req.query("tag") ?? "",
    });
  });
  app.post("/validate", async (c) => {
    const out = validateS04Body(await c.req.text());
    return out ? c.body(out, 200, { "content-type": "application/json" }) : c.text("bad input", 400);
  });
  app.get("/files/:size", (c) => {
    const buf = c.req.param("size") === "1m" ? file1m : file4k;
    const r = parseRangeHeader(c.req.header("range"), buf.length);
    if (r) {
      const slice = buf.subarray(r.start, r.end + 1);
      return c.body(slice, 206, {
        "content-type": "application/octet-stream",
        "content-range": `bytes ${r.start}-${r.end}/${buf.length}`,
      });
    }
    return c.body(buf, 200, { "content-type": "application/octet-stream" });
  });
  app.get("/gateway", async (c) => {
    const seq = Number(c.req.query("seq") || 0);
    const urls = [0, 1, 2].map((i) => `${downstreamBase}/downstream?seq=${seq * 3 + i}`);
    const results = await Promise.all(
      urls.map(async (u) => {
        const ac = new AbortController();
        const tm = setTimeout(() => ac.abort(), 100);
        try {
          const r = await fetch(u, { signal: ac.signal });
          if (r.status === 503) return { status: 503 };
          const j = await r.json();
          return { status: r.status, seq: j.seq };
        } catch {
          return { status: 504 };
        } finally {
          clearTimeout(tm);
        }
      })
    );
    return c.json({ ok: true, seq, downstream: results });
  });
  return app;
}

async function handleWebNative(req) {
  const u = new URL(req.url);
  if (u.pathname === "/plain") {
    return new Response("Hello, world!", { headers: { "content-type": "text/plain; charset=utf-8" } });
  }
  if (u.pathname === "/json") {
    return Response.json({ id: u.searchParams.get("id") ?? "", message: "hello" });
  }
  const s3 = handleS03(u.pathname, u.searchParams);
  if (s3) return new Response(s3.body, { status: s3.status, headers: { "content-type": "application/json" } });
  if (u.pathname === "/validate" && req.method === "POST") {
    const out = validateS04Body(await req.text());
    return out
      ? new Response(out, { status: 200, headers: { "content-type": "application/json" } })
      : new Response("bad input", { status: 400 });
  }
  if (u.pathname.startsWith("/files/")) {
    const buf = u.pathname === "/files/1m" ? file1m : file4k;
    const r = parseRangeHeader(req.headers.get("range"), buf.length);
    if (r) {
      return new Response(buf.subarray(r.start, r.end + 1), {
        status: 206,
        headers: {
          "content-type": "application/octet-stream",
          "content-range": `bytes ${r.start}-${r.end}/${buf.length}`,
        },
      });
    }
    return new Response(buf, { status: 200, headers: { "content-type": "application/octet-stream" } });
  }
  return new Response("not found", { status: 404 });
}

function handleNodeNative(req, res) {
  const u = new URL(req.url, "http://127.0.0.1");
  if (u.pathname === "/plain") {
    res.statusCode = 200;
    res.setHeader("content-type", "text/plain; charset=utf-8");
    res.end("Hello, world!");
    return;
  }
  if (u.pathname === "/json") {
    const id = u.searchParams.get("id") ?? "";
    const body = JSON.stringify({ id, message: "hello" });
    res.statusCode = 200;
    res.setHeader("content-type", "application/json");
    res.setHeader("content-length", Buffer.byteLength(body));
    res.end(body);
    return;
  }
  const s3 = handleS03(u.pathname, u.searchParams);
  if (s3) {
    res.statusCode = s3.status;
    res.setHeader("content-type", "application/json");
    res.end(s3.body);
    return;
  }
  if (u.pathname === "/validate" && req.method === "POST") {
    let raw = "";
    req.setEncoding("utf8");
    req.on("data", (x) => { raw += x; });
    req.on("end", () => {
      const out = validateS04Body(raw);
      if (!out) {
        res.statusCode = 400;
        res.end("bad input");
      } else {
        res.statusCode = 200;
        res.setHeader("content-type", "application/json");
        res.end(out);
      }
    });
    return;
  }
  if (u.pathname.startsWith("/files/")) {
    const buf = u.pathname === "/files/1m" ? file1m : file4k;
    const r = parseRangeHeader(req.headers.range, buf.length);
    if (r) {
      res.statusCode = 206;
      res.setHeader("content-type", "application/octet-stream");
      res.setHeader("content-range", `bytes ${r.start}-${r.end}/${buf.length}`);
      res.end(buf.subarray(r.start, r.end + 1));
    } else {
      res.statusCode = 200;
      res.setHeader("content-type", "application/octet-stream");
      res.end(buf);
    }
    return;
  }
  res.statusCode = 404;
  res.end("not found");
}

const app = track === "portable" ? buildHonoApp() : null;

if (isEno && track === "native") {
  const { serve } = await import("eno:http");
  globalThis.__enoHttpServer = serve({ hostname: host, port }, (req) => {
    const u = new URL(req.url, "http://127.0.0.1");
    if (u.pathname === "/plain") {
      return {
        status: 200,
        headers: { "content-type": "text/plain; charset=utf-8" },
        body: "Hello, world!",
      };
    }
    if (u.pathname === "/json") {
      const id = u.searchParams.get("id") ?? "";
      return {
        status: 200,
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ id, message: "hello" }),
      };
    }
    const s3 = handleS03(u.pathname, u.searchParams);
    if (s3) {
      return { status: s3.status, headers: { "content-type": "application/json" }, body: s3.body };
    }
    if (u.pathname === "/validate" && req.method === "POST") {
      const out = validateS04Body(req.text());
      return out
        ? { status: 200, headers: { "content-type": "application/json" }, body: out }
        : { status: 400, headers: { "content-type": "text/plain" }, body: "bad input" };
    }
    if (u.pathname.startsWith("/files/")) {
      const buf = u.pathname === "/files/1m" ? file1m : file4k;
      const r = parseRangeHeader(req.headers.range, buf.length);
      if (r) {
        return {
          status: 206,
          headers: {
            "content-type": "application/octet-stream",
            "content-range": `bytes ${r.start}-${r.end}/${buf.length}`,
          },
          body: buf.subarray(r.start, r.end + 1),
        };
      }
      return { status: 200, headers: { "content-type": "application/octet-stream" }, body: buf };
    }
    return { status: 404, body: "not found" };
  });
  console.log("READY " + port);
} else if (isDeno) {
  Deno.serve({ hostname: host, port, onListen: () => console.log("READY " + port) }, track === "portable" ? app.fetch : handleWebNative);
} else if (isBun) {
  Bun.serve({ hostname: host, port, fetch: track === "portable" ? app.fetch : handleWebNative });
  console.log("READY " + port);
} else if (track === "portable") {
  honoNodeServe({ fetch: app.fetch, hostname: host, port }, () => console.log("READY " + port));
} else {
  createServer(handleNodeNative).listen(port, host, () => console.log("READY " + port));
}
