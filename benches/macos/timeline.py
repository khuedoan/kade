"""Match one marked Kade window to the earliest proven presentation of each response."""

from bisect import bisect_left, bisect_right
from collections import Counter, defaultdict
from dataclasses import dataclass
import json
from math import ceil
from statistics import median

BUDGET = 1_000_000_000 / 240
CLOCK_MARGIN = 100_000


def require(condition, message):
    if not condition:
        raise ValueError(message)


def quantiles(values):
    if not values:
        return None

    ordered = sorted(values)
    return dict(
        count=len(values),
        median=median(values),
        p95=ordered[ceil(0.95 * len(values)) - 1],
        p99=ordered[ceil(0.99 * len(values)) - 1],
        worst=ordered[-1],
    )


def indexed(items, key):
    result = {}
    for item in items:
        value = item[key]
        require(value not in result, f"duplicate {key} {value}")
        result[value] = item
    return result


def load_events(path):
    # AppKit can terminate the process in the middle of the last flush.
    data = path.read_bytes()
    complete = data.rpartition(b"\n")[0]
    return [json.loads(line) for line in complete.splitlines()]


class Refreshes:
    """Use observed ticks even when the app submitted nothing."""

    def __init__(self, samples):
        self.ticks = sorted(
            (s["previous"], s["target"])
            for s in samples
            if s["previous"] and s["target"]
        )
        self.times = [time for time, _ in self.ticks]

    def response(self, dispatch, shown):
        first = bisect_right(self.times, dispatch)
        if not 0 < first < len(self.times):
            return {}

        before, _ = self.ticks[first - 1]
        next_tick = self.times[first]
        if min(dispatch - before, next_tick - dispatch) <= CLOCK_MARGIN:
            return {}

        if not self.contiguous(first):
            return {}

        result = {"first_tick": next_tick, "interval_ns": next_tick - before}
        if shown is None:
            return result

        last = bisect_left(self.times, shown - CLOCK_MARGIN)
        if last < first or last >= len(self.times):
            return result
        if abs(self.times[last] - shown) > CLOCK_MARGIN:
            return result
        if not all(self.contiguous(i) for i in range(first, last + 1)):
            return result

        return {**result, "missed_refreshes": last - first}

    def contiguous(self, index):
        actual = self.times[index]
        previous, target = self.ticks[index - 1]
        return previous < actual and abs(actual - target) <= CLOCK_MARGIN


@dataclass
class Frame:
    attempt: dict
    completion: dict | None
    feedback: dict | None

    @property
    def id(self):
        return self.attempt["id"]

    @property
    def probe(self):
        if self.completion and self.completion["success"] and self.completion["scene"]:
            return self.completion["probe"]
        return None

    @property
    def signature(self):
        return self.probe["signature"] if self.probe else None

    @property
    def shown(self):
        if self.feedback and self.feedback["phase"] == "presented":
            return self.feedback["at"]
        return None

    @property
    def skipped(self):
        return bool(self.feedback and self.feedback["phase"] == "skipped")


