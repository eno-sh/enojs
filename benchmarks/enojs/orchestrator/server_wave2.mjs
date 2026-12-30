import { createServer } from "node:http";
import https from "node:https";
import http2 from "node:http2";
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import process from "node:process";

const isEno = Boolean(process?.versions?.eno);
const isBun = !isEno && Boolean(globalThis.Bun && globalThis.Bun.revision !== "eno");
const isDeno = !isEno && Boolean(globalThis.Deno);
const env = (k, d = "") => (isDeno ? Deno.env.get(k) : process.env[k]) ?? d;

const caseId = env("CASE", "S06");
const track = env("TRACK", "portable");
const port = Number(env("PORT", "33000"));
const host = "127.0.0.1";
const workDir = env("WORK_DIR", "/tmp");
const keyFile = env("TLS_KEY", "");
const certFile = env("TLS_CERT", "");

// Deterministic 64 KiB chunk pattern matching Go oracle: byte((i*31 + 7) & 255)
// Note 256 divides 65536, and 65536*31 % 256 == 0, so every 64 KiB chunk is identical!
const CHUNK_64K = Buffer.alloc(65536);
for (let i = 0; i < CHUNK_64K.length; i++) {
  CHUNK_64K[i] = (i * 31 + 7) & 255;
}
const TOTAL_CHUNKS = 256; // 256 * 64 KiB = 16 MiB

function make16mWebStream() {
  let sent = 0;
  return new ReadableStream({
    pull(controller) {
      if (sent >= TOTAL_CHUNKS) {
        controller.close();
        return;
      }
      sent++;
      controller.enqueue(CHUNK_64K);
    },
  });
}

function streamNode16m(res) {
  res.statusCode = 200;
  res.setHeader("content-type", "application/octet-stream");
  res.setHeader("content-length", String(TOTAL_CHUNKS * CHUNK_64K.length));
  let sent = 0;
  let closed = false;
  res.on("close", () => { closed = true; });
  function push() {
    if (closed) return;
    while (sent < TOTAL_CHUNKS) {
      sent++;
      if (!res.write(CHUNK_64K)) {
        res.once("drain", push);
        return;
      }
    }
    res.end();
  }
  push();
}

let uploadSeq = 0;
async function handleNodeUpload(req, res) {
  const tmpPath = path.join(workDir, `s07-${process.pid}-${++uploadSeq}.bin`);
  const fh = await fs.promises.open(tmpPath, "w");
  const h = crypto.createHash("sha256");
  let bytes = 0;
  try {
    for await (const chunk of req) {
      const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
      h.update(buf);
      bytes += buf.length;
      await fh.write(buf);
    }
    await fh.close();
    const st = await fs.promises.stat(tmpPath);
    await fs.promises.unlink(tmpPath);
    const body = JSON.stringify({ bytes: st.size, sha256: h.digest("hex") });
    res.statusCode = 200;
    res.setHeader("content-type", "application/json");
    res.end(body);
  } catch (err) {
    try { await fh.close(); } catch {}
    try { await fs.promises.unlink(tmpPath); } catch {}
    res.statusCode = 500;
    res.end(String(err));
  }
}

async function handleWebUpload(req) {
  const tmpPath = path.join(workDir, `s07-${process.pid}-${++uploadSeq}.bin`);
  const fh = await fs.promises.open(tmpPath, "w");
  const h = crypto.createHash("sha256");
  let bytes = 0;
  try {
    const reader = req.body.getReader();
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      h.update(value);
      bytes += value.byteLength;
      await fh.write(value);
    }
    await fh.close();
    const st = await fs.promises.stat(tmpPath);
    await fs.promises.unlink(tmpPath);
    return Response.json({ bytes: st.size, sha256: h.digest("hex") });
  } catch (err) {
    try { await fh.close(); } catch {}
    try { await fs.promises.unlink(tmpPath); } catch {}
    return new Response(String(err), { status: 500 });
  }
}

