import { execFile, spawn } from "node:child_process";
import { promisify } from "node:util";

function check(condition, message) {
  if (!condition) throw new Error(message);
}

const missingCommand = "__eno_missing_executable_for_execfile_test__";
const completed = new Set();
function done(name) {
  check(!completed.has(name), `${name} completed twice`);
  completed.add(name);
  if (completed.size === 4) console.log("child process checks passed");
}

let callbackCount = 0;
const failedExec = execFile(missingCommand, [], (error, stdout, stderr) => {
  callbackCount++;
  check(error && error.code === "ENOENT", "execFile callback did not receive ENOENT");
  check(stdout === "" && stderr === "", "failed execFile output was not empty");
});
failedExec.on("close", (code) => {
  check(code !== 0, "failed execFile close reported success");
  check(callbackCount === 1, "execFile callback was not called exactly once");
  done("execFile failure");
});

promisify(execFile)(missingCommand, []).then(
  () => { throw new Error("missing execFile unexpectedly resolved"); },
  (error) => {
    check(error && error.code === "ENOENT", "promisified execFile did not reject with ENOENT");
    done("promisified failure");
  },
);

const failedSpawn = spawn(missingCommand, []);
let spawnErrors = 0;
failedSpawn.on("error", (error) => {
  check(error && error.code === "ENOENT", "spawn did not emit ENOENT");
  spawnErrors++;
});
failedSpawn.on("close", (code) => {
  check(code !== 0 && spawnErrors === 1, "spawn error and close events were not delivered");
  done("spawn failure");
});

execFile(process.execPath, ["-e", "console.log('eno-exec-ok')"], (error, stdout, stderr) => {
  check(!error, "successful execFile returned an error");
  check(stdout.trim() === "eno-exec-ok" && stderr === "", "successful execFile output differs");
  done("execFile success");
});
