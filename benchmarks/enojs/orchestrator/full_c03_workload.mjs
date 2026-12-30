const N = 128;
const getEnv = (key, fallback) =>
  (globalThis.Deno ? Deno.env.get(key) : process.env[key]) ?? fallback;
const ITERATIONS = Number(getEnv("ITERATIONS", "10"));
const WARMUP_ITERATIONS = Number(getEnv("WARMUP_ITERATIONS", "5"));
const a = new Float64Array(N * N);
const b = new Float64Array(N * N);
for (let i = 0; i < N * N; i++) {
  a[i] = ((i * 17 + 13) % 101) / 101;
  b[i] = ((i * 31 + 7) % 97) / 97;
}

function multiply() {
  const out = new Float64Array(N * N);
  for (let i = 0; i < N; i++) {
    for (let j = 0; j < N; j++) {
      let sum = 0;
      for (let k = 0; k < N; k++) {
        sum += a[i * N + k] * b[k * N + j];
      }
      out[i * N + j] = sum;
    }
  }
  return out;
}

for (let i = 0; i < WARMUP_ITERATIONS; i++) multiply();
const start = performance.now();
let result;
for (let i = 0; i < ITERATIONS; i++) result = multiply();
const elapsedSeconds = (performance.now() - start) / 1000;

let checksum = 0;
let weighted = 0;
for (let i = 0; i < result.length; i++) {
  checksum += result[i];
  weighted += (i + 1) * result[i];
}
const expectedChecksum = 513806.64632030163;
const expectedWeighted = 4210312284.3586793;
const valid =
  Math.abs(checksum - expectedChecksum) <= 1e-9 * Math.max(1, Math.abs(expectedChecksum)) &&
  Math.abs(weighted - expectedWeighted) <= 1e-9 * Math.max(1, Math.abs(expectedWeighted));
console.log("RESULT " + JSON.stringify({
  case: "C03",
  iterations: ITERATIONS,
  elapsed_seconds: elapsedSeconds,
  primary_value: ITERATIONS / elapsedSeconds,
  checksum,
  weighted,
  expected_checksum: expectedChecksum,
  expected_weighted: expectedWeighted,
  valid,
}));
