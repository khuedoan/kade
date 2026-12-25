"""Adversarial traces have known dispatch and scanout times. No GUI is required."""

import csv
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from report import CYCLES, calibrate, check_delivery, observe, summarize, validate_script
from report import observe_window, validate_build
from timeline import Trace

TICK = 4_166_667


def sample(phase, **properties):
    return {"event": "metal", "phase": phase, **properties}


def submission(number, start, signature, at):
    events = [
        {"event": "draw", "start": start, "end": start + 200},
        {"event": "scene", "id": number, "at": start + 150},
        sample("attempt", id=number, start=start + 300, ready=start + 350, end=start + 500,
               outcome=dict(status="submitted", commit=start + 450, drawable=number)),
        sample("completed", id=number, success=True, scene=number, gpu_start=start + 600,
               gpu_end=start + 700, callback=start + 800, probe=dict(signature=signature, matches=0)),
    ]
    if at is None:
        events.append(sample("skipped", id=number))
    else:
        events.append(sample("presented", id=number, at=at, callback=at + 100))
    return events


def response(*frames, action="typing", gap=None, through=None, tick=TICK):
    if through is None:
        through = tick * 7
    events = [sample("refresh", previous=n*tick, target=(n+1)*tick) for n in range(1, 8) if n != gap]
    events.extend(submission(1, 1000, "initial", tick))
    kinds = ["mouse_move"] * 3 if action == "reverse" else ["key_down", "key_up"]
    start = tick + 500_000
    for index, kind in enumerate(kinds, 1):
        events.append(dict(event="input", id=index, kind=kind,
                           start=start + index * 2, end=start + index * 2 + 1))
    for frame in frames:
        events.extend(frame)
    events.append(dict(event="flushed", through=through))
    step = dict(start=start, end=start+100, action=action, settled=tick*6)
    return observe(Trace(events), step, "wanted")


def measured_run(row):
    stall = {"no_submission_by_budget": 1, "samples": 1, "statuses": {"confirmed": 1}}
    return {
        "build": dict(
            revision="a" * 40, sha256="b" * 64, model="test", platform="macOS", rustc="test",
        ),
        "without_deliberate_stall": summarize([row]),
        "actions": {"slow-frame": stall},
    }


def acceptance(row):
    check_delivery(measured_run(row), physical_hz=240)


