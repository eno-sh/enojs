import http from "node:http";
import EventEmitter from "node:events";
import Stream, { PassThrough, Readable, Transform } from "node:stream";
import { createGunzip, gzipSync } from "node:zlib";

const StreamEventEmitter = Stream.EventEmitter;

function check(condition, message) {
  if (!condition) throw new Error(message);
}

const firstRequest = new http.IncomingMessage(null);
const secondRequest = new http.IncomingMessage(null);
const response = new http.ServerResponse({ method: "GET" });
const readable = new Readable({ read() {} });
const passthrough = new PassThrough();
const server = http.createServer();
const gunzip = createGunzip();
let gunzipped = "";
gunzip.on("data", (chunk) => { gunzipped += chunk.toString(); });
gunzip.write(gzipSync(Buffer.from("zlib-stream-check")));
gunzip.end();

check(server.setTimeout(0) === server, "HTTP Server.setTimeout(0) should be chainable");
check(gunzip instanceof Transform, "createGunzip should return a Transform stream");
check(gunzipped === "zlib-stream-check", "createGunzip should emit decompressed data");

check(firstRequest instanceof http.IncomingMessage, "IncomingMessage prototype was replaced");
check(response instanceof http.ServerResponse, "ServerResponse prototype was replaced");
check(typeof http.ServerResponse.prototype.getHeader === "function", "ServerResponse prototype is missing getHeader");
check(typeof response.getHeader === "function", "ServerResponse instance did not inherit getHeader");
check(typeof http.ServerResponse.prototype.setHeader === "function", "ServerResponse prototype is missing setHeader");
check(readable instanceof Readable, "Readable prototype was replaced");
check(passthrough instanceof PassThrough, "PassThrough prototype was replaced");
check(StreamEventEmitter === EventEmitter, "stream.EventEmitter differs from node:events");
check(readable instanceof EventEmitter, "Readable does not inherit from EventEmitter");

const parsedUrl = new URL("/api/items?tag=one", "http://localhost");
check(parsedUrl.pathname === "/api/items", "URL pathname accessor");
check(parsedUrl.origin === "http://localhost", "URL origin accessor");
parsedUrl.pathname = "/api/other";
check(parsedUrl.href === "http://localhost/api/other?tag=one", "URL pathname setter");
const parsedParams = parsedUrl.searchParams;
check(parsedParams === parsedUrl.searchParams, "URL searchParams getter is not stable");
parsedParams.set("tag", "two words");
check(parsedUrl.search === "?tag=two+words", "URLSearchParams did not sync URL state");
const paramPairs = Object.fromEntries(new URLSearchParams("tag=one&kind=demo"));
check(paramPairs.tag === "one" && paramPairs.kind === "demo", "URLSearchParams should be iterable for Object.fromEntries");
check(Object.keys(parsedUrl).length === 0, "URL internal state leaked enumerable own properties");
check(Buffer.byteLength("aé") === 3, "Buffer.byteLength utf8 mismatch");
const byteLenBuf = Buffer.from("hello world");
check(Buffer.byteLength(byteLenBuf) === 11, "Buffer.byteLength(Buffer) mismatch");
check(Buffer.byteLength(byteLenBuf.subarray(2, 7)) === 5, "Buffer.byteLength(subarray) mismatch");
check(byteLenBuf.subarray(2, 7).toString("utf8") === "llo w", "Buffer.subarray.toString mismatch");

const bufferSource = Buffer.from("copy");
const bufferCopy = Buffer.from(bufferSource);
bufferSource[0] = 0x58;
check(bufferCopy.toString() === "copy", "Buffer.from(Buffer) did not copy bytes");
const concatSource = Buffer.from("concat");
const concatCopy = Buffer.concat([concatSource]);
concatSource[0] = 0x58;
check(concatCopy.toString() === "concat", "Buffer.concat did not copy bytes");

const queued = new Readable({ read() {} });
const queuedChunk = Buffer.from("queued");
queued.push(queuedChunk);
check(queued.read() === queuedChunk, "Readable did not retain an unread chunk");
queued.push(null);
check(queued.read() === null, "Readable did not return EOF after queued data");

class WorkerEmitter extends StreamEventEmitter {}
const workerEmitter = new WorkerEmitter();
let workerEvents = 0;
workerEmitter.once("eno-probe", () => workerEvents++);
workerEmitter.emit("eno-probe");
check(workerEvents === 1, "stream.EventEmitter subclass did not dispatch events");

for (const [name, emitter] of [
  ["IncomingMessage", firstRequest],
  ["ServerResponse", response],
  ["Readable", readable],
  ["PassThrough", passthrough],
]) {
  const calls = [];
  const listener = (value) => calls.push(`on:${value}`);
  emitter.on("eno-probe", listener);
  emitter.once("eno-probe", (value) => calls.push(`once:${value}`));
  check(emitter.listenerCount("eno-probe") === 2, `${name} listener count`);
  emitter.emit("eno-probe", "first");
  emitter.emit("eno-probe", "second");
  check(calls.join(",") === "on:first,once:first,on:second", `${name} event dispatch`);
  emitter.removeListener("eno-probe", listener);
  check(emitter.listenerCount("eno-probe") === 0, `${name} listener removal`);
}

let firstCalls = 0;
let secondCalls = 0;
firstRequest.on("eno-isolation", () => firstCalls++);
secondRequest.on("eno-isolation", () => secondCalls++);
firstRequest.emit("eno-isolation");
check(firstCalls === 1 && secondCalls === 0, "request listeners are not isolated");

console.log("HTTP and stream emitter checks passed");
