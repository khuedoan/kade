"""Read one isolated Criterion 0.8 run and the matching GPUI frame report."""

import json
import math
import re
import statistics
from dataclasses import dataclass
from pathlib import Path

GPU_MEDIAN = "GPU p50 (ms)"


@dataclass(frozen=True)
class Estimate:
    value: float
    lower: float
    upper: float
    resolution: float = 0

    @classmethod
    def observed(cls, value: float, resolution: float = 0):
        # GPUI reports a single statistic per process without confidence bounds.
        return cls(value, value, value, resolution)


@dataclass(frozen=True)
class Trial:
    samples: tuple[float, ...]
    metrics: dict[str, Estimate | None]


def positive(value: float, name: str) -> float:
    if type(value) not in (int, float) or not math.isfinite(value) or value <= 0:
        raise ValueError(f"Expected a positive finite {name}, got {value!r}")
    return value


def criterion(directory: Path, case: str) -> tuple[tuple[float, ...], Estimate]:
    def read(name):
        return json.loads((directory / f"{name}.json").read_text())

    actual = read("benchmark")["full_id"]
    if actual != case:
        raise ValueError(f"Expected {case}, found {actual}")

    raw = read("sample")
    iterations, times = raw["iters"], raw["times"]
    # Criterion's --quick can leave just two samples. A normal run requires ten.
    if len(iterations) < 10 or len(iterations) != len(times):
        raise ValueError("Missing Criterion samples. Use a full release run without --quick")
    samples = tuple(
        positive(time, "elapsed time") / positive(count, "iteration count")
        for count, time in zip(iterations, times)
    )

    estimate = read("estimates")["median"]
    interval = estimate["confidence_interval"]
    median = statistics.median(samples)
    low = positive(interval["lower_bound"], "lower bound")
    high = positive(interval["upper_bound"], "upper bound")
    if (
        interval["confidence_level"] != 0.95
        or not low <= median <= high
        or not math.isclose(median, estimate["point_estimate"])
    ):
        raise ValueError("Criterion median or 95% interval disagrees with the samples")

    return samples, Estimate(median / 1e6, low / 1e6, high / 1e6)


def histogram(report: str, name: str) -> dict[str, str] | None:
    heading = f"  {name}:\n"
    if heading not in report:
        return None
    if report.count(heading) != 1:
        raise ValueError(f"Duplicate GPUI histogram {name}")

    fields = {}
    for line in report.split(heading, 1)[1].splitlines():
        if not line.startswith("    "):
            break
        label, value = line.strip().split(": ", 1)
        if label in fields:
            raise ValueError(f"Duplicate GPUI measurement {name} {label}")
        fields[label] = value
    positive(int(fields["samples"]), f"{name} sample count")
    return fields


def milliseconds(text: str) -> Estimate:
    if not text.endswith("ms"):
        raise ValueError(f"Expected a GPUI time in milliseconds, got {text!r}")
    return Estimate.observed(positive(float(text[:-2]), "frame time"), 0.001)


def counter(report: str, name: str) -> Estimate | None:
    prefix = f"  foreground {name} per iteration: median "
    if prefix not in report:
        return None
    if report.count(prefix) != 1:
        raise ValueError(f"Duplicate GPUI counter {name}")

    value = report.split(prefix, 1)[1].split(" (", 1)[0]
    match = re.fullmatch(rf"([0-9.]+) ([KMG] )?{name}", value)
    if not match:
        raise ValueError(f"Invalid {name} counter {value!r}")

    scale = {None: 1, "K ": 1e3, "M ": 1e6, "G ": 1e9}[match[2]]
    return Estimate.observed(positive(float(match[1]), name) * scale, scale / 1000)


def read_trial(directory: Path, case: str) -> Trial:
    results = list(directory.rglob("new/benchmark.json"))
    if len(results) != 1:
        raise ValueError(f"Expected one Criterion result, found {len(results)}")
    samples, wall = criterion(results[0].parent, case)

    report = (directory / "run.log").read_text()
    names = re.findall(r"^GPUI bench report .*: (.+)$", report, re.MULTILINE)
    if names != [case]:
        raise ValueError(f"Missing or mismatched GPUI report for {case}")

    draw = histogram(report, "window draw")
    allocations = counter(report, "allocations")
    if draw is None or allocations is None:
        raise ValueError("GPUI must record window draws and foreground allocations")
    gpu = histogram(report, "GPU frame time")
    overruns = int(draw["frame budget overruns total"])
    if overruns < 0:
        raise ValueError("Negative frame budget overrun count")

    per_thousand = 1000 / int(draw["samples"])
    metrics = {
        "wall median (ms)": wall,
        "draw p95 (ms)": milliseconds(draw["p95"]),
        "overruns per 1000 draws": Estimate.observed(overruns * per_thousand, per_thousand),
        "foreground allocations": allocations,
        "foreground instructions": counter(report, "instructions"),
        GPU_MEDIAN: milliseconds(gpu["p50"]) if gpu else None,
    }
    return Trial(samples, metrics)