class Delivery(unittest.TestCase):
    def test_matching_response_in_first_refresh(self):
        row = response(submission(2, 6_000_000, "wanted", 2*TICK))
        self.assertEqual(row["missed_refreshes"], 0)
        acceptance(row)

    def test_physical_120hz_and_software_budget_are_independent(self):
        tick = 8_333_333
        row = response(submission(2, 14_000_000, "wanted", 2 * tick), tick=tick)
        report = measured_run(row)
        normal = report["without_deliberate_stall"]
        self.assertEqual(normal["120hz_next_refresh"], 1)
        self.assertEqual(normal["no_submission_by_budget"], 1)
        self.assertEqual(normal["draw_over_budget"], 0)
        self.assertEqual(normal["confirmed_over_budget"], 1)
        check_delivery(report, physical_hz=120)

        with self.assertRaisesRegex(ValueError, "0/1.*240 Hz"):
            check_delivery(report, physical_hz=240)

    def test_a_wrong_cadence_gap_or_late_frame_fails_120hz_acceptance(self):
        tick = 8_333_333
        for row in [
            response(submission(2, 6_000_000, "wanted", 2 * TICK)),
            response(submission(2, 9_000_000, "wanted", 2 * tick), tick=tick, gap=2),
            response(submission(2, 9_000_000, "wanted", 3 * tick), tick=tick),
            response(submission(2, 9_000_000, "wanted", None), tick=tick),
        ]:
            with self.subTest(row=row), self.assertRaisesRegex(ValueError, "0/1.*120 Hz"):
                check_delivery(measured_run(row), physical_hz=120)

    def test_anonymous_traces_are_diagnostic_only(self):
        report = measured_run(response(submission(2, 6_000_000, "wanted", 2*TICK)))
        del report["build"]
        check_delivery(report)
        with self.assertRaisesRegex(ValueError, "build.json"):
            check_delivery(report, physical_hz=240)

    def test_physical_acceptance_identifies_the_executable_and_machine(self):
        row = response(submission(2, 6_000_000, "wanted", 2*TICK))
        for field, value in (
            ("revision", "a" * 7), ("sha256", "z" * 64),
            ("model", ""), ("platform", " "), ("rustc", None),
        ):
            with self.subTest(field=field):
                report = measured_run(row)
                report["build"][field] = value
                with self.assertRaisesRegex(ValueError, field):
                    check_delivery(report, physical_hz=240)

    def test_deferred_retry_keeps_its_original_scene(self):
        initial = submission(2, 5_000_000, "wanted", 3*TICK)[:2]
        retry = submission(3, 10_000_000, "wanted", 3*TICK)[2:]
        retry[1]["scene"] = 2
        row = response(initial, [sample("attempt", id=2, start=5_000_300,
                                        outcome=dict(status="deferred"))], retry)
        self.assertEqual(row["deferred"], 1)
        self.assertEqual(row["draw_start"], 5_000_000)
        self.assertEqual(row["missed_refreshes"], 1)
        with self.assertRaisesRegex(ValueError, "0/1"):
            acceptance(row)

    def test_no_attempt_is_a_miss(self):
        row = response()
        self.assertEqual(row["status"], "no-frame")
        self.assertEqual(summarize([row])["no_submission_by_budget"], 1)
        with self.assertRaisesRegex(ValueError, "no-frame"):
            acceptance(row)

    def test_unrelated_terminal_output_cannot_prove_a_key(self):
        row = response(submission(2, 6_000_000, "other", 2*TICK))
        self.assertEqual(row["status"], "wrong-content")

    def test_late_stale_frame_even_if_correct_again_at_settle(self):
        row = response(
            submission(2, 6_000_000, "wanted", 2*TICK),
            submission(3, 10_000_000, "initial", 3*TICK),
            submission(4, 14_000_000, "wanted", 4*TICK),
        )
        self.assertEqual(row["status"], "stale")
        with self.assertRaisesRegex(ValueError, "stale"):
            acceptance(row)

    def test_same_refresh_cannot_show_two_different_results(self):
        for previous, following, offset in (
            ("initial", "wanted", 0),
            ("wanted", "initial", 0),
            ("wanted", "initial", -1),
        ):
            first = submission(2, 5_000_000, previous, 2*TICK)
            other = submission(3, 6_000_000, following, 2*TICK + offset)
            with self.subTest(previous=previous, offset=offset):
                with self.assertRaisesRegex(ValueError, "conflicting"):
                    response(first, other)

        repeat = submission(2, 5_000_000, "wanted", 2*TICK)
        same = submission(3, 6_000_000, "wanted", 2*TICK)
        acceptance(response(repeat, same))

    def test_missing_refresh_or_clock_proof_cannot_pass(self):
        frame = submission(2, 6_000_000, "wanted", 2*TICK)
        rows = [
            response(frame, gap=2),
            response(frame, through=TICK),
            response(frame[:-1]),
            response(submission(2, 6_000_000, "wanted", None)),
            response(submission(2, 6_000_000, "wanted", None),
                     submission(3, 10_000_000, "wanted", 3*TICK)),
        ]
        for row in rows:
            with self.subTest(status=row["status"]):
                self.assertNotIn("missed_refreshes", row)
                with self.assertRaisesRegex(ValueError, "0/1|incomplete"):
                    acceptance(row)

    def test_last_move_in_a_reversal(self):
        row = response(submission(2, 6_000_000, "wanted", 2*TICK), action="reverse")
        self.assertEqual(row["combined"], 2)
        self.assertEqual(row["dispatch"], TICK + 500_006)
        acceptance(row)

    def test_input_while_waiting_cannot_trigger_a_passing_frame(self):
        extra = dict(event="input", id=3, kind="key_down", start=5_000_000, end=5_000_300)
        row = response([extra], submission(2, 6_000_000, "wanted", 2*TICK))
        self.assertEqual(row["status"], "dispatch-mismatch")

    def test_partial_trace_after_correct_frame_is_incomplete(self):
        row = response(submission(2, 6_000_000, "wanted", 2*TICK), through=3*TICK)
        self.assertEqual(row["status"], "incomplete")

    def test_old_draw_at_a_later_refresh_is_stale(self):
        waiting = submission(2, 2_000_000, "initial", 3*TICK)
        current = submission(3, 6_000_000, "wanted", 2*TICK)
        row = response(waiting, current)
        self.assertEqual(row["status"], "stale")

    def test_missing_late_evidence_cannot_hide_a_flash(self):
        current = submission(2, 6_000_000, "wanted", 2*TICK)
        stale = submission(3, 10_000_000, "initial", 3*TICK)
        missing = submission(3, 10_000_000, "initial", 3*TICK)
        missing[-2]["probe"] = None

        for frame in [missing, stale[:-1], submission(3, 10_000_000, "initial", None)]:
            with self.subTest(frame=frame[-1]["phase"]):
                row = response(current, frame)
                with self.assertRaisesRegex(ValueError, "0/1"):
                    acceptance(row)

    def test_impossible_gpu_and_callback_times(self):
        for field, value in [("gpu_end", 9_000_000), ("callback", 4_000_000)]:
            frame = submission(2, 6_000_000, "wanted", 2*TICK)
            frame[-2][field] = value
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "GPU"):
                response(frame)

    def test_each_available_gpu_timestamp_must_fit(self):
        for field in ("gpu_start", "gpu_end"):
            for stamp in (1, 11_000_000):
                frame = submission(2, 6_000_000, "wanted", 2*TICK)
                gpu = frame[-2]
                gpu.update(gpu_start=None, gpu_end=None, callback=12_000_000)
                gpu[field] = stamp
                with self.subTest(field=field, stamp=stamp), self.assertRaisesRegex(ValueError, "GPU"):
                    response(frame)

            frame = submission(2, 6_000_000, "wanted", 2*TICK)
            frame[-2][field] = None
            row = response(frame)
            self.assertNotIn("gpu_ns", row)
            acceptance(row)

    def test_callback_must_follow_commit_without_gpu_times(self):
        frame = submission(2, 6_000_000, "wanted", 2*TICK)
        frame[-2].update(gpu_start=None, gpu_end=None, callback=1)
        with self.assertRaisesRegex(ValueError, "GPU callback"):
            response(frame)

    def test_draw_and_drawable_must_be_ready_for_submission(self):
        frame = submission(2, 6_000_000, "wanted", 2*TICK)
        frame[0]["end"] = 12_000_000
        with self.subTest(phase="draw"), self.assertRaisesRegex(ValueError, "draw"):
            response(frame)

        frame = submission(2, 6_000_000, "wanted", 2*TICK)
        for start, end in ((6_000_320, 6_000_310), (6_000_300, 6_000_500)):
            acquired = sample("acquire", drawable=2, start=start, end=end, background=False)
            with self.subTest(end=end), self.assertRaisesRegex(ValueError, "drawable"):
                response([acquired], frame)

        acquired = sample("acquire", drawable=2, start=300, end=350, background=True)
        acceptance(response([acquired], frame))

    def test_presentation_must_precede_its_callback(self):
        frame = submission(2, 6_000_000, "wanted", 2*TICK)
        frame[-1]["callback"] = 7_000_000
        with self.assertRaisesRegex(ValueError, "feedback"):
            response(frame)

    def test_calibration_needs_a_real_action(self):
        step = dict(start=100, end=200, settled=TICK*3, action="typing", reference=True)
        trace = Trace(submission(1, 6_000_000, "wanted", 2*TICK))
        with self.assertRaisesRegex(ValueError, "calibration dispatch"):
            calibrate(trace, [step])

    def test_slow_frame_needs_a_real_submission(self):
        valid = response(submission(2, 6_000_000, "wanted", 2*TICK))
        report = {
            "without_deliberate_stall": summarize([valid]),
            "actions": {"slow-frame": summarize([response()])},
        }
        with self.assertRaisesRegex(ValueError, "stall"):
            check_delivery(report, physical_hz=240)

    def test_a_whole_frame_cannot_disappear_between_two_good_ones(self):
        frame = submission(3, 6_000_000, "wanted", 2*TICK)
        with self.assertRaisesRegex(ValueError, "scene 2"):
            response(frame)

        frame[1]["id"] = 2
        frame[3]["scene"] = 2
        with self.assertRaisesRegex(ValueError, "attempt 2"):
            response(frame)

    def test_duplicate_or_missing_input_id(self):
        for ids in ([1, 3], [1, 1], [2, 1]):
            with self.assertRaisesRegex(ValueError, "dispatch"):
                Trace([dict(event="input", id=i) for i in ids])

    def test_entire_missing_action_is_not_a_shorter_workload(self):
        expected = [
            (name, label, reference)
            for cycle in CYCLES
            for reference in (True, False)
            for name, label in cycle
        ]
        steps = []
        for i, (name, label, ref) in enumerate(expected, 1):
            start = i * 2_000_000_000
            steps.append(dict(
                id=i, start=start, end=start + 24_000_000, settled=start + 200_000_000,
                action=name, expected=label, reference=ref,
            ))
        validate_script(steps, 1)
        with self.assertRaisesRegex(ValueError, "missing"):
            validate_script(steps[:-1], 1)

        steps[3]["end"] = steps[3]["start"]
        with self.assertRaisesRegex(ValueError, "stall"):
            validate_script(steps, 1)


