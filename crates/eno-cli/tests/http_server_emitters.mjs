import http from "node:http";

let socketPrototype;
const connectionSockets = new Map();
const server = http.createServer((request, response) => {
  if (request.url === "/late-end") {
    setTimeout(() => {
      request.once("end", () => {
        response.writeHead(200, { "content-length": "8" });
        response.end("late-end");
      });
      request.on("data", () => {});
    }, 0);
    return;
  }

  const prototype = Object.getPrototypeOf(request.socket);
  if (socketPrototype && socketPrototype !== prototype) {
    throw new Error("HTTP requests do not share a socket prototype");
  }
  socketPrototype = prototype;
  const remotePort = request.socket.remotePort;
  const connectionSocket = connectionSockets.get(remotePort);
  if (connectionSocket && connectionSocket !== request.socket) {
    throw new Error("keep-alive requests did not share their connection socket");
  }
  connectionSockets.set(remotePort, request.socket);
  if (request.connection !== request.socket || response.socket !== request.socket) {
    throw new Error("request/response socket aliases do not share the connection socket");
  }
  if (request.socket.address().port !== server.address().port) {
    throw new Error("socket.address() returned the wrong local port");
  }
  response.setHeader("x-eno-check", "one");
  response.appendHeader("x-eno-check", "two");
  const headerValues = response.getHeader("x-eno-check");
  if (
    !response.hasHeader("x-eno-check") ||
    headerValues.join(",") !== "one,two" ||
    !response.getHeaderNames().includes("x-eno-check") ||
    response.getHeaders()["x-eno-check"].join(",") !== "one,two"
  ) {
    throw new Error("ServerResponse header methods did not preserve values");
  }
  response.removeHeader("x-eno-check");
  if (response.hasHeader("x-eno-check")) {
    throw new Error("ServerResponse.removeHeader did not remove the header");
  }

  const calls = { request: 0, response: 0, socket: 0, finish: 0 };
  request.once("eno-probe", () => calls.request++);
  response.once("eno-probe", () => calls.response++);
  response.once("finish", () => calls.finish++);
  request.socket.once("eno-probe", () => calls.socket++);

  request.emit("eno-probe");
  const isolated = calls.request === 1 && calls.response === 0 && calls.socket === 0;
  response.emit("eno-probe");
  request.socket.emit("eno-probe");
  if (!Array.isArray(request.rawHeaders) || request.rawHeaders.length < 2) {
    throw new Error("request.rawHeaders missing");
  }

  let body = "";
  request.on("end", () => {
    const result = JSON.stringify({ calls, isolated, method: request.method, body });
    response.writeHead(200, {
      "content-type": "application/json",
      "content-length": String(Buffer.byteLength(result)),
    });
    response.end(result);
    if (calls.finish !== 1 || !response.writableEnded) {
      throw new Error("response finish listener or writableEnded state missing");
    }
  });
  // HTTP bodies are pushed after this callback and its microtasks. Deferred
  // listener registration must still receive the body directly.
  queueMicrotask(() => request.on("data", (chunk) => { body += chunk.toString(); }));
});

let serverEvents = 0;
server.once("eno-probe", () => serverEvents++);
server.emit("eno-probe");
if (serverEvents !== 1) throw new Error("server event dispatch failed");
server.listen(0, "127.0.0.1", () => console.log("READY " + server.address().port));
