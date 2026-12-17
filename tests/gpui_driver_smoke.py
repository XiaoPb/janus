"""Run fixed UI assertions against the Janus-only stdio fixture executable."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
NAME = "janus-ui.exe" if os.name == "nt" else "janus-ui"
EXE = ROOT / "target" / "stdio-fixture" / NAME
VIEW = "find id:component-details role:button"
ACTION = "click id:component-details role:button"
COMMANDS = ("windows", VIEW, ACTION, VIEW, ACTION, VIEW)
EXPANDED = {1: False, 3: True, 5: False}


def main():
    if not EXE.is_file() or EXE.resolve() != EXE:
        raise SystemExit(f"Build the isolated fixture first: {EXE}")
    env = {
        key: value for key, value in os.environ.items()
        if not key.upper().startswith(("JANUS_", "GPUI_KIT_DRIVER"))
    }
    env.update(JANUS_BACKEND="mock", GPUI_KIT_DRIVER="stdin", GPUI_KIT_DRIVER_SIZE="1024x720")
    with tempfile.TemporaryDirectory(prefix="janus-stdio-") as fixture:
        # Keep both the working directory and fixture temp files independent.
        env.update(
            TEMP=fixture, TMP=fixture, TMPDIR=fixture, HOME=fixture,
            USERPROFILE=fixture, APPDATA=fixture, LOCALAPPDATA=fixture,
            XDG_CONFIG_HOME=fixture, XDG_CACHE_HOME=fixture, XDG_DATA_HOME=fixture,
        )
        # These fail in the gate, before any application or window is created.
        for args, backend in [
            (["--fixture-driver", "--smoke-mock"], "mock"),
            (["--fixture-driver"], "hardware"),
        ]:
            rejected = subprocess.run(
                [str(EXE), *args], cwd=fixture,
                env=dict(env, JANUS_BACKEND=backend),
                stdin=subprocess.DEVNULL, capture_output=True,
                encoding="utf-8", errors="replace", timeout=5, check=False,
            )
            if rejected.returncode != 2 or "Driver requires a debug fixture-driver" not in rejected.stderr:
                raise SystemExit(f"Unsafe fixture combination was not rejected: {args} / {backend}")
        child = subprocess.run(
            [str(EXE), "--fixture-driver"],
            input="\n".join(COMMANDS) + "\n",  # EOF asks the driver's own app to quit.
            cwd=fixture,
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            encoding="utf-8",
            errors="replace",
            timeout=30,
            check=False,
        )
    if child.returncode or "panicked at" in child.stderr:
        raise SystemExit(f"Fixture exited {child.returncode}: {child.stderr}")
    try:
        replies = [json.loads(line) for line in child.stdout.splitlines()]
    except json.JSONDecodeError as exc:
        raise SystemExit(f"Invalid driver JSON: {exc}") from exc
    if len(replies) != len(COMMANDS):
        raise SystemExit(f"Expected {len(COMMANDS)} replies; got {len(replies)}")
    for index, (command, reply) in enumerate(zip(COMMANDS, replies)):
        if not isinstance(reply, dict) or reply.get("ok") is not True:
            raise SystemExit(f"{command}: {reply}")
        if command == "windows" and len(reply.get("windows", [])) != 1:
            raise SystemExit(f"Expected one owned Janus window: {reply}")
        if command.startswith("find ") and reply.get("count") != 1:
            raise SystemExit(f"Expected exactly one match for {command}: {reply}")
        if index in EXPANDED:
            elements = reply.get("elements", [])
            if len(elements) != 1 or elements[0].get("expanded") is not EXPANDED[index]:
                raise SystemExit(f"Wrong expanded state after command {index}: {reply}")
    print("JANUS_STDIO_FIXTURE_OK About component details expanded and collapsed, Mock-only")


if __name__ == "__main__":
    main()
