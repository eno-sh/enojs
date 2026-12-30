# EnoJS benchmark starter pack

1. Extract the ZIP into a new folder in the EnoJS repository.
2. Open that repository in Codex. Tell it:
   "Read ENOJS_BENCHMARK_SPEC.md, benchmark-manifest.json, results.schema.json,
   BENCHMARK_LOCK.template.json and REPORT_TEMPLATE.md. Implement the harness,
   validate and benchmark EnoJS vs Node, Bun and Deno; run quick first then full
   on the actual environment. Preserve raw evidence and per-case ranking.
   Do not edit the runtime during the baseline."
3. Follow the generated harness commands and retain the pinned lockfile for
   future regression benchmarks.

The Markdown is the execution specification, the JSON manifest is the 94-case
machine-readable inventory, the results schema describes output data, the lock
template is a starting point, and the report template defines the final
Markdown format. Execution evidence and results are kept under `runs/`; the
final report and known limitations are in
`runs/master-20261229/report.md` and `runs/master-20261229/optimization-backlog.md`.
Hardware is described only as generic Linux x86_64 server CPU/distro specs.
