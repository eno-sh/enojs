import test from "node:test";
import assert from "node:assert/strict";
test("intentional_failure_control", () => { assert.strictEqual(1, 2); });
