#!/usr/bin/env python3
"""Adds up the `pass times:` lines of a log made with VICTORY_PASS_TIMES=1.

    linux/pass-times.py [log] [--min-frame-ms N] [--top N]

Only reports of about a second with frames of N ms or more on average count
(default 20), so that menus at 60 fps are left out.
"""
import argparse
import re
from collections import defaultdict
from pathlib import Path

HEAD = re.compile(r"pass times: (groups|pipeline) per frame over (\d+) frames")
GROUP = re.compile(r"\[([^\]]+)\] ([\d.]+) ms in ([\d.]+)")
PIPE = re.compile(r"frames: ([\d.]+) ms in ([\d.]+) \([^)]*\) (.*)")
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def add_up(lines, min_frame_ms=20.0):
    """(frames counted, {group: ms a frame}, {pipeline: ms a frame})."""
    frames = 0
    groups, pipes = defaultdict(float), defaultdict(float)
    take = False
    for line in lines:
        line = ANSI.sub("", line)
        head = HEAD.search(line)
        if not head:
            continue
        n = int(head[2])
        if head[1] == "groups":
            take = 0 < n <= 1000 / min_frame_ms
            if take:
                frames += n
                for name, ms, _ in GROUP.findall(line):
                    groups[name] += float(ms) * n
        elif take and (found := PIPE.search(line)):
            pipes[found[3].strip()] += float(found[1]) * n
    per = max(frames, 1)
    return frames, {k: v / per for k, v in groups.items()}, {k: v / per for k, v in pipes.items()}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    home = Path.home() / ".local/share/valhalla-xmem/logs/valhalla.log"
    ap.add_argument("log", nargs="?", type=Path, default=home)
    ap.add_argument("--min-frame-ms", type=float, default=20.0)
    ap.add_argument("--top", type=int, default=30)
    a = ap.parse_args()
    with a.log.open(errors="replace") as f:
        frames, groups, pipes = add_up(f, a.min_frame_ms)
    if not frames:
        raise SystemExit("no `pass times:` lines to count: was it the diagnostics build, with VICTORY_PASS_TIMES=1?")
    print(f"{frames} frames\n\nby group, ms a frame")
    for name, ms in sorted(groups.items(), key=lambda kv: -kv[1]):
        print(f"{ms:8.2f}  {name}")
    print(f"\nby pipeline, ms a frame (the largest {a.top})")
    for name, ms in sorted(pipes.items(), key=lambda kv: -kv[1])[:a.top]:
        print(f"{ms:8.2f}  {name[:150]}")


if __name__ == "__main__":
    main()
