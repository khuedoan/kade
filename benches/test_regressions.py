"""Exercise the benchmark gate with archived Criterion samples. No native build."""

import contextlib
import io
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import check_regressions as runner
from benchmark_results import Estimate, read_trial
from regression_gate import compare_metric

CASE = "Kade/update/Overview16"
TRIALS = json.loads((Path(__file__).parent / "fixtures/overview16.json").read_text())
ORDER = ("stock-1", "candidate-1", "candidate-2", "stock-2")


def write_trial(folder, key, *, gpu=True, allocations="2.045 K", instructions=True):
    result = folder / CASE / "new"
    result.mkdir(parents=True)
    data = TRIALS[key]
    for name, content in {
        "benchmark": {"full_id": CASE},
        "sample": {"sampling_mode": "Linear", "iters": data["iters"], "times": data["times"]},
        "estimates": {"median": data["median"]},
    }.items():
        (result / f"{name}.json").write_text(json.dumps(content))

    report = f"""GPUI bench report (all observed iterations): {CASE}
  foreground allocations per iteration: median {allocations} allocations (min 1, max 3, samples 28)
  window draw:
    samples: 885
    p95: 7.631ms
    frame budget overruns total: 913
"""
    if gpu:
        report += "  GPU frame time:\n    samples: 884\n    p50: 1.211ms\n"
    if instructions:
        report += "  foreground instructions per iteration: median 69.580 M instructions (min 68)\n"
    (folder / "run.log").write_text(report)


class GateTest(unittest.TestCase):
    def compare(self, before, after):
        baseline = [Estimate.observed(value) for value in before]
        candidate = [Estimate.observed(value) for value in after]
        return compare_metric(baseline, candidate)["status"]

    def test_repeat_and_baseline_variation_are_both_required(self):
        self.assertEqual(self.compare([100, 100], [120, 100]), "pass")
        self.assertEqual(self.compare([100, 100], [101, 101]), "pass")
        self.assertEqual(self.compare([100, 110], [118, 119]), "pass")
        self.assertEqual(self.compare([100, 110], [121, 122]), "regression")

    def test_confidence_overlap_and_counter_resolution(self):
        base = Estimate(10, 9, 11)
        candidate = Estimate(12, 10.9, 13)
        result = compare_metric([base, base], [candidate, candidate])
        self.assertEqual(result["status"], "pass")

        zero = Estimate.observed(0, 0.5)
        one = Estimate.observed(0.5, 0.5)
        self.assertEqual(compare_metric([zero, zero], [one, one])["status"], "pass")


class CommandTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.results = self.root / "results"
        self.output = io.StringIO()

    def command(self, *args):
        with contextlib.redirect_stdout(self.output), contextlib.redirect_stderr(self.output):
            return runner.main([str(arg) for arg in args])

    def replay(self, order=ORDER, **options):
        metadata = {
            "order": ["baseline", "candidate", "candidate", "baseline"],
            "builds": {role: self.metadata() for role in ("baseline", "candidate")},
            "case": CASE,
            "require_gpu": False,
        }
        for i, key in enumerate(order):
            write_trial(self.results / "0" / str(i), key, **options)
        (self.results / "run.json").write_text(json.dumps(metadata))
        return self.command("replay", self.results)

    @staticmethod
    def metadata():
        return {
            "hardware": "same Mac",
            "compiler": "pinned",
            "profile": {"opt_level": "3"},
            "workload": "fixture",
            "cases": [CASE],
        }

    def test_build_selects_the_optimized_artifact_and_discovers_exact_cases(self):
        package = self.root / "benches"
        (package / "desktop").mkdir(parents=True)
        for file in ("Cargo.toml", "Cargo.lock", "desktop/main.rs"):
            (package / file).touch()
        source = self.root / "output"
        source.write_text("fixture")
        artifact = {
            "reason": "compiler-artifact",
            "target": {"name": "desktop", "kind": ["bench"]},
            "profile": {"opt_level": "3"},
            "executable": str(source),
        }
        messages = json.dumps(artifact) + '\n{"reason": "build-finished"}'
        output = ["rustc test", messages, f"{CASE}: benchmark\n"]
        copied = self.root / "copy"
        with (
            patch.object(runner, "hardware", return_value="same Mac"),
            patch.object(runner, "output", side_effect=output),
            patch.object(runner, "check_features") as graph,
        ):
            build = runner.build(self.root, copied)
        graph.assert_called_once_with(package)
        self.assertEqual(build["cases"], [CASE])
        self.assertEqual(copied.read_bytes(), source.read_bytes())

        (package / "desktop/main.rs").write_text("different")
        self.assertNotEqual(build["workload"], runner.workload(package))

    def test_no_executable_empty_inventory_or_unknown_filter_cannot_pass(self):
        with self.assertRaisesRegex(ValueError, "executable"):
            runner.artifact_from('{"reason":"build-finished"}')
        builds = {role: self.metadata() for role in ("baseline", "candidate")}
        with self.assertRaisesRegex(ValueError, "Unknown case"):
            runner.select(builds, "Kade/unknown")
        for build in builds.values():
            build["cases"] = []
        with self.assertRaisesRegex(ValueError, "Empty"):
            runner.select(builds, None)

    def test_failed_command_keeps_the_log_but_no_replay_manifest(self):
        with (
            patch.object(runner, "build", return_value=self.metadata()),
            patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 1)),
        ):
            self.assertEqual(self.command("run", "before", "after", self.results), 2)
        self.assertTrue((self.results / "0/0/run.log").is_file())
        self.assertFalse((self.results / "run.json").exists())
        self.assertIn("Inspect", self.output.getvalue())

    def test_interleaves_the_revisions_and_replays_without_a_compiler(self):
        roles = []

        def invoke(command, *, env, stdout, **kwargs):
            roles.append(command[0].name)
            self.assertNotIn("BENCH_MEASUREMENT", env)
            self.assertEqual(command[1:], ["--bench", "--exact", CASE])
            write_trial(Path(env["CRITERION_HOME"]), ORDER[len(roles) - 1])
            return subprocess.CompletedProcess(command, 0)

        with (
            patch.object(runner, "build", return_value=self.metadata()),
            patch.object(subprocess, "run", invoke),
            patch.dict(os.environ, BENCH_MEASUREMENT="instructions"),
        ):
            code = self.command("run", "before", "after", self.results, "--case", CASE)
        self.assertEqual(code, 0, self.output.getvalue())
        self.assertEqual(roles, ["baseline", "candidate", "candidate", "baseline"])
        self.assertEqual(self.command("replay", self.results), 0)
        self.assertEqual(self.command("run", "before", "after", self.results), 2)

    def test_reversing_the_measured_improvement_fails_the_command(self):
        self.assertEqual(self.replay(("candidate-1", "stock-1", "stock-2", "candidate-2")), 1)
        self.assertIn(f"REGRESSION  {CASE}  wall median", self.output.getvalue())
        self.assertIn("spread", self.output.getvalue())

    def test_unsupported_counters_and_required_gpu(self):
        self.assertEqual(self.replay(gpu=False, instructions=False), 0)
        self.assertIn("GPU p50 (ms) unavailable", self.output.getvalue())
        self.assertIn("foreground instructions unavailable", self.output.getvalue())
        self.assertEqual(self.command("replay", self.results, "--require-gpu"), 2)

    def test_inconsistent_gpu_support_fails(self):
        self.assertEqual(self.replay(), 0)
        log = self.results / "0/0/run.log"
        log.write_text(log.read_text().replace("  GPU frame time:", "  unavailable:"))
        self.assertEqual(self.command("replay", self.results), 2)
        self.assertIn("Inconsistent GPU", self.output.getvalue())

    def test_each_secondary_metric_can_fail_the_comparison(self):
        self.assertEqual(self.replay(), 0)
        for i in (1, 2):
            log = self.results / f"0/{i}/run.log"
            text = log.read_text().replace("2.045 K", "2600").replace("69.580 M", "0.09 G")
            text = text.replace("7.631ms", "9.1ms").replace("1.211ms", "2.2ms")
            log.write_text(text.replace("total: 913", "total: 1200"))

        self.assertEqual(self.command("replay", self.results), 1)
        self.assertIn("5 regressions", self.output.getvalue())

    def test_conflicting_foreground_counters_are_not_replayed(self):
        self.assertEqual(self.replay(), 0)
        path = self.results / "0/1/run.log"
        original = path.read_text()
        for name in ("allocations", "instructions"):
            with self.subTest(counter=name):
                extra = (
                    f"  foreground {name} per iteration: median 9.999 G {name} "
                    "(min 1, max 10, samples 28)\n"
                )
                path.write_text(original + extra)
                self.assertEqual(self.command("replay", self.results), 2)
                self.assertIn(f"Duplicate GPUI counter {name}", self.output.getvalue())

    def test_wrong_process_order_is_not_replayed(self):
        self.assertEqual(self.replay(), 0)
        path = self.results / "run.json"
        metadata = json.loads(path.read_text())
        metadata["order"] = sorted(metadata["order"])
        path.write_text(json.dumps(metadata))
        self.assertEqual(self.command("replay", self.results), 2)
        self.assertIn("process order", self.output.getvalue())

    def test_mixed_hardware_or_workload_never_passes(self):
        for key in ("hardware", "compiler", "profile", "workload", "cases"):
            with self.subTest(key=key):
                changed = self.metadata()
                changed[key] = ["other"]
                with self.assertRaises(ValueError):
                    runner.select({"baseline": self.metadata(), "candidate": changed}, CASE)

    def test_reused_runs_never_count_as_repetitions(self):
        self.assertEqual(self.replay(("stock-1", "candidate-1", "candidate-1", "stock-2")), 2)
        self.assertIn("independent trials", self.output.getvalue())

    def test_quick_or_stale_results_never_pass(self):
        write_trial(self.root, "stock-1")
        with self.assertRaisesRegex(ValueError, "Expected Kade/session"):
            read_trial(self.root, "Kade/session/Overview16")
        path = self.root / CASE / "new/sample.json"
        original = json.loads(path.read_text())
        for factor in (0, -1, 2, float("nan")):
            bad = dict(original, times=[t * factor for t in original["times"]])
            path.write_text(json.dumps(bad))
            with self.assertRaises(ValueError):
                read_trial(self.root, CASE)
        path.write_text(json.dumps({"iters": [2, 4], "times": [20, 40]}))
        with self.assertRaisesRegex(ValueError, "quick"):
            read_trial(self.root, CASE)


if __name__ == "__main__":
    unittest.main()
