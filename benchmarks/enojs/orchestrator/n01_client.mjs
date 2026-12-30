import { performance } from "node:perf_hooks";

const getEnv = (k, d = "") => (globalThis.Deno ? Deno.env.get(k) : process.env[k]) ?? d;
const urlBase = getEnv("TARGET_URL", "http://127.0.0.1:32100");
const concurrency = Number(getEnv("CONCURRENCY", "1"));
const totalOps = Number(getEnv("TOTAL_OPS", "2000"));
const warmupOps = Number(getEnv("WARMUP_OPS", "200"));

async function runBatch(count, prefix) {
  let next = 0;
  let validCount = 0;
  let failedCount = 0;
  await Promise.all(
    Array.from({ length: concurrency }, async (_, worker) => {
      for (;;) {
        const seq = next++;
        if (seq >= count) return;
        const id = `${prefix}-${worker}-${seq}`;
        try {
          const resp = await fetch(`${urlBase}/json?id=${encodeURIComponent(id)}`);
          if (resp.status !== 200) {
            failedCount++;
            continue;
          }
          const body = await resp.json();
          if (body && body.id === id && body.message === "hello") {
            validCount++;
          } else {
            failedCount++;
          }
        } catch {
          failedCount++;
        }
      }
    })
  );
  return { validCount, failedCount };
}

const warm = await runBatch(warmupOps, "warm");
const start = performance.now();
const meas = await runBatch(totalOps, "meas");
const elapsedSeconds = (performance.now() - start) / 1000;
const valid = warm.failedCount === 0 && meas.failedCount === 0 && meas.validCount === totalOps;

console.log(
  "RESULT " +
    JSON.stringify({
      case: "N01",
      variant: `c${concurrency}`,
      operations: meas.validCount,
      failed_operations: meas.failedCount,
      elapsed_seconds: elapsedSeconds,
      primary_value: meas.validCount / elapsedSeconds,
      valid,
      metrics: {
        warmup_valid: warm.validCount,
        warmup_failed: warm.failedCount,
      },
    })
);