class WindowEvidence(unittest.TestCase):
    def observe(self, samples, **timing):
        row = dict(
            scene_id=12, expected="long-bar", probe_matches=4704, dispatch=TICK,
            commit=TICK + 900, gpu_end=TICK + 1000, settled=5*TICK, status="zero-timestamp",
        )
        row.update(timing)
        with TemporaryDirectory() as temp:
            folder = Path(temp)
            with (folder / "window.csv").open("w", newline="") as output:
                writer = csv.writer(output)
                writer.writerow(("scene", "display_ns", "callback_ns", "green"))
                writer.writerows(samples)
            stats = observe_window(folder, [row])
        return row, stats

    def test_window_does_not_turn_a_skipped_drawable_into_scanout(self):
        row, stats = self.observe([(12, 2*TICK, 2*TICK+100, 4704), (12, 3*TICK, 3*TICK+100, 4704)])
        self.assertEqual(row["window_ns"], TICK)
        self.assertEqual(stats["zero_timestamp_seen"], 1)
        self.assertEqual(row["status"], "zero-timestamp")
        self.assertNotIn("presented", row)

    def test_unrelated_capture_cannot_validate_a_run(self):
        with self.assertRaisesRegex(ValueError, "measured action"):
            self.observe([(42, 2*TICK, 2*TICK+100, 4704)])

    def test_check_all_samples_for_a_bad_swatch(self):
        for early, late in [(1568, 4704), (4704, 1568)]:
            with self.subTest(early=early), self.assertRaisesRegex(ValueError, "swatch"):
                self.observe([(12, 2*TICK, 2*TICK+100, early), (12, 3*TICK, 3*TICK+100, late)])

    def test_capture_cannot_precede_the_only_available_gpu_timestamp(self):
        with self.assertRaisesRegex(ValueError, "before rendering"):
            self.observe([(12, 2*TICK, 2*TICK+100, 4704)], gpu_start=3*TICK, gpu_end=None)

    def test_window_timestamp_must_precede_callback(self):
        with self.assertRaisesRegex(ValueError, "callback"):
            self.observe([(12, 2*TICK, TICK, 4704)])

    def test_compositor_must_use_the_requested_worker(self):
        machine = dict(scale=2, samples=4, drawables=2)
        trace = dict(maximum_drawables=[2], background_acquisitions=0)
        validate_build(dict(machine, acquisition="synchronous"), machine, trace)
        for mode in ("background", "on-demand"):
            build = dict(machine, acquisition=mode)
            with self.assertRaisesRegex(ValueError, "worker"):
                validate_build(build, machine, trace)
            validate_build(build, machine, dict(trace, background_acquisitions=8))


if __name__ == "__main__":
    unittest.main()
