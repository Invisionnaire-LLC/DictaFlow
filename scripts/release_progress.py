#!/usr/bin/env python3
"""What a release is doing, kept in release-progress.json so CodeForge's Release module shows it.

release.sh and what it runs in the background call it for each change:

  release_progress.py begin <version> <notes> <step>...
  release_progress.py start <step> [what it is doing]
  release_progress.py end <step>
  release_progress.py fail <message> [step]   a step that fails doesn't stop the others
  release_progress.py finish [summary]        failed if a step did
  release_progress.py beat <pid>     says every few seconds that the release still runs
"""
import fcntl
import json
import os
import sys
import time

FILE = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "release-progress.json")
LABELS = {
    "tests": "Run the tests",
    "mac": "Mac",
    "windows": "Windows",
    "linux": "Linux",
}


def now():
    return int(time.time() * 1000)


def read():
    try:
        with open(FILE) as file:
            return json.load(file)
    except (OSError, ValueError):
        return None


def begin(version, notes, *steps):
    usual = {}
    for step in (read() or {}).get("steps", []):
        done = step["state"] == "done" and step["startedAt"] is not None
        usual[step["id"]] = step["endedAt"] - step["startedAt"] if done else step["usualMs"]
    return {
        "version": version, "state": "running", "startedAt": now(), "endedAt": None,
        "steps": [
            {"id": id, "label": LABELS[id], "state": "waiting", "startedAt": None, "endedAt": None,
             "detail": "", "usualMs": usual.get(id)}
            for id in steps
        ],
        "error": "", "notes": notes,
    }


def change(state, command, args):
    if command == "begin":
        return begin(*args)
    if state is None or state["state"] != "running":
        return None
    for step in state["steps"]:
        if command == "start" and step["id"] == args[0]:
            started = step["startedAt"] if step["state"] == "running" else now()
            step.update(state="running", startedAt=started, endedAt=None, detail="".join(args[1:]))
        elif command == "end" and step["id"] == args[0]:
            step.update(state="done", endedAt=now())
        elif command == "fail" and step["state"] == "running":
            if len(args) < 2 or step["id"] == args[1]:
                step.update(state="failed", endedAt=now())
    if command == "fail":
        state["error"] = f"{state['error']}\n\n{args[0].strip()[-1500:]}".strip()
        if len(args) < 2:
            state.update(state="failed", endedAt=now())
    elif command == "finish":
        failed = any(step["state"] == "failed" for step in state["steps"])
        state.update(state="failed" if failed else "done", endedAt=now())
        state["error"] = "\n\n".join(filter(None, [*args, state["error"]]))
    return state


def save(command, args):
    with open(FILE + ".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        state = change(read(), command, args)
        if state is None:
            return False
        state["updatedAt"] = now()
        with open(FILE + ".tmp", "w") as file:
            json.dump(state, file)
        os.replace(FILE + ".tmp", FILE)
        return state["state"] == "running"


def beat(pid):
    while save("beat", []):
        time.sleep(5)
        try:
            os.kill(int(pid), 0)
        except OSError:
            return


if __name__ == "__main__":
    command, args = sys.argv[1], sys.argv[2:]
    beat(*args) if command == "beat" else save(command, args)
