"""Build and compare Kade desktop benchmarks on one machine, or replay a report."""

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from benchmark_results import read_trial
from regression_gate import ORDER, compare_trials


def output(command, directory, env=None):
    return subprocess.check_output(
        command, cwd=directory, text=True, timeout=290, env=env
    ).strip()


def hardware() -> dict:
    system = platform.system()
    if system == "Darwin":
        try:
            model = output(["sysctl", "-n", "machdep.cpu.brand_string"], Path.cwd())
        except (OSError, subprocess.SubprocessError) as error:
            raise ValueError("Use a host where sysctl can identify the CPU") from error
    elif system == "Linux":
        cpu = Path("/proc/cpuinfo").read_text()
        match = re.search(r"^(?:model name|Hardware)\s*:\s*(.+)$", cpu, re.MULTILINE)
        model = match[1] if match else platform.machine()
    else:
        raise ValueError(f"Unsupported runner {system}. Use a Linux or macOS host")

    if not model:
        raise ValueError("Cannot identify the benchmark CPU")
    return {
        "system": platform.platform(),
        "processor": model,
        "logical_cpus": os.cpu_count(),
    }


def environment(home: Path) -> dict:
    env = dict(os.environ, CRITERION_HOME=str(home.resolve()))
    # Changing the primary metric changes the unit of sample.json.
    env.pop("BENCH_MEASUREMENT", None)
    env.pop("CARGO_CRITERION_PORT", None)
    return env


def workload(package: Path) -> str:
    digest = hashlib.sha256()
    files = [package / "Cargo.toml", package / "Cargo.lock"]
    fixtures = (path for path in (package / "desktop").rglob("*") if path.is_file())
    for path in files + sorted(fixtures):
        digest.update(path.relative_to(package).as_posix().encode())
        digest.update(hashlib.sha256(path.read_bytes()).digest())
    return digest.hexdigest()


def revision(root: Path) -> str:
    if not (root / ".git").exists():
        return "source archive"
    head = output(["git", "rev-parse", "HEAD"], root)
    dirty = output(["git", "status", "--porcelain"], root)
    return head + (" (dirty)" if dirty else "")


def artifact_from(messages: str) -> dict:
    matches = []
    for line in messages.splitlines():
        artifact = json.loads(line)
        if artifact["reason"] != "compiler-artifact":
            continue
        target = artifact["target"]
        if target["name"] != "desktop" or "bench" not in target["kind"]:
            continue
        if artifact["profile"]["opt_level"] == "0":
            raise ValueError("The desktop benchmark must be optimized")
        if artifact["executable"]:
            matches.append(artifact)

    if len(matches) != 1:
        raise ValueError(f"Expected one desktop benchmark executable, found {len(matches)}")
    return matches[0]


def check_features(package: Path) -> None:
    subprocess.run(
        ["cargo", "run", "--locked", "-q", "-p", "kade-tests",
         "--example", "bench_features", "--", package.resolve()],
        cwd=Path(__file__).resolve().parent.parent,
        check=True,
        timeout=290,
    )


def build(root: Path, binary: Path) -> dict:
    package = root / "benches"
    check_features(package)
    metadata = {
        "revision": revision(root),
        "hardware": hardware(),
        "compiler": output(["rustc", "-vV"], package),
        "workload": workload(package),
    }
    command = [
        "cargo", "bench", "--locked", "--bench", "desktop", "--no-run",
        "--message-format=json-render-diagnostics",
    ]
    artifact = artifact_from(output(command, package))

    shutil.copy2(artifact["executable"], binary)
    metadata["profile"] = artifact["profile"]
    metadata["binary_sha256"] = hashlib.sha256(binary.read_bytes()).hexdigest()
    listing = output(
        [binary, "--bench", "--list", "--format", "terse"], package, environment(binary.parent)
    )
    metadata["cases"] = sorted(
        line.removesuffix(": benchmark")
        for line in listing.splitlines()
        if line.endswith(": benchmark")
    )
    return metadata


