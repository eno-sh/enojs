#!/usr/bin/env python3
import csv
import json
import pathlib
import subprocess
import sys
import tempfile
import unittest

THIS_DIR = pathlib.Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

from stats_and_schema import (  # noqa: E402
    ROOT,
    build_coverage_summary,
    deterministic_trial_schedule,
    redact_env,
    redact_secrets,
    summarize_group_records,
    validate_results_against_schema,
)
from build_master_report import compute_common_denominator_scores  # noqa: E402


def make_dummy_script(path: pathlib.Path, body: str) -> list[str]:
    path.write_text(body)
    return [sys.executable, str(path)]


class OrchestratorUnitTests(unittest.TestCase):
    def test_deterministic_trial_ordering(self) -> None:
        blocks = [("S01", "native", "c1"), ("A01", "portable", "default")]
        s1 = deterministic_trial_schedule(blocks, trials=5, seed=20261229)
        s2 = deterministic_trial_schedule(blocks, trials=5, seed=20261229)
        s3 = deterministic_trial_schedule(blocks, trials=5, seed=99999999)
        self.assertEqual(s1, s2)
        self.assertNotEqual(s1, s3)
        for item in s1:
            self.assertEqual(sorted(item["runtime_order"]), ["bun", "deno", "enojs", "node"])

    def test_ranking_directions_ties_and_inconclusive(self) -> None:
        # Higher is better: node & bun tie within 3% (1000 vs 995), deno clearly slower (700), enojs clearly slower (500).
        recs_hi = [
            {
                "case_id": "S01", "category": "HTTP", "tier": "quick", "track": "native",
                "variant": "c1", "runtime": rt, "status": "PASS",
                "primary_metric": "valid requests/s", "unit": "requests/s", "direction": "higher",
                "samples": [
                    {"trial": t, "status": "PASS", "primary_value": v, "raw_path": f"raw/{rt}/{t}"}
                    for t, v in enumerate(vals, 1)
                ],
                "evidence_path": f"raw/{rt}", "summary": {},
            }
            for rt, vals in [
                ("node", [1000.0, 1002.0, 998.0, 1001.0, 999.0]),
                ("bun", [996.0, 997.0, 994.0, 995.0, 995.0]),
                ("deno", [700.0, 705.0, 698.0, 702.0, 701.0]),
                ("enojs", [500.0, 502.0, 498.0, 501.0, 499.0]),
            ]
        ]
        summarize_group_records(recs_hi, seed=20261229, expected_trials=5)
        by_rt = {r["runtime"]: r for r in recs_hi}
        self.assertEqual(by_rt["node"]["summary"]["rank"], 1)
        self.assertEqual(by_rt["node"]["summary"]["comparison"], "leader")
        self.assertEqual(by_rt["bun"]["summary"]["rank"], 1)
        self.assertEqual(by_rt["bun"]["summary"]["comparison"], "confirmed_tie")
        # Competition ranking: 1, 1, 3, 4
        self.assertEqual(by_rt["deno"]["summary"]["rank"], 3)
        self.assertEqual(by_rt["deno"]["summary"]["comparison"], "clear_difference")
        self.assertEqual(by_rt["enojs"]["summary"]["rank"], 4)
        self.assertEqual(by_rt["enojs"]["summary"]["comparison"], "clear_difference")

        # Lower is better: enojs lowest (10ms), bun mid (20ms), node mid (40ms), deno slow (80ms)
        recs_lo = [
            {
                "case_id": "P01", "category": "Startup", "tier": "quick", "track": "portable",
                "variant": "default", "runtime": rt, "status": "PASS",
                "primary_metric": "milliseconds", "unit": "milliseconds", "direction": "lower",
                "samples": [
                    {"trial": t, "status": "PASS", "primary_value": v, "raw_path": f"raw/{rt}/{t}"}
                    for t, v in enumerate(vals, 1)
                ],
                "evidence_path": f"raw/{rt}", "summary": {},
            }
            for rt, vals in [
                ("enojs", [10.0, 10.2, 9.9, 10.1, 10.0]),
                ("bun", [20.0, 20.1, 19.9, 20.2, 20.0]),
                ("node", [40.0, 40.3, 39.8, 40.1, 40.0]),
                ("deno", [80.0, 80.2, 79.9, 80.1, 80.0]),
            ]
        ]
        summarize_group_records(recs_lo, seed=20261229, expected_trials=5)
        by_lo = {r["runtime"]: r for r in recs_lo}
        self.assertEqual(by_lo["enojs"]["summary"]["rank"], 1)
        self.assertEqual(by_lo["bun"]["summary"]["rank"], 2)
        self.assertEqual(by_lo["node"]["summary"]["rank"], 3)
        self.assertEqual(by_lo["deno"]["summary"]["rank"], 4)

    def test_dummy_processes_corruption_timeout_unsupported_and_resume_guard(self) -> None:
        with tempfile.TemporaryDirectory(prefix="enojs_orch_test_") as td:
            tmp = pathlib.Path(td)
            # 1) bun: fast valid response
            # 2) node: valid slower response
            # 3) deno: deliberately corrupted response (valid=false, huge fake primary_value!) -> MUST NOT BE RANKED!
            # 4) enojs: timeout on trial 1, unsupported on another test
            cmd_map = {
                "bun": make_dummy_script(
                    tmp / "bun_dummy.py",
                    'import json; print("RESULT " + json.dumps({"case":"A01","valid":True,"operations":100,"elapsed_seconds":0.01,"primary_value":10000.0}))\n',
                ),
                "node": make_dummy_script(
                    tmp / "node_dummy.py",
                    'import json; print("RESULT " + json.dumps({"case":"A01","valid":True,"operations":100,"elapsed_seconds":0.02,"primary_value":5000.0}))\n',
                ),
                "deno": make_dummy_script(
                    tmp / "deno_corrupt.py",
                    'import json; print("RESULT " + json.dumps({"case":"A01","valid":False,"reason":"corrupted payload checksum","operations":100,"elapsed_seconds":0.0001,"primary_value":999999999.0}))\n',
                ),
                "enojs": make_dummy_script(
                    tmp / "enojs_timeout.py",
                    'import time; time.sleep(5)\n',
                ),
            }
            cmd_map_path = tmp / "commands.json"
            cmd_map_path.write_text(json.dumps(cmd_map))
            out_dir = tmp / "run-out"

            res = subprocess.run(
                [
                    sys.executable,
                    str(THIS_DIR / "run.py"),
                    "run",
                    "--tier",
                    "quick",
                    "--cases",
                    "A01",
                    "--trials",
                    "3",
                    "--timeout",
                    "0.4",
                    "--seed",
                    "20261229",
                    "--run-id",
                    "unit-dummy-1",
                    "--output-dir",
                    str(out_dir),
                    "--command-map",
                    str(cmd_map_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            data = json.loads((out_dir / "results.json").read_text())
            self.assertEqual(validate_results_against_schema(data, run_dir=out_dir), [])
            by_rt = {r["runtime"]: r for r in data["records"]}
            self.assertEqual(by_rt["bun"]["status"], "PASS")
            self.assertEqual(by_rt["bun"]["summary"]["rank"], 1)
            self.assertEqual(by_rt["node"]["status"], "PASS")
            self.assertEqual(by_rt["node"]["summary"]["rank"], 2)
            # Corrupted deno response MUST be FAILED_CORRECTNESS and MUST NOT be performance-ranked!
            self.assertEqual(by_rt["deno"]["status"], "FAILED_CORRECTNESS")
            self.assertIsNone(by_rt["deno"]["summary"]["rank"])
            self.assertIsNone(by_rt["deno"]["summary"]["median"])
            # Timed out enojs MUST be FAILED_RUNTIME and NOT ranked!
            self.assertEqual(by_rt["enojs"]["status"], "FAILED_RUNTIME")
            self.assertIsNone(by_rt["enojs"]["summary"]["rank"])
            self.assertIsNone(by_rt["enojs"]["summary"]["median"])

            with (out_dir / "results.csv").open() as f:
                rows = list(csv.DictReader(f))
            self.assertEqual(len(rows), len(data["records"]))

            # Test UNSUPPORTED via another dummy map
            cmd_map_unsup = dict(cmd_map)
            cmd_map_unsup["enojs"] = make_dummy_script(
                tmp / "enojs_unsup.py",
                'import json; print("RESULT " + json.dumps({"case":"A01","status":"UNSUPPORTED","reason":"missing api"}))\n',
            )
            cmd_map_unsup_path = tmp / "commands_unsup.json"
            cmd_map_unsup_path.write_text(json.dumps(cmd_map_unsup))
            out_unsup = tmp / "run-unsup"
            res_u = subprocess.run(
                [
                    sys.executable,
                    str(THIS_DIR / "run.py"),
                    "run",
                    "--tier",
                    "quick",
                    "--cases",
                    "A01",
                    "--trials",
                    "2",
                    "--seed",
                    "20261229",
                    "--run-id",
                    "unit-unsup",
                    "--output-dir",
                    str(out_unsup),
                    "--command-map",
                    str(cmd_map_unsup_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_u.returncode, 0, res_u.stderr + res_u.stdout)
            u_data = json.loads((out_unsup / "results.json").read_text())
            u_eno = [r for r in u_data["records"] if r["runtime"] == "enojs"][0]
            self.assertEqual(u_eno["status"], "UNSUPPORTED")
            self.assertIsNone(u_eno["summary"]["rank"])
            self.assertIsNone(u_eno["summary"]["median"])

            # Test resume refuses lock mismatch
            bad_lock = tmp / "bad_lock.json"
            bad_lock.write_text(json.dumps({"runtimes": {"enojs": {"sha256": "deadbeef"}}}))
            res_bad = subprocess.run(
                [
                    sys.executable,
                    str(THIS_DIR / "run.py"),
                    "run",
                    "--tier",
                    "quick",
                    "--cases",
                    "A01",
                    "--trials",
                    "3",
                    "--resume",
                    "--lock",
                    str(bad_lock),
                    "--run-id",
                    "unit-dummy-1",
                    "--output-dir",
                    str(out_dir),
                    "--command-map",
                    str(cmd_map_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(res_bad.returncode, 0)
            self.assertIn("hash mismatch", res_bad.stderr)

    def test_secret_redaction(self) -> None:
        env = redact_env({"API_TOKEN": "supersecret123", "PATH": "/usr/bin", "AUTH_HEADER": "Bearer xyz"})
        self.assertEqual(env["API_TOKEN"], "<REDACTED>")
        self.assertEqual(env["AUTH_HEADER"], "<REDACTED>")
        self.assertEqual(env["PATH"], "/usr/bin")
        self.assertIn("<REDACTED>", redact_secrets("token=abc12345 ok"))

    def test_latency_absolute_tie_and_common_denominator_excludes_exploratory(self) -> None:
        # 0.04 ms difference on latency (<= 0.1 ms predeclared threshold) -> confirmed_tie
        recs_lat = [
            {
                "case_id": "W01", "category": "WebSocket", "tier": "quick", "track": "portable",
                "variant": "default", "runtime": rt, "status": "PASS",
                "primary_metric": "p99 RTT ms", "unit": "ms", "direction": "lower",
                "samples": [
                    {"trial": t, "status": "PASS", "primary_value": v, "raw_path": f"raw/{rt}/{t}"}
                    for t, v in enumerate(vals, 1)
                ],
                "evidence_path": f"raw/{rt}", "summary": {},
            }
            for rt, vals in [
                ("bun", [0.40, 0.41, 0.39, 0.40, 0.40]),
                ("node", [0.43, 0.44, 0.42, 0.43, 0.43]),
                ("deno", [0.80, 0.81, 0.79, 0.80, 0.80]),
                ("enojs", [1.50, 1.51, 1.49, 1.50, 1.50]),
            ]
        ]
        summarize_group_records(recs_lat, seed=20261229, expected_trials=5)
        by_rt = {r["runtime"]: r for r in recs_lat}
        self.assertEqual(by_rt["bun"]["summary"]["rank"], 1)
        self.assertEqual(by_rt["node"]["summary"]["rank"], 1)
        self.assertEqual(by_rt["node"]["summary"]["comparison"], "confirmed_tie")
        self.assertEqual(by_rt["deno"]["summary"]["rank"], 3)

        # Common-denominator score excludes exploratory quick-core-20261229
        for r in recs_lat:
            r["source_run_id"] = "quick-pack2-20261229"
        expl = [
            {**r, "case_id": "A01", "category": "Async", "source_run_id": "quick-core-20261229"}
            for r in recs_lat
        ]
        scores = compute_common_denominator_scores(recs_lat + expl)
        self.assertIn("W01/default", scores["portable"]["included_variants"])
        self.assertIn("A01/default (exploratory pre-lock)", scores["portable"]["excluded_variants"])
        cov = build_coverage_summary(recs_lat)
        self.assertEqual(cov["enojs"]["PASS"], 1)

    def test_repo_cli_doctor_lock_dry_run_and_verify(self) -> None:
        for argv in (
            [sys.executable, str(THIS_DIR / "run.py"), "doctor"],
            [sys.executable, str(THIS_DIR / "run.py"), "lock"],
            [sys.executable, str(THIS_DIR / "run.py"), "run", "--tier", "quick", "--dry-run"],
            [sys.executable, str(THIS_DIR / "run.py"), "verify", "--all"],
        ):
            r = subprocess.run(argv, capture_output=True, text=True, check=False)
            self.assertEqual(r.returncode, 0, f"{argv} failed: {r.stderr}\n{r.stdout}")


if __name__ == "__main__":
    unittest.main(verbosity=2)
