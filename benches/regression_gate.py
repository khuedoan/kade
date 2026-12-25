"""Compare two independent runs per revision without pooling iterations."""

from dataclasses import asdict

from benchmark_results import GPU_MEDIAN, Estimate, Trial

ORDER = ("baseline", "candidate", "candidate", "baseline")

# Criterion 0.8 uses a 1% relative noise threshold by default.
NOISE = 0.01


def compare_metric(baseline: list[Estimate], candidate: list[Estimate]) -> dict:
    low, high = sorted(value.value for value in baseline)
    spread = high - low
    resolution = max(value.resolution for value in baseline + candidate)

    limit = high + max(spread, high * NOISE, resolution)
    limit = max(limit, *(value.upper for value in baseline))
    failed = all(value.lower > limit for value in candidate)
    return {
        "baseline": [asdict(value) for value in baseline],
        "candidate": [asdict(value) for value in candidate],
        "baseline_spread": spread,
        "limit": limit,
        "status": "regression" if failed else "pass",
    }


def compare_trials(trials: list[Trial], require_gpu: bool) -> dict:
    if len(trials) != len(ORDER) or len({trial.samples for trial in trials}) != len(ORDER):
        raise ValueError("Need four independent trials. Do not copy a previous run")
    if len({len(trial.samples) for trial in trials}) != 1:
        raise ValueError("Criterion sample counts differ")

    results = {}
    for name in trials[0].metrics:
        values = [trial.metrics[name] for trial in trials]
        if all(value is None for value in values):
            if name == GPU_MEDIAN and require_gpu:
                raise ValueError("Missing GPU timings. Use a runner with GPU timestamps")
            results[name] = {"status": "unavailable"}
        elif None in values:
            raise ValueError(f"Inconsistent {name} support across trials")
        else:
            before, changed, repeated, after = values
            results[name] = compare_metric([before, after], [changed, repeated])

    return results
