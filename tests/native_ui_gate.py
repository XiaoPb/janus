"""Validate Janus native hidden Mock renders, not desktop input or simulated DPI."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
DEVICES = ("Uart", "Ble", "Tcp", "Mqtt")
ROUTES = ("Home", *DEVICES, "Protocols", "Plot", "Tools", "Settings")
SIZES = ("880x560", "1024x720", "1280x800")
VARIANTS = {"zh-light": "zh-CN Light", "zh-dark": "zh-CN Dark",
            "en-light": "en Light", "en-dark": "en Dark"}
TARGET_SCALE = dict(zip(SIZES, (1., 1.25, 1.5)))
PAIRS = {(r, c) for r in ROUTES for c in ("false", "true")}
FIELDS = {"rail_target", "rail", "width", "height", "slot_y", "pin_y", "slot_h", "pin_h",
          "split_y", "frame_x", "frame_y", "frame_w", "frame_h", "body_bottom",
          "status_x", "status_y", "status_w", "status_h", "status_inner_h",
          "dpi_scale", "viewport_w", "viewport_h"}


def require(condition, why):
    if not condition:
        raise ValueError(why)


def geometry(line, size):
    parts = line.split()[1:]
    row = dict(item.split("=", 1) for item in parts)
    require(len(parts) == len(row) and FIELDS <= row.keys(), "missing/duplicate bounds")
    key = row.get("route"), row.get("compact")
    require(key in PAIRS, "unknown layout route/rail")
    data = {k: float(row[k]) for k in FIELDS}
    scale = data["dpi_scale"]
    require(all(map(math.isfinite, data.values())) and scale > 0, "invalid layout values")
    require(min(data["viewport_w"], data["viewport_h"]) > 0, "invalid viewport")
    w, h = map(int, size.split("x"))
    rail = data["rail_target"]
    require(rail == 56 if key[1] == "true" else 105 <= rail < 180, "unexpected default rail width")
    # R5.4 uses a 10 px radius frame inset 8 px from the rail, right and
    # bottom. Its 32 px status band includes the shared 1 px bottom border.
    expected = dict(width=w, height=h, rail=rail,
                    frame_x=rail+8, frame_y=96, frame_w=w-rail-16, frame_h=h-104,
                    body_bottom=h-40, status_y=h-40, status_h=32, status_inner_h=31,
                    status_x=rail+9, status_w=w-rail-18,
                    slot_y=55, pin_y=55, slot_h=34, pin_h=34, split_y=96)
    errors = {k: abs(data[k] - v) * scale for k, v in expected.items()}
    errors["body overlaps status or leaves a gap"] = abs(data["body_bottom"]-data["status_y"])*scale
    errors["frame bottom"] = abs(data["frame_y"]+data["frame_h"]-(h-8))*scale
    errors["status right edge"] = abs(data["status_x"]+data["status_w"]-(w-9))*scale
    errors["status bottom edge"] = abs(data["status_y"]+data["status_inner_h"]-(h-9))*scale
    for side in ("pin", "slot"):
        errors[side + "_center"] = abs(data[side+"_y"] + data[side+"_h"]/2 - 72)*scale
    for suffix in ("_y", "_h"):
        errors["alignment"+suffix] = abs(data["pin"+suffix]-data["slot"+suffix])*scale
    for field, error in errors.items():
        require(error <= 1.0001, f"{size} {key}: {field} off by {error:.3f} physical px")
    return key, data


def check_trace(trace, size, required=(), variant=None, require_keyboard=False):
    cases = {k: set() for k in PAIRS}
    layout = {}
    summary = None
    observed = None
    keyboard = set()
    focus_modes = set()
    for line in trace.splitlines():
        if not line.startswith(("JANUS_SMOKE_", "JANUS_LAYOUT", "JANUS_KEYBOARD")):
            continue
        require(summary is None, "multiple summaries or trace after completion")
        if line.startswith("JANUS_SMOKE_VARIANT "):
            header = line.removeprefix("JANUS_SMOKE_VARIANT ")
            require(observed is None and header in VARIANTS.values(), "invalid variant header")
            observed = header
        elif line.startswith("JANUS_KEYBOARD "):
            m = re.fullmatch(
                r"JANUS_KEYBOARD route=(\w+) compact=(true|false) pinned=ok cycle=ok home=ok instances=(\d+)",
                line,
            )
            if m:
                key = m[1], m[2]
                require(key in PAIRS and key not in keyboard, f"unexpected keyboard route: {key}")
                if key[0] in (*DEVICES, "Plot"):
                    require(int(m[3]) >= 1, f"no instances to cycle in {key}")
                keyboard.add(key)
            else:
                m = re.fullmatch(
                    r"JANUS_KEYBOARD rail=ok search=ok return_focus=ok compact=(true|false)",
                    line,
                )
                require(m is not None and m[1] not in focus_modes, "invalid/duplicate focus marker")
                focus_modes.add(m[1])
        elif line.startswith("JANUS_LAYOUT "):
            require(size is not None, "unexpected layout: use full layout gate")
            key, bounds = geometry(line, size)
            require(key not in layout, f"duplicate layout: {key}")
            layout[key] = bounds
        elif line.startswith("JANUS_SMOKE_ROUTE "):
            m = re.fullmatch(r"JANUS_SMOKE_ROUTE (\w+) compact=(true|false) (.+)", line)
            require(m is not None, "invalid route marker")
            key, case = (m[1], m[2]), m[3]
            require(key in cases and case not in cases[key], f"unknown/duplicate view: {key} {case}")
            cases[key].add(case)
        else:
            m = re.fullmatch(r"JANUS_SMOKE_OK (\d+) native Mock views \(hidden\)", line)
            require(m is not None, "unrecognized smoke marker")
            summary = int(m[1])
    if variant is not None:
        require(observed == VARIANTS[variant], f"expected {variant}, observed {observed}")
    require(summary == sum(map(len, cases.values())), "missing or inconsistent draw count")
    for (route, compact), seen in sorted(cases.items()):
        needed = {"entry"}
        if route in DEVICES:
            needed.update(("session", "recorder"))
        if route == "Settings":
            needed.update(f"category={i}" for i in range(1, 8))
        if route == "Plot":
            docs = {s for s in seen if re.fullmatch(r"document=[1-9]\d*", s)}
            require(len(docs) >= 3, f"not enough distinct plot documents: compact={compact}")
        needed.update(c for r, c in required if r == route)
        require(not needed - seen, f"{route} compact={compact} missing {sorted(needed-seen)}")
        if compact == "true":
            def normalize(items):
                return sorted(re.sub(r"^document=\d+$", "document", s) for s in items)
            require(normalize(seen) == normalize(cases[route, "false"]), f"{route}: rail mismatch")
    if size:
        require(len({v["rail_target"] for (_, compact), v in layout.items() if compact == "false"}) == 1, "route changes rail width")
        require(layout.keys() == PAIRS, "expected measured entry bounds for all 18 route/rail pairs")
    if require_keyboard or keyboard or focus_modes:
        require(keyboard == PAIRS, "expected app keyboard exercises for all 18 route/rail pairs")
        require(focus_modes == {"true", "false"}, "missing focus exercise in one rail mode")
    scales = {b["dpi_scale"] for b in layout.values()}
    require(len(scales) <= 1, "DPI changed during capture; repeat on a single monitor")
    viewport_matches = bool(layout) and all(
        abs(row[dim] - row[source])*row["dpi_scale"] <= 1.0001
        for row in layout.values() for dim, source in (("viewport_w", "width"), ("viewport_h", "height"))
    )
    return {"variant": observed, "requestedSize": size, "viewportMatches": viewport_matches, "draws": summary, "nativeScale": next(iter(scales), None),
            "targetDpiObserved": bool(size and TARGET_SCALE[size] in scales),
            "gpuiKeyboardRouteChecks": len(keyboard), "gpuiFocusModes": len(focus_modes),
            "views": [{"route": r, "compact": c == "true", "cases": sorted(cases[r, c]),
                       "logicalBounds": layout.get((r, c))} for r, c in sorted(PAIRS)]}


def run(binary, size, required, variant, require_keyboard=False):
    env = dict(os.environ, JANUS_BACKEND="mock", JANUS_SMOKE_SIZE=size or "1024x720")
    env.pop("JANUS_SMOKE_VARIANT", None)
    if variant is not None:
        env["JANUS_SMOKE_VARIANT"] = variant
    with tempfile.TemporaryDirectory(prefix="janus-smoke-") as tmp:
        env.update(TEMP=tmp, TMP=tmp, TMPDIR=tmp)
        proc = subprocess.run([str(binary), "--smoke-mock"], env=env, cwd=tmp,
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, timeout=90, check=False)
    require(proc.returncode == 0, f"{size}: hidden Mock exited {proc.returncode}")
    return check_trace(proc.stdout.decode("utf8", errors="replace"), size, required, variant, require_keyboard)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path(os.getenv("CARGO_TARGET_DIR",
                        ROOT / "target")) / "debug" / ("janus-ui.exe" if os.name == "nt" else "janus-ui"))
    parser.add_argument("--baseline", action="store_true", help="only b323b93 pre-probe smoke")
    parser.add_argument("--keyboard", action="store_true", help="require native GPUI keyboard and focus exercises")
    parser.add_argument("--variants", action="store_true",
                        help="exercise both languages and themes and require exact native headers")
    parser.add_argument("--require-native", choices=SIZES,
                        help="only run this size and fail unless viewport AND system DPI match")
    parser.add_argument("--require", action="append", default=[], metavar="Route:case",
                        help="additional exact scenario required for each rail mode")
    parser.add_argument("--output", type=Path, help="new JSON file; never overwrite")
    args = parser.parse_args()
    required = []
    for item in args.require:
        route, _, case = item.partition(":")
        require(route in ROUTES and case, "unknown --require route or empty case")
        required.append((route, case))
    binary = args.binary.resolve(strict=True)
    require(binary.name in ("janus-ui.exe", "janus-ui"), "expected Janus desktop binary")
    def fingerprint():
        with binary.open("rb") as stream:
            return hashlib.file_digest(stream, "sha256").hexdigest()
    sha = fingerprint()
    require(not (args.baseline and args.require_native), "baseline cannot require native geometry")
    sizes = (None,) if args.baseline else SIZES
    if args.require_native:
        sizes = (args.require_native,)
    variants = list(VARIANTS) if args.variants else [None]
    runs = [run(binary, size, required, variant, args.keyboard) for size in sizes for variant in variants]
    require(sha == fingerprint(), "binary changed during measurement")
    result = {"schemaVersion": 1, "utc": datetime.now(timezone.utc).isoformat(),
              "binarySha256": sha, "backend": "mock", "hidden": True,
              "gate": "routes-only" if args.baseline else "routes-and-native-bounds",
              "notEvaluated": ["OS focus", "screen reader", "physical input", "visual clipping",
                               "text legibility", "devices", "system clipboard"],
              "runs": runs}
    if args.output:
        with args.output.open("x", encoding="utf8") as stream:
            json.dump(result, stream, allow_nan=False, sort_keys=True, indent=2)
    for record in runs:
        print(f"{record['variant'] or 'default'} {record['requestedSize'] or 'baseline'}: {record['draws']} hidden draws; "
              f"viewport matches={record['viewportMatches']}; scale={record['nativeScale']}; target DPI observed={record['targetDpiObserved']}")
    print("binary SHA-256:", sha)
    if args.require_native:
        require(all(r["targetDpiObserved"] and r["viewportMatches"] for r in runs),
                "physical viewport or OS DPI differs; do not claim this native configuration")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.TimeoutExpired) as exc:
        sys.exit(f"UI gate failed: {exc}")
