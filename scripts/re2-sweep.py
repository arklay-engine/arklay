#!/usr/bin/env python3
"""The RE 2 room sweep: a coarse net over every room of the game.

For every room of stages 1 to 7, each character (Leon, Claire) and each scenario (A, and B: flag 1:1), one short
run warps into the room in the original and in arklay with the same setup and the same generated input, and the
regression runner compares the traces. The runs are generated from the install's own room files, not written by
hand: a room's entry point is a door record of another room that leads into it. They live in a manifest of their
own, oracle/re2-sweep.toml and oracle/re2-sweep.d/, which the runner replays with `--manifest`.

  scripts/re2-sweep.py generate --game DIR BATCH...          write the batches' runs (what a run already holds is kept)
  scripts/re2-sweep.py record --out DIR --work DIR BATCH...  record the missing references, several at once
  scripts/re2-sweep.py judge --out DIR BATCH...              replay, and write each run's result as its `expect`
  scripts/re2-sweep.py table                                 the results, as Markdown
  scripts/re2-sweep.py batches                               the batches, in the order they are worked
  scripts/re2-sweep.py --self-test                           check the room file reader and the manifest's writer

A batch is `<pass>_<scenario>_<stage>`, such as `idle_a_5`; `idle_a` is every stage of it, `idle` both scenarios'.
The passes: `idle` warps and then gives no input for 300 ticks (the room's entry events and its enemies' first
moves); `probe` plays a fixed input after the warp (walk, run, turn, back off, the action button, aim and fire).
See "The room sweep" in oracle/re2.md.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import contextlib
import json
import os
import re
import shlex
import shutil
import signal
import struct
import subprocess
import sys
import threading
import time
import tomllib
from pathlib import Path

try:
    import fcntl
except ImportError:  # Windows: one process at a time there
    fcntl = None

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "oracle" / "re2-sweep.toml"
FOLDER = ROOT / "oracle" / "re2-sweep.d"
INPUTS = ROOT / "oracle" / "inputs-re2"
RUNNER = ROOT / "scripts" / "re2-regress.py"
OPCODES = ROOT / "src" / "scd2" / "opcode.rs"
DEFAULT_REFS = "~/.local/share/arklay/re2-refs"

# Play in the warp's room begins at the original's tick 344 (oracle/re2.md, "Ticks and input").
OFFSET = 344
# `--rush`: the boot and the warp's door without the game's frame wait or pictures. The pictures start 16 ticks on.
RUSH = OFFSET - 16
# `Rnd` as a NORMAL new game leaves it for the warp's door.
RND = 6114
STAGES = "1234567"
CHARACTERS = {"leon": 0, "claire": 1}
SCENARIOS = ("a", "b")
# Scenario B is the scenario flag, `fg_status`'s bank 1, bit 1.
SCENARIO_B_FLAG = (1, 1)
# The stages in the order they are worked: the rooms the other units reach next, first.
STAGE_ORDER = "5671234"

PROBE_INPUT = "sweep_probe.txt"
# The probe's input, from the warp's tick: (ticks, buttons). The same for every room.
PROBE = (
    (10, ""),
    # At the entry, facing into the room: whatever is in reach at the door.
    (2, "action"), (10, ""), (2, "action"), (10, ""),
    (30, "up"),
    (2, "action"), (10, ""), (2, "action"), (10, ""),
    (30, "up run"),
    (2, "action"), (10, ""), (2, "action"), (10, ""),
    (24, "left"),
    (2, "action"), (10, ""),
    (20, "down"),
    (2, "action"), (10, ""),
    # Aim and fire, three shots, then lower the weapon.
    (14, "aim"), (2, "aim fire"), (22, "aim"), (2, "aim fire"), (22, "aim"), (2, "aim fire"), (22, "aim"),
    (10, ""),
    (40, "right"),
    (30, "up run"),
    (2, "action"), (10, ""), (2, "action"), (10, ""), (2, "action"), (30, ""),
)
PROBE_TICKS = OFFSET + sum(ticks for ticks, _ in PROBE)
# What a pass's runs hold beside the manifest's defaults (the idle pass's: no input, 300 ticks of play).
PASSES = {
    "idle": {},
    "probe": {"input": PROBE_INPUT, "input_shift": OFFSET, "ticks": PROBE_TICKS, "frames": [OFFSET, PROBE_TICKS - 1]},
}

# What a run keeps across a `generate`: its results.
RESULT_KEYS = ("expect", "matched", "differs", "frame_mean", "unrecordable")


def die(text: str) -> None:
    raise SystemExit(f"re2-sweep: {text}")


# ---------------------------------------------------------------- the room files


def opcode_widths() -> dict[int, int]:
    """The width of each script opcode, from the converter's table (`OPS` in src/scd2/opcode.rs)."""
    widths = {int(op, 16): int(width) for op, width in
              re.findall(r'(?:op|cond)\(0x([0-9A-Fa-f]{2}), "[a-z0-9_]+", "[A-Za-z]*", (\d+)\)', OPCODES.read_text())}
    if len(widths) < 0x8F:
        die(f"{OPCODES} lists {len(widths)} opcodes, not the 0x8F of RE 2's script")
    return widths