if (caseId === "S06" || caseId === "S07") {
  if (track === "native" && isEno) {
    console.error(`UNSUPPORTED_NATIVE_STREAMING: eno:http buffers whole request/response payloads without ReadableStream/drain backpressure`);
    process.exit(42);
  }
  if (track === "native" && isBun) {
    Bun.serve({
      hostname: host,
      port,
      fetch(req) {
        const u = new URL(req.url);
        if (u.pathname === "/stream16m") {
          return new Response(make16mWebStream(), {
            headers: { "content-type": "application/octet-stream", "content-length": String(TOTAL_CHUNKS * CHUNK_64K.length) },
          });
        }
        if (u.pathname === "/upload" && req.method === "POST") {
          return handleWebUpload(req);
        }
        return new Response("not found", { status: 404 });
      },
    });
    console.log("READY " + port);
  } else if (track === "native" && isDeno) {
    Deno.serve({ hostname: host, port, onListen: () => console.log("READY " + port) }, (req) => {
      const u = new URL(req.url);
      if (u.pathname === "/stream16m") {
        return new Response(make16mWebStream(), {
          headers: { "content-type": "application/octet-stream", "content-length": String(TOTAL_CHUNKS * CHUNK_64K.length) },
        });
      }
      if (u.pathname === "/upload" && req.method === "POST") {
        return handleWebUpload(req);
      }
      return new Response("not found", { status: 404 });
    });
  } else {
    // Portable (or Node native): node:http stream backpressure + incremental upload to file
    const srv = createServer((req, res) => {
      if (req.url === "/stream16m") {
        streamNode16m(res);
        return;
      }
      if (req.url === "/upload" && req.method === "POST") {
        handleNodeUpload(req, res);
        return;
      }
      res.statusCode = 404;
      res.end("not found");
    });
    srv.listen(port, host, () => console.log("READY " + port));
  }
} else if (caseId === "S09") {
  const key = fs.readFileSync(keyFile);
  const cert = fs.readFileSync(certFile);
  if (isBun) {
    Bun.serve({
      hostname: host,
      port,
      tls: { key, cert },
      fetch(req) {
        const u = new URL(req.url);
        if (u.pathname === "/plain") {
          return new Response("Hello, world!", { headers: { "content-type": "text/plain; charset=utf-8" } });
        }
        return new Response("not found", { status: 404 });
      },
    });
    console.log("READY " + port);
  } else if (isDeno) {
    Deno.serve({ hostname: host, port, cert: cert.toString("utf8"), key: key.toString("utf8"), onListen: () => console.log("READY " + port) }, (req) => {
      const u = new URL(req.url);
      if (u.pathname === "/plain") {
        return new Response("Hello, world!", { headers: { "content-type": "text/plain; charset=utf-8" } });
      }
      return new Response("not found", { status: 404 });
    });
  } else {
    const opts = isEno ? { key, cert } : { key, cert, minVersion: "TLSv1.3" };
    const srv = https.createServer(opts, (req, res) => {
      if (req.url === "/plain") {
        res.statusCode = 200;
        res.setHeader("content-type", "text/plain; charset=utf-8");
        res.end("Hello, world!");
        return;
      }
      res.statusCode = 404;
      res.end("not found");
    });
    srv.listen(port, host, () => console.log("READY " + port));
  }
} else if (caseId === "S10") {
  const key = fs.readFileSync(keyFile);
  const cert = fs.readFileSync(certFile);
  const srv = http2.createSecureServer({ key, cert, ALPNProtocols: ["h2"] });
  srv.on("stream", (stream, headers) => {
    const reqPath = headers[":path"] || "/";
    if (reqPath === "/plain") {
      stream.respond({ ":status": 200, "content-type": "text/plain; charset=utf-8" });
      stream.end("Hello, world!");
    } else {
      stream.respond({ ":status": 404 });
      stream.end("not found");
    }
  });
  srv.listen(port, host, () => console.log("READY " + port));
} else if (caseId === "W02" || caseId === "APP03") {
  const rooms = new Map();
  const joinRoom = (room, ws) => {
    let set = rooms.get(room);
    if (!set) { set = new Set(); rooms.set(room, set); }
    set.add(ws);
    return set;
  };
  const leaveRoom = (room, ws) => {
    const set = rooms.get(room);
    if (set) { set.delete(ws); if (set.size === 0) rooms.delete(room); }
  };

  if (track === "native") {
    if (isBun) {
      Bun.serve({
        hostname: host,
        port,
        fetch(req, server) {
          const u = new URL(req.url);
          const room = u.searchParams.get("room") || "0";
          const id = u.searchParams.get("id") || "0";
          if (server.upgrade(req, { data: { room, id } })) return;
          return new Response("upgrade required", { status: 426 });
        },
        websocket: {
          open(ws) {
            const set = joinRoom(ws.data.room, ws);
            if (caseId === "APP03") {
              ws.send(JSON.stringify({ type: "presence", room: Number(ws.data.room), id: Number(ws.data.id), count: set.size }));
            }
          },
          message(ws, msg) {
            const txt = typeof msg === "string" ? msg : new TextDecoder().decode(msg);
            const set = rooms.get(ws.data.room);
            if (!set) return;
            for (const peer of set) peer.send(txt);
          },
          close(ws) {
            leaveRoom(ws.data.room, ws);
          },
        },
      });
      console.log("READY " + port);
    } else if (isDeno) {
      Deno.serve({ hostname: host, port, onListen: () => console.log("READY " + port) }, (req) => {
        if (req.headers.get("upgrade")?.toLowerCase() !== "websocket") {
          return new Response("upgrade required", { status: 426 });
        }
        const u = new URL(req.url);
        const room = u.searchParams.get("room") || "0";
        const id = u.searchParams.get("id") || "0";
        const { socket, response } = Deno.upgradeWebSocket(req);
        socket.onopen = () => {
          const set = joinRoom(room, socket);
          if (caseId === "APP03") {
            socket.send(JSON.stringify({ type: "presence", room: Number(room), id: Number(id), count: set.size }));
          }
        };
        socket.onmessage = (e) => {
          const set = rooms.get(room);
          if (!set) return;
          for (const peer of set) {
            if (peer.readyState === 1) peer.send(e.data);
          }
        };
        socket.onclose = () => leaveRoom(room, socket);
        return response;
      });
    } else {
      console.error("UNSUPPORTED_NATIVE_WS_SERVER");
      process.exit(42);
    }
  } else {
    const { WebSocketServer } = await import("ws");
    const srv = createServer((_req, res) => { res.statusCode = 426; res.end("upgrade required"); });
    const wss = new WebSocketServer({ server: srv });
    wss.on("connection", (ws, req) => {
      const u = new URL(req.url || "/", "http://127.0.0.1");
      const room = u.searchParams.get("room") || "0";
      const id = u.searchParams.get("id") || "0";
      const set = joinRoom(room, ws);
      if (caseId === "APP03") {
        ws.send(JSON.stringify({ type: "presence", room: Number(room), id: Number(id), count: set.size }));
      }
      ws.on("message", (data, isBinary) => {
        const s = rooms.get(room);
        if (!s) return;
        for (const peer of s) {
          if (peer.readyState === 1) peer.send(data, { binary: isBinary });
        }
      });
      ws.on("close", () => leaveRoom(room, ws));
    });
    srv.listen(port, host, () => console.log("READY " + port));
  }
} else {
  throw Error("unknown wave2 server CASE: " + caseId);
}
