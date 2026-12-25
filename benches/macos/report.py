"""Compare independent calibration cycles and report only matched responses."""

from collections import Counter, defaultdict
import csv
import json
from pathlib import Path
from string import hexdigits

from timeline import BUDGET, CLOCK_MARGIN, Trace, load_events, quantiles, require


CYCLES = (
    (("idle-key", "long-bar"), ("output", "short-bar"),
     ("typing", "long-bar"), ("slow-frame", "short-bar")),
    (("loaded-key", "long-bar"), ("live-output", "short-bar")),
    (("scroll", "history"), ("scroll", "bottom")),
    (("zoom", "zoom"), ("restore", "restore"), ("float", "float"), ("dock", "dock")),
    (("resize", "resize"), ("reverse", "reverse")),
    (("window-resize", "narrow"), ("window-resize", "full-size")),
    (("overview", "overview"), ("return", "return")),
)


def validate_script(steps, samples):
    expected = [
        (name, label, repeat == 0)
        for cycle in CYCLES
        for repeat in range(samples + 1)
        for name, label in cycle
    ]
    actual = [(s["action"], s["expected"], s["reference"]) for s in steps]
    require(actual == expected and samples > 0, "missing or out-of-order benchmark action")
    previous = 0
    for index, step in enumerate(steps, 1):
        require(step["id"] == index, "missing step ID")
        require(previous <= step["start"] <= step["end"] < step["settled"], "overlapping actions")
        if step["action"] == "slow-frame":
            require(step["end"] - step["start"] >= 24_000_000, "missing 24 ms stall")
        if step["action"] == "idle-key" and previous:
            require(step["start"] - previous >= 1_100_000_000, "missing 1.1 s idle interval")
        previous = step["settled"]


def calibrate(trace, steps):
    signatures = {}
    areas = {}
    for step in steps:
        if not step["reference"]:
            continue
        _, valid = inputs_for(trace, step)
        require(valid, f"calibration dispatch mismatch for {step['action']}")
        frames = [
            frame for frame in trace.interval(step)
            if (draw := trace.draw(frame)) and draw["start"] >= step["start"] - CLOCK_MARGIN
        ]
        require(frames, f"missing calibration frame for {step['action']}")
        frame = frames[-1]
        name = step["expected"]
        saved = signatures.setdefault(name, frame.signature)
        require(saved == frame.signature, f"unstable calibration of {name}")
        areas[name] = frame.probe["matches"]

    if "long-bar" in areas:
        short = areas.get("short-bar", 0)
        require(short > 0 and abs(areas["long-bar"] - 3 * short) <= 0.05 * short,
                "the content probe missed the terminal swatches")
    for cycle in CYCLES:
        for (_, left), (_, right) in zip(cycle, cycle[1:]):
            require(signatures[left] != signatures[right],
                    f"probe did not distinguish {left} from {right}")
    return signatures


def evidence(trace, frame, start):
    attempt = frame.attempt
    draw = trace.draw(frame)
    cpu = attempt["outcome"]
    gpu = frame.completion
    require(draw, "cannot associate a scene with a GPUI draw")
    record = {
        "attempt_id": frame.id,
        "scene_id": gpu["scene"],
        "probe_matches": frame.probe["matches"],
        "draw_start": draw["start"],
        "draw_end": draw["end"],
        "draw_ns": draw["end"] - draw["start"],
        "request": attempt["start"],
        "ready": attempt["ready"],
        "ready_ns": attempt["ready"] - attempt["start"],
        "commit": cpu["commit"],
        "submitted": attempt["end"],
        "cpu_ns": attempt["end"] - start,
        "gpu_start": gpu["gpu_start"],
        "gpu_end": gpu["gpu_end"],
        "gpu_callback": gpu["callback"],
    }
    acquired = trace.acquired.get(cpu["drawable"])
    if acquired:
        record["background"] = acquired["background"]
        record["acquire_ns"] = acquired["end"] - acquired["start"]
    if gpu["gpu_start"] and gpu["gpu_end"]:
        record["gpu_ns"] = gpu["gpu_end"] - gpu["gpu_start"]
    return record


def inputs_for(trace, step):
    inputs = [
        i for i in trace.inputs
        if step["start"] - CLOCK_MARGIN <= i["start"] < step["settled"] - CLOCK_MARGIN
    ]
    if any(i["end"] > step["end"] + CLOCK_MARGIN for i in inputs):
        return inputs, False

    action = step["action"]
    if action in ("output", "slow-frame", "live-output", "window-resize"):
        return inputs, not inputs

    if action in ("resize", "reverse"):
        expected = ["mouse_move"] * (3 if action == "reverse" else 1)
    elif action == "scroll":
        expected = ["scroll"]
    else:
        expected = ["key_down", "key_up"]

    return inputs, [i["kind"] for i in inputs] == expected