DOOR_AOT_SET = 0x3B
DOOR_AOT_SET_4P = 0x68


def room_doors(data: bytes, widths: dict[int, int]) -> list[dict]:
    """The door records of a room file's scripts (`door_aot_set` and `door_aot_set_4p`, in the init and the main
    procedure lists, sections 16 and 17): where each stands, and the room, place, turn and cut it leads to."""
    offsets = struct.unpack_from("<23I", data, 8)
    doors = []
    for slot in (16, 17):
        start = offsets[slot]
        if not start or start >= len(data):
            continue
        bound = min([offset for offset in offsets if offset > start] + [len(data)])
        first = struct.unpack_from("<H", data, start)[0]
        if first == 0 or first % 2 or start + first > bound:
            continue
        starts = [start + struct.unpack_from("<H", data, start + 2 * index)[0] for index in range(first // 2)]
        for begin, end in zip(starts, starts[1:] + [bound]):
            at = begin
            while at < end and data[at] in widths:
                op, width = data[at], widths[data[at]]
                if at + width > len(data):
                    break
                if op == DOOR_AOT_SET:
                    fields = struct.unpack_from("<5B8h10B", data, at + 1)
                    x, z, w, d = fields[5:9]
                    doors.append({"at": at, "floor": fields[3], "stands": (x + w // 2, z + d // 2), "to": fields[9:17]})
                elif op == DOOR_AOT_SET_4P:
                    fields = struct.unpack_from("<5B12h10B", data, at + 1)
                    xs, zs = fields[5:13:2], fields[6:13:2]
                    doors.append({"at": at, "floor": fields[3], "stands": (sum(xs) // 4, sum(zs) // 4), "to": fields[13:21]})
                at += width
    return doors


def camera_target(data: bytes) -> tuple[int, int] | None:
    """Where the room's first camera looks, on the floor: an entry of last resort."""
    offset = struct.unpack_from("<I", data, 8 + 7 * 4)[0]
    if not data[1] or not offset or offset + 0x20 > len(data):
        return None
    target = struct.unpack_from("<3i", data, offset + 16)
    return target[0], target[2]


def room_entries(game: Path, character: str) -> dict[str, dict]:
    """Every room of the character's stages 1 to 7 and the entry its run warps to: `pos`, `angle`, `cut` and `how`."""
    disc = CHARACTERS[character]
    folder = next((path for path in (game / "data" / f"Pl{disc}" / "Rdt", game / f"Pl{disc}" / "Rdt") if path.is_dir()), None)
    if folder is None:
        die(f"{game} has no data/Pl{disc}/Rdt: --game (or ARKLAY_RE2_ROOT) is the install holding bio2 1.10.exe")
    widths = opcode_widths()
    files = {}
    for path in sorted(folder.iterdir()):
        found = re.fullmatch(rf"ROOM([{STAGES}][0-9A-F]{{2}}){disc}\.RDT", path.name.upper())
        if found:
            files[found.group(1)] = path.read_bytes()
    doors = {room: room_doors(data, widths) if len(data) >= 100 else [] for room, data in files.items()}
    entries = {}
    for room, data in files.items():
        if len(data) < 100:
            continue  # a stub, not a room (the retail ROOM7051.RDT)
        inbound = []
        for source in sorted(doors):
            for door in doors[source]:
                x, y, z, angle, stage, number, cut, _ = door["to"]
                # -32000 is a place a script fills in, not one to stand at.
                if source != room and f"{stage + 1:X}{number:02X}" == room and -32000 not in (x, y, z):
                    inbound.append((source, x, y, z, angle, cut))
        if inbound:
            source, x, y, z, angle, cut = inbound[0]
            entries[room] = {"pos": [x, y, z], "angle": angle & 0xFFF, "cut": cut, "how": f"room {source}'s door"}
        elif doors[room]:
            door = doors[room][0]
            x, z = door["stands"]
            entries[room] = {"pos": [x, -1800 * door["floor"], z], "angle": 0, "cut": 0,
                             "how": "no door leads here: at the room's own first door"}
        else:
            x, z = camera_target(data) or (0, 0)
            entries[room] = {"pos": [x, 0, z], "angle": 0, "cut": 0,
                             "how": "no door leads here or out: where the first camera looks"}
        if entries[room]["cut"] >= data[1]:
            entries[room]["cut"] = 0
    return entries


# ---------------------------------------------------------------- the manifest


def batch_names() -> list[str]:
    return [f"{sweep}_{scenario}_{stage}" for sweep in PASSES for scenario in SCENARIOS for stage in STAGE_ORDER]


def expand_batches(words: list[str]) -> list[str]:
    """The batches `words` name: a batch, or a prefix of batches (`idle_a`, `idle`), in working order."""
    picked = []
    for word in words:
        found = [name for name in batch_names() if name == word or name.startswith(word + "_")]
        if not found:
            die(f"no batch {word} (see: re2-sweep.py batches)")
        picked += [name for name in found if name not in picked]
    return picked


def run_name(room: str, character: str, scenario: str, sweep: str) -> str:
    return f"sweep_{room.lower()}_{character}_{scenario}_{sweep}"


def make_run(room: str, character: str, scenario: str, sweep: str, entry: dict) -> dict:
    x, y, z = entry["pos"]
    setup = {"pos": [x, y, z], "angle": entry["angle"], "health": 200, "rnd": RND, "camera": entry["cut"]}
    record = f"--rush {RUSH} --warp {room}:{x}:{y}:{z}:{entry['angle']}:{entry['cut']}"
    if scenario == "b":
        setup["flags"] = [list(SCENARIO_B_FLAG)]
        record += " --flag {}:{}".format(*SCENARIO_B_FLAG)
    run = {"name": run_name(room, character, scenario, sweep), "room": room, "entry": entry["how"]}
    if character == "claire":
        run |= {"character": 1, "player": 1}
        record = "--start claire " + record
    extra = PASSES[sweep]
    # The player in the room at some tick of play: a warp the original throws straight out of is no test of the room.
    return run | extra | {"setup": setup, "requires": [f"room == {compared_room(room)}"], "record": record}


def compared_room(room: str) -> str:
    """A room (`50A`) as the comparison spells a trace's `room`: the traces write the room's number in decimal
    (`5:10`), and `oracle.normalize_room` reads it as hex (`5:16`), on both sides alike."""
    return f"{int(room[0])}:{int(str(int(room[1:], 16)), 16)}"


def traced_room(text: str | None) -> str:
    """A trace's `room` (`5:10`) as the room's three hex digits (`50A`)."""
    if not text or ":" not in text:
        return "none"
    stage, _, number = text.partition(":")
    return f"{int(stage):X}{int(number):02X}"


def toml_value(value) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return str(value)
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    if isinstance(value, (list, tuple)):
        return "[" + ", ".join(toml_value(item) for item in value) + "]"
    if isinstance(value, dict):
        return "{ " + ", ".join(f"{key} = {toml_value(item)}" for key, item in value.items()) + " }"
    die(f"can't write {value!r} to the manifest")


RUN_KEYS = ("name", "room", "entry", "character", "player", "input", "input_shift", "ticks", "frames", "setup", "requires", "record", *RESULT_KEYS)


def batch_text(batch: str, runs: list[dict]) -> str:
    sweep, scenario, stage = batch.split("_")
    lines = [
        f"# Generated by scripts/re2-sweep.py (oracle/re2.md, \"The room sweep\"): the {sweep} pass over stage {stage},",
        f"# scenario {scenario.upper()}. `generate` adds runs and keeps what a run holds; `judge` writes the results.",
    ]
    for run in runs:
        unknown = set(run) - set(RUN_KEYS)
        if unknown:
            die(f"{run['name']}: the sweep doesn't write the keys {sorted(unknown)}")
        lines += ["", "[[run]]"] + [f"{key} = {toml_value(run[key])}" for key in RUN_KEYS if key in run]
    return "\n".join(lines) + "\n"


def batch_path(batch: str) -> Path:
    return FOLDER / f"{batch}.toml"


def read_batch(batch: str) -> list[dict]:
    path = batch_path(batch)
    if not path.exists():
        return []
    with open(path, "rb") as handle:
        return tomllib.load(handle).get("run", [])


def defaults() -> dict:
    with open(MANIFEST, "rb") as handle:
        return tomllib.load(handle)["defaults"]


WRITE = threading.Lock()


@contextlib.contextmanager
def manifest_lock():
    """One writer of the batch files at a time: a `record` writes what it can't record while a `judge` of another
    batch writes its results, as threads of one process or as two processes."""
    with WRITE:
        if fcntl is None:
            yield
            return
        # The lock is on the folder itself, so it leaves no file behind.
        folder = os.open(FOLDER, os.O_RDONLY)
        try:
            fcntl.flock(folder, fcntl.LOCK_EX)
            yield
        finally:
            os.close(folder)


def update_runs(changes: dict[str, dict]) -> None:
    """Set keys of runs by name (`None` drops a key), in whichever batch files hold them."""
    with manifest_lock():
        left = dict(changes)
        for batch in batch_names():
            runs = read_batch(batch)
            if not any(run["name"] in left for run in runs):
                continue
            for run in runs:
                for key, value in left.pop(run["name"], {}).items():
                    if value is None:
                        run.pop(key, None)
                    else:
                        run[key] = value
            batch_path(batch).write_text(batch_text(batch, runs))
        if left:
            die(f"not in the sweep's manifest: {', '.join(sorted(left))}")


def selected_runs(words: list[str]) -> list[dict]:
    """The runs `words` name: batches, or run names."""
    known = {run["name"]: run for batch in batch_names() for run in read_batch(batch)}
    runs = []
    for word in words:
        if word in known:
            runs.append(known[word])
        else:
            for batch in expand_batches([word]):
                found = read_batch(batch)
                if not found:
                    die(f"the batch {batch} has no runs yet (re2-sweep.py generate {batch})")
                runs += found
    names = [run["name"] for run in runs]
    return [run for index, run in enumerate(runs) if run["name"] not in names[:index]]


# ---------------------------------------------------------------- generate


def probe_text() -> str:
    lines = [
        "# Generated by scripts/re2-sweep.py: the room sweep's probe (oracle/re2.md, \"The room sweep\"), the same for",
        "# every room. From the warp's tick: the action button at the entry, a walk and a run forward with the action",
        "# button after each, a turn, a step back, three aimed shots, a turn the other way and a last run.",
    ]
    tick, last = OFFSET, None
    for ticks, buttons in PROBE:
        if buttons != last:
            lines.append(f"{tick} {buttons}".rstrip())
            last = buttons
        tick += ticks
    return "\n".join(lines) + "\n"


def generate(args) -> int:
    game = Path(args.game or os.environ.get("ARKLAY_RE2_ROOT") or die("generate needs --game or ARKLAY_RE2_ROOT"))
    entries = {character: room_entries(game, character) for character in CHARACTERS}
    FOLDER.mkdir(exist_ok=True)
    (INPUTS / PROBE_INPUT).write_text(probe_text())
    for batch in expand_batches(args.batches):
        sweep, scenario, stage = batch.split("_")
        before = {run["name"]: run for run in read_batch(batch)}
        runs = []
        for room in sorted({room for rooms in entries.values() for room in rooms if room[0] == stage}):
            for character in CHARACTERS:
                if room not in entries[character]:
                    continue
                run = make_run(room, character, scenario, sweep, entries[character][room])
                old = before.get(run["name"])
                if old is not None:
                    # A recorded run's setup is its reference's: never moved under it.
                    same = all(old.get(key) == run.get(key) for key in ("record", "input")) and all(
                        old["setup"].get(key) == value for key, value in run["setup"].items())
                    if not same and not args.force:
                        print(f"{run['name']}: the room files now give another entry; the run's is kept (--force replaces it and drops its result)")
                        run = old
                    elif same:
                        run |= {key: old[key] for key in ("setup", *RESULT_KEYS) if key in old}
                runs.append(run)
        with manifest_lock():
            batch_path(batch).write_text(batch_text(batch, runs))
        print(f"{batch}: {len(runs)} runs ({len(runs) - len(before.keys() & {run['name'] for run in runs})} new)")
    return 0


# ---------------------------------------------------------------- record


def refs_dir(args) -> Path:
    return Path(args.refs or os.environ.get("ARKLAY_RE2_REFS") or DEFAULT_REFS).expanduser().resolve()


def stop_group(proc: subprocess.Popen, grace: float = 30.0) -> None:
    """End a recording that is past its time: Ctrl-C to its group, so that the recorder stops Wine and its display,
    then a kill if that isn't enough."""
    for signum, wait in ((signal.SIGINT, grace), (signal.SIGKILL, 10.0)):
        try:
            os.killpg(proc.pid, signum)
        except ProcessLookupError:
            return
        try:
            proc.wait(wait)
            return
        except subprocess.TimeoutExpired:
            continue


def last_traced(recording: Path) -> tuple[int | None, str | None]:
    """The last tick a recording's trace holds and its room there, or (None, None) with no tick traced."""
    trace = recording / "ref.trace"
    if not trace.is_file():
        return None, None
    last = None
    with open(trace, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            if line.startswith("t=") and line.endswith("\n"):
                last = line
    if last is None:
        return None, None
    return int(last[2:].split(" ", 1)[0]), (re.search(r" room=(\S+)", last) or [None, None])[1]


def record_once(run: dict, args, work: Path, log: Path) -> tuple[str, str]:
    """One recording of `run`: ("recorded", ""), ("unrecordable", why), ("launch", why) for a record that died before
    play began (the machine's, so it is tried again) or ("failed", why)."""
    refs = refs_dir(args)
    recording = refs / (run["name"] + ".recording")
    command = shlex.split(args.via) + [
        sys.executable, str(RUNNER), "--manifest", str(MANIFEST), "--jobs", "1", "--out", str(args.out),
        "--work", str(work), "--refs", str(refs), "record", run["name"]]
    if args.game:
        command[-2:-2] = ["--game", args.game]
    started = time.monotonic()
    with open(log, "w") as handle:
        proc = subprocess.Popen(command, cwd=ROOT, stdout=handle, stderr=subprocess.STDOUT, start_new_session=True)
        try:
            proc.wait(args.timeout)
            timed_out = False
        except subprocess.TimeoutExpired:
            timed_out = True
            stop_group(proc)
        except BaseException:
            stop_group(proc)
            raise
    took = time.monotonic() - started
    said = log.read_text(errors="replace")
    if proc.returncode == 0 and not timed_out:
        return "recorded", f"{took:.0f} s"
    record_log = (recording / "ref.log").read_text(errors="replace") if (recording / "ref.log").is_file() else ""
    tick, room = last_traced(recording)
    began = "play begins" in record_log
    if "NOT WHAT THE RUN IS FOR" in said:
        return "unrecordable", f"the warp doesn't leave the player in the room: at tick {tick} the original is in room {traced_room(room)}"
    if timed_out and began:
        return "unrecordable", f"the original hangs after tick {tick}: no tick in {args.timeout} s of recording"
    if "the game exited" in record_log and began:
        return "unrecordable", f"the original exits after tick {tick}"
    why = (record_log.strip().splitlines() or said.strip().splitlines() or ["no output"])[-1]
    if timed_out:
        return "launch", f"no play after {args.timeout} s ({why})"
    if "exists (--force" in said:
        return "recorded", "already there"
    return ("launch" if not began else "failed"), why


def record(args) -> int:
    runs = selected_runs(args.names)
    refs = refs_dir(args)
    out = Path(args.out).expanduser().resolve()
    out.mkdir(parents=True, exist_ok=True)
    args.out = out
    todo = [run for run in runs if not (refs / run["name"] / "ref.trace").exists() and (args.again or not run.get("unrecordable"))]
    print(f"{len(runs)} runs: {len(runs) - len(todo)} recorded or not recordable, {len(todo)} to record, {args.jobs} at a time", flush=True)
    works = [Path(f"{Path(args.work).expanduser()}-{index + 1}") for index in range(args.jobs)]
    free = list(works)
    lock = threading.Lock()
    counts: dict[str, int] = {}
    journal = open(out / "record.jsonl", "a")

    def one(run: dict) -> None:
        with lock:
            work = free.pop()
        try:
            name = run["name"]
            if run.get("unrecordable"):
                update_runs({name: {"unrecordable": None}})  # `--again`: the runner refuses a run that holds it
            # Twice at most: a launch that dies is the machine's, and a hang or an exit in play is what a stalled
            # machine looks like too. A warp that ends elsewhere is the game's own doing, the same every time.
            for attempt in (1, 2):
                verdict, why = record_once(run, args, work, out / f"{name}.record.log")
                if verdict == "recorded" or (verdict == "unrecordable" and "the warp doesn't" in why):
                    break
            if verdict == "unrecordable":
                update_runs({name: {"unrecordable": why}})
            elif verdict == "recorded" and run.get("unrecordable"):
                update_runs({name: {"unrecordable": None}})
            with lock:
                counts[verdict] = counts.get(verdict, 0) + 1
                journal.write(json.dumps({"name": name, "verdict": verdict, "why": why, "attempts": attempt, "at": time.time()}) + "\n")
                journal.flush()
                print(f"{name:34} {verdict} ({why}{', attempt ' + str(attempt) if attempt > 1 else ''})", flush=True)
        finally:
            with lock:
                free.append(work)

    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(one, todo))
    journal.close()
    print("; ".join(f"{count} {verdict}" for verdict, count in sorted(counts.items())) or "nothing to record")
    return 1 if counts.get("launch") or counts.get("failed") else 0


# ---------------------------------------------------------------- judge


def enemy_memory(run: dict, trace: Path) -> dict:
    """What the room's enemy works held when the original's load placed them, for the run's setup: each listed
    slot's `Dest` (`zd`) and speeds (`zm`'s last three) two ticks before play: the room is loaded by then, and the
    tick before play is already a pass over the room's enemies (a zombie's `Root_ck` writes its `Dest` there).

    Neither is set as an enemy is placed: the work starts as whatever lay at `Mem_top`, which after a warp is what
    the new game's room 100 and the way from it left there. arklay follows that memory from a new game's rooms, but
    its run starts in the room, so the setup hands it over (`set_re2_enemy_dest`, `set_re2_enemy_speed`)."""
    room = "{}:{}".format(int(run["room"][0]), int(run["room"][1:], 16))
    with open(trace, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            fields = dict(token.partition("=")[::2] for token in line.split(" "))
            if fields.get("t") != str(OFFSET - 2):
                continue
            if fields.get("room") != room or fields.get("zm", "-") in ("-", ""):
                return {}
            dests = {slot: values.split(",") for slot, _, values in (row.partition(":") for row in fields.get("zd", "-").split(";")) if values}
            memory: dict = {"enemy_dest": [], "enemy_speed": []}
            for row in fields["zm"].split(";"):
                slot, _, values = row.partition(":")
                values = values.split(",")
                if slot in dests:
                    memory["enemy_dest"].append([int(slot), *map(int, dests[slot])])
                if len(values) >= 17:
                    memory["enemy_speed"].append([int(slot), *map(int, values[14:17])])
            return {key: rows for key, rows in memory.items() if rows}
    return {}


def seed_memory(runs: list[dict], refs: Path) -> None:
    """Write each recorded run's enemy memory into its setup, where the manifest doesn't hold it yet."""
    changes = {}
    for run in runs:
        trace = refs / run["name"] / "ref.trace"
        if not trace.exists():
            continue
        entry = {key: value for key, value in run["setup"].items() if key not in ("enemy_dest", "enemy_speed")}
        setup = entry | enemy_memory(run, trace)
        if setup != run["setup"]:
            changes[run["name"]] = {"setup": setup}
            run["setup"] = setup
    if changes:
        update_runs(changes)


def short(value: str, limit: int = 72) -> str:
    return value if len(value) <= limit else value[:limit - 3] + "..."


def expectation(result: dict) -> dict:
    """The manifest keys a replay's result gives a run: `expect` as the runner judges it, and what the table shows."""
    keys: dict = {"expect": None, "matched": None, "differs": None, "frame_mean": None}
    if result.get("exit"):
        failed = result["exit"]
        error = short(" ".join(failed["error"].split()[-40:]), 300)
        keys["expect"] = {"exit": failed["code"], "note": f"arklay stops after tick {failed['tick']}: {error}"}
        return keys
    trace = result.get("trace")
    if trace is None:
        die(f"{result['name']}: no result to write ({result['text']}; {'; '.join(result['problems'])})")
    if result.get("frames"):
        keys["frame_mean"] = round(result["frames"]["mean"], 2)
    short_trace = next((problem for problem in result["problems"] if "ticks compared" in problem), None)
    if trace["tick"] is None and not short_trace:
        keys["expect"] = "match"
        return keys
    keys["matched"] = f"{trace['matched']}/{trace['ticks']}"
    if trace["tick"] is None:
        keys["expect"] = {"ticks": trace["ticks"], "note": "arklay's trace ends there: " + short_trace}
        return keys
    keys["differs"] = ", ".join(f"{field} {count}" for field, count in trace["counts"].items())
    note = "; ".join(f"{field}: ref={short(ref)} ark={short(ark)}" for field, ref, ark in trace["first"][:4])
    keys["expect"] = {"tick": trace["tick"], "fields": trace["fields"], "note": note}
    if short_trace:
        keys["expect"]["ticks"] = trace["ticks"]
    return keys


def replay(args, names: list[str], results: Path, extra: list[str]) -> dict[str, dict]:
    command = shlex.split(args.via) + [
        sys.executable, str(RUNNER), "--manifest", str(MANIFEST), "--out", str(args.out), "--refs", str(refs_dir(args)),
        "--jobs", str(args.jobs), "--results", str(results), "--skip-missing", *extra, *names]
    if args.game:
        command[-len(names):-len(names)] = ["--game", args.game]
    with open(results.with_suffix(".log"), "w") as log:
        subprocess.run(command, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, check=False)
    if not results.is_file():
        die(f"the runner wrote no results: see {results.with_suffix('.log')}")
    return {result["name"]: result for result in map(json.loads, results.read_text().splitlines())}


def judge(args) -> int:
    runs = selected_runs(args.names)
    refs = refs_dir(args)
    out = Path(args.out).expanduser().resolve()
    out.mkdir(parents=True, exist_ok=True)
    args.out = out
    names = [run["name"] for run in runs if (refs / run["name"] / "ref.trace").exists()]
    if not names:
        die("none of these runs has a reference yet")
    seed_memory(runs, refs)
    tag = time.strftime("%Y%m%d-%H%M%S")
    # Played to the end, whatever the manifest expects, so that the result holds every tick's differences.
    results = replay(args, names, out / f"judge-{tag}.jsonl", ["--no-fail-fast", "--no-cache"])
    changes = {}
    for name in names:
        result = results.get(name)
        if result is None or result.get("missing") or "stale pack" in result["problems"]:
            die(f"{name}: not played ({result and result['text']}); see {out / f'judge-{tag}.log'}")
        changes[name] = expectation(result)
    update_runs(changes)
    for name in names:
        # The first pass's differing runs leave their worst frames: the manifest holds what is kept of them.
        shutil.rmtree(out / f"{name}.frames", ignore_errors=True)
    tally: dict[str, int] = {}
    for keys in changes.values():
        kind = "match" if keys["expect"] == "match" else "arklay stops" if "exit" in keys["expect"] else "differ"
        tally[kind] = tally.get(kind, 0) + 1
    print(f"{len(names)} runs judged: " + ", ".join(f"{count} {kind}" for kind, count in sorted(tally.items())))
    if args.no_check:
        return 0
    # Once more against what was written: every run is now as the manifest expects, or the result isn't stable.
    checked = replay(args, names, out / f"check-{tag}.jsonl", ["--no-cache"])
    unstable = [name for name in names if name not in checked or checked[name]["problems"]]
    for name in unstable:
        print(f"{name}: NOT STABLE: {checked[name]['text'] if name in checked else 'not played'}")
    print(f"checked again: {len(names) - len(unstable)} of {len(names)} as written")
    return 1 if unstable else 0


# ---------------------------------------------------------------- table


def cell(run: dict | None, refs: Path | None) -> str:
    if run is None:
        return ""
    if run.get("unrecordable"):
        return "no reference"
    expect = run.get("expect")
    if expect is None:
        return "recorded" if refs is not None and (refs / run["name"] / "ref.trace").exists() else "-"
    if expect == "match":
        return "match"
    if "exit" in expect:
        return f"arklay stops ({expect['exit']})"
    if "tick" not in expect:
        return f"ends at {OFFSET + expect['ticks']}"
    fields = expect["fields"]
    return f"{expect['tick']}: {', '.join(fields[:3])}" + (f" +{len(fields) - 3}" if len(fields) > 3 else "")


def table(args) -> int:
    refs = refs_dir(args) if args.refs_state else None
    columns = [(character, scenario) for scenario in SCENARIOS for character in CHARACTERS]
    for sweep in PASSES:
        runs = {run["name"]: run for batch in batch_names() if batch.startswith(sweep + "_") for run in read_batch(batch)}
        if not runs:
            continue
        rooms = sorted({run["room"] for run in runs.values()})
        print(f"### The {sweep} pass\n")
        print("| Stage | " + " | ".join(f"{character.title()} {scenario.upper()}" for character, scenario in columns) + " |")
        print("|---|" + "---|" * len(columns))
        totals = []
        for stage in STAGES:
            row = []
            for character, scenario in columns:
                judged = [run for run in runs.values() if run["room"][0] == stage and run["name"] == run_name(run["room"], character, scenario, sweep)
                          and (run.get("expect") is not None or run.get("unrecordable"))]
                matched = sum(1 for run in judged if run.get("expect") == "match")
                row.append(f"{matched} / {len(judged)}" if judged else "-")
                totals.append((character, scenario, matched, len(judged)))
            print(f"| {stage} | " + " | ".join(row) + " |")
        sums = [(sum(m for c, s, m, _ in totals if (c, s) == column), sum(n for c, s, _, n in totals if (c, s) == column)) for column in columns]
        print("| all | " + " | ".join(f"**{matched} / {judged}**" if judged else "-" for matched, judged in sums) + " |")
        print("\nRuns that match, of those judged (a run with no reference counts as judged and not matching).\n")
        print("| Room | " + " | ".join(f"{character.title()} {scenario.upper()}" for character, scenario in columns) + " |")
        print("|---|" + "---|" * len(columns))
        for room in rooms:
            cells = [cell(runs.get(run_name(room, character, scenario, sweep)), refs) for character, scenario in columns]
            if any(text not in ("", "-") for text in cells):
                print(f"| {room} | " + " | ".join(cells) + " |")
        print()
    return 0


def batches(args) -> int:
    for batch in batch_names():
        runs = read_batch(batch)
        judged = sum(1 for run in runs if run.get("expect") is not None or run.get("unrecordable"))
        print(f"{batch:12} {len(runs):3} runs, {judged:3} judged")
    return 0


# ---------------------------------------------------------------- self-test


def self_test() -> int:
    """The door reader on a made-up room file, the manifest's writer against TOML's reader, the probe's ticks, and
    the manifest keys a replay's result becomes."""
    widths = opcode_widths()
    door = struct.pack("<6B8h10B", DOOR_AOT_SET, 3, 1, 0, 2, 0, 100, 200, 40, 60, -1200, -1800, 3400, -416, 4, 0x0A, 7, 1, 0, 0, 0, 0, 0, 0)
    door_4p = struct.pack("<6B12h10B", DOOR_AOT_SET_4P, 4, 1, 0, 0, 0, 0, 0, 40, 0, 40, 80, 0, 80, 5, 0, 6, 1024, 0, 0x1D, 2, 0, 0, 0, 0, 0, 0, 0)
    script = struct.pack("<H", 2) + bytes([0x00]) + door + door_4p + bytes([0x01, 0x00])
    header = bytearray(8 + 23 * 4)
    header[1] = 3
    struct.pack_into("<I", header, 8 + 17 * 4, len(header))
    doors = room_doors(bytes(header) + script, widths)
    want = [((120, 230), 2, (-1200, -1800, 3400, -416, 4, 0x0A, 7, 1)), ((20, 40), 0, (5, 0, 6, 1024, 0, 0x1D, 2, 0))]
    if [(door["stands"], door["floor"], door["to"]) for door in doors] != want:
        print(f"re2-sweep self-test FAILED: the doors read as {doors}", file=sys.stderr)
        return 1
    entry = {"pos": [-1200, -1800, 3400], "angle": -416 & 0xFFF, "cut": 7, "how": "room 100's door"}
    run = make_run("50A", "claire", "b", "probe", entry) | {
        "expect": {"tick": 350, "fields": ["rng", "zm1"], "note": 'a "quoted" note; ref=1 ark=2'}, "differs": "rng 3", "frame_mean": 0.25}
    read = tomllib.loads(batch_text("probe_b_5", [run, make_run("500", "leon", "a", "idle", entry)]))["run"]
    if read[0] != run or read[0]["record"] != "--start claire --rush 328 --warp 50A:-1200:-1800:3400:3680:7 --flag 1:1" \
            or read[0]["requires"] != ["room == 5:16"] or traced_room("5:10") != "50A" or read[0]["setup"]["flags"] != [[1, 1]] or "character" in read[1]:
        print(f"re2-sweep self-test FAILED: the manifest reads back as {read}", file=sys.stderr)
        return 1
    ticks = [int(line.split()[0]) for line in probe_text().splitlines() if not line.startswith("#")]
    if ticks != sorted(set(ticks)) or ticks[0] != OFFSET or ticks[-1] >= PROBE_TICKS or read[0]["ticks"] != PROBE_TICKS or "ticks" in read[1]:
        print(f"re2-sweep self-test FAILED: the probe's ticks {ticks}", file=sys.stderr)
        return 1
    cases = [
        ({"trace": {"tick": None, "ticks": 300, "matched": 300, "fields": [], "counts": {}, "first": []}, "problems": [],
          "frames": {"mean": 0.126}}, {"expect": "match", "matched": None, "differs": None, "frame_mean": 0.13}),
        ({"trace": {"tick": 350, "ticks": 300, "matched": 290, "fields": ["rng"], "counts": {"rng": 10}, "first": [["rng", "1", "2"]]},
          "problems": ["expected a match"]},
         {"expect": {"tick": 350, "fields": ["rng"], "note": "rng: ref=1 ark=2"}, "matched": "290/300", "differs": "rng 10", "frame_mean": None}),
        ({"exit": {"code": 101, "tick": 360, "error": "thread panicked at x"}, "problems": ["arklay failed"]},
         {"expect": {"exit": 101, "note": "arklay stops after tick 360: thread panicked at x"}, "matched": None, "differs": None, "frame_mean": None}),
        ({"trace": {"tick": None, "ticks": 20, "matched": 20, "fields": [], "counts": {}, "first": []},
          "problems": ["only 20 of 300 ticks compared (a trace ended early)"]},
         {"expect": {"ticks": 20, "note": "arklay's trace ends there: only 20 of 300 ticks compared (a trace ended early)"},
          "matched": "20/20", "differs": None, "frame_mean": None}),
    ]
    for result, want in cases:
        got = expectation({"name": "x", "text": "", **result})
        if got != want:
            print(f"re2-sweep self-test FAILED: {result} gives {got}", file=sys.stderr)
            return 1
    if expand_batches(["idle_a"])[:3] != ["idle_a_5", "idle_a_6", "idle_a_7"] or len(batch_names()) != 28:
        print(f"re2-sweep self-test FAILED: the batches {batch_names()}", file=sys.stderr)
        return 1
    print("re2-sweep self-test ok")
    return 0


# ---------------------------------------------------------------- main


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)

    command = commands.add_parser("generate", help="write batches' runs from the install's room files")
    command.add_argument("batches", nargs="+")
    command.add_argument("--game", default=None, help="the RE 2 install (else ARKLAY_RE2_ROOT)")
    command.add_argument("--force", action="store_true", help="replace a run whose entry the room files now give differently")
    command.set_defaults(func=generate)

    def shared(command, jobs: int) -> None:
        command.add_argument("names", nargs="+", help="batches or run names")
        command.add_argument("--out", required=True, help="output directory (not under /tmp)")
        command.add_argument("--game", default=None, help="the RE 2 install (else ARKLAY_RE2_ROOT)")
        command.add_argument("--refs", default=None, help=f"references dir (else ARKLAY_RE2_REFS, else {DEFAULT_REFS})")
        command.add_argument("--jobs", type=int, default=jobs)
        command.add_argument("--via", default="", metavar="COMMAND",
                             help="a command to run each runner call through, such as a machine's job queue")

    command = commands.add_parser("record", help="record the runs' missing references, --jobs at a time")
    shared(command, 3)
    command.add_argument("--work", required=True, help="the Wine prefixes' base: each job records in its own, WORK-1, WORK-2, ...")
    command.add_argument("--timeout", type=int, default=240, help="seconds one recording may take before it counts as hung")
    command.add_argument("--again", action="store_true", help="also try the runs the manifest says can't be recorded")
    command.set_defaults(func=record)

    command = commands.add_parser("judge", help="replay the runs and write their results into the manifest")
    shared(command, 2)
    command.add_argument("--no-check", action="store_true", help="don't replay once more against the results written")
    command.set_defaults(func=judge)

    command = commands.add_parser("table", help="the results as Markdown")
    command.add_argument("--refs-state", action="store_true", help="show a run with a reference and no result as `recorded`")
    command.add_argument("--refs", default=None)
    command.set_defaults(func=table)

    command = commands.add_parser("batches", help="the batches in working order, and how far each is")
    command.set_defaults(func=batches)

    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
