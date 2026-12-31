import fs from "node:fs";
import { promisify } from "node:util";

function check(condition, message) {
  if (!condition) throw new Error(message);
}

const path = `/tmp/eno-fs-write-sync-${process.pid}`;
check(typeof fs.chown === "function", "fs.chown should be available for util.promisify");
check(typeof fs.fsync === "function", "fs.fsync should be available for util.promisify");
check(typeof fs.chownSync === "function", "fs.chownSync should be available");
check(typeof fs.fsyncSync === "function", "fs.fsyncSync should be available");
const promisedChown = promisify(fs.chown);
const promisedFsync = promisify(fs.fsync);
const promisedWrite = promisify(fs.write);
check(typeof promisedChown === "function" && typeof promisedFsync === "function" && typeof promisedWrite === "function", "fs callback APIs should be promisifiable");
const fd = fs.openSync(path, "w+");
try {
  check(fs.writeSync(fd, Buffer.from("abcdef"), 2, 3, 0) === 3, "Buffer overload byte count");
  check(fs.writeSync(fd, "XY", 1, "utf8") === 2, "string overload byte count");
  check(fs.readFileSync(path, "utf8") === "cXY", "writeSync offset/position result");
  fs.fsyncSync(fd);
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
