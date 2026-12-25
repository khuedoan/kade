"""Measure release Kade in one isolated AppKit window, or replay a saved trace."""

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
from tempfile import TemporaryDirectory

from report import analyze, check_delivery
from timeline import require

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def command(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def build():
    subprocess.run([
        "cargo", "build", "--locked", "--release", "-p", "kade-desktop",
        "--features", "frame-trace,scene", "--example", "metal",
    ], cwd=ROOT, check=True)
    info = json.loads(command("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"))
    return Path(info["target_directory"]) / "release/examples/metal"


def probe_region(scale):
    return (240 * scale, 43 * scale, 470 * scale, 20 * scale)


def environment(args, home):
    env = {
        key: value for key, value in os.environ.items()
        if not key.startswith(("KADE_", "GPUI_"))
    }
    region = probe_region(args.scale)
    return dict(
        env,
        HOME=home,
        CFFIXED_USER_HOME=home,
        KADE_STEPS=str(args.output / "steps.json"),
        KADE_UI_TRACE=str(args.output / "trace.jsonl"),
        KADE_UI_METAL_PROBE=",".join(map(str, region)) + ",11c65d",
        KADE_UI_SCENE_MARKER="1",
        KADE_UI_REFRESH_TIMES="1",
        KADE_SAMPLES=str(args.samples),
        KADE_METAL_DRAWABLES=str(args.drawables),
        GPUI_METAL_ACQUISITION=args.mode,
    )


def capture(args):
    require(sys.platform == "darwin", "capture requires macOS")
    binary = build()
    args.output.mkdir(parents=True)
    details = {
        "revision": command("git", "rev-parse", "HEAD"),
        "changes": command("git", "status", "--short", "--", "Cargo.*", "crates", "nix", "benches"),
        "sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
        "platform": platform.platform(),
        "model": command("sysctl", "-n", "hw.model"),
        "rustc": command("rustc", "-Vv"),
        "drawables": args.drawables,
        "acquisition": args.mode,
        "observer": args.observe_window,
        "samples": args.samples,
        "scale": args.scale,
    }
    (args.output / "build.json").write_text(json.dumps(details, indent=2) + "\n")

    with TemporaryDirectory() as home:
        env = environment(args, home)
        helper = Path(home) / "observer"
        if args.observe_window:
            subprocess.run([
                "xcrun", "swiftc", "-parse-as-library", "-O", "-target",
                platform.machine() + "-apple-macos15.0", HERE / "observer.swift", "-o", helper,
            ], check=True)

        with ExitStack() as stack:
            log = stack.enter_context((args.output / "run.log").open("w"))
            app = stack.enter_context(subprocess.Popen(
                [binary], cwd=home, env=env, stdout=log, stderr=subprocess.STDOUT,
            ))
            observer = None
            try:
                if args.observe_window:
                    observer = stack.enter_context(subprocess.Popen([
                        helper, str(app.pid), args.output / "window.csv",
                        *map(str, probe_region(args.scale)),
                    ], cwd=home))
                result = app.wait(timeout=36 + args.samples * 10)
                require(result == 0 and Path(env["KADE_STEPS"]).is_file(),
                        f"test window failed, see {log.name}")
                if observer:
                    require(observer.wait(timeout=10) == 0, "window observer failed")
            finally:
                for process in (app, observer):
                    if process and process.poll() is None:
                        process.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="a new directory, or a trace to replay")
    parser.add_argument("--replay", action="store_true")
    parser.add_argument("--samples", type=int, default=4)
    parser.add_argument("--scale", type=int, choices=(1, 2), default=2)
    parser.add_argument("--drawables", type=int, choices=(2, 3), default=2)
    parser.add_argument("--mode", choices=("synchronous", "on-demand", "background"), default="on-demand")
    parser.add_argument("--observe-window", action="store_true", help="also validate frame IDs with ScreenCaptureKit")
    acceptance = parser.add_mutually_exclusive_group()
    for hz in (120, 240):
        acceptance.add_argument(
            f"--require-{hz}hz", dest="physical_hz", action="store_const", const=hz,
            help=f"require the next presented refresh on a physical {hz} Hz display",
        )
    args = parser.parse_args()
    args.output = args.output.resolve()
    if not args.replay:
        require(0 < args.samples <= 65535, "expected 1 to 65535 repetitions")
        capture(args)

    report = analyze(args.output)
    print(json.dumps(report["overall"], indent=2))
    print(f"Per-action and per-input results in {args.output}")
    check_delivery(report, physical_hz=args.physical_hz)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error
