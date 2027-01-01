"""Record input outside the output stream of a foreground terminal job."""

import os
import select
import signal
import sys
import termios
import threading
import time
from pathlib import Path


def write_burst(output):
    block = (b"." * 62 + b"\n") * 256
    for _ in range(256):
        # With python3 -u, SIGINT can leave a prefix written to the PTY.
        remaining = memoryview(block)
        while remaining:
            written = output.write(remaining)
            if not written:
                raise OSError("PTY output made no progress")
            remaining = remaining[written:]
    output.flush()


def publish(name, record):
    path = Path(__file__).with_name(name)
    pending = path.with_suffix(".tmp")
    pending.write_text(record)
    pending.replace(path)


def observe_input(label):
    select.select([0], [], [])
    publish("ready", f"{label} readable_ns={time.monotonic_ns()}")


def burst(label):
    observer = threading.Thread(target=observe_input, args=(label,), daemon=True)
    observer.start()

    started = time.monotonic_ns()
    write_burst(sys.stdout.buffer)
    finished = time.monotonic_ns()
    queued = bool(select.select([0], [], [], 0)[0])
    elapsed = (finished - started) / 1_000_000_000
    publish(
        "drained",
        f"{label} write={elapsed:.3f}s input_ready={queued} write_end_ns={finished}",
    )
    return observer


def run(journal):
    observer = None
    while True:
        if not select.select([0], [], [], 1)[0]:
            print("working", flush=True)
            continue

        if observer is not None:
            observer.join()
            observer = None

        line = sys.stdin.buffer.readline()
        if not line:
            break
        os.write(journal, line)
        if line == b"finish\n":
            break

        label = line.strip().decode()
        if line.startswith(b"burst-"):
            observer = burst(label)
        print("accepted", label, flush=True)


def main():
    journal = os.open(
        Path(__file__).with_name("received"),
        os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_APPEND,
        0o600,
    )
    original = termios.tcgetattr(0)
    tty = termios.tcgetattr(0)
    tty[3] &= ~termios.ECHO
    tty[3] |= termios.ISIG
    termios.tcsetattr(0, termios.TCSANOW, tty)
    signal.signal(signal.SIGINT, lambda *_: os.write(journal, b"interrupt\n"))
    os.write(journal, f"{os.getpid()}\n".encode())
    try:
        run(journal)
    finally:
        termios.tcsetattr(0, termios.TCSANOW, original)
        os.close(journal)


if __name__ == "__main__":
    main()
