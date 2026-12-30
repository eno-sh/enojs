import { createHash, createHmac } from "node:crypto";

function check(condition, message) {
  if (!condition) throw new Error(message);
}

for (const [name, make] of [
  ["hash", () => createHash("sha256")],
  ["hmac", () => createHmac("sha256", "test-key")],
]) {
  const bytes = make().update("sample").digest("buffer");
  const text = make().update("sample").digest("hex");
  check(Buffer.isBuffer(bytes), `${name} digest("buffer") did not return a Buffer`);
  check(bytes.toString("hex") === text, `${name} buffer and hex digests differ`);
}

console.log("crypto digest buffer checks passed");
