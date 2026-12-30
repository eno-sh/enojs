function check(condition, message) {
  if (!condition) throw new Error(message);
}

const first = process.cpuUsage();
check(first && Number.isFinite(first.user) && Number.isFinite(first.system), "cpuUsage result shape");
check(first.user >= 0 && first.system >= 0, "cpuUsage values must be non-negative");

let work = 0;
for (let i = 0; i < 100_000; i++) work += Math.sqrt(i);
check(work > 0, "CPU workload was optimized away");

const delta = process.cpuUsage(first);
check(Number.isFinite(delta.user) && Number.isFinite(delta.system), "cpuUsage delta shape");
check(delta.user >= 0 && delta.system >= 0, "cpuUsage delta must be non-negative");

console.log("process cpuUsage checks passed");