def observe(trace, step, expected):
    inputs, valid = inputs_for(trace, step)
    frames = trace.interval(step)
    start = inputs[-1 if step["action"] == "reverse" else 0]["start"] if inputs else step["start"]
    measured = {
        **step,
        "dispatch_ids": [i["id"] for i in inputs],
        "dispatch": start,
        "dispatch_end": inputs[-1]["end"] if inputs else step["end"],
        "combined": 0,
        "deferred": sum(f.attempt["outcome"]["status"] == "deferred" for f in frames),
        "discarded": sum(f.attempt["outcome"]["status"] == "discarded" for f in frames),
        "skipped": sum(f.skipped for f in frames),
        "missing_feedback": sum(
            f.attempt["outcome"]["status"] == "submitted" and not f.feedback for f in frames
        ),
    }
    if not valid:
        return {**measured, "status": "dispatch-mismatch"}

    target = [
        f for f in frames if f.signature == expected
        and (draw := trace.draw(f)) and draw["start"] >= start
    ]
    shown = [f for f in target if f.shown and f.shown < step["settled"]]
    first = min(shown, key=lambda f: f.shown, default=None)
    if target:
        measured.update(evidence(trace, first or target[0], start))
        measured["first_submit_ns"] = target[0].attempt["end"] - start
    if step["action"] == "reverse" and target:
        measured["combined"] = sum(
            not any(i["start"] <= stamp < following["start"] for stamp in trace.starts)
            for i, following in zip(inputs, inputs[1:])
        )

    schedule = trace.refreshes.response(start, first.shown if first else None)
    if "first_tick" in schedule:
        measured.update(first_tick=schedule["first_tick"], interval_ns=schedule["interval_ns"])
    status = verify(trace, measured, expected, frames, target, first)
    if status == "confirmed":
        measured["presented"] = first.shown
        measured["response_ns"] = first.shown - start
        measured.update(schedule)

    measured["status"] = status
    return measured


def verify(trace, measured, expected, frames, target, first):
    start, settled = measured["dispatch"], measured["settled"]
    baseline = trace.baseline(start)
    visible = trace.presentations(start, settled)

    if any(f.signature not in (None, baseline, expected) for f in visible):
        return "wrong-content"
    if not target:
        return "wrong-content" if any(f.probe for f in frames) else "no-frame"
    if trace.through < settled:
        return "incomplete"
    if not first:
        return "zero-timestamp" if all(f.skipped for f in target) else "unverified"

    if any(f.shown > first.shown and f.signature not in (None, expected) for f in visible):
        return "stale"
    if any(not f.probe for f in visible):
        return "unverified"
    if any(f.shown < first.shown and f.signature == expected for f in visible):
        return "uncertain-first"

    # A zero timestamp does not prove absence from the window. Missing
    # feedback can hide an earlier response or a later content regression.
    for frame in frames:
        if frame.shown or frame.attempt["outcome"]["status"] != "submitted":
            continue
        if frame.id < first.id and frame.signature != baseline:
            return "uncertain-first"
        if frame.id > first.id and frame.signature != expected:
            return "unverified"

    if baseline is None:
        return "no-baseline"
    if baseline == expected:
        return "unchanged"
    return "confirmed"


def summarize(results):
    confirmed = [r for r in results if r["status"] == "confirmed"]
    timed = [r for r in confirmed if "missed_refreshes" in r]

    def next_at(hz):
        return sum(
            r["missed_refreshes"] == 0 and abs(r["interval_ns"] - 1_000_000_000 / hz) <= CLOCK_MARGIN
            for r in timed
        )

    metrics = ("draw_ns", "ready_ns", "acquire_ns", "gpu_ns", "cpu_ns", "response_ns")
    return {
        "samples": len(results),
        "statuses": dict(Counter(r["status"] for r in results)),
        "combined_moves": sum(r["combined"] for r in results),
        "skipped_drawables": sum(r["skipped"] for r in results),
        "no_submission_by_budget": sum(
            r.get("first_submit_ns", BUDGET + 1) > BUDGET for r in results
        ),
        "confirmed_over_budget": sum(r["response_ns"] > BUDGET for r in confirmed),
        "next_refresh": sum(r["missed_refreshes"] == 0 for r in timed),
        "late": sum(r["missed_refreshes"] > 0 for r in timed),
        "missed_refreshes": sum(r["missed_refreshes"] for r in timed),
        "unverified_refresh": len(results) - len(timed),
        "120hz_next_refresh": next_at(120),
        "240hz_next_refresh": next_at(240),
        "draw_over_budget": sum(r["draw_ns"] > BUDGET for r in results if "draw_ns" in r),
        "unverified_draw": sum("draw_ns" not in r for r in results),
        **{key: quantiles([r[key] for r in results if key in r]) for key in metrics},
    }


