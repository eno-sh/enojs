import { deserialize, serialize } from "node:v8";

function check(condition, message) {
  if (!condition) throw new Error(message);
}

const shared = { value: 42 };
const original = {
  tree: new Map([["folder", new Map([["file", ["name", 3, null, undefined]]])]]),
  values: new Set(["first", "second"]),
  first: shared,
  second: shared,
  bytes: Buffer.from("cache"),
};
original.self = original;

const result = deserialize(serialize(original));
check(result.tree instanceof Map, "root Map was not preserved");
check(result.tree.get("folder") instanceof Map, "nested Map was not preserved");
check(result.tree.get("folder").get("file")[3] === undefined, "undefined was not preserved");
check(result.values instanceof Set && result.values.has("second"), "Set was not preserved");
check(result.first === result.second, "shared object identity was not preserved");
check(result.self === result, "cycle was not preserved");
check(Buffer.isBuffer(result.bytes) && result.bytes.toString() === "cache", "Buffer was not preserved");
console.log("v8 structured serialization checks passed");