class Trace:
    def __init__(self, events):
        groups = defaultdict(list)
        for event in events:
            if event["event"] == "lost":
                require(not event["count"], "GPUI journal overflow")
            groups[event.get("phase", event["event"])].append(event)

        self.inputs = groups["input"]
        ids = [i["id"] for i in self.inputs]
        require(ids == list(range(1, len(ids) + 1)), "missing or reordered dispatch")
        require(all(i["start"] <= i["end"] for i in self.inputs), "invalid dispatch interval")
        require(all(a["start"] <= b["start"] for a, b in zip(self.inputs, self.inputs[1:])),
                "out-of-order dispatch times")
        self.draws = sorted(groups["draw"], key=lambda d: d["start"])
        require(all(d["start"] <= d["end"] for d in self.draws), "invalid draw interval")
        self.starts = [d["start"] for d in self.draws]
        self.paints = indexed(groups["scene"], "id")
        for expected, scene in enumerate(self.paints, 1):
            require(scene == expected, f"missing or reordered scene {expected}")

        require(all(a["start"] <= a["end"] for a in groups["acquire"]), "invalid drawable interval")
        self.acquired = indexed((a for a in groups["acquire"] if a["drawable"] is not None), "drawable")
        self.refreshes = Refreshes(groups["refresh"])
        self.through = max((e["through"] for e in groups["flushed"]), default=0)
        self.failed_acquisitions = sum(a["drawable"] is None for a in groups["acquire"])

        attempts = indexed(groups["attempt"], "id")
        completed = indexed(groups["completed"], "id")
        feedback = indexed(groups["presented"] + groups["skipped"], "id")
        self.frames = []
        for key, attempt in sorted(attempts.items()):
            expected = len(self.frames) + 1
            require(key == expected, f"missing Metal attempt {expected}")
            frame = Frame(attempt, completed.pop(key, None), feedback.pop(key, None))
            self.validate(frame)
            self.frames.append(frame)

        require(not completed and not feedback, "orphan Metal feedback")
        self.visible = sorted(
            (f for f in self.frames if f.shown), key=lambda f: f.shown
        )
        self.times = [f.shown for f in self.visible]
        for left, right in zip(self.visible, self.visible[1:]):
            if right.shown - left.shown <= CLOCK_MARGIN and left.probe and right.probe:
                require(left.signature == right.signature,
                        f"conflicting presentations {left.id} and {right.id}")

    def validate(self, frame):
        attempt = frame.attempt
        result = attempt["outcome"]
        if result["status"] != "submitted":
            require(not frame.completion and not frame.feedback, "feedback for an unsubmitted attempt")
            return

        start, ready, end = attempt["start"], attempt["ready"], attempt["end"]
        commit = result["commit"]
        require(ready and start <= ready <= commit <= end, "invalid submission interval")
        acquired = self.acquired.get(result["drawable"])
        if acquired:
            require(acquired["end"] <= ready, "drawable acquired after use")

        if frame.completion:
            gpu = frame.completion
            require(commit <= gpu["callback"], "GPU callback precedes commit")
            for stamp in (gpu["gpu_start"], gpu["gpu_end"]):
                if not stamp:
                    continue
                require(commit <= stamp + CLOCK_MARGIN, "GPU work precedes commit")
                require(stamp <= gpu["callback"] + CLOCK_MARGIN, "late GPU completion")
                if frame.shown:
                    require(stamp <= frame.shown + CLOCK_MARGIN, "presentation precedes GPU work")
            if gpu["gpu_start"] and gpu["gpu_end"]:
                require(gpu["gpu_start"] <= gpu["gpu_end"], "invalid GPU interval")

        if frame.shown:
            require(commit <= frame.shown, "presentation precedes commit")
            require(frame.shown <= frame.feedback["callback"] + CLOCK_MARGIN,
                    "presentation follows feedback")
        if frame.probe:
            paint = self.paints.get(frame.completion["scene"])
            require(paint and paint["at"] <= start, "missing or late paint")
            if draw := self.draw(frame):
                require(draw["end"] <= start, "draw ends after Metal request")

    def draw(self, frame):
        if not frame.probe:
            return None
        paint = self.paints[frame.completion["scene"]]["at"]
        index = bisect_right(self.starts, paint) - 1
        if index < 0 or self.draws[index]["end"] < paint:
            return None
        return self.draws[index]

    def baseline(self, start):
        index = bisect_left(self.times, start) - 1
        if index < 0:
            return None

        last = self.visible[index]
        # A zero timestamp can occur even for an image seen in the window
        # stream. Do not assume the last timed frame remained on screen.
        for frame in self.frames:
            if frame.id <= last.id or frame.attempt["start"] >= start:
                continue
            if (not frame.shown and frame.attempt["outcome"]["status"] == "submitted"
                    and frame.signature != last.signature):
                return None
        return last.signature

    def presentations(self, start, settled):
        return self.visible[bisect_left(self.times, start):bisect_left(self.times, settled)]

    def interval(self, step):
        first, last = step["start"], step["settled"]
        return [f for f in self.frames if first <= f.attempt["start"] < last]

    def counts(self):
        attempted = Counter(f.attempt["outcome"]["status"] for f in self.frames)
        submissions = [f for f in self.frames if f.attempt["outcome"]["status"] == "submitted"]
        return dict(
            attempts=len(self.frames),
            **attempted,
            presented=len(self.visible),
            unused_acquisitions=len(set(self.acquired) - {
                f.attempt["outcome"]["drawable"] for f in submissions
            }),
            acquisition=quantiles([a["end"] - a["start"] for a in self.acquired.values()]),
            background_acquisitions=sum(a["background"] for a in self.acquired.values()),
            skipped=sum(f.skipped for f in submissions),
            failed_acquisitions=self.failed_acquisitions,
            missing_presentation_time=sum(not f.skipped and not f.shown for f in submissions),
            missing_gpu_time=sum(
                not f.completion or not f.completion["gpu_start"] or not f.completion["gpu_end"]
                for f in submissions
            ),
            missing_probe=sum(not f.probe for f in submissions),
            missing_drawable=sum(
                f.attempt["outcome"]["drawable"] not in self.acquired for f in submissions
            ),
            maximum_drawables=sorted({f.attempt["outcome"]["maximum_drawables"] for f in submissions}),
            refresh_callbacks=len(self.refreshes.ticks),
            dispatches=len(self.inputs),
        )