def analyze(folder: Path):
    configuration = json.loads((folder / "steps.json").read_text())
    trace = Trace(load_events(folder / "trace.jsonl"))
    steps = configuration["steps"]
    validate_script(steps, configuration["samples"])

    signatures = calibrate(trace, steps)
    observations = [
        observe(trace, step, signatures[step["expected"]]) for step in steps if not step["reference"]
    ]
    require(observations, "no measured actions")
    per_action = defaultdict(list)
    for observation in observations:
        per_action[observation["action"]].append(observation)
    report = {
        "scale": configuration["scale"],
        "trace": trace.counts(),
        "overall": summarize(observations),
        "without_deliberate_stall": summarize([r for r in observations if r["action"] != "slow-frame"]),
        "actions": {key: summarize(rows) for key, rows in per_action.items()},
    }

    if (folder / "build.json").exists():
        build = json.loads((folder / "build.json").read_text())
        validate_build(build, configuration, report["trace"])
        report["build"] = build
        if build["observer"]:
            report["window"] = observe_window(folder, observations)

    keys = dict.fromkeys(key for observation in observations for key in observation)
    with (folder / "samples.csv").open("w", newline="") as output:
        writer = csv.DictWriter(output, fieldnames=keys)
        writer.writeheader()
        writer.writerows(observations)
    (folder / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    return report


def validate_build(build, configuration, trace):
    require(build["scale"] == configuration["scale"], "wrong --scale for this display")
    require(build["samples"] == configuration["samples"], "incomplete run")
    require(trace["maximum_drawables"] == [build["drawables"]], "unexpected buffer count")

    requested_worker = build["acquisition"] != "synchronous"
    used_worker = trace["background_acquisitions"] > 0
    require(requested_worker == used_worker,
            f"{build['acquisition']} mode used {trace['background_acquisitions']} worker acquisitions")


def observe_window(folder, rows):
    # A ScreenCaptureKit sample can precede the Metal timestamp. This is
    # independent evidence of window content, never a substitute for scanout.
    targets = {row["scene_id"]: row for row in rows if "scene_id" in row}
    seen = set()
    with (folder / "window.csv").open() as stream:
        for sample in csv.DictReader(stream):
            scene = int(sample["scene"])
            stamp = int(sample["display_ns"])
            if not scene or not stamp:
                continue
            seen.add(scene)
            row = targets.get(scene)
            if not row or not row["dispatch"] <= stamp < row["settled"]:
                continue

            ready = row["gpu_end"] or row["gpu_start"] or row["commit"]
            require(ready <= stamp + CLOCK_MARGIN, f"scene {scene} seen before rendering")
            require(stamp <= int(sample["callback_ns"]) + CLOCK_MARGIN,
                    f"scene {scene} timestamp follows screen capture callback")
            green = int(sample["green"])
            if row["expected"] in ("long-bar", "short-bar"):
                require(green == row["probe_matches"],
                        f"scene {scene} swatch has {green} green pixels, expected {row['probe_matches']}")
            elapsed = stamp - row["dispatch"]
            if "window_ns" not in row or elapsed < row["window_ns"]:
                row.update(window_ns=elapsed, window_green=green)

    matched = [row for row in rows if "window_ns" in row]
    require(matched, "no measured action decoded by ScreenCaptureKit")
    return {
        "marked_scenes": len(seen),
        "matched": len(matched),
        "unverified": len(rows) - len(matched),
        "zero_timestamp_seen": sum(row["status"] == "zero-timestamp" for row in matched),
    }


def require_identity(build):
    require(isinstance(build, dict), "physical acceptance requires build.json")
    for field in ("model", "platform", "rustc"):
        value = build.get(field)
        require(isinstance(value, str) and value.strip(), f"missing {field} in build.json")

    # Git supports both SHA-1 and SHA-256 object IDs. The binary uses SHA-256.
    for field, lengths in (("revision", (40, 64)), ("sha256", (64,))):
        value = build.get(field)
        require(
            isinstance(value, str) and len(value) in lengths and all(c in hexdigits for c in value),
            f"invalid {field} in build.json",
        )


def check_delivery(report, *, physical_hz=None):
    rows = report["without_deliberate_stall"]
    invalid = {"wrong-content", "stale", "dispatch-mismatch", "no-frame", "incomplete"}
    require(not invalid.intersection(rows["statuses"]), f"invalid response {rows['statuses']}")
    stall = report["actions"]["slow-frame"]
    require(not invalid.intersection(stall["statuses"]),
            f"invalid stall response {stall['statuses']}")
    require(stall["no_submission_by_budget"] == stall["samples"], "missed the injected stall")
    if physical_hz is not None:
        require(physical_hz in (120, 240), "unsupported display rate")
        require_identity(report.get("build"))
        verified = rows[f"{physical_hz}hz_next_refresh"]
        require(verified == rows["samples"] > 0,
                f"verified {verified}/{rows['samples']} next-refresh responses at {physical_hz} Hz"
                f" ({rows['late']} late, {rows['unverified_refresh']} unverified)")
