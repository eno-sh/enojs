import fs from "node:fs";

function check(condition, message) {
  if (!condition) throw new Error(message);
}

const path = `/tmp/eno-fs-write-sync-${process.pid}`;
const fd = fs.openSync(path, "w+");
try {
  check(fs.writeSync(fd, Buffer.from("abcdef"), 2, 3, 0) === 3, "Buffer overload byte count");
  check(fs.writeSync(fd, "XY", 1, "utf8") === 2, "string overload byte count");
  check(fs.readFileSync(path, "utf8") === "cXY", "writeSync offset/position result");
} finally {
  fs.closeSync(fd);
  fs.unlinkSync(path);
}

let badFd = false;
try {
  fs.writeSync(999999, "x");
} catch (error) {
  badFd = error.code === "EBADF";
}
check(badFd, "invalid descriptor should fail with EBADF");
console.log("fs.writeSync checks passed");
