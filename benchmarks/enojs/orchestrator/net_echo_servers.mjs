import net from "node:net";
import dgram from "node:dgram";
import process from "node:process";

const isEno = Boolean(process?.versions?.eno);
const isBun = !isEno && Boolean(globalThis.Bun && globalThis.Bun.revision !== "eno");
const isDeno = !isEno && Boolean(globalThis.Deno);
const env = (k, d = "") => (isDeno ? Deno.env.get(k) : process.env[k]) ?? d;

const mode = env("MODE", "tcp");
const track = env("TRACK", "portable");
const port = Number(env("PORT", "32300"));
const host = "127.0.0.1";

if (mode === "tcp") {
  if (track === "native" && isBun) {
    Bun.listen({
      hostname: host,
      port,
      socket: {
        data(socket, data) {
          socket.write(data);
        },
      },
    });
    console.log("READY " + port);
  } else if (track === "native" && isDeno) {
    const listener = Deno.listen({ hostname: host, port });
    console.log("READY " + port);
    (async () => {
      for await (const conn of listener) {
        (async () => {
          const buf = new Uint8Array(65536);
          try {
            while (true) {
              const n = await conn.read(buf);
              if (n === null) break;
              let off = 0;
              while (off < n) {
                off += await conn.write(buf.subarray(off, n));
              }
            }
          } catch {} finally {
            try { conn.close(); } catch {}
          }
        })();
      }
    })();
  } else {
    const srv = net.createServer((socket) => {
      socket.setNoDelay(true);
      socket.on("data", (chunk) => socket.write(chunk));
    });
    srv.listen(port, host, () => console.log("READY " + port));
  }
} else if (mode === "udp") {
  if (track === "native" && isBun) {
    Bun.udpSocket({
      hostname: host,
      port,
      socket: {
        data(socket, buf, p, addr) {
          socket.send(buf, p, addr);
        },
      },
    });
    console.log("READY " + port);
  } else if (track === "native" && isDeno) {
    try {
      const sock = Deno.listenDatagram({ hostname: host, port, transport: "udp" });
      console.log("READY " + port);
      (async () => {
        for await (const [data, addr] of sock) {
          await sock.send(data, addr);
        }
      })();
    } catch (e) {
      console.error("UNSUPPORTED_DENO_UDP: " + e.message);
      process.exit(42);
    }
  } else {
    const sock = dgram.createSocket("udp4");
    sock.on("message", (msg, rinfo) => {
      sock.send(msg, rinfo.port, rinfo.address);
    });
    sock.bind(port, host, () => console.log("READY " + port));
  }
}