def select(builds, case):
    baseline = builds["baseline"]
    candidate = builds["candidate"]
    if not baseline["cases"] or len(set(baseline["cases"])) != len(baseline["cases"]):
        raise ValueError("Empty or duplicate benchmark inventory")
    if baseline["cases"] != candidate["cases"]:
        different = sorted(set(baseline["cases"]) ^ set(candidate["cases"]))
        raise ValueError(f"Benchmark inventory differs for {different}")
    for field in ("compiler", "profile", "workload", "hardware"):
        if not baseline[field] or baseline[field] != candidate[field]:
            raise ValueError(
                f"Different {field}. Use the same host, build settings, harness and lockfile"
            )

    cases = baseline["cases"]
    if case is None:
        return cases
    if case not in cases:
        raise ValueError(f"Unknown case {case}. Choose one of {', '.join(cases)}")
    return [case]


def measure(binary: Path, root: Path, case: str, trial: Path):
    trial.mkdir(parents=True)
    log = trial / "run.log"
    with log.open("w") as stream:
        process = subprocess.run(
            [binary, "--bench", "--exact", case],
            cwd=root / "benches",
            env=environment(trial),
            stdout=stream,
            stderr=subprocess.STDOUT,
            timeout=290,
        )
    if process.returncode:
        raise ValueError(f"{case} {binary.name} failed. Inspect {log}")


def collect(args):
    roots = {"baseline": args.baseline.resolve(), "candidate": args.candidate.resolve()}
    if args.results.exists():
        raise ValueError(f"Choose a new result directory instead of {args.results}")

    with tempfile.TemporaryDirectory() as temporary:
        binaries = {role: Path(temporary) / role for role in roots}
        builds = {role: build(root, binaries[role]) for role, root in roots.items()}
        cases = select(builds, args.case)
        manifest = {
            "order": ORDER,
            "builds": builds,
            "case": args.case,
            "require_gpu": args.require_gpu,
        }
        args.results.mkdir(parents=True)
        for index, case in enumerate(cases):
            for position, role in enumerate(ORDER):
                print(f"{case}  {position + 1}/4  {role}", flush=True)
                trial = args.results / str(index) / str(position)
                measure(binaries[role], roots[role], case, trial)

        save(args.results / "run.json", manifest)


def save(path: Path, value):
    path.write_text(json.dumps(value, indent=2, allow_nan=False) + "\n")


def read_case(folder: Path, case: str, require_gpu: bool) -> dict:
    try:
        trials = [read_trial(folder / str(i), case) for i in range(len(ORDER))]
        return compare_trials(trials, require_gpu)
    except (OSError, KeyError, TypeError, ValueError) as error:
        raise ValueError(f"Incomplete evidence for {case} in {folder}. {error}") from error


def show_findings(case: str, metrics: dict) -> int:
    failures = 0
    for name, metric in metrics.items():
        if metric["status"] == "unavailable":
            print(f"{case}  {name} unavailable")
        elif metric["status"] == "regression":
            failures += 1
            baseline = [round(v["value"], 4) for v in metric["baseline"]]
            candidate = [round(v["value"], 4) for v in metric["candidate"]]
            print(
                f"REGRESSION  {case}  {name}  baseline {baseline}  candidate {candidate}  "
                f"spread {metric['baseline_spread']:.4g}  limit {metric['limit']:.4g}"
            )
    return failures


def evaluate(results: Path, require_gpu: bool) -> int:
    metadata = json.loads((results / "run.json").read_text())
    if metadata["order"] != list(ORDER):
        raise ValueError("Expected baseline, candidate, candidate, baseline process order")
    cases = select(metadata["builds"], metadata["case"])
    require_gpu = require_gpu or metadata["require_gpu"]

    report = {}
    failures = 0
    for index, case in enumerate(cases):
        metrics = read_case(results / str(index), case, require_gpu)
        report[case] = metrics
        failures += show_findings(case, metrics)

    path = results / "comparison.json"
    save(path, report)
    print(f"Checked {len(cases)} cases, {failures} regressions. See {path}")
    return int(failures > 0)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run", help="compare two Kade source roots")
    run.add_argument("baseline", type=Path)
    run.add_argument("candidate", type=Path)
    run.add_argument("--case", help="one exact case from Criterion --list")
    replay = commands.add_parser("replay", help="check a previous run without rebuilding")
    for command in (run, replay):
        command.add_argument("results", type=Path)
        command.add_argument("--require-gpu", action="store_true")
    args = parser.parse_args(argv)

    try:
        if args.command == "run":
            collect(args)
        return evaluate(args.results, args.require_gpu)
    except (
        OSError, KeyError, TypeError, ValueError, OverflowError, subprocess.SubprocessError
    ) as error:
        print(f"Cannot compare desktop benchmarks. {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
