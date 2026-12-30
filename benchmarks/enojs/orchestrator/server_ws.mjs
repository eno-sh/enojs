import { createServer } from "node:http";
import process from "node:process";

const isEno = Boolean(process?.versions?.eno);
const isBun = !isEno && Boolean(globalThis.Bun && globalThis.Bun.revision !== "eno");
const isDeno = !isEno && Boolean(globalThis.Deno);
const env = (k, d = "") => (isDeno ? Deno.env.get(k) : process.env[k]) ?? d;

const port = Number(env("PORT", "32200"));
const track = env("TRACK", "portable");
const host = "127.0.0.1";

if (track === "native") {
  if (isDeno) {
    Deno.serve(
      { hostname: host, port, onListen: () => console.log("READY " + port) },
      (req) => {
        if (req.headers.get("upgrade")?.toLowerCase() === "websocket") {
          const { socket, response } = Deno.upgradeWebSocket(req);
          socket.onmessage = (e) => socket.send(e.data);
          return response;
        }
        return new Response("upgrade required", { status: 426 });
      }
    );
  } else if (isBun) {
    Bun.serve({
      hostname: host,
      port,
      fetch(req, server) {
        if (server.upgrade(req)) return;
        return new Response("upgrade required", { status: 426 });
      },
      websocket: {
        message(ws, msg) {
          ws.send(msg);
        },
      },
    });
    console.log("READY " + port);
  } else {
    // Node 26 and EnoJS lack a built-in native WebSocket server without `ws` npm package.
    console.error("UNSUPPORTED_NATIVE_WS_SERVER");
    process.exit(42);
  }
} else {
  const { WebSocketServer } = await import("ws");
  const srv = createServer((_req, res) => {
    res.statusCode = 426;
    res.end("upgrade required");
  });
  const wss = new WebSocketServer({ server: srv, path: "/ws" });
  wss.on("connection", (ws) => {
    ws.on("message", (data, isBinary) => {
      ws.send(data, { binary: isBinary });
    });
  });
  srv.listen(port, host, () => console.log("READY " + port));
}
