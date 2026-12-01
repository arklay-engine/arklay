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
import functools
import importlib.util
import json
import os
import re
import shlex
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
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


def opcode_table() -> dict[int, tuple[int, str]]:
    """Each script opcode's width and operand signature, from the converter's table (`OPS` in src/scd2/opcode.rs)."""
    table = {int(op, 16): (int(width), signature) for op, signature, width in
             re.findall(r'(?:op|cond)\(0x([0-9A-Fa-f]{2}), "[a-z0-9_]+", "([A-Za-z]*)", (\d+)\)', OPCODES.read_text())}
    if len(table) < 0x8F:
        die(f"{OPCODES} lists {len(table)} opcodes, not the 0x8F of RE 2's script")
    for op, (width, signature) in table.items():
        if 1 + sum(operand_size(kind) for kind in signature) != width:
            die(f"{OPCODES}: opcode 0x{op:02X}'s signature {signature} isn't its {width} bytes")
    return table


def operand_size(kind: str) -> int:
    return 2 if kind in "UILJ" else 1


def block_target(data: bytes, at: int, width: int, signature: str) -> int | None:
    """Where a block's length (`L`, from the instruction's end) or a jump (`J`, from its start) leads, as the
    converter's `block_target` reads them."""
    field = at + 1
    for kind in signature:
        if kind == "L":
            return at + width + struct.unpack_from("<H", data, field)[0]
        if kind == "J":
            return at + struct.unpack_from("<h", data, field)[0]
        field += operand_size(kind)
    return None


EVT_END = 0x01
DOOR_AOT_SET = 0x3B
DOOR_AOT_SET_4P = 0x68


