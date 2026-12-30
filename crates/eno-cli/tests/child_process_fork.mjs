import { fork } from "node:child_process";

function check(condition, message) {
  if (!condition) throw new Error(message);
}

const childPath = process.argv[2];
const completed = new Set();
const timeout = setTimeout(() => {
  console.error("fork test timed out");
  process.exit(1);
}, 10000);

function done(mode) {
  completed.add(mode);
  if (completed.size === 2) {
    clearTimeout(timeout);
    console.log("fork IPC checks passed");
  }
}

for (const mode of ["json", "advanced"]) {
  const child = fork(childPath, ["fixture-argument"], { silent: true, serialization: mode });
  let stdout = "";
  let callbacks = 0;
  let messages = 0;
  child.stdout.on("data", (chunk) => { stdout += chunk.toString(); });
  child.on("error", (error) => { throw error; });
  child.on("message", (message) => {
    messages++;
    check(message.mode === mode && message.arg === "fixture-argument", `${mode} child arguments`);
    if (mode === "advanced") {
      check(message.map instanceof Map && message.map.get("x") === 7, "advanced Map");
      check(Buffer.isBuffer(message.bytes) && message.bytes.toString() === "hello", "advanced Buffer");
      check(message.cycle.self === message.cycle, "advanced cycle");
    } else {
      check(message.value === "hello", "JSON message");
    }
    child.disconnect();
  });
  child.on("exit", (code) => {
    check(code === 0, `${mode} child exit`);
    check(callbacks === 1 && messages === 1, `${mode} callback or message count`);
    check(stdout.includes("fork-child-ready"), `${mode} stdout`);
    check(child.connected === false, `${mode} disconnect`);
    done(mode);
  });

  const cycle = {};
  cycle.self = cycle;
  const payload = mode === "advanced"
    ? { mode, map: new Map([["x", 7]]), bytes: Buffer.from("hello"), cycle }
    : { mode, value: "hello" };
  child.send(payload, (error) => {
    check(!error, `${mode} send callback`);
    callbacks++;
  });
}