def room_doors(data: bytes, table: dict[int, tuple[int, str]]) -> list[dict]:
    """The door records of a room file's scripts (`door_aot_set` and `door_aot_set_4p`, in the init and the main
    procedure lists, sections 16 and 17): where each stands, and the room, place, turn and cut it leads to.

    Procedures are walked as the converter's reader does (`parse_list`, `decode_procedure` in src/scd2/reader.rs):
    an instruction lies whole inside its procedure, and a list's last procedure, which has no stored end, stops
    at the first `evt_end` past every block and jump it has opened, so bytes after a script are never read as one."""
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
        if any(later < earlier for earlier, later in zip(starts, starts[1:])) or starts[-1] > bound:
            continue
        for index, begin in enumerate(starts):
            last = index + 1 == len(starts)
            end = bound if last else starts[index + 1]
            at, reach = begin, begin
            while at < end and data[at] in table:
                op, (width, signature) = data[at], table[data[at]]
                if at + width > end:
                    break
                reach = max(reach, block_target(data, at, width, signature) or 0)
                if op == DOOR_AOT_SET:
                    fields = struct.unpack_from("<5B8h10B", data, at + 1)
                    x, z, w, d = fields[5:9]
                    doors.append({"at": at, "floor": fields[3], "stands": (x + w // 2, z + d // 2), "to": fields[9:17]})
                elif op == DOOR_AOT_SET_4P:
                    fields = struct.unpack_from("<5B12h10B", data, at + 1)
                    xs, zs = fields[5:13:2], fields[6:13:2]
                    doors.append({"at": at, "floor": fields[3], "stands": (sum(xs) // 4, sum(zs) // 4), "to": fields[13:21]})
                if last and op == EVT_END and at >= reach:
                    break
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
    table = opcode_table()
    files = {}
    for path in sorted(folder.iterdir()):
        found = re.fullmatch(rf"ROOM([{STAGES}][0-9A-F]{{2}}){disc}\.RDT", path.name.upper())
        if found:
            files[found.group(1)] = path.read_bytes()
    doors = {room: room_doors(data, table) if len(data) >= 100 else [] for room, data in files.items()}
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


def write_batch(batch: str, runs: list[dict]) -> None:
    """Replace a batch's file whole: a runner or a sweep command that loads it meanwhile reads the old or the new."""
    path = batch_path(batch)
    scratch = path.with_name(f".{path.name}.{os.getpid()}")
    try:
        scratch.write_text(batch_text(batch, runs))
        os.replace(scratch, path)
    finally:
        scratch.unlink(missing_ok=True)


def read_batch(batch: str) -> list[dict]:
    path = batch_path(batch)
    if not path.exists():
        return []
    with open(path, "rb") as handle:
        return tomllib.load(handle).get("run", [])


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


def update_runs(changes: dict[str, dict], records: dict[str, str] | None = None) -> list[str]:
    """Set keys of runs by name (`None` drops a key), in whichever batch files hold them. With `records`, each
    run's `record` as the caller read it, a run that a `generate --force` has replaced meanwhile is left alone:
    what the caller saw was another setup's. Returns the names left alone."""
    skipped = []
    with manifest_lock():
        left = dict(changes)
        for batch in batch_names():
            runs = read_batch(batch)
            if not any(run["name"] in left for run in runs):
                continue
            for run in runs:
                change = left.pop(run["name"], {})
                if change and records is not None and records.get(run["name"]) != run["record"]:
                    skipped.append(run["name"])
                    continue
                for key, value in change.items():
                    if value is None:
                        run.pop(key, None)
                    else:
                        run[key] = value
            write_batch(batch, runs)
        if left:
            die(f"not in the sweep's manifest: {', '.join(sorted(left))}")
    return skipped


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
    refs = refs_dir(args)
    entries = {character: room_entries(game, character) for character in CHARACTERS}
    FOLDER.mkdir(exist_ok=True)
    (INPUTS / PROBE_INPUT).write_text(probe_text())
    for batch in expand_batches(args.batches):
        sweep, scenario, stage = batch.split("_")
        # Held from the read: a `record` that marks a run meanwhile isn't written over.
        with manifest_lock():
            before = {run["name"]: run for run in read_batch(batch)}
            runs = []
            for room in sorted({room for rooms in entries.values() for room in rooms if room[0] == stage}):
                for character in CHARACTERS:
                    if room not in entries[character]:
                        continue
                    run = make_run(room, character, scenario, sweep, entries[character][room])
                    old = before.get(run["name"])
                    if old is not None:
                        # A recorded run's entry is its reference's, never moved under it. The entry is the `record`
                        # arguments: the setup's place is the reference's once `judge` has seen it.
                        same = all(old.get(key) == run.get(key) for key in ("record", "input"))
                        if not same and (not args.force or (refs / run["name"]).exists()):
                            # A reference is never replaced, and the run's name is its reference's.
                            print(f"{run['name']}: the room files now give another entry; the run's is kept ("
                                  + (f"it has a reference, {refs / run['name']}, recorded from the old one: only once "
                                     "that is removed, here and wherever it was sent, does --force replace the run"
                                     if args.force else "--force replaces it and drops its result") + ")")
                            run = old
                        elif same:
                            run |= {key: old[key] for key in ("setup", *RESULT_KEYS) if key in old}
                    runs.append(run)
            write_batch(batch, runs)
        print(f"{batch}: {len(runs)} runs ({len(runs) - len(before.keys() & {run['name'] for run in runs})} new)")
    return 0


# ---------------------------------------------------------------- record


def refs_dir(args) -> Path:
    return Path(args.refs or os.environ.get("ARKLAY_RE2_REFS") or DEFAULT_REFS).expanduser().resolve()


@functools.cache
def manifest_defaults() -> dict:
    with open(MANIFEST, "rb") as handle:
        return tomllib.load(handle)["defaults"]


@functools.cache
def runner():
    """The regression runner as a module, for what it knows of a reference."""
    spec = importlib.util.spec_from_file_location("re2_regress", RUNNER)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def reference_state(run: dict, refs: Path) -> str | None:
    """None for a run with no reference, "ok" for one whose reference was recorded with the run's own `record`
    arguments and input, else what it was recorded with (the runner's `same_record` check): a run must not be
    judged against the recording of another entry."""
    folder = refs / run["name"]
    if not (folder / "ref.trace").exists():
        return None
    return runner().reference_setup(manifest_defaults() | run, folder) or "ok"


def reference_whole(run: dict, refs: Path) -> bool:
    """Whether a reference's trace ends with the run's last tick, on a whole line: a copy cut short would be
    judged as an arklay that differs or stops there."""
    last = manifest_defaults()["ticks"] if "ticks" not in run else run["ticks"]
    with open(refs / run["name"] / "ref.trace", "rb") as handle:
        handle.seek(0, os.SEEK_END)
        handle.seek(max(0, handle.tell() - 262144))
        tail = handle.read()
    lines = tail.splitlines(keepends=True)
    return bool(lines) and lines[-1].endswith(b"\n") and lines[-1].startswith(f"t={last - 1} ".encode())


def group_alive(group: int) -> bool:
    if not hasattr(os, "killpg"):
        return False  # Windows: the call's own process is all there is to wait for
    try:
        os.killpg(group, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def stop_group(proc: subprocess.Popen, grace: float = 30.0) -> None:
    """End a recording: Ctrl-C to its process group, so that the recorder stops Wine and its display, then a kill
    for what is left of the group once the grace is spent. The group, not its leader, is waited for: a `--via`
    wrapper can exit before the recorder it started."""
    if not hasattr(os, "killpg"):
        proc.terminate()
        proc.wait()
        return
    for signum, wait in ((signal.SIGINT, grace), (signal.SIGKILL, 10.0)):
        if not group_alive(proc.pid):
            break
        try:
            os.killpg(proc.pid, signum)
        except ProcessLookupError:
            break
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline:
            # The leader is reaped here, or it would count as alive for as long as it is a zombie.
            if proc.poll() is not None and not group_alive(proc.pid):
                break
            time.sleep(0.2)
    proc.wait()


def file_mark(path: Path) -> tuple | None:
    try:
        stat = path.stat()
    except OSError:
        return None
    return stat.st_ino, stat.st_mtime_ns, stat.st_size


class Attempt:
    """One recording's files in `<reference>.recording`, apart from what an earlier attempt left there: the
    folder is the runner's, which takes its own lock on the reference before it clears it, so nothing is removed
    here (another sweep or a plain `record` of the same run may be writing it)."""

    def __init__(self, recording: Path) -> None:
        self.recording = recording
        self.stale = {name: file_mark(recording / name) for name in ("ref.log", "ref.trace")}

    def size(self, name: str) -> int:
        """A file's size, -1 while it isn't there or is still the earlier attempt's. The runner renames the
        folder away when the record is whole, at any moment."""
        mark = file_mark(self.recording / name)
        return mark[2] if mark is not None and mark != self.stale[name] else -1

    def progress(self) -> tuple:
        """What the recording has written so far: it goes on for as long as this changes."""
        return tuple(self.size(name) for name in self.stale)

    def read(self, name: str) -> str:
        try:
            return (self.recording / name).read_text(encoding="utf-8", errors="replace") if self.size(name) >= 0 else ""
        except OSError:
            return ""

    def log(self) -> str:
        return self.read("ref.log")

    def last_traced(self) -> tuple[int | None, str | None]:
        """The last tick the recording's trace holds and its room there, or (None, None) with no tick traced."""
        last = None
        for line in self.read("ref.trace").splitlines(keepends=True):
            if line.startswith("t=") and line.endswith("\n"):
                last = line
        if last is None:
            return None, None
        return int(last[2:].split(" ", 1)[0]), (re.search(r" room=(\S+)", last) or [None, None])[1]


# How long a recording may go without writing anything before its recorder has made its folder: the wait for a
# turn in a machine's queue (`--via`).
QUEUE_WAIT = 3600
# How long what a call started may outlive it before it is stopped: a prefix takes one recording at a time.
LINGER = 15.0


class Recorder:
    """The sweep's recordings: `jobs` at a time, each in a Wine prefix of its own, stopped together on Ctrl-C."""

    def __init__(self, args, out: Path) -> None:
        self.args, self.out = args, out
        self.refs = refs_dir(args)
        self.free = [Path(f"{Path(args.work).expanduser()}-{index + 1}") for index in reversed(range(args.jobs))]
        self.lock = threading.Lock()
        self.stopping = threading.Event()
        self.counts: dict[str, int] = {}
        self.journal = open(out / "record.jsonl", "a")

    def once(self, run: dict, work: Path, log: Path) -> tuple[str, str]:
        """One recording of `run`: ("recorded", how long), ("unrecordable", why) when the original itself doesn't
        get there, or ("failed", why) for anything that is the machine's: a launch that dies, a queue that never
        lets it start, a recorder that stalls once its ticks are traced, a record stopped from outside. Only the
        first two are written to the manifest."""
        args = self.args
        attempt = Attempt(self.refs / (run["name"] + ".recording"))
        command = shlex.split(args.via) + [
            sys.executable, str(RUNNER), "--manifest", str(MANIFEST), "--jobs", "1", "--out", str(self.out),
            "--work", str(work), "--refs", str(self.refs), *(["--game", args.game] if args.game else []),
            "record", run["name"]]
        started = time.monotonic()
        stalled = None
        with open(log, "w") as handle:
            if self.stopping.is_set():
                return "failed", "stopped"
            proc = subprocess.Popen(command, cwd=ROOT, stdout=handle, stderr=subprocess.STDOUT, start_new_session=True)
            try:
                # A recording is hung when it has written nothing for `--timeout` seconds, however long it has run:
                # a busy machine slows a record without stopping its ticks.
                seen, since = attempt.progress(), time.monotonic()
                while proc.poll() is None and not self.stopping.is_set():
                    time.sleep(1.0)
                    now = attempt.progress()
                    limit = args.timeout if any(size >= 0 for size in now) else QUEUE_WAIT
                    if now != seen:
                        seen, since = now, time.monotonic()
                    elif time.monotonic() - since > limit:
                        stalled = limit
                        break
            finally:
                # Whatever the call started is gone before its prefix is used again: its own process, and what
                # a `--via` wrapper that returned early left behind.
                deadline = time.monotonic() + LINGER
                while proc.poll() is not None and group_alive(proc.pid) and time.monotonic() < deadline \
                        and not self.stopping.is_set():
                    time.sleep(0.2)
                if proc.poll() is None or group_alive(proc.pid):
                    stop_group(proc)
        if proc.returncode == 0 and stalled is None:
            # Whatever stopped the sweep meanwhile, the reference is there.
            if reference_state(run, self.refs) != "ok":
                return "failed", "the call ended well and left no reference of the run's"
            return "recorded", f"{time.monotonic() - started:.0f} s"
        if self.stopping.is_set():
            return "failed", "stopped"
        said = log.read_text(errors="replace")
        record_log = attempt.log()
        tick, room = attempt.last_traced()
        began = "play begins" in record_log or tick is not None
        why = (record_log.strip().splitlines() or said.strip().splitlines() or ["no output"])[-1]
        if "NOT WHAT THE RUN IS FOR" in said:
            return "unrecordable", f"the warp doesn't leave the player in the room: at tick {tick} the original is in room {traced_room(room)}"
        if tick is not None and tick + 1 >= run.get("ticks", manifest_defaults()["ticks"]):
            # Every tick is traced: what stalls or fails after that is the recorder's end, not the room.
            return "failed", f"the recorder didn't finish after its last tick ({why})"
        if stalled is not None and began:
            return "unrecordable", f"the original hangs after tick {tick}: nothing in {stalled} s"
        if "the game exited" in record_log and began:
            return "unrecordable", f"the original exits after tick {tick}"
        return "failed", f"nothing in {stalled} s before play ({why})" if stalled is not None else why

    def one(self, run: dict) -> None:
        if self.stopping.is_set():
            return
        with self.lock:
            work = self.free.pop()
        try:
            name = run["name"]
            # A prefix takes one recording at a time, another sweep's too.
            with prefix_lease(work, self.stopping) as held:
                if not held:
                    return
                if run.get("unrecordable"):
                    update_runs({name: {"unrecordable": None}})  # `--again`: the runner refuses a run that holds it
                # A launch that dies is the machine's, and a hang or an exit in play is what a stalled machine
                # looks like too: only the same end at the same tick on two attempts is taken as the original's.
                # A warp that ends elsewhere is the game's own doing, the same every time.
                seen: dict[str, int] = {}
                for attempt in (1, 2, 3):
                    verdict, why = self.once(run, work, self.out / f"{name}.record.log")
                    kind = why if verdict == "unrecordable" else verdict
                    seen[kind] = seen.get(kind, 0) + 1
                    if verdict == "recorded" or self.stopping.is_set() or seen[kind] == 2 \
                            or (verdict == "unrecordable" and "the warp doesn't" in why):
                        break
                else:
                    verdict, why = "failed", f"three attempts, no two alike; the last: {why}"
                if verdict == "unrecordable" and seen[kind] < 2 and "the warp doesn't" not in why:
                    verdict, why = "failed", f"stopped after one attempt ({why})"
            if verdict == "unrecordable" or (verdict == "failed" and run.get("unrecordable")):
                # A failed `--again` leaves the run as it was.
                update_runs({name: {"unrecordable": why if verdict == "unrecordable" else run["unrecordable"]}}, {name: run["record"]})
            with self.lock:
                self.counts[verdict] = self.counts.get(verdict, 0) + 1
                self.journal.write(json.dumps({"name": name, "verdict": verdict, "why": why, "attempts": attempt, "at": time.time()}) + "\n")
                self.journal.flush()
                print(f"{name:34} {verdict} ({why}{', attempt ' + str(attempt) if attempt > 1 else ''})", flush=True)
        finally:
            with self.lock:
                self.free.append(work)


@contextlib.contextmanager
def prefix_lease(work: Path, stopping: threading.Event):
    """Hold a Wine prefix for one recording, against another sweep given the same `--work`; False when the sweep
    is stopped before the prefix is free."""
    work.parent.mkdir(parents=True, exist_ok=True)
    with open(f"{work}.lease", "w") as handle:
        held = fcntl is None
        while not held and not stopping.is_set():
            try:
                fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
                held = True
            except BlockingIOError:
                time.sleep(1.0)
        yield held


def on_signal(signum, frame):
    raise KeyboardInterrupt(f"signal {signum}")


# What ends a sweep command from outside, beside Ctrl-C: each is taken as one, so that the command tidies up.
STOP_SIGNALS = [signum for signum in (signal.SIGINT, signal.SIGTERM, getattr(signal, "SIGHUP", None)) if signum is not None]


def record(args) -> int:
    runs = selected_runs(args.names)
    out = Path(args.out).expanduser().resolve()
    out.mkdir(parents=True, exist_ok=True)
    recorder = Recorder(args, out)
    states = {run["name"]: reference_state(run, recorder.refs) for run in runs}
    stale = {name: state for name, state in states.items() if state not in (None, "ok")}
    for name, state in stale.items():
        print(f"{name}: its reference was {state}: it is another entry's, and has to be removed before the run is recorded")
    # A run recorded after all (`re2-regress.py record --force`) is no longer one without a reference.
    found = {run["name"]: {"unrecordable": None} for run in runs if run.get("unrecordable") and states[run["name"]] == "ok"}
    if found:
        update_runs(found)
        print(f"recorded after all, and no longer marked: {', '.join(found)}")
    todo = [run for run in runs if states[run["name"]] is None and (args.again or not run.get("unrecordable"))]
    print(f"{len(runs)} runs: {len(runs) - len(todo)} recorded or not recordable, {len(todo)} to record, {args.jobs} at a time", flush=True)
    pool = concurrent.futures.ThreadPoolExecutor(args.jobs)
    try:
        list(pool.map(recorder.one, todo))
    except BaseException:
        # Each worker stops its own recording, Wine and display with it; nothing interrupts that.
        for signum in STOP_SIGNALS:
            signal.signal(signum, signal.SIG_IGN)
        recorder.stopping.set()
        pool.shutdown(wait=True, cancel_futures=True)
        raise
    finally:
        pool.shutdown()
        recorder.journal.close()
    print("; ".join(f"{count} {verdict}" for verdict, count in sorted(recorder.counts.items())) or "nothing to record")
    return 1 if recorder.counts.get("failed") or stale else 0


# ---------------------------------------------------------------- judge


def handed_over(run: dict, trace: Path) -> dict:
    """What a run's setup takes from its reference, so that arklay starts play where the original's way in left
    the room: the state of the ticks just before `OFFSET`, which arklay, starting in the room, never plays.

    The player's place and turn are the last tick's before play (`OFFSET - 1`). The warp sets the player at the
    door's place, and on that tick the original already makes a pass over the room, which pushes the player out
    of what the door's place stands in (room 102's: 270 units west, and 3 more on the first tick of play). The
    hand-made warp runs give arklay that place too. The cut stays the door record's: where the original shows
    another by then, a script of the room's has set it (room 200's entry scene, cut 11), and arklay's does too.

    Each enemy work's `Dest` (`zd`) and speeds (`zm`'s last three) are those of two ticks before play: the room is
    loaded by then, and the tick before play is already a pass over the room's enemies (a zombie's `Root_ck`
    writes its `Dest` there). Neither is set as an enemy is placed: the work starts as whatever lay at `Mem_top`,
    which after a warp is what the new game's room 100 and the way from it left there. arklay follows that memory
    from a new game's rooms, but its run starts in the room, so the setup hands it over (`set_re2_enemy_dest`,
    `set_re2_enemy_speed`)."""
    room = "{}:{}".format(int(run["room"][0]), int(run["room"][1:], 16))
    setup: dict = {}
    with open(trace, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            fields = dict(token.partition("=")[::2] for token in line.split(" "))
            tick = fields.get("t")
            if tick == str(OFFSET - 2) and fields.get("room") == room and fields.get("zm", "-") not in ("-", ""):
                dests = {slot: values.split(",") for slot, _, values in (row.partition(":") for row in fields.get("zd", "-").split(";")) if values}
                memory: dict = {"enemy_dest": [], "enemy_speed": []}
                for row in fields["zm"].split(";"):
                    slot, _, values = row.partition(":")
                    values = values.split(",")
                    if slot in dests:
                        memory["enemy_dest"].append([int(slot), *map(int, dests[slot])])
                    if len(values) >= 17:
                        memory["enemy_speed"].append([int(slot), *map(int, values[14:17])])
                setup |= {key: rows for key, rows in memory.items() if rows}
            elif tick == str(OFFSET - 1):
                player = fields.get("p", "").split(",")
                if fields.get("room") == room and len(player) >= 4:
                    setup |= {"pos": [int(value) for value in player[:3]], "angle": int(player[3])}
                break
    return setup


HANDED_OVER = ("pos", "angle", "enemy_dest", "enemy_speed")


def door_place(run: dict) -> dict:
    """The place and turn a run's `record` warps to: what its setup starts as."""
    x, y, z, angle = re.search(r"--warp [0-9A-Fa-f]{3}:(-?\d+):(-?\d+):(-?\d+):(-?\d+)", run["record"]).groups()
    return {"pos": [int(x), int(y), int(z)], "angle": int(angle)}


def seed_memory(runs: list[dict], refs: Path) -> set[str]:
    """Write into each recorded run's setup what its reference hands over, where the manifest doesn't hold it yet.
    A run whose setup changes loses its results with it: they were another start's. Returns those runs' names."""
    changes = {}
    for run in runs:
        trace = refs / run["name"] / "ref.trace"
        if not trace.exists():
            continue
        # From the door's place each time, so that nothing a reference no longer hands over stays.
        kept = {key: value for key, value in run["setup"].items() if key not in HANDED_OVER}
        setup = kept | door_place(run) | handed_over(run, trace)
        # In the order every run's setup is written in.
        setup = {key: setup[key] for key in (*run["setup"], *HANDED_OVER) if key in setup}
        if setup != run["setup"]:
            changes[run["name"]] = {"setup": setup} | dict.fromkeys(EXPECT_KEYS)
            run["setup"] = setup
    if changes:
        update_runs(changes, {run["name"]: run["record"] for run in runs})
    return set(changes)


def short(value: str, limit: int = 72) -> str:
    return value if len(value) <= limit else value[:limit - 3] + "..."


# The problems a replay's result may hold that are the result itself: what the manifest expected and didn't get.
VERDICT_PROBLEMS = ("expected ", "only ", "arklay failed")
EXPECT_KEYS = ("expect", "matched", "differs", "frame_mean")


def expectation(result: dict) -> dict | None:
    """The manifest keys a replay's result gives a run: `expect` as the runner judges it, and what the table shows.
    None for a result that is no verdict on the room (a frame that couldn't be compared, a reference cut short)."""
    trace = result.get("trace")
    if trace is None or any(not problem.startswith(VERDICT_PROBLEMS) for problem in result["problems"]):
        return None
    if any(problem.startswith("only ") for problem in result["problems"]) and not trace["short"]:
        return None  # the reference is the short one
    if result.get("exit") and trace["ticks"] == 0:
        # An arklay that fails before its first tick says nothing of the room that a status could tell from any
        # other failure to start (a setup that doesn't load): it is looked at by hand.
        return None
    keys: dict = {"expect": "match", "matched": None, "differs": None, "frame_mean": None}
    if result.get("frames"):
        keys["frame_mean"] = round(result["frames"]["mean"], 2)
    expect, notes = {}, []
    if trace["tick"] is not None:
        expect |= {"tick": trace["tick"], "fields": trace["fields"]}
        notes.append("; ".join(f"{field}: ref={short(ref)} ark={short(ark)}" for field, ref, ark in trace["first"][:4]))
        keys["differs"] = ", ".join(f"{field} {count}" for field, count in trace["counts"].items())
    if result.get("exit"):
        # Where it stops is part of what is expected: the same status anywhere else is another failure.
        expect |= {"exit": result["exit"]["code"], "ticks": trace["ticks"]}
        notes.append("arklay stops: " + short(" ".join(result["exit"]["error"].split()[-40:]), 300))
    elif trace["short"]:
        expect["ticks"] = trace["ticks"]
        notes.append("arklay's trace ends there")
    if expect:
        keys["expect"] = expect | {"note": "; ".join(notes)}
        keys["matched"] = f"{trace['matched']}/{trace['ticks']}"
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
    states = {run["name"]: reference_state(run, refs) for run in runs}
    stale = [f"{name} ({state})" for name, state in states.items() if state not in (None, "ok")]
    stale += [f"{run['name']} (its trace is cut short)" for run in runs if states[run["name"]] == "ok" and not reference_whole(run, refs)]
    if stale:
        die("a reference that isn't its run's: " + "; ".join(stale))
    runs = [run for run in runs if states[run["name"]] == "ok"]
    names = [run["name"] for run in runs]
    if not names:
        die("none of these runs has a reference yet")
    records = {run["name"]: run["record"] for run in runs}
    before = {run["name"]: {key: run.get(key) for key in EXPECT_KEYS} for run in runs}
    for name in seed_memory(runs, refs):
        before[name] = dict.fromkeys(EXPECT_KEYS)
    tag = time.strftime("%Y%m%d-%H%M%S")
    # Played to the end, whatever the manifest expects, so that the result holds every tick's differences.
    results = replay(args, names, out / f"judge-{tag}.jsonl", ["--no-fail-fast", "--no-cache"])
    changes, unjudged = {}, {}
    for name in names:
        result = results.get(name)
        keys = expectation(result) if result is not None else None
        if keys is None:
            unjudged[name] = f"{result['text']} [{'; '.join(result['problems'])}]" if result else "not played"
        else:
            changes[name] = keys
    try:
        for name in update_runs(changes, records):
            unjudged[name] = "the run was generated again meanwhile"
            del changes[name]
        for name in names:
            # The first pass's differing runs leave their worst frames: the manifest holds what is kept of them.
            shutil.rmtree(out / f"{name}.frames", ignore_errors=True)
        if changes and not args.no_check:
            # Once more against what was written: every run is now as the manifest expects, or its result isn't
            # stable and is taken out again, so that the manifest holds only results a replay confirms.
            checked = replay(args, list(changes), out / f"check-{tag}.jsonl", ["--no-cache"])
            for name in changes:
                if name not in checked or checked[name]["problems"]:
                    unjudged[name] = "NOT STABLE: " + (checked[name]["text"] if name in checked else "not played")
            dropped = {name: dict.fromkeys(EXPECT_KEYS) for name in unjudged if name in changes}
            if dropped:
                update_runs(dropped, records)
    except BaseException:
        # A judge that doesn't end (Ctrl-C, a signal, a runner that writes nothing) puts back what the runs held.
        for signum in STOP_SIGNALS:
            signal.signal(signum, signal.SIG_IGN)
        update_runs({name: before[name] for name in changes}, records)
        raise
    tally: dict[str, int] = {}
    for name, keys in changes.items():
        if name not in unjudged:
            expect = keys["expect"]
            kind = "match" if expect == "match" else "arklay stops" if "exit" in expect else "differ"
            tally[kind] = tally.get(kind, 0) + 1
    print(f"{len(names)} runs: " + (", ".join(f"{count} {kind}" for kind, count in sorted(tally.items())) or "none judged")
          + ("" if args.no_check else ", each confirmed by a second replay"))
    for name, why in unjudged.items():
        print(f"{name}: no result written: {why} (see {out / f'judge-{tag}.log'})")
    return 1 if unjudged else 0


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
    table = opcode_table()
    door = struct.pack("<6B8h10B", DOOR_AOT_SET, 3, 1, 0, 2, 0, 100, 200, 40, 60, -1200, -1800, 3400, -416, 4, 0x0A, 7, 1, 0, 0, 0, 0, 0, 0)
    door_4p = struct.pack("<6B12h10B", DOOR_AOT_SET_4P, 4, 1, 0, 0, 0, 0, 0, 40, 0, 40, 80, 0, 80, 5, 0, 6, 1024, 0, 0x1D, 2, 0, 0, 0, 0, 0, 0, 0)
    evt_end = bytes([EVT_END, 0x00])
    # Two procedures. The last one's `evt_end` inside its `if` doesn't end it, the one after the block does, and
    # the door-shaped bytes after that are no script.
    first = bytes([0x00]) + door + evt_end
    inner = evt_end + door_4p + bytes([0x0E, 0x00])
    # (A `for`'s length is the second of its three operands, and counts from the instruction's end.)
    second = struct.pack("<BBHH", 0x0D, 0, len(inner), 2) + inner + evt_end + door
    script = struct.pack("<2H", 4, 4 + len(first)) + first + second
    header = bytearray(8 + 23 * 4)
    header[1] = 3
    struct.pack_into("<I", header, 8 + 17 * 4, len(header))
    doors = room_doors(bytes(header) + script, table)
    want = [((120, 230), 2, (-1200, -1800, 3400, -416, 4, 0x0A, 7, 1)), ((20, 40), 0, (5, 0, 6, 1024, 0, 0x1D, 2, 0))]
    if [(door["stands"], door["floor"], door["to"]) for door in doors] != want:
        print(f"re2-sweep self-test FAILED: the doors read as {doors}", file=sys.stderr)
        return 1
    # A door opcode cut off by its procedure's end takes nothing from the next procedure.
    cut = struct.pack("<2H", 4, 4 + 5) + door[:5] + door[5:] + evt_end
    if room_doors(bytes(header) + cut, table):
        print("re2-sweep self-test FAILED: a door was read across two procedures", file=sys.stderr)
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
    whole = {"tick": None, "ticks": 300, "matched": 300, "fields": [], "counts": {}, "first": [], "wanted": 300, "short": False}
    differs = whole | {"tick": 350, "matched": 290, "fields": ["rng"], "counts": {"rng": 10}, "first": [["rng", "1", "2"]]}
    cut = whole | {"ticks": 20, "matched": 20, "short": True}
    crash = {"code": 101, "tick": 363, "error": "thread panicked at x"}
    none = {"matched": None, "differs": None, "frame_mean": None}
    cases = [
        ({"trace": whole, "problems": [], "frames": {"mean": 0.126}}, none | {"expect": "match", "frame_mean": 0.13}),
        ({"trace": differs, "problems": ["expected a match"]},
         none | {"expect": {"tick": 350, "fields": ["rng"], "note": "rng: ref=1 ark=2"}, "matched": "290/300", "differs": "rng 10"}),
        ({"trace": cut, "exit": crash, "problems": ["arklay failed"]},
         none | {"expect": {"exit": 101, "ticks": 20, "note": "arklay stops: thread panicked at x"}, "matched": "20/20"}),
        # A short trace the manifest already expects comes with no problem, and stays a short trace.
        ({"trace": cut, "problems": []}, none | {"expect": {"ticks": 20, "note": "arklay's trace ends there"}, "matched": "20/20"}),
        ({"trace": differs | {"ticks": 20, "matched": 10, "short": True}, "problems": ["expected a match", "only 20 of 300 ticks compared (a trace ended early)"]},
         none | {"expect": {"tick": 350, "fields": ["rng"], "ticks": 20, "note": "rng: ref=1 ark=2; arklay's trace ends there"},
                 "matched": "10/20", "differs": "rng 10"}),
        ({"trace": whole, "problems": ["no frames to compare"]}, None),
        # A reference cut short and an arklay that never plays a tick are no verdict on the room.
        ({"trace": whole | {"ticks": 295, "matched": 295}, "problems": ["only 295 of 300 ticks compared (a trace ended early)"]}, None),
        ({"trace": whole | {"ticks": 0, "matched": 0}, "exit": crash, "problems": ["arklay failed"]}, None),
        ({"problems": ["stale pack"]}, None),
    ]
    for result, want in cases:
        got = expectation({"name": "x", "text": "", **result})
        if got != want:
            print(f"re2-sweep self-test FAILED: {result} gives {got}", file=sys.stderr)
            return 1
    with tempfile.TemporaryDirectory() as tmp:
        trace = Path(tmp) / "ref.trace"
        trace.write_text(
            "t=342 room=5:10 cam=3 p=10,0,20,512,1,0,200 zm=0:31,1,0,2,87,1,1,1,0,0,30,14,6,65,-7,8,9;2:31,1,0,2,87,1,1,1,0,0,30,14,6,65,1,2,3 zd=0:100,-200\n"
            "t=343 room=5:10 cam=4 p=-260,0,25,500,1,0,200 zm=0:31,1,0,2,103,1,1,1,0,0,30,14,6,65,0,0,0 zd=0:1,1\n"
            "t=344 room=5:10 cam=4 p=-263,0,26,500,1,0,200 zm=- zd=-\n")
        want = {"enemy_dest": [[0, 100, -200]], "enemy_speed": [[0, -7, 8, 9], [2, 1, 2, 3]], "pos": [-260, 0, 25], "angle": 500}
        got = handed_over({"room": "50A"}, trace)
        if door_place(run) != {"pos": [-1200, -1800, 3400], "angle": 3680} or got != want or handed_over({"room": "500"}, trace):
            print(f"re2-sweep self-test FAILED: a reference hands over {got}", file=sys.stderr)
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
    command.add_argument("--refs", default=None, help=f"references dir (else ARKLAY_RE2_REFS, else {DEFAULT_REFS})")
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
    if getattr(args, "game", None):
        # Resolved here: the runner and the recorder start in the checkout, where a relative path would name
        # another install.
        args.game = str(Path(args.game).expanduser().resolve())
    for signum in STOP_SIGNALS[1:]:
        signal.signal(signum, on_signal)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
