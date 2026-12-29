#!/usr/bin/env python3
"""Check arklay's RE 2 against the stored recordings of the original.

Every run in oracle/re2-regress.toml names a reference (a folder in the refs dir
holding ref.trace and, for some, frames/), the arklay run that plays the same
input, the fields to compare, and the expected result: a match, or a known first
divergence. The original is deterministic (oracle/re2.md), so a reference is
recorded once and reused.

  scripts/re2-regress.py --out DIR [NAME...]          run the manifest (or the named runs)
  scripts/re2-regress.py --out DIR --list             list the runs and whether their reference exists
  scripts/re2-regress.py --out DIR record NAME...     record a missing reference (needs wine)
  scripts/re2-regress.py --self-test                  check the frame windows' judge, compare_from and the ignore list, and
                                                      the frame streaming against the post-hoc comparison (check.sh runs it)

Exits non-zero when any run gives an unexpected result. See "The regression
runner" in oracle/re2.md.
"""

from __future__ import annotations

import argparse
import atexit
import bisect
import concurrent.futures
import contextlib
import datetime
import functools
import hashlib
import importlib.util
import io
import json
import multiprocessing
import multiprocessing.util
import os
import random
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
import tracemalloc
import zlib
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "oracle" / "re2-regress.toml"
INPUTS = ROOT / "oracle" / "inputs-re2"
DEFAULT_REFS = "~/.local/share/arklay/re2-refs"
GAME_SCRIPTS = ROOT / "games" / "re2"
DEFAULT_ARKLAY = ROOT / "target" / "fast-release" / ("arklay.exe" if sys.platform == "win32" else "arklay")


def load_oracle():
    spec = importlib.util.spec_from_file_location("oracle", ROOT / "scripts" / "oracle.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules["oracle"] = module
    spec.loader.exec_module(module)
    return module


oracle = load_oracle()


# ---------------------------------------------------------------- manifest


def load_manifest(path: Path) -> tuple[dict, list[dict]]:
    with open(path, "rb") as handle:
        data = tomllib.load(handle)
    defaults = data.get("defaults", {})
    fieldsets = data.get("fields", {})
    entries = list(data.get("run", []))
    # More runs, one file each or one per family, in `<manifest stem>.d/`: a new
    # run there doesn't touch the lines every other new run appends to.
    for extra in sorted((path.parent / f"{path.stem}.d").glob("*.toml")):
        with open(extra, "rb") as handle:
            more = tomllib.load(handle)
        unknown = set(more) - {"run"}
        if unknown:
            raise SystemExit(f"re2-regress: {extra} may only hold [[run]] tables, not {sorted(unknown)}")
        entries.extend(more.get("run", []))
    runs = []
    for entry in entries:
        run = {**defaults, **entry}
        run.setdefault("ref", run["name"])
        fields = run.get("fields", "")
        run["fields"] = fieldsets.get(fields, fields)
        unknown = [name for name in run["fields"].split(",") if name and not oracle.comparable(name)]
        Ignored(run.get("ignore", []))
        unknown += [entry[-1] for entry in run.get("ignore", []) if not oracle.comparable(ignored_field(str(entry[-1])))]
        if "late_fields" in run:
            late = run["late_fields"]
            if not (isinstance(late, list) and [type(value) for value in late] == [int, str] and late[1]):
                raise SystemExit(f"re2-regress: {run['name']}: late_fields {late!r} isn't [tick, \"fields\"]")
            first = run.get("compare_from", run.get("offset", 344))
            last = run.get("ticks", 0)
            if isinstance(run.get("expect"), dict) and "ticks" in run["expect"]:
                last = min(last, first + run["expect"]["ticks"])
            if not first < late[0] < last:
                raise SystemExit(f"re2-regress: {run['name']}: late_fields' tick {late[0]} isn't one the run compares after {first}")
            run["late_fields"] = [late[0], fieldsets.get(late[1], late[1])]
            unknown += [name for name in run["late_fields"][1].split(",") if not oracle.comparable(name)]
        if unknown:
            raise SystemExit(f"re2-regress: {run['name']}: the comparison has no field {', '.join(unknown)}")
        stride = run.get("frame_stride", 1)
        if not isinstance(stride, int) or isinstance(stride, bool) or stride < 1:
            raise SystemExit(f"re2-regress: {run['name']}: frame_stride {stride!r} is not a whole number of 1 or more")
        expect = run.get("expect", "match")
        ends = expect.get("ticks", 1) if isinstance(expect, dict) else 1
        if isinstance(ends, bool) or not isinstance(ends, int) or ends < 0:
            raise SystemExit(f"re2-regress: {run['name']}: expect's ticks {ends!r} is not a number of ticks")
        if isinstance(expect, dict) and "exit" in expect and not expect.get("ticks"):
            # Where arklay stops is part of what is expected: any other failure with the same status is not it,
            # and one before the first tick can't be told from any other failure to start.
            raise SystemExit(f"re2-regress: {run['name']}: expect's exit needs ticks, the ticks (1 or more) compared before arklay stops")
        windows = run.get("frame_windows", [])
        for window in windows if isinstance(windows, list) else [windows]:
            if not (isinstance(window, list) and [type(value) for value in window[:2]] == [int, int] and len(window) == 3
                    and type(window[2]) in (int, float) and window[0] <= window[1]):
                raise SystemExit(f"re2-regress: {run['name']}: frame_windows {window!r} isn't [first tick, last tick, limit]")
        for text in run.get("requires", []):
            try:
                parse_requirement(text)
            except ValueError as error:
                raise SystemExit(f"re2-regress: {run['name']}: requires {text!r}: {error}") from None
        runs.append(run)
    names = [run["name"] for run in runs]
    if len(set(names)) != len(names):
        raise SystemExit("re2-regress: duplicate run names in the manifest")
    return data, runs


def refs_dir(args) -> Path:
    text = args.refs or os.environ.get("ARKLAY_RE2_REFS") or DEFAULT_REFS
    # Absolute: the driver scripts name reference files, and arklay runs them from the repo root.
    return Path(text).expanduser().resolve()


# ---------------------------------------------------------------- requires

# `requires = ["p.hp < 0", "zm*.life <= 0", "snd has 2:10", "die"]`: what a run is for, each somewhere in its
# reference from the run's `offset` on. A key is a field of the comparison (`p.hp`, `room`, `zm3`, `inv`); `zmN.COL`
# or `zm*.COL` (any slot) is one column of an enemy's `zm` (ENEMY_COLUMNS) and `KEY[i]` the i-th comma value of
# any. `KEY` alone holds where the field is present and not `-`; `has V` where an entry of the value (split at
# `/`, `;` or `,`) is V or starts with `V:`, as `snd`'s `2:10:40:0` has `2:10`. Numbers compare as numbers (`0x`
# for hex), anything else as text. `bit N` holds where flag N of a bank's field is up, in `ck`'s and `set`'s
# numbering: `fgscn bit 192` is 3:192, `fgstat bit 3` 1:3.
ENEMY_COLUMNS = ("id", "x", "y", "z", "dir", "r0", "r1", "r2", "r3", "m0", "m1", "m2", "type", "life")
REQUIREMENT = re.compile(r"\s*([A-Za-z0-9_.*-]+?)(?:\.([a-z0-9]+)|\[(\d+)\])?(?:\s+(==|!=|<=|>=|<|>|has|bit)\s+(\S+))?\s*")
# The banks `bit` reads: those traced as their bytes in memory's order, and those traced as one word.
BYTE_BANKS, WORD_BANKS = ("fgscn", "fgcom", "fgitem", "fgitem2"), ("fgstat", "fgroom")


def bank_bit(key: str, value: str, index: int) -> bool:
    """Whether flag `index` is up in a bank's traced value (hex): a word's bit `0x80000000 >> index`, which in the
    bytes of memory's order is bit `0x80 >> (index & 7)` of byte `4 * (index >> 5) + 3 - ((index & 31) >> 3)`."""
    try:
        if key in WORD_BANKS:
            return index < 32 and bool(int(value, 16) & 0x80000000 >> index)
        return bool(bytes.fromhex(value)[4 * (index >> 5) + 3 - ((index & 31) >> 3)] & 0x80 >> (index & 7))
    except (ValueError, IndexError):
        return False


def parse_requirement(text: str) -> tuple[str, str | None, int | None, str | None, str | None]:
    """A `requires` entry as (field, enemy column, value index, operator, value); ValueError for one it can't be."""
    found = REQUIREMENT.fullmatch(text)
    if not found:
        raise ValueError("not `KEY`, `KEY OP VALUE` (OP one of == != < <= > >= has) or `zmN.COL OP VALUE`")
    key, column, index, op, value = found.groups()
    if column is not None:
        if not re.fullmatch(r"zm(\*|0|[1-9][0-9]*)", key):
            # `p.hp` is one field, not `p`'s column `hp`.
            key, column = f"{key}.{column}", None
        elif column not in ENEMY_COLUMNS:
            raise ValueError(f"an enemy's columns are {', '.join(ENEMY_COLUMNS)}")
    if not oracle.comparable(key):
        raise ValueError(f"the comparison has no field {key}")
    if op == "bit" and (key not in BYTE_BANKS + WORD_BANKS or not re.fullmatch(r"[0-9]+", value)):
        raise ValueError(f"`bit` takes a flag's number in one of {', '.join(BYTE_BANKS + WORD_BANKS)}")
    return key, column, None if index is None else int(index), op, value


def number(text: str) -> int | None:
    for base in (10, 0):
        try:
            return int(text, base)
        except ValueError:
            pass
    return None


def requirement_holds(requirement, values: dict[str, str]) -> bool:
    """Whether one tick's fields (`tick_fields`' pairs as a dict) meet a parsed requirement."""
    key, column, index, op, want = requirement
    if key == "zm*":
        found = [value for name, value in values.items() if re.fullmatch(r"zm[0-9]+", name)]
    else:
        found = [values[key]] if key in values else []
    if column is not None:
        found = [parts[ENEMY_COLUMNS.index(column)] for value in found
                 if len(parts := value.split(",")) > ENEMY_COLUMNS.index(column)]
    if index is not None:
        found = [parts[index] for value in found if len(parts := value.split(",")) > index]
    for value in found:
        if value in ("", "-", "absent", "?"):
            continue  # a field the tick doesn't have (`?`: a player value a trace without the player lacks)
        if op is None:
            return True
        elif op == "has":
            if any(entry == want or entry.startswith(want + ":") for entry in re.split(r"[/;,]", value)):
                return True
        elif op == "bit":
            if bank_bit(key, value, int(want)):
                return True
        else:
            left, right = number(value), number(want)
            if left is None or right is None:
                if op in ("==", "!=") and (value == want) == (op == "=="):
                    return True
                continue
            if {"==": left == right, "!=": left != right, "<": left < right, "<=": left <= right,
                    ">": left > right, ">=": left >= right}[op]:
                return True
    return False


def unmet_requirements(run: dict, trace: Path) -> list[str]:
    """The run's `requires` entries that no tick of `trace` from the run's `offset` on meets."""
    wanted = {text: parse_requirement(text) for text in run.get("requires", [])}
    if not wanted:
        return []
    offset = run.get("offset", 344)
    # A tick at a time: a whole game's, parsed, are 2 GB, and a record has the recorder's memory.
    for tick in oracle.trace_ticks(str(trace)):
        if tick.t < offset:
            continue
        values = dict(oracle.tick_fields(tick))
        for text in [text for text, requirement in wanted.items() if requirement_holds(requirement, values)]:
            del wanted[text]
        if not wanted:
            break
    return list(wanted)


# ---------------------------------------------------------------- inputs


def setup_lua(setup: dict, room: str = "") -> str:
    """The Lua of a setup table: what the original's state is at the run's tick 0. `room` is the run's, for the
    enemy works' memory (`enemy_dest`, `enemy_speed`, `enemy_life_u`, `enemy_spl`), whose slot is a number, or "ROOM:SLOT" for a
    room a door leads on to."""
    pair_of = lambda slot: lua_str(slot if isinstance(slot, str) else f"{room}:{slot}")  # noqa: E731
    lines = ["-- generated by scripts/re2-regress.py from oracle/re2-regress.toml", "local api = ..."]
    x, y, z = setup["pos"]
    lines.append(f"api:set_player_pos({x}, {y}, {z})")
    lines.append(f"api:set_player_angle({setup.get('angle', 0)})")
    lines.append(f"api:set_health({setup.get('health', 200)})")
    if "poison" in setup:
        # `poison_timer`: the record's `--var=-9454:5400` has the warp's load take a life and start it at 30.
        lines.append(f"api:set_re2_poison(true, {setup['poison']})")
    if "rnd" in setup:
        lines.append(f"api:set_re2_rnd({setup['rnd']})")
    if "sce_rnd" in setup:
        lines.append(f"api:set_re2_sce_rnd({setup['sce_rnd']})")
    if "camera" in setup:
        lines.append(f"api:set_room_camera({setup['camera']})")
    for bank, index, *value in setup.get("flags", []):
        # A setup's bits in `fg_room`'s first word stand for play since the room's load, but these mirror the
        # record's `--flag`s, which the original's load clears there.
        if bank == 5 and index < 32:
            raise SystemExit(f"setup flag 5:{index}: the room's load clears it in the original; set it in a setup script")
        # A third value of 0 clears the flag, as the record's `--flag BANK:INDEX:0` does.
        lines.append(f"api:set_re2_flag({bank}, {index}" + (", false)" if value == [0] else ")"))
    # The script variables the record's `--var`s set.
    for index, value in setup.get("vars", []):
        lines.append(f"api:set_re2_var({index}, {value})")
    # A script variable of the next enemy placed in a slot of a room (`["ROOM:SLOT", index, value]`): a work byte
    # the enemy's script keeps in a variable and the original leaves as the work's memory held it.
    for pair, index, value in setup.get("enemy_var", []):
        lines.append(f"api:set_re2_enemy_var({lua_str(pair)}, {index}, {value})")
    # The inventory the record's `--give`s and `--equip` make: `items` as (slot, id, count), `equip` the weapon held.
    for slot, item, count in setup.get("items", []):
        lines.append(f"api:set_item_slot({slot}, {item}, {count})")
    if "equip" in setup:
        lines.append(f"api:set_equipped({setup['equip']})")
    # What the room's enemy works held as the original's load placed them (`Dest` and the speeds are whatever lay
    # at `Mem_top`): a warp's memory is the original's way there, which arklay's start in the room doesn't have.
    for slot, x, z in setup.get("enemy_dest", []):
        lines.append(f"api:set_re2_enemy_dest({pair_of(slot)}, {x}, {z})")
    for slot, x, y, z in setup.get("enemy_speed", []):
        lines.append(f"api:set_re2_enemy_speed({pair_of(slot)}, {x}, {y}, {z})")
    # A character's `D_life_u` (slot 32: the partner's work), which only five ids' inits (`Spl_in41` and so on) write.
    for slot, value in setup.get("enemy_life_u", []):
        lines.append(f"api:set_re2_enemy_life_u({pair_of(slot)}, {value})")
    # The `L_spl` (and `Dir_spl`, when its top two bits are up) of an enemy another one makes, which nothing writes
    # until a partner looks at it.
    for slot, *words in setup.get("enemy_spl", []):
        lines.append(f"api:set_re2_enemy_spl({pair_of(slot)}, {', '.join(str(word) for word in words)})")
    # The nine words of `kara_rootck2`'s frame a route search that finds no route takes `Dest` from: what the
    # recording's stack held there (its trace's `rk`), which is the session's and no other recording's.
    if "root_stack" in setup:
        if len(setup["root_stack"]) != 9:
            raise SystemExit("setup root_stack: nine words, as the reference's rk lists them")
        lines.append(f"api:set_re2_root_stack({', '.join(str(word) for word in setup['root_stack'])})")
    return "\n".join(lines) + "\n"


def route_searches(trace: Path) -> list[tuple[int, list[list[int]]]]:
    """The words a reference's route searches with no route read (`rk=SLOT:flag,word,...;...`, hex; the slot is
    -1 for a work that is neither an enemy's nor the partner's): each tick with one, and its different sets of
    nine in the order met."""
    searches: list[tuple[int, list[list[int]]]] = []
    with open(trace, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            found = re.match(r"t=(\d+) .* rk=(\S+)", line)
            if not found:
                continue
            frames: list[list[int]] = []
            for row in found.group(2).split(";"):
                words = [int(word, 16) for word in row.partition(":")[2].split(",")]
                if words not in frames:
                    frames.append(words)
            searches.append((int(found.group(1)), frames))
    return searches


def route_words(trace: Path) -> list[int] | None:
    """The words a reference's first route search with no route read, for a setup's `root_stack`; None when it
    made none."""
    return next((frames[0] for _, frames in route_searches(trace)), None)


def route_changes(run: dict, trace: Path) -> dict[int, list[int]]:
    """Where a reference's searches read other words than the last one did, by arklay's traced tick: `root_stack` is
    what the first read, and the driver hands these over as their tick comes. The stack changes under a session:
    natively a tick now and again finds Windows's own words there (addresses in its libraries). Only for a run
    whose setup hands over the first, and for a title run, which has no setup table: every tick that searches hands over
    its words there, since each game the title starts is a new session, which begins with arklay's own. arklay plays
    the pass before `offset` as its first tick begins, so a change from that pass to the next can't be told from one
    before both: the later words stand for the two."""
    title = run.get("ui") == "title"
    if not title and "root_stack" not in run.get("setup", {}):
        return {}
    offset, changes, last = run.get("offset", 344), {}, None
    for tick, frames in route_searches(trace):
        if title or (frames[0] != last and last is not None):
            changes[max(tick - offset, 0)] = frames[0]
        last = frames[0]
    return changes


def root_stack_fault(run: dict, trace: Path) -> tuple[str | None, str | None]:
    """A run whose setup table hands over `root_stack`: why it can't be replayed (the words aren't its
    reference's first `rk`: the reference was recorded again, or the key was copied from another run's), and a
    note when the searches of one tick read more than one frame, since only the first of a tick is handed over. A
    title run, whose words come from its reference alone, can only have the note."""
    given = run.get("setup", {}).get("root_stack")
    title = run.get("ui") == "title"
    if given is None and not title:
        return None, None
    searches = route_searches(trace)
    listed = lambda words: "[" + ", ".join(f"0x{word:x}" if word > 4096 else str(word) for word in words) + "]"  # noqa: E731
    if not searches and not title:
        return "its setup hands over a root_stack, and its reference shows no route search without a route (rk): drop the key", None
    if not title and [word & 0xFFFFFFFF for word in given] != searches[0][1][0]:
        return f"its setup's root_stack isn't what its reference's searches read: root_stack = {listed(searches[0][1][0])}", None
    split = [str(tick) for tick, frames in searches if len(frames) > 1]
    if split:
        return None, f"the reference's route searches read different frames within tick {', '.join(split)}, and only a tick's first is handed over"
    return None, None


def setup_place(run: dict) -> dict[str, tuple[int, ...] | str]:
    """The player's place, angle and camera a run's setup starts arklay with: the table's `pos`, `angle` and
    `camera`, or the numbers of its script's last calls. A call given anything but numbers is kept as its text."""
    calls = {"pos": "set_player_pos", "angle": "set_player_angle", "camera": "set_room_camera"}
    if not run.get("setup_script"):
        given = {key: run.get("setup", {}).get(key) for key in calls}
        return {key: tuple(value) if key == "pos" else (value,) for key, value in given.items() if value is not None}
    path = INPUTS / run["setup_script"]
    text = path.read_text(encoding="utf-8")
    text = re.sub(r"--\[(=*)\[.*?\]\1\]|--[^\n]*", "", text, flags=re.DOTALL)
    place = {}
    for key, call in calls.items():
        if found := re.findall(rf"\b{call}\s*\(([^)]*)\)", text):
            try:
                place[key] = tuple(int(value.strip(), 0) for value in found[-1].split(","))
            except ValueError:
                place[key] = found[-1].strip()
    return place


def start_place_fault(run: dict) -> str | None:
    """Why a run recorded from a `--warp` doesn't start arklay as the warp starts the original: its setup gives
    another place, angle or camera (none is angle 0 and cut 0). The original's load tests the camera zones at the
    warp's place, and the pass after it pushes the player out of what they stand in; arklay's start does both, so a
    setup that gives where the push left them has the first test find the pushed place's cut (#1281)."""
    if "--w" not in run.get("record", "") or run.get("offset", 344) != 344 or run.get("ui", "game") != "game":
        return None
    if run.get("setup_script") and not (INPUTS / run["setup_script"]).is_file():
        return None  # the run says that the script is missing
    warp = record_args(run).warp
    if not warp:
        return None
    try:
        x, y, z, angle, *cut = (int(part, 0) for part in warp.split(":")[1:])
    except ValueError:
        return f"its record's --warp {warp} isn't ROOM:X:Y:Z:ANGLE[:CUT]"
    wanted = {"pos": (x, y, z), "angle": (angle & 0xFFF,), "camera": (cut[0] if cut else 0,)}
    given = {"pos": "none", "angle": (0,), "camera": (0,), **setup_place(run)}
    if not isinstance(given["angle"], str):
        given["angle"] = (given["angle"][0] & 0xFFF,)
    words = lambda value: value if isinstance(value, str) else ", ".join(map(str, value))  # noqa: E731
    wrong = [f"{key} {words(given[key])} (the warp's is {words(value)})" for key, value in wanted.items() if given[key] != value]
    if not wrong:
        return None
    return f"its setup doesn't start where its record's --warp does: {'; '.join(wrong)}. arklay makes the load's push itself"


def choice_args(run: dict) -> list[str]:
    """The new game's choice a run asks for, as the arguments of `oracle-re2.py record` (the original's title route
    takes them; arklay's start takes the same through `choice_options`)."""
    choice = []
    if run.get("difficulty", "normal") != "normal":
        choice += ["--difficulty", run["difficulty"]]
    if run.get("arrange"):
        choice.append("--arrange")
    return choice


def choice_options(run: dict) -> list[str]:
    """The new game's choice a run asks for (`difficulty = "hard"`, `arrange = true`), as `load_game_pack` options,
    for both engines: the original's title route and arklay's start take the same options. It is not in the setup
    script, which runs after the room's first load."""
    choice = []
    if run.get("difficulty", "normal") != "normal":
        choice.append(f"difficulty = {lua_str(run['difficulty'])}")
    if run.get("arrange"):
        choice.append("arrange = true")
    return choice


def lua_str(text: str) -> str:
    """`text` as a Lua string literal."""
    out = []
    for byte in text.encode():
        char = chr(byte)
        if char in '"\\' or byte < 0x20 or byte >= 0x7F:
            out.append(f"\\{byte:03d}")
        else:
            out.append(char)
    return '"' + "".join(out) + '"'


# The recorder's words for the keyboard's own arrows, which KEYCONFIG's page reads in place of the pad: arklay's
# screens have one set of directions. A key by its name (`key:X`, a letter or a digit, or a paging key) is handed to
# arklay with `press_key` on its line's first tick when the line before held another, as the recorder hands it to
# `Kb_get_state` or `FUN_00432670`.
KEYBOARD_BUTTONS = {"kbup": "up", "kbdown": "down", "kbleft": "left", "kbright": "right"}
# The recorder's named keys (its `NAMED_KEYS`) by arklay's names for them, SDL's.
NAMED_KEYS = {"pageup": "PageUp", "pagedown": "PageDown", "end": "End", "home": "Home", "delete": "Delete"}


def key_button(word: str) -> str:
    """An input word as arklay's button or key: `key:q` is `key:Q`, as the recorder's virtual key is one, and
    `key:pageup` is `key:PageUp`."""
    if word in KEYBOARD_BUTTONS:
        return KEYBOARD_BUTTONS[word]
    if word.startswith("key:") and len(word) == 5:
        return "key:" + word[4:].upper()
    if word.startswith("key:") and word[4:].lower() in NAMED_KEYS:
        return "key:" + NAMED_KEYS[word[4:].lower()]
    return word


def input_entries(path: Path) -> dict[int, list[str]]:
    """An arklay input file (`<tick> <button>...` lines, `#` comments) as the buttons each line holds from its
    tick on; the last line at a tick wins."""
    held = {}
    for number, line in enumerate(path.read_text().splitlines(), 1):
        words = line.split("#", 1)[0].split()
        if not words:
            continue
        if not words[0].isdigit():
            raise SystemExit(f"re2-regress: {path}:{number}: `{words[0]}` is not a tick number")
        buttons = [key_button(word) for word in words[1:]]
        if sum(":" in button for button in buttons) > 1:
            raise SystemExit(f"re2-regress: {path}:{number}: one key per line, as the recorder hands one over")
        held[int(words[0])] = buttons
    return dict(sorted(held.items()))


# The loop of every run's driver script: the input's buttons from their traced tick on, a frame after each traced
# tick `shots` holds (every one without it), until `ticks` ticks are traced or the bound is spent (the trace then ends early, which the judge reports).
DRIVER_LOOP = """
local applied, keys_held
local updates, bound = 0, ticks * 2 + 10000
while trace_ticks() < ticks and updates < bound do
    local index = trace_ticks()
    if index ~= applied then
        applied = index
        -- What the original's stack held for this tick's route searches, where it isn't what the last one's read.
        if root_stacks[index] then game:set_re2_root_stack(table.unpack(root_stacks[index])) end
        local buttons = held[index]
        if buttons then
            release()
            -- A key by its name (`key:X`) is pressed on the line's first tick, as KEYCONFIG's page and the save screen read it,
            -- unless the line before held it already.
            local plain, keys = {}, {}
            for _, button in ipairs(buttons) do
                if button:find(":", 1, true) then
                    keys[button] = true
                    if not (keys_held and keys_held[button]) then press_key(button) end
                else
                    plain[#plain + 1] = button
                end
            end
            keys_held = keys
            if #plain > 0 then hold(table.unpack(plain)) end
        end
    end
    -- Only a tick whose frame is compared is drawn, and the ticks before it that it may still show.
    if draw_ticks then draw_ticks(drawn == nil or drawn[index] == true) end
    tick()
    updates = updates + 1
    if after_tick then after_tick() end
    if frames and trace_ticks() > index and (shots == nil or shots[index]) then
        if capture(frames .. string.format("/f%05d.bmp", index)) == false then print("undrawn-frame " .. index) end
    end
end
if after_run then after_run() end
"""


# `redirect_stderr` swaps the process's `sys.stderr`: the replays' threads parse one at a time.
RECORDER_PARSE = threading.Lock()


@functools.lru_cache(maxsize=1)
def recorder_parser() -> argparse.ArgumentParser:
    """The recorder's own parser. Building it is most of a parse, and the self-test reads every run's record."""
    return load_recorder().build_parser()


def record_args(run: dict) -> argparse.Namespace:
    """The run's `record` arguments as the recorder reads them (its own parser, which takes an option abbreviated and
    the last of one given twice)."""
    said = io.StringIO()
    try:
        with RECORDER_PARSE, contextlib.redirect_stderr(said):
            return recorder_parser().parse_args(
                ["record", "--ticks", str(run.get("ticks", 1)), "--trace", "ref.trace", *shlex.split(run["record"])])
    except SystemExit:
        reason = (said.getvalue().strip().splitlines() or ["no reason given"])[-1]
        raise SystemExit(f"re2-regress: {run['name']}: the recorder refuses the record's arguments ({reason})") from None


def no_enemies_lua(run: dict) -> str | None:
    """The setup call that switches arklay's enemies off as the record's `--no-enemies` switches off the original's
    (`remove_enemies` at the top of every tick, from before the run's first), its kept slots and room with it; None
    for a run whose record leaves the enemies on, a `--boot` record (the title's route never applies it) or one whose
    `--no-enemies-room` no `ROOM` can be."""
    if "record" not in run or run.get("ui", "game") != "game":
        return None
    record = record_args(run)
    if not record.no_enemies or not 0 <= (record.no_enemies_room or 0) <= 0xFF:
        return None
    # A slot or room no enemy is in keeps nothing.
    keep = [str(slot) for slot in record.keep_enemy if slot >= 0]
    keep += [f"{room:03X}:{slot}" for room, slot in record.keep_enemy_in if 0 <= room <= 0xFFF and slot >= 0]
    room = "" if record.no_enemies_room is None else f", {record.no_enemies_room}"
    kept = "{ " + ", ".join(lua_str(entry) for entry in keep) + " }" if keep else "{}"
    return f"game:set_re2_no_enemies({kept}{room})"


def play_flags_lua(run: dict) -> str | None:
    """For a run from the title, the record's `--flag`s raised as `record --boot` raises them: once, when play begins
    (the player's life has been set for more than the recorder's SETTLE_TICKS ticks). None for a run whose record
    raises none."""
    if "record" not in run:
        return None
    flags = record_args(run).flag
    if not flags:
        return None
    sets = " ".join(
        f"game:set_re2_flag({int(bank, 0)}, {int(index, 0)}" + (", false)" if value == ["0"] else ")")
        for bank, index, *value in (flag.split(":") for flag in flags))
    settle = load_recorder().SETTLE_TICKS
    return (
        "local play_settled = 0\n"
        "local after_tick_before = after_tick\n"
        "function after_tick()\n"
        "    if after_tick_before then after_tick_before() end\n"
        f"    if play_settled <= {settle} and mode() == \"play\" and game:health() ~= 0 then\n"
        "        play_settled = play_settled + 1\n"
        f"        if play_settled > {settle} then {sets} end\n"
        "    end\n"
        "end"
    )


def play_setup_lua(chunk: str) -> str:
    """A title run's `setup_script`, run once, after the tick on which the title hands over to the game: before the
    game's first tick of play, and before the record's `--flag`s, which wait for the life to settle. The room the game
    starts in is placed by then, so what the script says of the original's memory (`set_re2_enemy_dest`,
    `set_re2_enemy_speed`, `set_re2_enemy_var`) reaches the rooms after it. The first session in play takes it: an
    attract demo's, if the run idles into one."""
    return ("local play_set_up = false\n"
            "local after_tick_before_setup = after_tick\n"
            "function after_tick()\n"
            "    if after_tick_before_setup then after_tick_before_setup() end\n"
            "    if not play_set_up and mode() == \"play\" then\n"
            "        play_set_up = true\n"
            f"        do {chunk.replace('local api = ...', 'local api = game').rstrip()}\n"
            "        end\n"
            "    end\n"
            "end")


def driver_lua(run: dict, ctx: dict, screen: str, ticks: int, trace: Path, input_path: Path, setup: Path | None,
               saves_dir: Path, frames_dir: Path | None, voice: list[int] | None, films: list[int] | None = None,
               shots: list[tuple[int, int]] | None = None, drawn: list[tuple[int, int]] | None = None,
               root_stacks: dict[int, list[int]] | None = None) -> str:
    """The arklay driver script of one run: the boot, the setup, the trace and the scripted input. `root_stacks`: the
    words to hand over as a tick comes (`route_changes`). `drawn`: the
    ranges of arklay's traced ticks to draw (`drawn_ticks`), every one when None. `shots`: the
    ranges of arklay's traced ticks (its indexes) to capture a frame after, every one when None."""
    options = [f"save_dir = {lua_str(str(saves_dir))}"]
    lines = ["-- generated by scripts/re2-regress.py", "strict(false)"]
    if screen != "game":
        # A screen before play (`ui = "title"`): arklay boots it, and the reference is a `--boot` record.
        if screen != "title":
            raise SystemExit(f"re2-regress: {run['name']}: arklay can only boot the title screen, not `{screen}`")
        if "special" in run:
            # config.ini's SPECIAL, which the record's `--config SPECIAL=N` sets.
            options.append(f"title_special = {int(run['special'])}")
        if "gallery" in run:
            # config.ini's GALLERY0 to GALLERY4, which the record's `--config GALLERYn=0x...` set.
            options.append("title_gallery = { " + ", ".join(str(int(word)) for word in run["gallery"]) + " }")
        if "extreme" in run:
            # Its ExFlag and ExTime00 to ExTime22, which the record's `--config`s set.
            options.append("title_extreme = { " + ", ".join(str(int(word)) for word in run["extreme"]) + " }")
        if "seed" in run:
            # The first value of the title's generator, which the record took from the clock: its pick of Leon or
            # Claire for the attract demo.
            options.append(f"title_seed = {int(run['seed'])}")
        if "keys" in run:
            # config.ini's `KeyDef` and `JoyDef_Emulated` in the install the reference was recorded from.
            keys = run["keys"]
            options.append(f"title_keys = {{ keys = {lua_str(keys['keys'])}, pad = {lua_str(keys['pad'])} }}")
        lines.append(f"load_game_pack({lua_str(str(ctx['pack']))}, {{ {', '.join(options)} }})")
        # `boot = true`: from the game's boot, the warning before the title, as the record has it from its tick 0.
        lines.append("open_title({ boot = true })" if run.get("boot") else "open_title()")
        # The sound device and the voice lines' lengths wait on the title for the game it starts: a `--boot`
        # record has sound unless the run says not, and its doors hold for the music.
        trace_options = []
        if run.get("sound", True):
            trace_options.append("sound = true")
        if voice is not None:
            trace_options.append(voice_option(voice))
        lines.append(f"trace_start({lua_str(str(trace))}, {{ {', '.join(trace_options)} }})")
        flags = play_flags_lua(run)
        if flags:
            lines.append(flags)
        if setup is not None:
            lines.append(play_setup_lua(setup.read_text()))
    else:
        options += choice_options(run)
        lines.append(f"load_game_pack({lua_str(str(ctx['pack']))}, {{ {', '.join(options)} }})")
        boot = [f"character = {int(run.get('character', 0))}"]
        # `room = "new"` starts arklay's new game, as the original's record does, in its start room.
        if run["room"] != "new":
            boot += [f"room = {lua_str(str(run['room']))}", f"player = {int(run.get('player', 0))}"]
        lines.append(f"new_game({{ {', '.join(boot)} }})")
        # The setup chunk takes the game state as its argument (`local api = ...`).
        chunk = setup.read_text().replace("local api = ...", "local api = game")
        lines += ["do", chunk.rstrip("\n"), "end"]
        switch = no_enemies_lua(run)
        if switch:
            # After the chunk, so the record's switch is the one followed, whether or not the setup makes the call.
            lines.append(switch)
        # Settled as an authored start, as the original's `--warp` is, though the chunk may edit nothing.
        lines.append("mark_authored()")
        trace_options = ["all_frames = true"]
        if run.get("mono"):
            # config.ini's SoundChannels, which the record's `--config SoundChannels=1` sets: the speakers on MONO.
            trace_options.append("mono = true")
        if run.get("sound", True):
            trace_options.append("sound = true")
            if voice is not None:
                trace_options.append(voice_option(voice))
        if films is not None:
            trace_options.append("film_pads = { " + ", ".join(str(pads) for pads in films) + " }")
        lines.append(f"trace_start({lua_str(str(trace))}, {{ {', '.join(trace_options)} }})")
    held = ", ".join(
        f"[{tick}] = {{ {', '.join(lua_str(button) for button in buttons)} }}"
        for tick, buttons in input_entries(input_path).items()
    )
    lines.append(f"local held = {{ {held} }}")
    stacks = ", ".join(f"[{tick}] = {{ {', '.join(map(str, words))} }}" for tick, words in (root_stacks or {}).items())
    lines.append(f"local root_stacks = {{ {stacks} }}")
    lines.append(f"local ticks = {ticks}")
    lines.append(f"local frames = {lua_str(str(frames_dir)) if frames_dir else 'nil'}")
    for name, chosen in (("shots", shots), ("drawn", drawn)):
        if chosen is None:
            lines.append(f"local {name} = nil")
        else:
            ranges = ", ".join(f"{{ {a}, {b} }}" for a, b in chosen)
            lines.append(f"local {name} = {{}}\nfor _, r in ipairs({{ {ranges} }}) do for i = r[1], r[2] do {name}[i] = true end end")
    if screen == "game" and run.get("saves"):
        refs = {count: path for path in reference_saves(ctx["refs"] / run["ref"]) if (count := save_count(path)) is not None}
        entries = ", ".join(f"[{count}] = {lua_str(str(path))}" for count, path in sorted(refs.items()))
        lines.append(f"local save_refs = {{ {entries} }}")
        lines.append(SAVE_IMAGE_CHECK)
    return "\n".join(lines) + "\n" + DRIVER_LOOP


# A run that keeps its saves (`saves = true`) compares the original's save image of each save arklay makes with the
# reference's file of the same save count, under the image's mask (`src/save/re2_image.rs`). After every update the
# driver reads the save count from arklay's image (`re2_save_image`, offset 0x220), and when a save raises it by one prints
# `save-image COUNT JSON`, the regions that differ (`-` for a save the reference keeps no file of, one a later save
# overwrote), and `save-folder COUNT JSON`, the save folder as the engine reads it back (`re2_saves`). At the end it
# prints `save-final JSON`, the folder again with each kept save's image (the game the file holds, as a load applies
# it) compared with the reference's. `judge_save_images` reads the lines.
SAVE_IMAGE_CHECK = """
local saves_seen
local function save_count(image)
    return image:byte(0x221) | image:byte(0x222) << 8
end
function after_tick()
    local count = save_count(re2_save_image())
    if saves_seen == nil then saves_seen = count end
    if count == saves_seen then return end
    -- A save raises the count by one; any other change is the work replaced
    -- (the main game's results make the next scenario's, at 0xFFFF).
    local raised = (count - saves_seen) & 0xFFFF == 1
    saves_seen = count
    if not raised then return end
    local ref = save_refs[count]
    if ref then
        local _, differ = re2_save_image(ref)
        print("save-image " .. count .. " " .. json(differ))
    else
        print("save-image " .. count .. " -")
    end
    print("save-folder " .. count .. " " .. json(re2_saves()))
end
function after_run()
    print("save-final " .. json(re2_saves(save_refs)))
end
"""


def listed_saves(ref_dir: Path) -> list[tuple[str, str]] | None:
    """The save files a reference's `meta.txt` lists (`save: NAME SHA256`, or `save: none`), or None when it lists
    none at all (a reference recorded before `saves` kept them)."""
    meta = ref_dir / "meta.txt"
    lines = [line[len("save: "):] for line in meta.read_text().splitlines() if line.startswith("save: ")] \
        if meta.exists() else []
    if not lines:
        return None
    if lines == ["none"]:
        return []
    return [tuple(line.rsplit(" ", 1)) for line in lines]


def reference_saves(ref_dir: Path) -> list[Path]:
    """The reference's save files that `meta.txt` lists and that are there."""
    return [path for name, _ in listed_saves(ref_dir) or [] if (path := ref_dir / "saves" / name).is_file()]


def save_count(path: Path) -> int | None:
    """The save count a save image holds (offset 0x220), or None for a file that isn't one."""
    data = path.read_bytes()
    return int.from_bytes(data[0x220:0x222], "little") if len(data) == 0x800 else None


def newest_first(paths: list[Path]) -> list[Path]:
    """Save files in the order the save screen lists them: by the file's write time, newest first (`Card_write`'s
    sort on `Save_open_fp`'s `GetFileTime`), the name breaking a tie."""
    return sorted(paths, key=lambda path: (-path.stat().st_mtime_ns, path.name))


def traced_writes(trace: Path) -> list[tuple[int, int, int, int]]:
    """The original's writes in order, overwritten saves included: each change of `sv`'s last value (`0x98E9BC`'s
    low word, the count) while the save screen runs, as `(count, previous, state, picked)`. The write tick's state
    is 0x22 for a new file and 0x20 for a save's row, and `picked` (`Cursor` plus the top row, `sv`'s fifth and
    sixth values) is the row's place among the folder's saves, newest first, from 1."""
    writes, last = [], None
    with open(trace) as lines:
        for line in lines:
            found = re.search(r" sv=(\S+)", line)
            if not found or found.group(1) == "-":
                continue
            values = found.group(1).split(",")
            count = int(values[-1])
            if last is not None and count != last:
                writes.append((count, last, int(values[2], 16), int(values[4]) + int(values[5])))
            last = count
    return writes


# The write tick's state: a new file's reveal, and a save's row's (`Card_access`, `oracle/re2.md`).
WRITE_NEW, WRITE_OVER = 0x22, 0x20


def folder_after_writes(writes: list[tuple[int, int, int, int]], start: list[int]) -> tuple[list[list[int]], list[str]]:
    """The saves the folder holds after each of `writes`, newest first, from the folder's `start` (newest first): a
    new file's write adds one, and a row's write replaces the save on that row. Also what doesn't add up: a write
    that isn't the count before it plus one (`Card_access` raises the low word by one), or one whose count the
    folder already holds."""
    folder, after, problems = list(start), [], []
    for count, previous, state, picked in writes:
        if count != (previous + 1) & 0xFFFF:
            problems.append(f"save {count} follows save {previous}: a write raises the count by one")
        if state == WRITE_OVER:
            if not 1 <= picked <= len(folder):
                problems.append(f"save {count} overwrites row {picked} of a folder of {len(folder)}")
            else:
                del folder[picked - 1]
        elif state != WRITE_NEW:
            problems.append(f"save {count} is written in state {state:#x}, neither a new file's nor a row's")
        if count in folder:
            problems.append(f"save {count} is written while the folder holds a save {count}")
        folder.insert(0, count)
        after.append(list(folder))
    return after, problems


def json_lines(out_text: str, tag: str) -> list[tuple[int | None, object]]:
    """arklay's `TAG [COUNT] JSON` lines, in order: the count (None where the tag has none) and the JSON, None for
    `-`."""
    found = []
    for line in out_text.splitlines():
        if not line.startswith(tag + " "):
            continue
        rest = line[len(tag) + 1:]
        count = None
        if tag != "save-final":
            text, _, rest = rest.partition(" ")
            count = int(text)
        found.append((count, None if rest == "-" else json.loads(rest)))
    return found


def regions_text(differ: list[dict]) -> str:
    return ", ".join(f"{d['region']} at 0x{d['offset']:03x} (ours {d['ours']}, theirs {d['theirs']})" for d in differ)


def judge_save_images(ref_dir: Path, out_text: str, start: list[int] = ()) -> tuple[str, list[str]]:
    """The save images' verdict.

    - The original's writes are the changes of its trace's `sv` count, in order; each must raise the count by one.
      arklay's `save-image` lines must be the same counts in the same order, each once.
    - Which saves the folder holds after each write follows from the write's kind and row (`folder_after_writes`,
      from `start`, the folder's saves before the run, newest first). arklay's folder after each write, as the
      engine reads it back, must hold those counts, so a wrong row's file going fails as well as a missing write.
    - `meta.txt` must list a file of each save kept at the end and no other, and they must be what the reference's
      `saves/` holds, each with its listed hash. arklay's image of each kept save on its write tick, and the image
      of the game its file holds at the end, must match the reference's under the mask.
    - Every file in arklay's folder must be a usable RE 2 save: its RE 2 trailer parses and applies."""
    problems = []
    listed = listed_saves(ref_dir)
    if listed is None:
        return "save images: meta.txt lists no saves", ["the reference's meta.txt lists no saves: record it again"]
    stored = sorted(path.name for path in (ref_dir / "saves").iterdir()) if (ref_dir / "saves").is_dir() else []
    if sorted(name for name, _ in listed) != stored:
        problems.append(f"the reference's saves/ holds {stored}, meta.txt lists {sorted(name for name, _ in listed)}")
    refs = {}
    for name, digest in listed:
        path = ref_dir / "saves" / name
        if not path.is_file():
            problems.append(f"the reference's {name} is missing")
            continue
        data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            problems.append(f"the reference's {name} isn't the file meta.txt lists")
            continue
        count = save_count(path)
        if count is None:
            problems.append(f"the reference's {name} isn't a 2048-byte save image")
            continue
        if count in refs:
            problems.append(f"the reference keeps two files of save {count}")
        refs[count] = name
    writes = traced_writes(ref_dir / "ref.trace")
    after, unfollowed = folder_after_writes(writes, list(start))
    problems += unfollowed
    survivors = after[-1] if after else list(start)
    if sorted(survivors) != sorted(refs):
        problems.append(f"the original's folder should keep saves {sorted(survivors)}, meta.txt lists {sorted(refs)}")
    made = json_lines(out_text, "save-image")
    folders = json_lines(out_text, "save-folder")
    final = json_lines(out_text, "save-final")
    wanted = [count for count, _, _, _ in writes]
    if [count for count, _ in made] != wanted or [count for count, _ in folders] != wanted:
        problems.append(f"arklay wrote saves {[count for count, _ in made]}, the original {wanted}")
    else:
        for (count, differ), (_, folder), expected in zip(made, folders, after):
            held = sorted(row.get("count", -1) for row in folder)
            if held != sorted(expected):
                problems.append(f"after save {count} arklay's folder holds saves {held}, the original's {sorted(expected)}")
            if count not in survivors:
                continue
            if differ is None:
                problems.append(f"save {count}: arklay's driver had no reference for it")
            elif differ:
                problems.append(f"save {count}'s image differs: {regions_text(differ)}")
    if len(final) != 1:
        problems.append(f"arklay's run printed {len(final)} save-final lines")
        final = [(None, [])]
    rows = final[0][1]
    for row in rows:
        if "error" in row:
            problems.append(f"arklay's {row['name']} isn't a usable RE 2 save: {row['error']}")
        elif row.get("count") in refs and row.get("differ") is None:
            problems.append(f"arklay's {row['name']} wasn't compared with the reference")
        elif row.get("differ"):
            problems.append(f"arklay's {row['name']} holds a game whose image differs: {regions_text(row['differ'])}")
    counts = sorted(row["count"] for row in rows if "count" in row)
    if counts != sorted(survivors):
        problems.append(f"arklay's save folder holds saves {counts}, the original's {sorted(survivors)}")
    matched = sum(1 for count, differ in made if count in refs and differ == [])
    text = f"save images {matched}/{len(survivors)} match" if survivors else "no saves, as the original"
    if len(writes) > len(survivors):
        text += f" ({len(writes)} written)"
    return text, problems


def shift_input(source: Path, dest: Path, shift: int, drop_early: bool = False) -> None:
    """The input with every tick moved `shift` ticks earlier, for a run that starts at the original's tick `shift`.

    With `drop_early`, what the input does before `shift` is left out (the pad is neutral at `shift`, as the manifest
    says by using it) and the run starts with a neutral line."""
    out = []
    for line in source.read_text().splitlines():
        text = line.strip()
        if not text or text.startswith("#"):
            continue
        tick, _, rest = text.partition(" ")
        moved = int(tick) - shift
        if moved < 0 and drop_early:
            continue
        if moved < 0:
            raise SystemExit(f"{source}: tick {tick} is before the shift of {shift}")
        out.append(f"{moved} {rest}".rstrip())
    if drop_early and not (out and out[0].split()[0] == "0"):
        out.insert(0, "0")
    dest.write_text("\n".join(out) + "\n")


# ---------------------------------------------------------------- traces


def drop_sound_3_line(line: str) -> str:
    """A trace line without the `3:` entries of `snd`: arklay's --room start plays room sounds the original's warp doesn't."""

    def clean(match):
        kept = [x for x in match.group(1).split("/") if x != "-" and not x.startswith("3:")]
        return " snd=" + ("/".join(kept) or "-")

    return re.sub(r" snd=(\S+)", clean, line)


def film_pads(ref_dir: Path) -> list[int]:
    """How many of its own `Pad_set`s each film in play took, in order, in a recording made with the films on
    (`--config MovieEnable=1`), as the recorder's `ref.log` says. They are no ticks: the game stands still under a
    film, which runs on the wall clock. A run with `films_from_ref` hands arklay these (`trace_start`'s
    `film_pads`)."""
    log = (ref_dir / "ref.log").read_text()
    return [int(count) for count in re.findall(r"^a film ran (\d+) of its own Pad_sets before tick \d+$", log, re.M)]


def voice_option(voice: list[int]) -> str:
    """`trace_start`'s `voice_ticks` option for the lines' lengths `voice`."""
    return "voice_ticks = { " + ", ".join(str(held) for held in voice) + " }"


def voice_ticks(trace: Path) -> list[int]:
    """How long each voice line of play held `fg_status`'s voice bit (flag 1:26, `0x20`) in the recording, in order. The
    prologue's narration (`pro` is set) comes before the game that takes the lengths.

    With `--sound` the original ends a line by DirectSound's clock, so a line's length in ticks follows the
    recording's pace (`oracle/re2-deviations.md`, "Voice lines"); a run with `voice_from_ref` hands arklay these."""
    held = []
    start = None
    with open(trace) as lines:
        for line in lines:
            tick = re.match(r"t=(\d+) ", line)
            status = re.search(r" fgstat=([0-9a-f]+)", line)
            if not tick or not status:
                continue
            on = int(status.group(1), 16) & 0x20 != 0 and (" pro=" not in line or " pro=- " in line)
            if on and start is None:
                start = int(tick.group(1))
            elif not on and start is not None:
                held.append(int(tick.group(1)) - start)
                start = None
    return held


# The flag-bank fields a reference recorded before they existed lacks (`fgitem` is newer than the rest).
# A run that names one of them against such a reference would compare `absent` with arklay's value on
# every tick; the runner says why instead. Only these keys are checked: others (`em`, `hk`) are
# legitimately absent from some ticks.
# `fglock` is a bit of `fgstat`: a reference has it where it has `fgstat`.
BANK_FIELDS = ("fgitem", "fgroom", "fgscn", "fgstat", "fglock")


def missing_bank_fields(ref: list, offset: int, fields: str) -> list[str]:
    """The bank fields `fields` names that the reference carries on no compared tick."""
    named = [name for name in fields.split(",") if name in BANK_FIELDS] if fields else []
    present = set()
    for tick in ref[offset:]:
        present.update(key for key, _ in oracle.tick_fields(tick))
    return [name for name in named if name not in present]


IGNORED_FIELD = re.compile(r"(?P<field>[^\[\]*]+)(?:\[(?P<columns>\d+(?:,\d+)*)\])?")


def ignored_field(name: str) -> str:
    """The field an `ignore` entry's name is about: `spl` for `spl` and for `spl[5,6]`."""
    return name.partition("[")[0]


class Ignored:
    """What a run's `ignore` list names. An entry is [tick, field], or [first, last, field] for a run of ticks; a
    range that ends before it starts is a manifest error. A field followed by columns, `spl[5,6]`, leaves out those
    of its comma-separated values alone, counted from 0 as the runner prints the row: the others are compared."""

    def __init__(self, ignore):
        self.whole: set = set()
        self.columns: dict[tuple, frozenset] = {}
        for entry in ignore:
            if len(entry) not in (2, 3) or any(type(tick) is not int for tick in entry[:-1]):
                raise SystemExit(f"re2-regress: ignore entry {entry} is not [tick, field] or [first, last, field]")
            first, last = entry[0], entry[-2]
            if last < first:
                raise SystemExit(f"re2-regress: ignore entry {entry} ends before it starts")
            name = IGNORED_FIELD.fullmatch(str(entry[-1]))
            if name is None:
                raise SystemExit(f"re2-regress: ignore entry {entry}: {entry[-1]!r} is not a field or field[column,...] (one field: no *)")
            keys = ((tick, name["field"]) for tick in range(first, last + 1))
            if name["columns"] is None:
                self.whole.update(keys)
                continue
            columns = frozenset(int(column) for column in name["columns"].split(","))
            for key in keys:
                self.columns[key] = self.columns.get(key, frozenset()) | columns

    def covers(self, tick: int, difference) -> bool:
        """Whether `difference`, (field, reference's value, arklay's), is all accounted for on that reference tick."""
        field, ref, ark = difference
        if (tick, field) in self.whole:
            return True
        columns = self.columns.get((tick, field))
        # A side with no row (`absent`, `-` or empty) differs as a whole, not in a column.
        if columns is None or not {"absent", "-", ""}.isdisjoint((ref, ark)):
            return False
        ours, theirs = ref.split(","), ark.split(",")
        return len(ours) == len(theirs) and all(a == b or n in columns for n, (a, b) in enumerate(zip(ours, theirs)))


def drop_ignored(rows, skip: Ignored) -> tuple[list, int]:
    """The differing ticks left once the ignored differences are dropped, and how many ticks had an ignored
    field that actually differed (a tick in an ignored range that matched is not counted)."""
    divergent = []
    ignored = 0
    for row in rows:
        kept = [d for d in row["differences"] if not skip.covers(row["ref_t"], d)]
        if len(kept) < len(row["differences"]):
            ignored += 1
        if kept:
            divergent.append((row["ref_t"], kept))
    return divergent, ignored


class TraceJudge:
    """`oracle.compare_pair` and `drop_ignored` fed one arklay tick at a time: the comparison from reference tick
    `offset` (arklay's `ark_offset`), leaving out what the manifest says differs for a known reason. The live comparison that stops a run early and the one of a finished trace are this one."""

    def __init__(self, ref: list, offset: int, fields: str, ignore=(), ark_offset: int = 0, late=None):
        self.ref, self.offset, self.ark_offset = ref, offset, ark_offset
        self.names = fields.split(",") if fields else None
        # `late_fields`: [tick, fields], what is compared instead from that reference tick on.
        self.late_from, late_fields = late or (None, "")
        self.late_names = late_fields.split(",")
        self.skip = Ignored(ignore)
        self.missing = missing_bank_fields(ref, offset, fields)
        self.seen = self.length = self.divergent = self.ignored = 0
        self.first = None  # (reference tick, kept differences) of the first tick that differs
        self.chosen: dict[tuple, bool] = {}  # `oracle.selected`'s answers, by field and whether `late_fields` hold
        self.counts: dict[str, int] = {}  # the ticks each field differs on (`--results`)
        self.last_ref = None  # the reference tick of the last tick compared

    def compared(self, tick, late: bool) -> dict[str, str]:
        """The fields of `tick` that are compared."""
        fields, names = {}, self.late_names if late else self.names
        for key, value in oracle.tick_fields(tick):
            chosen = self.chosen.get((key, late))
            if chosen is None:
                chosen = self.chosen[key, late] = oracle.selected(key, names)
            if chosen:
                fields[key] = value
        return fields

    def feed(self, tick) -> None:
        index, self.seen = self.seen, self.seen + 1
        if index < self.ark_offset or self.offset + index - self.ark_offset >= len(self.ref):
            return
        left = self.ref[self.offset + index - self.ark_offset]
        self.length += 1
        self.last_ref = left.t
        late = self.late_from is not None and left.t >= self.late_from
        ours = self.compared(left, late)
        theirs = self.compared(oracle.drop_untraced(left, tick), late)
        differences = [
            (key, ours.get(key, "absent"), theirs.get(key, "absent"))
            for key in sorted(set(ours) | set(theirs))
            if ours.get(key, "absent") != theirs.get(key, "absent")
        ]
        kept = [d for d in differences if not self.skip.covers(left.t, d)]
        if len(kept) < len(differences):
            self.ignored += 1
        if kept:
            self.divergent += 1
            for key, _, _ in kept:
                self.counts[key] = self.counts.get(key, 0) + 1
            if self.first is None:
                self.first = (left.t, kept)

    def result(self) -> dict:
        if self.missing:
            return {
                "ticks": 0, "matched": 0, "tick": 0, "fields": self.missing, "ignored": 0, "counts": {}, "first": [],
                "detail": [f"the reference has no {name} (recorded before it existed): record it again or drop the field"
                           for name in self.missing],
            }
        first = self.first
        return {
            "ticks": self.length,
            "matched": self.length - self.divergent,
            "tick": first[0] if first else None,
            "fields": [d[0] for d in first[1]] if first else [],
            "detail": [f"{k}: ref={a} ark={b}" for k, a, b in first[1][:3]] if first else [],
            "ignored": self.ignored,
            "counts": dict(sorted(self.counts.items(), key=lambda item: (-item[1], item[0]))),
            "first": [list(difference) for difference in first[1]] if first else [],
        }


def compare_traces(ref_path: Path, ark_path: Path, offset: int, fields: str, ignore=(), ark_offset: int = 0) -> dict:
    """Compare from reference tick `offset` (arklay's `ark_offset`), leaving out the (reference tick, field) pairs the manifest says differ for a known reason."""
    judge = TraceJudge(oracle.parse_trace(str(ref_path)), offset, fields, ignore, ark_offset)
    if not judge.missing:
        for tick in oracle.parse_trace(str(ark_path)):
            judge.feed(tick)
    return judge.result()


class TraceWatch:
    """arklay's trace read as arklay writes it, each whole line fed to a `TraceJudge` (arklay writes the trace
    through a buffer, so lines arrive a few at a time). With `fail_fast`, `poll` says to stop arklay once the
    comparison's verdict can't change: at the first difference `expect` doesn't name (the run has failed), or once
    the one it names is confirmed and the run's frames (to `hold`, a reference tick) are captured. A run that keeps
    its saves plays to its end unless it has failed: its saves are judged at the end."""

    # How much of the trace a `poll` reads at most, about 500 ticks: arklay plays faster than the ticks are compared, and
    # the frames it has written meanwhile wait for the poll to end.
    PIECE = 1 << 20

    def __init__(self, path: Path, judge: TraceJudge, run: dict, transform, fail_fast: bool, hold: int | None):
        self.path, self.judge, self.run, self.transform = path, judge, run, transform
        self.fail_fast, self.hold = fail_fast and not judge.missing, hold
        self.handle = None
        self.pending = ""
        self.header = False
        self.asked = False  # `poll` said to stop arklay
        self.killed = False  # and arklay was still running when `stop` killed it

    def read(self, until_stop: bool = False, size: int = -1) -> None:
        """Feed the whole lines arklay has written, or those of the next `size` characters, up to the one that decides
        to stop it with `until_stop`."""
        if self.handle is None:
            try:
                self.handle = open(self.path, encoding="utf-8", errors="replace", newline="")
            except FileNotFoundError:
                return
        text, start = self.pending + self.handle.read(size), 0
        while not (until_stop and self.asked) and (end := text.find("\n", start)) >= 0:
            line, start = text[start:end], end + 1
            if not self.header:
                self.header = True
                if not line.startswith("oracle-trace v1"):
                    raise SystemExit(f"{self.path}: not an oracle trace (header: {line.strip()!r})")
                continue
            line = self.transform(line).strip()
            if line:
                self.judge.feed(oracle.parse_tick(line))
                self.asked = self.fail_fast and self.stop_now()
        self.pending = text[start:]

    def stop_now(self) -> bool:
        if self.judge.first is None:
            return False
        tick, differences = self.judge.first
        if judge_trace(self.run, {"tick": tick, "fields": [d[0] for d in differences]}):
            return True
        expect = self.run.get("expect")
        if self.run.get("saves") or (isinstance(expect, dict) and ("ticks" in expect or "exit" in expect)):
            # Judged at the end: the saves, or where arklay's trace ends and how arklay exits.
            return False
        return self.hold is None or (self.judge.last_ref is not None and self.judge.last_ref > self.hold)

    def stop(self, proc) -> None:
        """Kill arklay, which `stream_frames` may have paused, if it is still running, and wait for it. One that
        exited by itself first is judged as a run played out (its exit status, its whole trace)."""
        if proc.poll() is None:
            proc.kill()
            self.killed = True
        set_paused(proc, False)
        proc.wait()

    def poll(self) -> bool:
        """Read what arklay has written; whether to stop it now."""
        self.read(until_stop=True, size=self.PIECE)
        return self.asked

    def finish(self, stopped: bool) -> None:
        """Read the rest once arklay has exited (to the tick that stopped it, if it was stopped). A stopped
        arklay's last line may be cut short: it is dropped from a kept trace."""
        self.read(until_stop=stopped)
        if not stopped and self.pending.strip():
            # A last line with no newline, which arklay doesn't write.
            self.pending += "\n"
            self.read()
        if self.handle is not None:
            self.handle.close()
        if stopped and self.path.exists():
            with open(self.path, "r+b") as trace:
                data = trace.read()
                trace.truncate(data.rfind(b"\n") + 1)


def trace_text(cmp: dict) -> str:
    if cmp["tick"] is None:
        extra = f" (not counting {cmp['ignored']} known differences)" if cmp["ignored"] else ""
        return f"trace MATCH {cmp['ticks']} ticks{extra}"
    shown = ",".join(cmp["fields"][:4]) + ("..." if len(cmp["fields"]) > 4 else "")
    return f"trace {cmp['matched']}/{cmp['ticks']} ticks, first differs at tick {cmp['tick']} ({shown})"


def judge_trace(run: dict, cmp: dict) -> str | None:
    """None when the trace is what the manifest expects, else why not."""
    expect = run.get("expect", "match")
    if expect == "match" or "tick" not in expect:
        # `{ ticks = N }` alone: a trace that matches as far as it goes, and ends early (`finish_run`).
        return None if cmp["tick"] is None else "expected a match"
    if cmp["tick"] is None:
        return f"expected a first divergence at tick {expect['tick']}, got a match (update the manifest)"
    if cmp["tick"] != expect["tick"] or set(cmp["fields"]) != set(expect["fields"]):
        return (
            f"expected first divergence at tick {expect['tick']} in {','.join(expect['fields'])}, "
            f"got tick {cmp['tick']} in {','.join(cmp['fields'])}"
        )
    return None


# ---------------------------------------------------------------- frames


def open_shared_image(path: Path):
    """Open a frame arklay has just written. On Windows another process (the virus scanner) can hold a new
    file for a moment, and the open is refused meanwhile: try again for up to two seconds."""
    from PIL import Image

    for _ in range(100):
        try:
            return Image.open(path)
        except PermissionError:
            time.sleep(0.02)
    return Image.open(path)


def arklay_picture(path: Path):
    """A frame arklay has written, in RGB. Pillow takes a BMP of just black and white for one bit a pixel, where
    arklay's has a byte for each: a white flash came out as thin lines."""
    from PIL import Image

    image = open_shared_image(path)
    if image.mode == "1":
        data = path.read_bytes()
        start, depth = struct.unpack_from("<I", data, 10)[0], struct.unpack_from("<H", data, 28)[0]
        if depth == 8:
            pixels = bytes(255 if index else 0 for index in range(256))
            image = Image.frombytes("L", image.size, data[start:].translate(pixels), "raw", "L", (image.width + 3) & ~3, -1)
    return image.convert("RGB")


# Where the game's 640x480 picture is in a reference's frame, and the size it is compared at, arklay's.
GAME_AREA, PICTURE_SIZE = (3, 29, 643, 509), (320, 240)
# The shared cache keeps the references' frames as they are compared (`reference_picture`), 60 to 100 KB each, up to
# PICTURES_BYTES. All the references' are some thirty times that, so only a runner whose runs fit all together adds
# any (`pictures_root`), and only on a disk with PICTURES_FREE bytes to spare. The version goes up with what a file
# holds.
PICTURES_VERSION, PICTURES_BYTES, PICTURES_FREE, PICTURE_BYTES = 1, 2 << 30, 10 << 30, 100_000


class Pictures(NamedTuple):
    """Where a reference's pictures are kept, and whether to keep those not there yet."""
    folder: Path
    add: bool


def reference_picture(ref_png: Path, kept: Pictures | None):
    """A reference's frame as it is compared: the game area boxed down to 320x240. Decoding the 1024x768 PNG is nearly
    all a frame's comparison costs, so the picture is kept in `kept` under the PNG's name, with the PNG's
    size and time, and read from there while those are the PNG's. One that can't be read or written is made again."""
    from PIL import Image

    path = kept and kept.folder / ref_png.stem
    with open(ref_png, "rb") as png:
        stat = os.fstat(png.fileno())
        stamp = struct.pack("<Qq", stat.st_size, stat.st_mtime_ns)
        if path is not None:
            try:
                data = path.read_bytes()
                if data[: len(stamp)] == stamp:
                    return Image.frombytes("RGB", PICTURE_SIZE, zlib.decompress(data[len(stamp):]))  # it checks the bytes
            except (OSError, ValueError, zlib.error):
                pass
        image = Image.open(png)
        if image.mode != "RGB":
            image = image.convert("RGB")
        picture = image.resize(PICTURE_SIZE, Image.BOX, box=GAME_AREA)
    if path is not None and kept.add:
        part = path.with_name(f"{path.name}.{os.getpid()}.{threading.get_ident()}.part")
        try:
            kept.folder.mkdir(parents=True, exist_ok=True)
            part.write_bytes(stamp + zlib.compress(picture.tobytes(), 1))
            os.replace(part, path)
        except OSError:  # a full disk, or on Windows a picture another runner is reading
            with contextlib.suppress(OSError):
                part.unlink(missing_ok=True)
    return picture


MOVIE_IDX_RE = re.compile(r"^t=(\d+) .* movie=[^, ]*,(\d+),")


def hold_ends(ref_trace: Path) -> set[int]:
    """The reference ticks that are the first `WinMain` presents after a hold: `Movie_idx` (the `movie` field's second
    value, what is left after the tick's decrement) is 0 on the tick and on the one before, and was 1 on the one
    before that, whose frame and the next were still held. The three lines must be three ticks in a row. None for a
    trace without the field. A `Movie_set(1)` reads 0 after its own tick's decrement, so a hold of one frame doesn't
    show in the field: one set on what would be a hold's first presented tick holds that tick too, and the field can't
    say so (no recording has one; `late_pictures` asks for more than a hold's end)."""
    ends, ticks, held = set(), [], []
    with open(ref_trace, encoding="utf-8") as trace:
        for line in trace:
            found = MOVIE_IDX_RE.match(line)
            if not found or (ticks and int(found.group(1)) != ticks[-1] + 1):
                ticks, held = [], []
            if not found:
                continue
            ticks, held = [*ticks[-2:], int(found.group(1))], [*held[-2:], int(found.group(2))]
            if held == [1, 0, 0]:
                ends.add(ticks[-1])
    return ends


def late_pictures(ref_dir: Path, ticks: list[int]) -> list[int]:
    """The ticks of `ticks` whose picture in the reference is late: still the picture of the tick before.

    The recorder takes a tick's picture off the display. Until it could ask when the tick's own had been drawn (a
    record with `--rush`), it waited a bounded time for the display to change, and stored what the display showed when
    that ran out. So a picture that came later than that is the tick before's. It can be told where the picture has
    to change: on the first tick presented after a hold (`hold_ends`), when a room or a camera has just been loaded.
    Two recordings of the same ticks of the original differ in exactly such a frame (#752: `route_claire_a_diamond`'s
    tick 26697 is its 26696 again, `route_claire_a_spade`'s is the new camera's picture, and every other picture
    around it is the same in both).

    A tick is late when the reference has its picture, the one before and the one after, the first two have the same
    game area, pixel for pixel, and the third differs: the new picture did come, a tick after the hold let it. A hold
    that ends on the picture before it and stays there (a room that fades in from black, the boot's black frames) is
    what the original shows, and is compared like any other tick."""
    from PIL import Image

    frames = ref_dir / "frames"
    ends = hold_ends(ref_dir / "ref.trace") & set(ticks)

    @functools.lru_cache(maxsize=8)
    def area(tick: int) -> bytes | None:
        try:
            with Image.open(frames / f"t{tick:06d}.png") as image:
                return image.convert("RGB").crop(GAME_AREA).tobytes()
        except OSError:
            return None

    def late(tick: int) -> bool:
        own, after = area(tick), area(tick + 1)
        return own is not None and after is not None and own == area(tick - 1) and own != after

    return sorted(tick for tick in sorted(ends) if late(tick))


def compared_ticks(run: dict, ctx: dict) -> list[int]:
    """The reference ticks whose frames this runner compares for `run`, none without frames."""
    ref_dir = ctx["refs"] / run["ref"]
    if not run.get("frames") or not (ref_dir / "frames").is_dir():
        return []
    offset, (first, last) = run.get("offset", 344), run["frames"]
    shots = frame_shots(ref_dir, first, last, frame_stride(run, ctx), run.get("frame_windows", ()))
    return [tick for tick in shots if 0 <= tick - offset < run["ticks"] - offset]


def pictures_root(cache: Path, runs: list[dict], ctx: dict, limit: int = PICTURES_BYTES) -> Pictures | None:
    """Where the shared cache keeps the references' pictures, by what is kept, so that a change to it finds none of
    the old ones. This runner adds its own when they all fit in `limit` bytes (else each would push out another's),
    and room is made for them first."""
    root = cache / "pictures" / f"{PICTURES_VERSION}-{'-'.join(map(str, GAME_AREA + PICTURE_SIZE))}"
    need, own = 0, {}  # each folder's ticks, which runs may share
    for run in runs:
        # A reference that isn't whole is the run's to report.
        with contextlib.suppress(OSError, ValueError):
            if need <= limit and (ticks := compared_ticks(run, ctx)):
                held = own.setdefault(pictures_name(ctx["refs"] / run["ref"] / "frames"), set())
                need -= len(held) * PICTURE_BYTES
                held.update(ticks)
                need += len(held) * PICTURE_BYTES
    if not need:
        return None
    fits = need <= limit
    prune_pictures(root, limit, set(own) if fits else set(), need if fits else 0)
    return Pictures(root, fits)


def pictures_name(frames: Path) -> str:
    return f"{frames.parent.name}-{hashlib.sha256(str(frames.resolve()).encode()).hexdigest()[:12]}"


def pictures_folder(root: Pictures | None, frames: Path, free: int = PICTURES_FREE) -> Pictures | None:
    """The folder under `root` that keeps the pictures of the reference folder `frames`, marked as used now. None are
    added with under `free` bytes free on the disk."""
    if root is None:
        return None
    folder, add = root.folder / pictures_name(frames), False
    with contextlib.suppress(OSError):
        if root.add:
            folder.mkdir(parents=True, exist_ok=True)
            add = shutil.disk_usage(folder).free >= free
        os.utime(root.folder)
        os.utime(folder)
    return Pictures(folder, add)


def prune_pictures(root: Path, limit: int, own: set[str], need: int) -> None:
    """Make room in `root` for the `need` bytes the folders `own` hold or will: remove the others past `limit` bytes
    with them, the longest unused first. What a killed runner left (`*.part`) goes too, and another version's root
    unused for a week."""
    now, others, held = time.time(), [], 0
    with contextlib.suppress(OSError):
        for old in root.parent.iterdir():
            if old != root and now - old.stat().st_mtime > 7 * 86400:
                shutil.rmtree(old, ignore_errors=True)
    with contextlib.suppress(OSError):
        for folder in list(os.scandir(root)):
            size = 0
            with contextlib.suppress(OSError):  # another runner may be removing it
                used = os.stat(folder.path).st_mtime
                for entry in os.scandir(folder.path):
                    with contextlib.suppress(OSError):  # or have just put a part in its place
                        stat = entry.stat()
                        if entry.name.endswith(".part") and now - stat.st_mtime > 3600:
                            os.unlink(entry.path)
                            os.utime(folder.path, (used, used))  # which made it look just used
                        else:
                            size += stat.st_size
                if folder.name in own:
                    held += size
                else:
                    others.append((used, folder.path, size))
    total = max(need, held)
    for _, path, size in sorted(others, reverse=True):
        total += size
        if total > limit:
            shutil.rmtree(path, ignore_errors=True)


def frame_error(ref_png: Path, ark_bmp: Path, boxes_variants, pictures: Pictures | None = None) -> list[float] | None:
    """Mean error of one tick: the original's 640x480 frame cropped to the game area and boxed down to 320x240, against arklay's.

    One error per entry of `boxes_variants`, each a list of rectangles blanked on both sides first (`[]` for the plain error).
    None when the reference has no frame for this tick. Both the streaming and the post-hoc comparisons use this.
    `pictures` is where the reference's pictures are kept (`reference_picture`)."""
    from PIL import ImageChops, ImageDraw, ImageStat

    if not ref_png.exists():
        return None
    ref0 = reference_picture(ref_png, pictures)
    ark0 = arklay_picture(ark_bmp)
    result = []
    for boxes in boxes_variants:
        ref, ark = ref0, ark0
        if boxes:
            ref, ark = ref0.copy(), ark0.copy()
            for image in (ref, ark):
                draw = ImageDraw.Draw(image)
                for x0, y0, x1, y1 in boxes:
                    draw.rectangle((x0, y0, x1 - 1, y1 - 1), fill=(0, 0, 0))
        result.append(sum(ImageStat.Stat(ImageChops.difference(ref, ark)).mean) / 3)
    return result


def frame_errors(ref_dir: Path, ark_dir: Path, first: int, last: int, offset: int, variants,
                 pictures: Pictures | None = None) -> list[list[tuple[float, int]]]:
    """Per variant of `frame_error`, the (error, tick) of each tick in first..last that both sides have a frame for."""
    errors = [[] for _ in variants]
    for tick in range(first, last + 1):
        ark_bmp = ark_dir / f"f{tick - offset:05d}.bmp"
        if not ark_bmp.exists():
            continue
        values = frame_error(ref_dir / f"t{tick:06d}.png", ark_bmp, variants, pictures)
        if values is not None:
            for out, value in zip(errors, values):
                out.append((value, tick))
    return errors


def over(mean: float, limit: float) -> bool:
    """Whether a mean is over a run's limit, as it is printed: a limit copied from a run's line holds for that run."""
    return round(mean, 2) > limit


def judge_means(run: dict, plain: float, boxed: float | None) -> list[str]:
    """`frame_max_mean` on the plain mean, and `boxed_max_mean` on the mean with the run's `boxes` blanked on both
    sides: the limit for a run whose boxes hold what can't match (the save labels' wall-clock dates and times), so
    the rest of the frame keeps a tight one. A `boxed_max_mean` without `boxes` is refused."""
    problems = []
    limit = run.get("frame_max_mean")
    if limit is not None and over(plain, limit):
        problems.append(f"frame mean {plain:.2f} is over {limit}")
    boxed_limit = run.get("boxed_max_mean")
    if boxed_limit is not None:
        if boxed is None:
            problems.append("boxed_max_mean needs boxes")
        elif over(boxed, boxed_limit):
            problems.append(f"frame mean {boxed:.2f} with the boxes blanked is over {boxed_limit}")
    return problems


def every_tick(errors: list[tuple[float, int]], stride: int) -> list[tuple[float, int]]:
    """A strided replay's errors as if it had compared every tick. The compared ones hold every frame of the event
    windows and one in `stride` of the rest, so a mean of theirs leans to the windows'. A tick between two compared
    ones at most a stride apart has the error on the line between theirs, but the earlier one's when the later starts
    a window (is off the stride, or has the tick after it compared too), as that is the event itself, and the later
    one's when only the earlier ends one."""
    compared = {tick for _, tick in errors}
    filled = errors[:1]
    for (before, start), (after, end) in zip(errors, errors[1:]):
        if 1 < end - start <= stride:
            left, right = before, after
            if end % stride != 0 or end + 1 in compared:
                right = before
            elif start % stride != 0 or start - 1 in compared:
                left = after
            filled += [(left + (right - left) * (tick - start) / (end - start), tick) for tick in range(start + 1, end)]
        filled.append((after, end))
    return filled


def tick_mean(errors: list[tuple[float, int]], stride: int = 1) -> float:
    """The mean error over every tick (`every_tick`): what is printed and what a limit is held to, so that a limit
    means the same whether it was taken from a replay of every frame or a strided one, and whichever it judges. The
    ticks before the first compared one and after the last, fewer than a stride each, count for nothing."""
    filled = every_tick(errors, stride)
    return sum(e for e, _ in filled) / len(filled)


def judge_windows(windows, errors, stride: int = 1) -> tuple[list[str], list[str]]:
    """`frame_windows`: each `[first, last, max_mean]` judged on the frames of
    its own ticks (`tick_mean`). Returns the text for each window and the problems."""
    texts, problems = [], []
    for first, last, limit in windows:
        inside = [(e, tick) for e, tick in errors if first <= tick <= last]
        if not inside:
            problems.append(f"no frames in the window {first}-{last}")
            continue
        mean = tick_mean(inside, stride)
        texts.append(f"{first}-{last} {mean:.2f}")
        if over(mean, limit):
            problems.append(f"frame mean {mean:.2f} in {first}-{last} is over {limit}")
    return texts, problems


def strided_reference(ref_dir: Path) -> bool:
    """Whether a reference's frames were shot on a stride (`--shot-every` above 1, or `--shot-events`), as its
    `meta.txt`'s record command says."""
    meta = ref_dir / "meta.txt"
    command = next((line for line in meta.read_text().splitlines() if line.startswith("command: ")), "") \
        if meta.is_file() else ""
    words = shlex.split(command[len("command: "):]) if command else []
    every = [words[i + 1] for i, word in enumerate(words[:-1]) if word == "--shot-every"]
    return "--shot-events" in words or any(number(value) not in (None, 0, 1) for value in every)


# The longest of a run's `frame_windows` a strided replay compares every frame of: sampled, a short one has too few
# frames for its mean, or none.
WHOLE_WINDOW = 256


def frame_shots(ref_dir: Path, first: int, last: int, stride: int, windows=()) -> list[int]:
    """The reference ticks of first..last whose frames a run compares, in order: those the reference has a frame
    of, and against a reference with every frame and a `stride` above 1 only those the recorder's rule picks
    (`FrameEvents`: every `stride`th tick and the event windows of the reference's trace), and those of the run's
    short `windows` (WHOLE_WINDOW). Against a strided reference, every frame it has."""
    present = sorted(tick for entry in os.scandir(ref_dir / "frames")
                     if (found := REF_FRAME_RE.fullmatch(entry.name)) and first <= (tick := int(found.group(1))) <= last)
    if stride <= 1 or strided_reference(ref_dir):
        return present
    rule = load_recorder().FrameEvents(stride, True)
    picked = {tick for start, end, _ in windows if end - start < WHOLE_WINDOW for tick in range(start, end + 1)}
    with open(ref_dir / "ref.trace", encoding="utf-8") as trace:
        next(trace, None)
        for line in trace:
            line = line.strip()
            if line and (found := re.match(r"t=(\d+) ", line)) and rule.wants(int(found.group(1)), line):
                picked.add(int(found.group(1)))
    return [tick for tick in present if tick in picked]


# How long arklay may show the frame before a camera cut or a room's load: `Movie_idx` holds it for two ticks after a
# cut's (`present_skip` in src/engine.rs), and more is no harm.
HELD_TICKS = 4


def drawn_ticks(ref_trace: Path, shots: list[int]) -> list[int]:
    """The reference ticks arklay draws for the frames of `shots`: those, and before one that comes up to HELD_TICKS
    after the reference changes camera or room, the ticks back to the last before the change, whose frame it may still
    show. A frame that shows another undrawn one all the same is reported by arklay (`undrawn-frame`), and the run is
    then played again with every tick drawn."""
    changes, last = [], None
    with open(ref_trace, encoding="utf-8") as trace:
        next(trace, None)
        for line in trace:
            fields = dict(token.partition("=")[::2] for token in line.split(" ", 12))
            view = (fields.get("room"), fields.get("cam"))
            if last is not None and view != last and "t" in fields:
                changes.append(int(fields["t"]))
            last = view
    drawn = set(shots)
    for tick in shots:
        for change in changes[bisect.bisect_left(changes, tick - HELD_TICKS):bisect.bisect_right(changes, tick + 1)]:
            drawn.update(range(change - 2, tick))
    return sorted(drawn)


def tick_ranges(ticks: list[int]) -> list[tuple[int, int]]:
    """Sorted ticks as runs of consecutive ones, `(first, last)`."""
    ranges = []
    for tick in ticks:
        if ranges and ranges[-1][1] == tick - 1:
            ranges[-1] = (ranges[-1][0], tick)
        else:
            ranges.append((tick, tick))
    return ranges


def comparison_start(run: dict) -> tuple[int, str | None]:
    """The reference tick the comparison starts at (`compare_from`, else `offset`), and why it can't be used, if it can't.

    `compare_from` must lie in the run: at or past `offset` (before it, arklay's index would go negative) and before
    `ticks` (at or past it, nothing would be compared). An `ignore` entry that ends before it is never used, so it is
    refused as stale."""
    offset = run.get("offset", 344)
    start = run.get("compare_from", offset)
    if start < offset:
        return start, f"compare_from {start} is before the run's offset {offset}"
    if start >= run["ticks"]:
        return start, f"compare_from {start} is not before the run's last tick {run['ticks']}"
    stale = [entry for entry in run.get("ignore", []) if entry[-2] < start]
    if stale:
        return start, f"ignore {stale} ends before the comparison starts at tick {start}: drop it"
    return start, None


def self_test() -> int:
    """The window judge on a synthetic list of frame errors, and `compare_from`'s bounds."""
    errors = [(1.0, 10), (3.0, 11), (0.2, 20), (0.4, 21), (9.0, 30)]
    texts, problems = judge_windows([[10, 11, 2.0], [20, 21, 0.25], [40, 50, 1.0]], errors)
    want_texts = ["10-11 2.00", "20-21 0.30"]
    want_problems = ["frame mean 0.30 in 20-21 is over 0.25", "no frames in the window 40-50"]
    if texts != want_texts or problems != want_problems:
        print(f"re2-regress self-test FAILED: {texts} {problems}", file=sys.stderr)
        return 1
    if sys.platform == "win32":
        # The recorder's sound comes back at the game's level, whatever it was played at, and is cut off where it is louder.
        import array

        import oracle_re2_windows as win

        levels = [array.array("h", win.restored(array.array("f", [0.5 * volume, -2 * volume]).tobytes(), volume)).tolist()
                  for volume in (win.QUIET, 1.0)]
        if levels != [[16384, -32768]] * 2:
            print(f"re2-regress self-test FAILED: restored {levels}", file=sys.stderr)
            return 1
    # A strided replay: 49 ticks at 0.1 but for two event windows of 8 at 0.9, one starting off the stride and one on
    # it, of which it compares those and every 8th. Their mean is 0.71 and the ticks' 0.36, which what is filled gives;
    # the gap after 48 is longer than a stride, and nothing fills it.
    truth = [(0.9 if 10 <= tick < 18 or 40 <= tick < 48 else 0.1, tick) for tick in range(49)]
    strided = [(e, tick) for e, tick in truth if tick % 8 == 0 or e == 0.9]
    filled = every_tick([*strided, (0.1, 60)], 8)
    if filled != [*truth, (0.1, 60)] or every_tick(truth, 1) != truth or every_tick([], 8) != []:
        print(f"re2-regress self-test FAILED: every_tick {filled}", file=sys.stderr)
        return 1
    # An event every 15 ticks, one tick of 3.0 in a window of 8: a gap between two windows isn't drawn up to the event.
    ticks = [(3.0 if tick % 15 == 11 else 0.1, tick) for tick in range(1001)]
    shot = [(e, tick) for e, tick in ticks if tick % 8 == 0 or (tick - 11) % 15 < 8 and tick >= 11]
    if every_tick(shot, 8) != ticks:
        print(f"re2-regress self-test FAILED: every_tick over close events {tick_mean(shot, 8)}, not {tick_mean(ticks)}", file=sys.stderr)
        return 1
    judged = [judge_windows([[0, 48, 0.36]], errors, stride) for errors, stride in ((truth, 1), (strided, 8), (strided, 1))]
    if judged != [(["0-48 0.36"], []), (["0-48 0.36"], []), (["0-48 0.71"], ["frame mean 0.71 in 0-48 is over 0.36"])]:
        print(f"re2-regress self-test FAILED: strided limits {judged}", file=sys.stderr)
        return 1
    # The means' limits: the plain one, and the one with the boxes blanked.
    means = [
        judge_means({"frame_max_mean": 1.0}, 0.5, None),
        judge_means({"frame_max_mean": 1.0}, 1.5, None),
        judge_means({"boxed_max_mean": 0.2, "boxes": [[0, 0, 1, 1]]}, 4.0, 0.1),
        judge_means({"boxed_max_mean": 0.2, "boxes": [[0, 0, 1, 1]]}, 4.0, 0.3),
        judge_means({"boxed_max_mean": 0.2}, 0.1, None),
        judge_means({"frame_max_mean": 1.0, "boxed_max_mean": 0.2, "boxes": [[0, 0, 1, 1]]}, 1.0, 0.2),
        judge_means({"frame_max_mean": 1.0, "boxed_max_mean": 0.2, "boxes": [[0, 0, 1, 1]]}, 1.5, 0.3),
        judge_means({"frame_max_mean": 2.43}, 2.4349, None),
        judge_means({"frame_max_mean": 2.43}, 2.4351, None),
    ]
    want_means = [[], ["frame mean 1.50 is over 1.0"], [], ["frame mean 0.30 with the boxes blanked is over 0.2"],
                  ["boxed_max_mean needs boxes"], [],
                  ["frame mean 1.50 is over 1.0", "frame mean 0.30 with the boxes blanked is over 0.2"],
                  [], ["frame mean 2.44 is over 2.43"]]
    if means != want_means:
        print(f"re2-regress self-test FAILED: means {means}", file=sys.stderr)
        return 1
    # The ignore list: only ticks whose ignored field differed count, and a backwards range is refused.
    rows = [
        {"ref_t": 5, "differences": [("fgroom", "1", "2")]},
        {"ref_t": 6, "differences": [("fgroom", "1", "2"), ("inv", "a", "b")]},
        {"ref_t": 9, "differences": [("fl", "0", "1")]},
    ]
    divergent, ignored = drop_ignored(rows, Ignored([[0, 100, "fgroom"], [9, "inv"]]))
    if ignored != 2 or divergent != [(6, [("inv", "a", "b")]), (9, [("fl", "0", "1")])]:
        print(f"re2-regress self-test FAILED: ignore gave {divergent} {ignored}", file=sys.stderr)
        return 1
    for entry in ([], [20, 10, "fgroom"], [True, "spl"], [20, "spl[]"], [20, "spl[1"], [20, "spl[a]"], [20, "zm*[13]"]):
        try:
            Ignored([entry])
        except SystemExit:
            continue
        print(f"re2-regress self-test FAILED: the ignore entry {entry} was accepted", file=sys.stderr)
        return 1
    # A column's entry: the row's other columns are still compared, two entries of a tick add up, and a row that is
    # missing or of another length isn't covered.
    columns = Ignored([[5, 8, "spl[1]"], [6, "spl[2]"]])
    for tick, ref, ark, want in (
        (5, "a,1,2", "a,9,2", True), (5, "a,1,2", "a,1,9", False), (5, "a,1,2", "b,9,2", False), (6, "a,1,2", "a,8,9", True),
        (9, "a,1,2", "a,9,2", False), (5, "a,1,2", "absent", False), (5, "a,1,2", "a,9,2,3", False),
    ):
        if columns.covers(tick, ("spl", ref, ark)) != want or columns.covers(tick, ("zm0", ref, ark)):
            print(f"re2-regress self-test FAILED: columns {tick} {ref} {ark}", file=sys.stderr)
            return 1
    # A row that one side doesn't have isn't covered by its first column.
    first = Ignored([[5, "espk[0]"]])
    if not first.covers(5, ("espk", "3", "4")) or any(first.covers(5, ("espk", *pair)) for pair in (("-", "absent"), ("", "4"), ("3", "-"))):
        print("re2-regress self-test FAILED: a column covers a missing row", file=sys.stderr)
        return 1
    starts = [comparison_start({"ticks": 3000, **extra}) for extra in ({}, {"compare_from": 1818})]
    bad = [comparison_start({"ticks": 3000, "compare_from": at})[1] for at in (343, 3000, 4000)]
    bad.append(comparison_start({"ticks": 3000, "compare_from": 1818, "ignore": [[400, 1817, "rng"]]})[1])
    kept = comparison_start({"ticks": 3000, "compare_from": 1818, "ignore": [[400, 1818, "rng"], [1900, "inv"]]})
    if starts != [(344, None), (1818, None)] or None in bad or kept != (1818, None):
        print(f"re2-regress self-test FAILED: compare_from {starts} {bad}", file=sys.stderr)
        return 1
    problem = (self_test_fields() or self_test_gallery_hold() or self_test_keys() or self_test_pace() or self_test_pictures() or self_test_rush() or self_test_drawn()
               or self_test_save_images() or self_test_title_voice() or self_test_voice_ticks() or self_test_no_enemies()
               or self_test_play_flags() or self_test_frame_stride() or self_test_requires() or self_test_cache()
               or self_test_run_cached() or self_test_play_runs()
               or self_test_build_proof() or self_test_base_pack() or self_test_warp_from() or self_test_rebirth()
               or self_test_fail_fast() or self_test_expect_forms() or self_test_same_record()
               or self_test_untraced() or self_test_root_stack() or self_test_start_place() or self_test_late_pictures())
    if problem:
        print(f"re2-regress self-test FAILED: {problem}", file=sys.stderr)
        return 1
    print("re2-regress self-test ok")
    return 0


def self_test_frame_stride() -> str | None:
    """The frame stride: the recorder's rule (`FrameEvents`) on sound starts and life changes, the runner's pick of
    a reference's frames from it with the run's offset, a strided reference's frames taken as they are, and the
    driver capturing only the picked ticks."""
    rule = load_recorder().FrameEvents

    def line(tick, life=200, sound="-", enemies="-"):
        return f"t={tick} room=1:2 p=0,0,0,0,0,0,{life} snd={sound} zm={enemies}"

    def enemy(life):
        return f"0:16,0,0,0,0,1,0,0,0,0,0,0,0,{life},0,0,0"

    lines = []
    for tick in range(64):
        life = 200 if tick < 20 else 190
        sound = "2:10:40:0" if tick == 3 else "-"
        # Slot 0's life changes on tick 40; slot 1 appears on tick 50, which is no change of life.
        enemies = enemy(100 if tick < 40 else 90) + (";" + enemy(70)[1:].replace("0:", "1:", 1) if tick >= 50 else "")
        enemies = enemy(100 if tick < 40 else 90) + (";1:" + enemy(70).partition(":")[2] if tick >= 50 else "")
        lines.append(line(tick, life, sound, enemies))
    strided = rule(8, True)
    got = [tick for tick, text in enumerate(lines) if strided.wants(tick, text)]
    want = sorted(set(range(0, 64, 8)) | set(range(3, 11)) | set(range(20, 28)) | set(range(40, 48)))
    if got != want:
        return f"FrameEvents(8) picked {got}, not {want}"
    plain = rule(8, False)
    if [tick for tick, text in enumerate(lines) if plain.wants(tick, text)] != list(range(0, 64, 8)):
        return "FrameEvents(8) without events picked more than every 8th tick"
    every = rule(1, True)
    if not all(every.wants(tick, text) for tick, text in enumerate(lines)):
        return "FrameEvents(1) left a tick out"
    with tempfile.TemporaryDirectory() as folder:
        ref = Path(folder)
        (ref / "frames").mkdir()
        offset = 344
        # The reference's tick 352 starts a sound; its frames are 340..420 but for 356.
        trace = ["oracle-trace v1 engine=ref"] + [line(tick, sound="2:1:0:0" if tick == 352 else "-") for tick in range(421)]
        (ref / "ref.trace").write_text("\n".join(trace) + "\n")
        for tick in range(340, 421):
            if tick != 356:
                (ref / "frames" / f"t{tick:06d}.png").write_bytes(b"")
        (ref / "meta.txt").write_text("command: python3 scripts/oracle-re2.py record --shot-every 1 --ticks 421\n")
        picked = frame_shots(ref, 350, 400, 8)
        want = sorted((set(range(352, 401, 8)) | set(range(352, 360))) - {356})
        if picked != want:
            return f"frame_shots(stride 8) picked {picked}, not {want}"
        if frame_shots(ref, 350, 400, 8, [[353, 358, 1.0], [360, 360 + WHOLE_WINDOW, 1.0]]) != sorted({*want, 353, 354, 355, 357, 358}):
            return "frame_shots(stride 8) didn't pick a short window's frames, or picked a long one's"
        if frame_shots(ref, 350, 400, 1) != [tick for tick in range(350, 401) if tick != 356]:
            return "frame_shots(stride 1) didn't pick every frame the reference has"
        ranges = tick_ranges([tick - offset for tick in picked])
        if ranges != [(8, 11), (13, 15), (16, 16), (24, 24), (32, 32), (40, 40), (48, 48), (56, 56)] and \
                ranges != [(8, 11), (13, 16), (24, 24), (32, 32), (40, 40), (48, 48), (56, 56)]:
            return f"tick_ranges gave {ranges}"
        (ref / "meta.txt").write_text("command: python3 scripts/oracle-re2.py record --shot-every 8 --shot-events\n")
        if not strided_reference(ref) or frame_shots(ref, 350, 400, 8) != frame_shots(ref, 350, 400, 1):
            return "a strided reference's frames aren't taken as they are"
        source = ref / "input.txt"
        source.write_text("0\n")
        lua = driver_lua({"name": "n", "room": "102", "ticks": 400}, {"pack": ref / "re2.akpak"}, "game", 56,
                         ref / "a.trace", source, ref / "frames" / "t000340.png", ref, ref / "f", None, None, ranges)
        if "ipairs({ { 8, 11 }," not in lua or "(shots == nil or shots[index])" not in lua:
            return f"the driver doesn't capture only the picked ticks:\n{lua}"
    return None


def self_test_late_pictures() -> str | None:
    """A reference's late pictures: the first tick presented after a hold whose picture is the tick before's again,
    with the new one on the tick after. Kept: a picture that changes there, one that stays the same after the hold
    too, one that repeats anywhere else, one that differs only outside the game area from a late one's neighbours in
    the wrong way, and one whose tick before or after has no picture."""
    from PIL import Image

    def line(tick, held):
        return f"t={tick} room=1:2 cam=0 movie=0000,{held},0 inv=-"

    def write(ref, held, ticks=range(100)):
        (ref / "ref.trace").write_text("\n".join(["oracle-trace v1 engine=ref"] + [line(tick, held.get(tick, 0)) for tick in ticks]) + "\n")

    with tempfile.TemporaryDirectory() as folder:
        ref = Path(folder)
        (ref / "frames").mkdir()
        # Holds of four frames from 10 and of two from 30, 40, 50, 60, 70, 80 and 86: their first presented ticks are
        # 14, 32, 42, 52, 62, 72, 82 and 88. One from 20 is set again on 21 (a load inside it), so it ends on 23, not
        # 22. A count that goes from 2 to 0 (90, 91) ends no hold.
        held = {10: 3, 11: 2, 12: 1, 20: 1, 21: 1, 30: 1, 40: 1, 50: 1, 60: 1, 70: 1, 80: 1, 86: 1, 90: 3, 91: 2}
        write(ref, held)
        ends = {14, 23, 32, 42, 52, 62, 72, 82, 88}
        if (got := hold_ends(ref / "ref.trace")) != ends:
            return f"hold_ends gave {sorted(got)}, not {sorted(ends)}"
        # A trace with ticks missing: 1 on 30, then 0 on 31 and on 40 is no hold's end on 40.
        write(ref, {30: 1}, [*range(32), *range(40, 60)])
        if hold_ends(ref / "ref.trace"):
            return "hold_ends found a hold's end across a gap in the trace"
        write(ref, held)
        # Each tick's picture is its own shade, but for these. 14 changes. 23 and 32 are late: the tick before's, with
        # the next tick's a new one. 42 is the tick before's and so is 43: the hold ends on a picture that stays. 52 is
        # the tick before's in the game area and differs outside it (late), 62 the other way round (it changes). 72
        # is the tick before's with no picture after it, 82 has none before it, and 88 has neither its own nor the one
        # before. 97 repeats 96 with no hold.
        same = {23: 22, 32: 31, 42: 41, 43: 41, 52: 51, 72: 71, 97: 96}
        for tick in range(100):
            if tick in (73, 81, 87, 88):
                continue
            image = Image.new("RGB", (1024, 768), (0, tick, 0))
            image.paste((same.get(tick, tick), 0, 0), GAME_AREA)
            if tick == 62:
                image = Image.new("RGB", (1024, 768), (0, 61, 0))
                image.paste((62, 0, 0), GAME_AREA)
            image.save(ref / "frames" / f"t{tick:06d}.png")
        every = list(range(100))
        if (got := late_pictures(ref, every)) != [23, 32, 52]:
            return f"late_pictures gave {got}, not [23, 32, 52]"
        if late_pictures(ref, [tick for tick in every if tick not in (23, 32, 52)]):
            return "late_pictures named a tick that isn't compared"
        (ref / "ref.trace").write_text("oracle-trace v1 engine=ref\n" + "\n".join(f"t={tick} room=1:2" for tick in every) + "\n")
        if late_pictures(ref, every):
            return "late_pictures named a tick of a trace without `movie`"
    return None


def self_test_untraced() -> str | None:
    """A reference recorded before the recorder traced an id shows its work in `e` alone: arklay's `zm`, `zp` and
    `zd` rows for that slot aren't differences, whichever of them the run compares, and every other row still is."""
    head = "t={t} room=6:8 rng=1 p=0,0,0,0,1,0,200 "
    prop, zombie = "e=1,63,5,0,5,1024,2,0,0,17677,0,0,0 ", "e=2,31,0,0,0,0,1,0,0,50,0,0,0 "
    old = [oracle.parse_tick(head.format(t=t) + prop + "zm=- zp=- zd=-") for t in range(3)]
    both = [oracle.parse_tick(head.format(t=t) + prop + zombie + "zm=1:31,0,0,0,0,1,0,0,0,0,1,0,0,50 "
                              "zp=1:0,808080,0 zd=1:7,8") for t in range(3)]
    new = [oracle.parse_tick(head.format(t=t) + prop + zombie +
                             "zm=0:63,5,0,5,1024,2,0,0,0,0,1,0,16384,17677;1:31,0,0,0,0,1,0,0,0,0,1,0,0,50 "
                             "zp=0:0,808080,0;1:0,808080,0 zd=0:1,2;1:7,8") for t in range(3)]
    alone = "zm=0:63,5,0,5,1024,2,0,0,0,0,1,0,16384,17677,0,0,0 zp=0:0,808080,0 zd=0:1,2"
    ours = ("zm=0:63,5,0,5,1024,2,0,0,0,0,1,0,16384,17677,0,0,0;1:31,0,0,0,0,1,0,0,0,0,1,0,0,50,0,0,0 "
            "zp=0:0,808080,0;1:0,808080,0 zd=0:1,2;1:7,8")
    every = "room,rng,zm*,zp,zd"
    cases = [
        # The untraced slot's rows go, and the reference's `zm=-`, `zp=-` and `zd=-` are met,
        (old, alone, every, []),
        # also when the run compares `zp` or `zd` without `zm`,
        (old, alone, "room,zp", []),
        (old, alone, "room,zd", []),
        # and beside a traced enemy's rows, which are compared.
        (both, ours, every, []),
        (both, ours.replace("zd=0:1,2;1:7,8", "zd=0:1,2;1:7,9"), every, ["zd"]),
        # A slot the reference doesn't show at all is still a difference, and so is another id in the slot.
        (old, ours, every, ["zd", "zm1", "zp"]),
        (old, alone.replace("0:63,", "0:62,"), every, ["zd", "zm0", "zp"]),
        # A reference that lists the id is compared on it.
        (new, ours, every, []),
        (new, ours.replace("16384,17677,0", "16384,1,0"), every, ["zm0"]),
        (new, ours.replace("zd=0:1,2", "zd=0:1,3"), "room,zd", ["zd"]),
    ]
    for ref, tail, fields, want in cases:
        judge = TraceJudge(ref, 0, fields)
        for t in range(3):
            judge.feed(oracle.parse_tick(head.format(t=t) + tail))
        result = judge.result()
        if result["fields"] != want or (not want and result["matched"] != 3):
            return f"untraced ids: {fields} of {tail!r} gave {result['fields']} ({result['matched']} matched), not {want}"
        pair = oracle.compare_pair(ref, [oracle.parse_tick(head.format(t=t) + tail) for t in range(3)], 0, 0, 1, 0,
                                   fields.split(","))
        if sorted(pair["mismatch_counts"]) != want:
            return f"untraced ids: compare_pair gave {pair['mismatch_counts']} for {fields} of {tail!r}"
    return None


def self_test_requires() -> str | None:
    """`requires`: the entries the manifest takes, and which ticks meet them."""
    for bad in ("p.q < 1", "zm1.speed > 0", "p.hp <> 3", "room ==", "zm1.life<=0", "inv bit 3", "fgscn bit x", "fgscn bit ²"):
        try:
            parse_requirement(bad)
            return f"requires {bad!r} is taken"
        except ValueError:
            pass
    line = ("t=900 room=1:2 p=0,0,0,0,0,0,-3 snd=2:10:40:0/1:2:116:-32 inv=2,15,0 fgstat=90000020 "
            "fgscn=" + "00" * 19 + "80" + "00" * 7 + "80" + "00" * 4 + " "
            "zm=1:58,0,0,0,0,1,9,0,0,0,0,0,16,0;2:59,0,0,0,0,1,3,0,0,0,0,0,16,150")
    values = dict(oracle.tick_fields(oracle.parse_tick(line)))
    cases = [
        ("p.hp < 0", True), ("p.hp >= 0", False), ("room == 1:2", True), ("room != 1:2", False),
        ("snd has 2:10", True), ("snd has 1:2:116", True), ("snd has 2:1", False), ("snd", True), ("die", False),
        ("zm1.life <= 0", True), ("zm2.life <= 0", False), ("zm*.r1 == 9", True), ("zm*.r1 == 4", False),
        ("zm3.life <= 0", False), ("zm*.id == 0x3B", True), ("inv[1] == 15", True), ("inv[5] == 15", False),
        ("fgstat == 90000020", True),
        # 3:128 is byte 19's 0x80 and 3:192 byte 27's; 1:0, 1:3 and 1:26 are the word's 0x80000000, 0x10000000 and 0x20.
        ("fgscn bit 128", True), ("fgscn bit 192", True), ("fgscn bit 129", False), ("fgscn bit 0", False),
        ("fgscn bit 999", False), ("fgstat bit 0", True), ("fgstat bit 3", True), ("fgstat bit 26", True),
        ("fgstat bit 1", False), ("fgstat bit 40", False),
    ]
    # A trace with no player (a title's) has `?` for its values, which meets nothing.
    bare = dict(oracle.tick_fields(oracle.parse_tick("t=3 room=1:2")))
    for text in ("p.hp", "p.hp != 200", "p.hp < 0"):
        if requirement_holds(parse_requirement(text), bare):
            return f"requires {text!r} is met by a tick with no player"
    for text, want in cases:
        if requirement_holds(parse_requirement(text), values) != want:
            return f"requires {text!r} on {line!r} gave {not want}"
    with tempfile.TemporaryDirectory() as folder:
        trace = Path(folder) / "ref.trace"
        trace.write_text("oracle-trace v1 engine=ref\n" + "".join(
            f"t={tick} room=1:2 p=0,0,0,0,0,0,{-1 if tick == 5 else 100}\n" for tick in range(10)))
        if unmet_requirements({"requires": ["p.hp < 0", "p.hp > 100"], "offset": 0}, trace) != ["p.hp > 100"]:
            return "unmet_requirements doesn't name the one never met"
        if unmet_requirements({"requires": ["p.hp < 0"], "offset": 6}, trace) != ["p.hp < 0"]:
            return "a requirement met before the run's offset counts"
        # A record's own trace is looked through a tick at a time: a whole game's doesn't fit the recorder's memory.
        trace.write_text("oracle-trace v1 engine=ref\n" + "".join(
            f"t={tick} room=1:2 p=0,0,0,0,0,0,100\n" for tick in range(4000)))
        tracemalloc.start()
        try:
            unmet_requirements({"requires": ["p.hp < 0"], "offset": 0}, trace)
            peak = tracemalloc.get_traced_memory()[1]
        finally:
            tracemalloc.stop()
        if peak > 1 << 20:
            return f"unmet_requirements held {peak} bytes for 4000 ticks"
    return None


def input_digest(path: Path) -> str:
    """An input's SHA-256 with the line ends the repository keeps, whatever a checkout on Windows made of them."""
    return hashlib.sha256(path.read_bytes().replace(b"\r\n", b"\n")).hexdigest()


def self_test_rebirth() -> str | None:
    """What the recorder changes in Classic REbirth's DLL on Windows: each mutex's name wherever its address is pushed."""
    recorder = load_recorder()

    class Memory(recorder.Game):
        def __init__(self, code):
            super().__init__()
            self.memory = {}
            self.write(BASE + 0x3C, (0x80).to_bytes(4, "little"))
            self.write(BASE + 0x80 + 0x1C, len(code).to_bytes(4, "little"))
            self.write(BASE + 0x80 + 0x2C, (0x1000).to_bytes(4, "little"))
            self.write(TEXT, code)

        def read(self, address, size):
            return bytes(self.memory.get(address + n, 0) for n in range(size))

        def write(self, address, data):
            self.memory.update({address + n: value for n, value in enumerate(data)})

    BASE = 0x72870000
    TEXT = BASE + 0x1000
    one, two = bytes.fromhex("0cceb272"), bytes.fromhex("6c9fb272")
    opened = bytes.fromhex("68") + one + bytes.fromhex("5068 01001f00") + bytes.fromhex("68") + two + bytes.fromhex("6a00 68 01001f00")
    made = bytes.fromhex("68") + two + bytes.fromhex("6a006a00")
    game = Memory(opened + made)
    recorder.patch_rebirth(game, BASE)
    at = [game.u32(TEXT + offset) for offset in (1, 12, 24)]
    if at[1] != at[2] or at[0] == at[1] or not all(game.read(address, 14) == b"arklay-oracle-" for address in at):
        return f"the DLL's mutexes keep their names or share one: {at}"
    return None


def self_test_warp_from() -> str | None:
    """`--warp-from`: variable 27 written, `Set_door`'s write of it out until the warp's room is the current one."""
    recorder = load_recorder()

    class Memory(recorder.Game):
        def __init__(self):
            super().__init__()
            self.bytes = {}

        def read(self, address, size):
            return bytes(self.bytes.get(address + n, 0) for n in range(size))

        def write(self, address, data):
            self.bytes.update({address + n: value for n, value in enumerate(data)})

    code = bytes.fromhex("66890d1aeb9800")
    last_rdt = recorder.SCD_VARIABLES + 2 * recorder.LAST_RDT

    def place(game, stage, room):
        game.write(recorder.STAGE, stage.to_bytes(2, "little"))
        game.write(recorder.ROOM, room.to_bytes(2, "little"))

    game = Memory()
    game.write(recorder.SET_DOOR_LAST_RDT, code)
    place(game, 0, 0)
    patch = recorder.WarpFrom(game, "40E", "500:-19720:0:-22800:150:0")
    if game.u16(last_rdt) != 0x40E or game.read(recorder.SET_DOOR_LAST_RDT, 7) != b"\x90" * 7:
        return "--warp-from doesn't write variable 27 and take Set_door's write out"
    if patch.tick(game, 1) or game.read(recorder.SET_DOOR_LAST_RDT, 7) == code:
        return "--warp-from puts Set_door's write back before the door's load"
    place(game, 4, 0)
    if not patch.tick(game, 38) or game.read(recorder.SET_DOOR_LAST_RDT, 7) != code:
        return "--warp-from leaves Set_door's write out after the warp's room has loaded"
    # A warp into the room play began in can't be seen in the room's number: tick 300.
    patch = recorder.WarpFrom(game, "500", "500:0:0:0:0")
    if patch.tick(game, 299) or not patch.tick(game, 300) or game.read(recorder.SET_DOOR_LAST_RDT, 7) != code:
        return "--warp-from into the room play began in doesn't wait for tick 300"
    game.write(recorder.SET_DOOR_LAST_RDT, b"\x00" * 7)
    try:
        recorder.WarpFrom(game, "40E", "500:0:0:0:0")
        return "--warp-from patches an executable whose Set_door isn't the one it knows"
    except SystemExit:
        pass
    if record_args({"record": "--warp 501:0:0:0:0 --warp-from 500"}).warp_from != "500":
        return "the recorder's parser doesn't take --warp-from"
    # A letter stage's room is its stage's, with the file's 9 for `Set_room` (Extreme Battle's rooms).
    rooms = {"100": (0, 0, False), "70A": (6, 10, False), "A05": (0, 5, True), "F06": (5, 6, True), "G00": (6, 0, True)}
    for room, want in rooms.items():
        if recorder.room_stage(room) != want:
            return f"room_stage({room!r}) is {recorder.room_stage(room)}, not {want}"
    return None


def self_test_cache() -> str | None:
    """The verified results' key changes with each thing it stands for, a result is found under it again (one with
    every frame for a strided run too), and only a clean checkout has a tree to key on."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        ref = root / "ref"
        ref.mkdir()
        (ref / "meta.txt").write_text("name: a\n")
        (ref / "ref.trace").write_text("oracle-trace v1 engine=ref\nt=0 room=1:2\n")
        run = {"name": "a", "ticks": 400, "fields": "room"}
        base = verified_key(run, [ref], 1, "tree", "build")
        others = [verified_key({**run, "ticks": 401}, [ref], 1, "tree", "build"),
                  verified_key(run, [ref], 8, "tree", "build"),
                  verified_key(run, [ref], 1, "tree2", "build"),
                  verified_key(run, [ref], 1, "tree", "build2")]
        (ref / "meta.txt").write_text("name: b\n")
        others.append(verified_key(run, [ref], 1, "tree", "build"))
        (ref / "meta.txt").write_text("name: a\n")
        (ref / "ref.trace").write_text("oracle-trace v1 engine=ref\nt=0 room=1:3\n")
        others.append(verified_key(run, [ref], 1, "tree", "build"))
        (ref / "ref.trace").write_text("oracle-trace v1 engine=ref\nt=0 room=1:2\n")
        if verified_key(run, [ref], 1, "tree", "build") != base:
            return "the verified key isn't the same for the same reference"
        # A frame gone, a save changed, a log changed: the reference isn't the one verified.
        (ref / "frames").mkdir()
        (ref / "frames" / "t000001.png").write_bytes(b"x")
        others.append(verified_key(run, [ref], 1, "tree", "build"))
        (ref / "saves").mkdir()
        (ref / "saves" / "a").write_bytes(b"1")
        others.append(verified_key(run, [ref], 1, "tree", "build"))
        (ref / "saves" / "a").write_bytes(b"2")
        others.append(verified_key(run, [ref], 1, "tree", "build"))
        (ref / "ref.log").write_text("a film ran 3 of its own Pad_sets before tick 9\n")
        others.append(verified_key(run, [ref], 1, "tree", "build"))
        # The files the run plays, and those of the run its saves come from.
        named = {**run, "input": "a.txt", "setup_script": "a.lua"}
        seen = [verified_key(named, [ref], 1, "tree", "build", None, root)]
        for name in ("a.txt", "a.lua"):
            for text in ("1", "2"):
                (root / name).write_text(text)
                seen.append(verified_key(named, [ref], 1, "tree", "build", None, root))
        same = {**named, "same_record": True, "record_input": "record.txt"}
        for text in ("1", "2"):
            (root / "record.txt").write_text(text)
            seen.append(verified_key(same, [ref], 1, "tree", "build", None, root))
        seen.append(verified_key(run, [ref], 1, "tree", "build", named, root))
        seen.append(verified_key(run, [ref], 1, "tree", "build", {**named, "ticks": 401}, root))
        (root / "a.txt").write_text("3")
        seen.append(verified_key(run, [ref], 1, "tree", "build", named, root))
        (root / "other.txt").write_text("another run's input")
        if verified_key(run, [ref], 1, "tree", "build", named, root) != seen[-1]:
            return "the verified key changes with another run's input"
        others += seen
        if base in others or len(set(others)) != len(others):
            return "the verified key doesn't change with the run, its files, stride, tree, build or a reference file"
        cache = root / "cache"
        store_verified(cache, base, {"name": "a", "text": "trace MATCH 56 ticks"})
        if (verified_before(cache, [others[1], base]) or {}).get("text") != "trace MATCH 56 ticks":
            return "a verified result isn't found again"
        if verified_before(cache, [others[1]]) is not None:
            return "a result is found under another key"
        repo = root / "repo"
        repo.mkdir()
        quiet = {"cwd": repo, "capture_output": True, "check": True}
        try:
            subprocess.run(["git", "init", "-q"], **quiet)
            (repo / "a").write_text("a\n")
            subprocess.run(["git", "add", "a"], **quiet)
            subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "a"], **quiet)
        except (OSError, subprocess.CalledProcessError):
            return None  # no git here
        tree = checkout_tree(repo)
        if not tree or len(tree) < 40:
            return f"a clean checkout's tree is {tree!r}"

        def commit(name: str) -> str:
            path = repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(f"{name}\n")
            subprocess.run(["git", "add", name], **quiet)
            subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", name], **quiet)
            return played_tree(repo)

        played = played_tree(repo)
        for name in ("oracle/re2.md", "oracle/inputs-re2/b.txt", "docs/a.md", ".github/workflows/ci.yml", ".claude/a", "README.md"):
            if commit(name) != played:
                return f"a change to {name} changes what a verified result stands for"
        for name in ("scripts/a.py", "src/a.rs", "games/re2/a.lua", "mods/a/README.md", "Cargo.toml", "new"):
            if commit(name) == played:
                return f"a change to {name} leaves what a verified result stands for"
            played = played_tree(repo)
        (repo / "b").write_text("b\n")
        if checkout_tree(repo) is not None:
            return "a checkout with a file not tracked has a tree to key on"
        (repo / "b").unlink()
        (repo / "a").write_text("changed\n")
        if checkout_tree(repo) is not None:
            return "a checkout with a change not committed has a tree to key on"
        subprocess.run(["git", "update-index", "--assume-unchanged", "a"], **quiet)
        if checkout_tree(repo) is not None:
            return "a checkout with a file marked assume-unchanged has a tree to key on"
    return None


def self_test_run_cached() -> str | None:
    """`run_cached` takes a verdict only while the files of the run, and of the run its saves come from, are those it
    was stored under."""
    global INPUTS, run_one
    kept, played = (INPUTS, run_one), []

    def counted(run: dict, ctx: dict) -> dict:
        played.append(run["name"])
        return {"name": run["name"], "problems": [], "notes": [], "text": "trace MATCH 56 ticks"}

    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        for name in ("a", "b"):
            (root / "refs" / name).mkdir(parents=True)
            (root / "refs" / name / "ref.trace").write_text("oracle-trace v1 engine=ref\n")
            (root / f"{name}.txt").write_text(name)
        runs = {"a": {"name": "a", "ref": "a", "input": "a.txt", "saves_from": "b"},
                "b": {"name": "b", "ref": "b", "input": "b.txt"}}
        ctx = {"verified": (root / "cache", "tree", "build", True), "still": lambda: None, "refs": root / "refs",
               "manifest": runs}

        def plays(what: str, wanted: bool) -> str | None:
            played.clear()
            run_cached(runs["a"], ctx)
            return None if bool(played) == wanted else f"{what}: the run was {'' if played else 'not '}played"

        try:
            INPUTS, run_one = root, counted
            if problem := plays("a first run", True) or plays("nothing changed", False):
                return problem
            (root / "a.txt").write_text("changed")
            if problem := plays("its input changed", True) or plays("nothing changed since", False):
                return problem
            (root / "b.txt").write_text("changed")
            if problem := plays("the input of the run its saves come from changed", True):
                return problem
            runs["b"] = {**runs["b"], "ticks": 401}
            if problem := plays("the entry of the run its saves come from changed", True):
                return problem
            ctx["verified"] = (root / "cache", "tree2", "build", True)
            if problem := plays("the rest of the checkout changed", True):
                return problem
            shutil.rmtree(root / "refs" / "b")
            return plays("the reference its saves come from is gone", True)
        finally:
            INPUTS, run_one = kept


STARTED = "long.driver.lua"  # what `self_test_run`'s arklay writes to, named as a run's driver is


def self_test_run(run: dict, ctx: dict) -> dict:
    """A run of `self_test_play_runs`, played in a process of the runner's."""
    folder, name = ctx["folder"], run["name"]
    (folder / name).touch()

    def wait_until(name: str) -> None:
        until = time.monotonic() + 60
        while not (folder / name).exists():
            if time.monotonic() > until:
                raise SystemExit(f"{run['name']}: no {name} after a minute")
            time.sleep(0.01)

    if name == "fails":
        wait_until(STARTED)
        raise SystemExit("a run failed")
    if name == "dies":
        wait_until(STARTED)
        os._exit(3)
    if name == "comparer dies":
        # As the OOM killer ends one, while another compares and the run goes on handing out frames.
        wait_until(STARTED)
        comparers = ctx["comparers"]
        comparers.submit(time.sleep, 0.5)
        os.kill(comparers.submit(os.getpid).result(), getattr(signal, "SIGKILL", signal.SIGTERM))
        while True:
            comparers.submit(os.getpid).result()
            time.sleep(0.01)
    if name == "long":  # as arklay is started and waited for (`finish_run`)
        beat = "import sys, time\nfor _ in range(2400):\n    open(sys.argv[1], 'a').write('.'); time.sleep(0.05)"
        proc = subprocess.Popen([sys.executable, "-c", beat, str(ctx["out"] / STARTED)])
        with LIVE_LOCK:
            LIVE.add(proc)
        proc.wait()
        (folder / "killed").touch()
        raise Interrupted()
    for other in ctx["together"]:
        wait_until(other)
    return {"name": name, "pid": os.getpid(), "comparer": ctx["comparers"].submit(os.getpid).result()}


def self_test_runner(names: list[str], ctx: dict) -> None:
    """A runner of `self_test_play_runs`, in a process of its own: how `play_runs` ended goes to `ended`."""
    runs, how = play_runs([{"name": name, "ticks": 1} for name in names], ctx, len(names), self_test_run), "played"
    try:
        if "taken" in names:
            how = next(runs)["name"]
            runs.close()
        else:
            how = str(sorted(result["name"] for result in runs))
    except SystemExit as error:
        how = str(error)
    (ctx["folder"] / "ended").write_text(how)


def self_test_play_runs() -> str | None:
    """`play_runs` plays its runs at once, each in a process with comparers of its own. When a run raises, a process
    dies, whoever takes the results stops, or the runner itself is killed, everything ends, a run's arklay too."""
    start_resource_tracker()

    def ends(other: str, want: str | None) -> str | None:
        """Plays `long` and `other` in a runner that is to end by `want`; None for one that is killed."""
        folder = Path(root) / other
        folder.mkdir()
        case = {**ctx, "folder": folder, "out": folder, "together": (STARTED,)}
        names = ["long", other] if want else ["long"]
        runner = multiprocessing.get_context("spawn").Process(target=self_test_runner, args=(names, case))
        runner.start()
        try:
            until = time.monotonic() + 60
            while not (folder / STARTED).exists():
                if time.monotonic() > until:
                    return f"{other}: the run's arklay didn't start"
                time.sleep(0.01)
            if want is None:
                runner.kill()
            runner.join(15)  # it takes about one; a player that has to end by itself takes 30
            if runner.is_alive():
                return f"{other}: the runner didn't end"
        finally:
            runner.kill()
        if want and (how := (folder / "ended").read_text()) != want:
            return f"{other}: the runner ended by {how!r}, not {want!r}"
        if other in ("fails", "taken") and not (folder / "killed").exists():
            return f"{other}: the run didn't see its arklay stopped"
        size, until = -1, time.monotonic() + 20
        while size != (size := (folder / STARTED).stat().st_size):
            if time.monotonic() > until:
                return f"{other}: the run's arklay was left running"
            time.sleep(1)
        return None

    died = "re2-regress: a process of the runner's died (out of memory?) while these played: long, {}"
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as root:
        ctx = {"keep": False, "workers": 2, "folder": Path(root), "out": Path(root), "together": ("a", "b")}
        results = list(play_runs([{"name": name, "ticks": 1} for name in ("a", "b")], ctx, 2, self_test_run))
        if sorted(result["name"] for result in results) != ["a", "b"]:
            return f"two runs played at once gave {results}"
        if len({os.getpid()} | {result[key] for result in results for key in ("pid", "comparer")}) != 5:
            return f"two runs and their comparers shared a process: {results}"
        with concurrent.futures.ThreadPoolExecutor(2) as two:
            return next(filter(None, two.map(ends, *zip(("fails", "a run failed"), ("taken", "taken"),
                                                        ("dies", died.format("dies")), ("runner killed", None),
                                                        ("comparer dies", died.format("comparer dies"))))), None)


def self_test_build_proof() -> str | None:
    """A binary is a build of the commit only when every input id `--version` gives but games/re2's is the commit's;
    the converter's id follows the build's sources less games/re2, not the binary's bytes, and the results' stamp
    the scripts as well."""
    with tempfile.TemporaryDirectory() as folder:
        repo = Path(folder) / "repo"
        for part in ("src", "games/re1", "games/re2"):
            (repo / part).mkdir(parents=True)
        quiet = {"cwd": repo, "capture_output": True, "check": True, "text": True}
        try:
            subprocess.run(["git", "init", "-q"], **quiet)
            (repo / "src" / "a.rs").write_text("a\n")
            (repo / "games" / "re1" / "ui.txt").write_text("UI = 1\n")
            (repo / "games" / "re2" / "x.lua").write_text("return 1\n")
            subprocess.run(["git", "add", "-A"], **quiet)
            subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "a"], **quiet)
            src, re1, re2, games = subprocess.run(
                ["git", "rev-parse", "HEAD:src", "HEAD:games/re1", "HEAD:games/re2", "HEAD:games"], **quiet).stdout.split()
        except (OSError, subprocess.CalledProcessError):
            return None  # no git here
        info = {"source": f"src={src} games/re1={re1} games/re2={re2}", "profile": "fast-release", "rustc": "r",
                "target": "t", "features": ""}
        other = {**info, "source": f"src={src} games/re1={re1} games/re2={src}"}
        if built_from(info, repo) is not None:
            return f"a build of the commit isn't taken as one: {built_from(info, repo)}"
        if built_from(other, repo) is not None:
            return "a build that differs from the commit only in games/re2, which the runs don't read, isn't its build"
        if built_from({**info, "source": f"src={re1} games/re1={re1} games/re2={re2}"}, repo) is None:
            return "a build of other sources is taken as the commit's"
        if built_from({**info, "source": f"src={src} games/re1={src} games/re2={re2}"}, repo) is None:
            return "a build of another games/re1 is taken as the commit's"
        if built_from({**info, "source": f"src={src} games/re1={re1} gone={src}"}, repo) is None:
            return "a build with an input the commit lacks is taken as the commit's"
        if built_from({**info, "source": "unknown"}, repo) is None:
            return "a build that doesn't know its sources is taken as the commit's"
        # An older build's one id for all of `games` holds games/re2 too, so it is still held to it.
        if built_from({**info, "source": f"src={src} games={games}"}, repo) is not None:
            return "an older build of the commit isn't taken as one"
        if built_from({**info, "source": f"src={src} games={src}"}, repo) is None:
            return "an older build of another `games` is taken as the commit's"
        one, two = Path(folder) / "one", Path(folder) / "two"
        one.write_bytes(b"binary one")
        two.write_bytes(b"binary two")
        if converter_id(one, info) != converter_id(two, info):
            return "the converter's id changes with the binary's bytes when the build says what it is"
        if converter_id(one, other) != converter_id(one, info):
            return "the converter's id changes with the copy of games/re2 built in"
        if converter_id(one, {**info, "source": f"src={src} games/re1={src} games/re2={re2}"}) == converter_id(one, info):
            return "the converter's id doesn't change with games/re1"
        if converter_id(one, {**info, "profile": "release"}) == converter_id(one, info):
            return "the converter's id doesn't change with the profile"
        if converter_id(one, {**info, "source": "unknown"}) == converter_id(two, {**info, "source": "unknown"}):
            return "two binaries that don't know their sources share a converter id"
        scripts = repo / "games" / "re2"
        stamp = pack_stamp("c", scripts)
        (scripts / "x.lua").write_text("return 2\n")
        if pack_stamp("c", scripts) == stamp or pack_stamp("d", scripts) == pack_stamp("c", scripts):
            return "the results' stamp doesn't change with a script or the converter"
        if base_stamp("c") == base_stamp("d") or base_stamp("c") == pack_stamp("c", scripts):
            return "the base pack's stamp doesn't change with the converter, or is the results' stamp"
    return None


def self_test_base_pack() -> str | None:
    """The base pack is converted once for a converter and an install, whatever games/re2 holds; converters that
    write the same pack share one file; and the cache drops what no runner is using, an older runner's packs with
    the scripts in them among it."""
    converted = []

    def convert(arklay, game, pack):
        converted.append(pack)
        Path(pack).write_bytes(arklay.read_bytes())

    def old(path: Path) -> Path:
        path.write_bytes(b"pack")
        os.utime(path, (time.time() - 2 * PACK_IDLE, time.time() - 2 * PACK_IDLE))
        return path

    real, root_env = globals()["convert_pack"], os.environ.pop("ARKLAY_RE2_ROOT", None)
    globals()["convert_pack"] = convert
    try:
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()):
            root = Path(folder)
            out, cache, game = root / "out", root / "cache", root / "game"
            for path in (out, cache / "packs", game):
                path.mkdir(parents=True)
            arklay = root / "arklay"
            arklay.write_bytes(b"the pack this converter writes")
            args = argparse.Namespace(pack=None, game=str(game), arklay=arklay)
            full = old(cache / "packs" / f"{'0' * 64}.akpak")
            used = cache / "packs" / f"{'1' * 64}.akpak"
            used.write_bytes(b"an older runner's, in use")
            idle = old(cache / "packs" / f"{BASE_PREFIX}{'2' * 64}.akpak")
            part = old(cache / "packs" / f"{BASE_PREFIX}{'3' * 64}.akpak.1.part")
            mine = old(out / "re2.akpak")
            (out / "re2.akpak.stamp").write_text("stamp\n")
            first, build = ensure_pack(args, out, "converter a\n", "scripts 1\n", cache)
            if len(converted) != 1 or first.parent != cache / "packs" or not first.name.startswith(BASE_PREFIX):
                return f"the base pack wasn't converted into the cache: {first} {converted}"
            if build != f"scripts 1\ngame {game.resolve()}\n":
                return f"the results' key doesn't hold the scripts and the install: {build!r}"
            if full.exists() or idle.exists() or part.exists() or not used.exists():
                return "the cache keeps an idle pack or part, or drops one in use"
            if mine.exists() or (out / "re2.akpak.stamp").exists():
                return "an older runner's pack is left in the out folder"
            again, edited = ensure_pack(args, out, "converter a\n", "scripts 2\n", cache)
            if again != first or len(converted) != 1 or edited == build:
                return "an edit to games/re2 converts a pack, or leaves the results' key as it was"
            # Another converter that writes the same bytes: a second name for the one file.
            os.utime(first, (0, 0))
            twin, _ = ensure_pack(args, out, "converter b\n", "scripts 2\n", cache)
            if twin == first or len(converted) != 2 or not os.path.samefile(twin, first):
                return "two converters that write the same pack don't share one file"
            if twin.stat().st_mtime == 0:
                return "a pack linked to an idle one isn't marked as in use"
            arklay.write_bytes(b"a pack another converter writes")
            third, _ = ensure_pack(args, out, "converter c\n", "scripts 2\n", cache)
            if len(converted) != 3 or os.path.samefile(third, first) or third.read_bytes() == first.read_bytes():
                return "a converter that writes another pack shares a file"
            if not first.exists() or list((cache / "packs").glob("*.part")) or list((cache / "packs").glob("*.link")):
                return "a base pack just used is dropped, or a part is left"
            other_game = argparse.Namespace(pack=None, game=str(root), arklay=arklay)
            if ensure_pack(other_game, out, "converter c\n", "scripts 2\n", cache)[0] == third or len(converted) != 4:
                return "two installs share a base pack"
            # With no cache the base pack is the out folder's, and is found again without the install.
            local, built = ensure_pack(args, out, "converter c\n", "scripts 2\n", None)
            if local != out / "re2-base.akpak" or len(converted) != 5:
                return "with no cache the base pack isn't converted into the out folder"
            args.game = None
            if ensure_pack(args, out, "converter c\n", "scripts 3\n", None) != (local, built.replace("2", "3", 1)):
                return "the out folder's base pack isn't taken again without --game"
            try:
                ensure_pack(args, out, "converter d\n", "scripts 3\n", None)
                return "another converter's base pack is taken from the out folder"
            except SystemExit:
                pass
            if len(converted) != 5:
                return "a pack was converted with no install"
            # A pack isn't kept when the binary changed under its conversion, nor put over one another runner
            # placed meanwhile.
            try:
                ensure_pack(other_game, out, "converter e\n", "scripts 3\n", cache, lambda: False)
                return "a pack converted by a binary that changed meanwhile is taken"
            except SystemExit:
                pass
            if len(converted) != 6 or len(list((cache / "packs").glob(f"{BASE_PREFIX}*"))) != 4:
                return "a pack converted by a binary that changed meanwhile is kept"
            fresh = root / "fresh.part"
            fresh.write_bytes(b"late")
            place_base(fresh, first)
            if first.read_bytes() == b"late":
                return "a newly converted pack replaces the one another runner placed"
            # A cached pack's digest is kept with it, and a new pack's is its bytes', whatever is kept.
            digest = pack_digest(first)
            if digest != pack_digest(first, new=True) or digest == pack_digest(fresh, new=True):
                return "a base pack's digest isn't its bytes'"
            fresh.write_bytes(first.read_bytes())
            if pack_digest(fresh, new=True) != digest:
                return "a new base pack is told by another's digest"
            # The runner's copy of games/re2: the files as they were, whatever the checkout holds later.
            scripts = root / "re2"
            (scripts / "lib").mkdir(parents=True)
            (scripts / "lib" / "a.lua").write_text("return 1\n")
            left = out / f"{SNAPSHOT_PREFIX}999999999"
            left.mkdir()
            copy = snapshot_scripts(out, scripts)
            stamp = pack_stamp("c", copy)
            if stamp != pack_stamp("c", scripts):
                return "the copy of games/re2 isn't the folder's files"
            (scripts / "lib" / "a.lua").write_text("return 2\n")
            if pack_stamp("c", copy) != stamp or (copy / "lib" / "a.lua").read_text() != "return 1\n":
                return "the copy of games/re2 follows an edit to the checkout"
            if left.exists() and Path(f"/proc/{os.getpid()}").exists():
                return "a dead runner's copy of games/re2 is left in the out folder"
            shutil.rmtree(copy)
            if own_lua("     120 bgm/000.wav\n      12 lua/hook.LUA\n       9 manifest.toml\n") != ["lua/hook.LUA"]:
                return "a pack's own Lua isn't found in its listing"
            fields = pack_manifest("pack: p\nmanifest: re2 (base)\n  convert_version: 34\nentries:\n  9 a: b\n")
            if fields != {"id": "re2", "kind": "(base)", "convert_version": "34"}:
                return f"a pack's manifest isn't read from its info: {fields}"
            # A pack of the cache that arklay can't read is removed, so that the next runner converts it again;
            # one given with --pack is left.
            fake = root / "fake-arklay"
            fake.write_text("#!/bin/sh\necho 'pack magic is not APAK' >&2\nexit 1\n")
            fake.chmod(0o755)
            if os.name != "nt":
                for given in (False, True):
                    broken = old(cache / "packs" / f"{BASE_PREFIX}{'4' * 64}.akpak")
                    try:
                        check_pack(fake, broken, given)
                        return "a pack arklay can't read is taken"
                    except SystemExit as refusal:
                        if "can't be read (pack magic is not APAK)" not in str(refusal):
                            return f"a pack arklay can't read is refused for another reason: {refusal}"
                    if broken.exists() != given:
                        return "a cache pack arklay can't read is left, or one given with --pack is removed"
    finally:
        globals()["convert_pack"] = real
        if root_env is not None:
            os.environ["ARKLAY_RE2_ROOT"] = root_env
    return None


def self_test_fail_fast() -> str | None:
    """The live comparison (`TraceWatch`, `TraceJudge`): the verdict of a finished trace is `compare_pair`'s with
    the ignore list's, and arklay is stopped at the first difference `expect` doesn't name, or once the one it
    names is confirmed and the frames to `hold` are in, unless the run keeps its saves."""
    def write(path: Path, ticks, changed=None):
        path.write_text("oracle-trace v1 engine=t\n" + "".join(
            f"t={t} room=1:2 rng={t} p={5 if (t, 'p.x') == changed else 0},0,0,0,0,0,{9 if (t, 'p.hp') == changed else 200}\n"
            for t in ticks))

    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        ref, ark = root / "ref.trace", root / "ark.trace"
        write(ref, range(30))
        # arklay's tick 0 is the reference's 10; its tick 6 (16) differs in p.x and 12 (22) in p.hp.
        ark.write_text(ref.read_text().replace("t=16 room=1:2 rng=16 p=0", "t=16 room=1:2 rng=16 p=5")
                       .replace("t=22 room=1:2 rng=22 p=0,0,0,0,0,0,200", "t=22 room=1:2 rng=22 p=0,0,0,0,0,0,9"))
        ark.write_text("oracle-trace v1 engine=t\n" + "".join(
            line.replace(f"t={int(line[2:line.index(' ')])} ", f"t={int(line[2:line.index(' ')]) - 10} ", 1) + "\n"
            for line in ark.read_text().splitlines()[11:]))
        parsed_ref, parsed_ark = oracle.parse_trace(str(ref)), oracle.parse_trace(str(ark))
        for ignore in ([], [[16, "p.x"]], [[10, 29, "p.x"]]):
            got = compare_traces(ref, ark, 12, "room,p.x,p.hp", ignore, 2)
            pair = oracle.compare_pair(parsed_ref, parsed_ark, 12, 2, 10**9, 0, ["room", "p.x", "p.hp"])
            divergent, ignored = drop_ignored(pair["first_divergences"], Ignored(ignore))
            want = (pair["length"], pair["length"] - len(divergent), divergent[0][0] if divergent else None, ignored)
            if (got["ticks"], got["matched"], got["tick"], got["ignored"]) != want:
                return f"TraceJudge with ignore {ignore} gave {got}, compare_pair {want}"
        # From the late fields' tick on only they are compared: tick 22's `p.hp` isn't one, and 16's `p.x` comes before.
        for late, want in (([22, "room,p.x"], (17, [16])), ([16, "room,p.hp"], (17, [22])), (None, (16, [16, 22]))):
            judge = TraceJudge(parsed_ref, 12, "room,p.x,p.hp", (), 2, late)
            differs = []
            for tick in parsed_ark:
                before = judge.divergent
                judge.feed(tick)
                differs += [judge.last_ref] * (judge.divergent - before)
            if (judge.length - judge.divergent, differs) != want:
                return f"TraceJudge with late fields {late} differs on {differs}, not {want[1]}"
        lines = ark.read_text().splitlines(keepends=True)

        def play(run, hold, ignore=()):
            """Write arklay's trace a line and a half at a time; the arklay tick it is stopped after."""
            live = root / "live.trace"
            live.write_text("")
            judge = TraceJudge(parsed_ref, 10, "room,p.x,p.hp", ignore, 0)
            watch = TraceWatch(live, judge, run, lambda text: text, True, hold)
            written = 0
            text = "".join(lines)
            step = len(lines[1]) * 3 // 2
            while written < len(text):
                with open(live, "a") as out:
                    out.write(text[written:written + step])
                written += step
                if watch.poll():
                    watch.finish(True)
                    if not live.read_text().endswith("\n"):
                        return "a stopped trace kept a line cut short"
                    return judge.last_ref
            watch.finish(False)
            return None

        match = {"expect": "match"}
        confirmed = {"expect": {"tick": 16, "fields": ["p.x"]}}
        other = {"expect": {"tick": 16, "fields": ["p.hp"]}}
        cases = [
            (match, None, (), 16), (confirmed, None, (), 16), (confirmed, 20, (), 21), (other, None, (), 16),
            ({**confirmed, "saves": True}, None, (), None), ({**match, "saves": True}, None, (), 16),
            # The ignored difference passes; the next one stops the run.
            (match, None, [[16, "p.x"]], 22),
        ]
        for run, hold, ignore, want in cases:
            got = play(run, hold, ignore)
            if isinstance(got, str) or got != want:
                return f"fail-fast with {run} and hold {hold} stopped after reference tick {got}, not {want}"
        # An arklay far ahead of the comparison: each poll takes a piece of what waits, and nothing is lost between two.
        live = root / "ahead.trace"
        live.write_text("".join(lines), newline="\n")
        judge = TraceJudge(parsed_ref, 10, "room,p.x,p.hp", (), 0)
        watch = TraceWatch(live, judge, match, lambda text: text, False, None)
        watch.PIECE = 7
        for polls in range(1, 41):
            watch.poll()
            if watch.handle.tell() > 7 * polls:
                return f"{polls} polls of 7 characters read {watch.handle.tell()}"
        watch.finish(False)
        if judge.result() != compare_traces(ref, ark, 10, "room,p.x,p.hp"):
            return "a trace read in pieces compares otherwise than the whole"
        # An arklay that exited by itself before the stop isn't counted as stopped: its exit status still counts.
        class Exited:
            def poll(self):
                return 3

            def kill(self):
                raise AssertionError("killed an arklay that had exited")

            def send_signal(self, signum):
                pass

            def wait(self):
                return 3

        watch = TraceWatch(root / "none.trace", TraceJudge(parsed_ref, 0, "room"), match, lambda text: text, True, None)
        watch.stop(Exited())
        if watch.killed:
            return "an arklay that exited by itself counts as stopped"
    return None


def self_test_same_record() -> str | None:
    """`same_record`: a reference is the run's when its meta shows the run's `record` arguments and input."""
    with tempfile.TemporaryDirectory() as tmp:
        ref = Path(tmp)
        run = {"name": "x", "record": "--rush 328 --warp 500:1:2:3:4:0", "input": "none.txt"}
        digest = input_digest(INPUTS / "none.txt")
        (ref / "lines.txt").write_bytes(b"10 action\r\n12\r\n")
        if input_digest(ref / "lines.txt") != hashlib.sha256(b"10 action\n12\n").hexdigest():
            return "an input's digest depends on its checkout's line ends"
        cases = [
            (None, "recorded with ``"),
            (f"input_sha256: {digest}\ncommand: python3 x record --ticks 644 --rush 328 --warp 500:1:2:3:4:0", None),
            (f"input_sha256: {digest}\ncommand: python3 x record --ticks 644 --rush 328 --warp 500:9:2:3:4:0", "recorded with `--rush 328 --warp 500:9"),
            ("input_sha256: 0\ncommand: python3 x record --rush 328 --warp 500:1:2:3:4:0", "recorded with another none.txt"),
        ]
        for meta, want in cases:
            if meta is not None:
                (ref / "meta.txt").write_text(meta + "\n")
            got = reference_setup(run, ref)
            if (got is None) != (want is None) or (want and not got.startswith(want)):
                return f"same_record: a meta of {meta!r} gives {got!r}"
    return None


def self_test_root_stack() -> str | None:
    """`root_stack`: the words a reference's `rk` hands over, and a setup that holds another recording's."""
    with tempfile.TemporaryDirectory() as tmp:
        trace = Path(tmp) / "ref.trace"
        first, second = [0, 0x150000, 0xFFFFFFF0, 1, 0x1E0, 0, 0x41000800, 2, 0x161ED18], [1, 2, 3, 4, 5, 6, 7, 8, 9]
        trace.write_text("t=344 room=2:24 snd=-\n")
        if route_words(trace) is not None or root_stack_fault({"setup": {}}, trace) != (None, None):
            return "root_stack: a reference with no rk hands some over"
        if not (root_stack_fault({"setup": {"root_stack": first}}, trace)[0] or "").endswith("drop the key"):
            return "root_stack: a setup's words pass with a reference that shows none"
        # A work that is no enemy's (-1) comes first, and one tick holds two searches.
        trace.write_text("t=344 room=2:24 snd=-\n"
                         "t=348 room=2:24 snd=- rk=-1:0,150000,fffffff0,1,1e0,0,41000800,2,161ed18;32:0,150000,fffffff0,1,1e0,0,41000800,2,161ed18\n")
        signed = [word - (1 << 32) if word >> 31 else word for word in first]
        if route_words(trace) != first or root_stack_fault({"setup": {"root_stack": signed}}, trace) != (None, None):
            return f"root_stack: the words read as {route_words(trace)}"
        fault = root_stack_fault({"setup": {"root_stack": second}}, trace)[0] or ""
        if "root_stack = [0, 0x150000, 0xfffffff0, 1, 480, 0, 0x41000800, 2, 0x161ed18]" not in fault:
            return f"root_stack: another recording's words give {fault!r}"
        with open(trace, "a") as handle:
            handle.write("t=355 room=2:24 snd=- rk=0:1,2,3,4,5,6,7,8,9\n")
            handle.write("t=356 room=2:24 snd=- rk=0:1,2,3,4,5,6,7,8,9\n")
            handle.write("t=360 room=2:24 snd=-\nt=361 room=2:24 snd=- " + f"rk=0:{','.join(f'{word:x}' for word in first)}\n")
        run = {"setup": {"root_stack": first}}
        if (changes := route_changes(run, trace)) != {11: second, 17: first} or root_stack_fault(run, trace) != (None, None):
            return f"root_stack: later searches' words are handed over as {changes}"
        if route_changes({"setup": {}}, trace):
            return "root_stack: a setup with none is handed later ones"
        if (changes := route_changes({"ui": "title"}, trace)) != {4: first, 11: second, 12: second, 17: first}:
            return f"root_stack: a title run's searches' words are handed over as {changes}"
        with open(trace, "a") as handle:
            handle.write("t=362 room=2:24 snd=- rk=0:1,2,3,4,5,6,7,8,9;1:1,2,3,4,5,6,7,8,8\n")
        if "within tick 362" not in (root_stack_fault(run, trace)[1] or ""):
            return "root_stack: two frames of one tick aren't noted"
        fault, note = root_stack_fault({"ui": "title"}, trace)
        if fault or "within tick 362" not in (note or ""):
            return "root_stack: two frames of one tick aren't noted for a title run"
    return None


def self_test_start_place() -> str | None:
    """A setup that starts where the original's load left the player and not where its record's `--warp` put them,
    and the manifest's own runs, none of which may."""
    warp = "--life 200 --warp 103:-21400:-5400:-13317:0x400"
    good = {"pos": [-21400, -5400, -13317], "angle": 1024}
    table = lambda record=warp, **given: {"name": "x", "setup": {**good, **given}, "record": record}  # noqa: E731
    pushed = start_place_fault(table(pos=[-21456, -5400, -13317])) or ""
    if "pos -21456, -5400, -13317 (the warp's is -21400, -5400, -13317)" not in pushed or "angle" in pushed:
        return f"start place: the pushed place gives {pushed!r}"
    right = [table(), table(camera=0), table(warp + ":2", camera=2), table(warp.replace("0x400", "-3072")), table(angle=-3072),
             table("--warp 102:0:0:0:0 " + warp), table("--boot", pos=[1, 2, 3]), {**table(pos=[1, 2, 3]), "offset": 900}]
    for run in right:
        if fault := start_place_fault(run):
            return f"start place: a run that starts at its warp, or isn't compared from it, is refused: {fault}"
    for run, said in [(table(camera=1), "camera 1 (the warp's is 0)"), (table(warp + ":2"), "camera 0 (the warp's is 2)"),
                      ({**table(), "setup": {"pos": good["pos"]}}, "angle 0 (the warp's is 1024)"),
                      ({**table(), "setup": {"angle": 1024}}, "pos none"),
                      (table("--warp 103:1:2:3"), "--warp 103:1:2:3 isn't ROOM:"), (table("--warp 103:a:2:3:0"), "--warp 103:a:2:3:0 isn't ROOM:")]:
        if said not in (start_place_fault(run) or ""):
            return f"start place: {said!r} is not said of {run['setup']}: {start_place_fault(run)!r}"
    with tempfile.TemporaryDirectory() as folder:
        script = Path(folder) / "x.lua"
        for place, said in [("-21400, -5400, -13317", ""), ("-21456, -5400, -13317", "pos -21456"), ("x, -5400, -13317", "pos x, -5400")]:
            script.write_text(f"local api = ...\napi:set_player_pos ({place})\n--[[ api:set_player_angle(1)\n"
                              "api:set_player_pos(9, 9, 9) ]]\n--[==[\napi:set_player_pos(9, 9, 9)\n]] ]==]\n"
                              "api:set_player_angle(0x400) -- api:set_player_angle(9)\n")
            fault = start_place_fault({"name": "x", "setup_script": str(script), "record": warp}) or ""
            if said not in fault or bool(said) != bool(fault):
                return f"start place: a setup script at {place} gives {fault!r}"
        if fault := start_place_fault({"name": "x", "setup_script": str(Path(folder) / "gone.lua"), "record": warp}):
            return f"start place: a missing setup script gives {fault!r}"
    for run in load_manifest(MANIFEST)[1]:
        if fault := start_place_fault(run):
            return f"{run['name']}: {fault}"
    return None


def self_test_expect_forms() -> str | None:
    """`expect`'s forms for an arklay that doesn't play a run out (`exit`, `ticks`), a run with no reference to
    make (`unrecordable`), the setup table's enemy memory, and what `--results` adds to a comparison."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        ref_dir = root / "x"
        ref_dir.mkdir()
        ref = ref_dir / "ref.trace"
        ref.write_text("oracle-trace v1 engine=t\n" + "".join(f"t={t} room=1:2 rng={t} p=0,0,0,0,0,0,200\n" for t in range(20)))
        ctx = {"out": root, "refs": root, "keep": False, "fail_fast": False}
        source = root / "source.trace"
        ark = root / "x.ark.trace"

        def play(expect, code: int, ticks: int, differs: int | None = None) -> dict:
            """A stand-in arklay that writes `ticks` ticks of the reference from its tick 10 on, its `differs`th
            with another `rng`, and exits with `code`."""
            source.write_text("oracle-trace v1 engine=t\n" + "".join(
                f"t={t} room=1:2 rng={99 if t == differs else t + 10} p=0,0,0,0,0,0,200\n" for t in range(ticks)))
            command = [sys.executable, "-c", f"import shutil, sys; shutil.copy({str(source)!r}, {str(ark)!r}); sys.exit({code})"]
            run = {"name": "x", "ref": "x", "fields": "room,rng", "ticks": 20, "expect": expect}
            result = {"name": "x", "problems": [], "notes": [], "text": ""}
            return finish_run(run, ctx, result, command, root / "frames", False, False, 10, 10, 10, ref_dir, ref, ark, root / "saves")

        cases = [
            ({"exit": 3, "ticks": 5}, 3, 5, None, None), ("match", 3, 5, None, "arklay failed"),
            # The same status somewhere else: before any tick, later, or once the trace is whole.
            ({"exit": 3, "ticks": 5}, 3, 0, None, "no ticks compared"),
            ({"exit": 3, "ticks": 5}, 3, 7, None, "only 7 of 10 ticks compared"),
            ({"exit": 3, "ticks": 5}, 3, 10, None, "expected the trace to end after 5 ticks"),
            ({"exit": 3, "ticks": 0}, 3, 0, None, "no ticks compared"),
            ({"exit": 3, "ticks": 5}, 0, 10, None, "expected arklay to exit 3"),
            ({"exit": 3, "ticks": 5}, 4, 5, None, "arklay failed"),
            ({"tick": 12, "fields": ["rng"], "exit": 3, "ticks": 5}, 3, 5, 2, None),
            ({"exit": 3, "ticks": 5}, 3, 5, 2, "expected a match"),
            ({"ticks": 5}, 0, 5, None, None), ("match", 0, 5, None, "only 5 of 10 ticks compared"),
            ({"ticks": 5}, 0, 10, None, "expected the trace to end after 5 ticks"),
            ({"tick": 12, "fields": ["rng"], "ticks": 5}, 0, 5, 2, None),
            ({"tick": 12, "fields": ["rng"]}, 0, 5, 2, "only 5 of 10 ticks compared"),
            ({"ticks": 5}, 0, 5, 2, "expected a match"),
        ]
        for expect, code, ticks, differs, want in cases:
            result = play(expect, code, ticks, differs)
            said = "; ".join(result["problems"])
            if (want is None and said) or (want is not None and want not in said):
                return f"expect {expect} with an arklay that exits {code} after {ticks} ticks: {said or 'no problem'} ({result['text']})"
        # Frames: arklay's are black, and the reference's too but for ticks 13 and 14, which are white. Of 12 to 16 a replay at stride 4 compares all but 15; it is judged as if it had that too, unless 15
        # is what the reference lacks. The box covers half the picture.
        try:
            from PIL import Image
        except ImportError:
            return "the frame limits' check needs Pillow (pip install Pillow)"

        for kept, name, size in ((ref_dir / "frames", "t{:06d}.png", (1024, 768)), (root / "frames", "f{:05d}.bmp", (320, 240))):
            kept.mkdir()
            for tick in range(12, 17):
                white = name[0] == "t" and tick in (13, 14)
                Image.new("RGB", size, (255 if white else 0,) * 3).save(kept / name.format(tick if name[0] == "t" else tick - 10))
        run = {"name": "x", "ref": "x", "fields": "room", "ticks": 20, "offset": 10, "frames": [12, 16], "frame_max_mean": 102,
               "boxes": [[0, 0, 160, 240]], "boxed_max_mean": 51, "frame_windows": [[12, 16, 102]]}
        over_all = ["frame mean 127.50 is over 102", "frame mean 63.75 with the boxes blanked is over 51",
                    "frame mean 127.50 in 12-16 is over 102"]
        play("match", 0, 10)
        for every, stride, compared, want in ((1, 1, (12, 13, 14, 15, 16), []), (1, 4, (12, 13, 14, 16), []),
                                              (4, 4, (12, 13, 14, 16), over_all)):
            (ref_dir / "meta.txt").write_text(f"command: record --shot-every {every}\n")
            if every > 1:
                (ref_dir / "frames" / "t000015.png").unlink()
            shown = root / f"shown{every}-{stride}"
            shown.mkdir()
            pictures = [str(root / "frames" / f"f{tick - 10:05d}.bmp") for tick in compared]
            copy = f"import shutil\nfor picture in {pictures!r}: shutil.copy(picture, {str(shown)!r})\nshutil.copy({str(source)!r}, {str(ark)!r})"
            result = finish_run(run, {**ctx, "keep": True, "frame_stride": stride}, {"name": "x", "problems": [], "notes": [], "text": ""},
                                [sys.executable, "-c", copy], shown, True, False, 10, 10, 10, ref_dir, ref, ark, root / "saves")
            if result["problems"] != want:
                return f"frames shot every {every} and compared at stride {stride}: {result['problems']} ({result['text']})"
        (ref_dir / "meta.txt").write_text("command: record --shot-every 1\n")
        for windows, want in (([], [12, 16]), ([[13, 14, 1.0]], [12, 13, 14, 16])):
            if (got := compared_ticks({**run, "frame_windows": windows}, {**ctx, "frame_stride": 4})) != want:
                return f"a replay at stride 4 with the windows {windows} compares {got}, not {want}"
        failed = play("match", 3, 5)
        if failed.get("exit", {}).get("code") != 3 or failed["exit"]["tick"] != 14 or failed["trace"]["ticks"] != 5:
            return f"a failed arklay's result holds {failed.get('exit')} {failed.get('trace')}"
        told = play("match", 0, 10, 2)["trace"]
        if (told["tick"], told["counts"], told["first"], told["short"]) != (12, {"rng": 1}, [["rng", "12", "99"]], False):
            return f"a difference's result holds {told}"
        # A short trace says so whether or not the manifest expects it, and a reference that is short itself
        # doesn't make arklay's whole trace an early end.
        if not play({"ticks": 5}, 0, 5)["trace"]["short"] or not play("match", 0, 5)["trace"]["short"]:
            return "a short trace's result doesn't say so"
        whole = ref.read_text()
        ref.write_text("".join(whole.splitlines(keepends=True)[:16]))
        cut = play({"ticks": 5}, 0, 10)
        ref.write_text(whole)
        if not any("only 5 of 10" in problem for problem in cut["problems"]):
            return f"a reference cut short passed as an early end: {cut}"
        # Fail-fast leaves a run alone whose expectation is about its end: only an unexpected difference stops it.
        watch = TraceWatch(root / "none.trace", TraceJudge(oracle.parse_trace(str(ref)), 10, "room,rng"),
                           {"expect": {"tick": 12, "fields": ["rng"], "ticks": 5}}, lambda text: text, True, None)
        watch.judge.first = (12, [("rng", "12", "99")])
        if watch.stop_now():
            return "fail-fast would stop a run whose expected end is still to come"
        watch.judge.first = (11, [("rng", "11", "99")])
        if not watch.stop_now():
            return "fail-fast doesn't stop a run with a difference its expectation doesn't name"
        try:
            load_manifest_text = root / "bad.toml"
            load_manifest_text.write_text('[[run]]\nname = "x"\nfields = "room"\nexpect = { exit = 3 }\n')
            load_manifest(load_manifest_text)
            return "an exit expectation without ticks was accepted"
        except SystemExit:
            pass
        skipped = run_one({"name": "x", "ref": "none", "unrecordable": "the original hangs"}, ctx)
        if skipped["problems"] or "the original hangs" not in skipped["text"]:
            return f"an unrecordable run gave {skipped}"
        skipped = run_one({"name": "x", "ref": "x", "unrecordable": "the original hangs"}, ctx)
        if skipped["problems"] != ["unrecordable with a reference"]:
            return f"an unrecordable run with a reference gave {skipped}"
        try:
            load_manifest_text.write_text('[[run]]\nname = "x"\nfields = "room"\nexpect = { exit = 3, ticks = 0 }\n')
            load_manifest(load_manifest_text)
            return "an exit expectation before the first tick was accepted"
        except SystemExit:
            pass
        try:
            load_manifest_text.write_text('[[run]]\nname = "x"\nfields = "room"\nexpect = { exit = 3, ticks = -1 }\n')
            load_manifest(load_manifest_text)
            return "an exit expectation with ticks below zero was accepted"
        except SystemExit:
            pass
        for windows, good in (("[[1, 2, 0.5]]", True), ("[1, 2, 0.5]", False), ("5", False), ("[[1.0, 2, 0.5]]", False), ("[[2, 1, 0.5]]", False),
                              ("[[1, 2]]", False), ("[[1, 2, \"0.5\"]]", False)):
            load_manifest_text.write_text(f'[[run]]\nname = "x"\nfields = "room"\nframe_windows = {windows}\n')
            try:
                load_manifest(load_manifest_text)
                refused = False
            except SystemExit:
                refused = True
            if refused == good:
                return f"frame_windows = {windows} was {'refused' if refused else 'accepted'}"
        for late, good in (('[17, "room,rng"]', True), ('[17, "rez,rng"]', False), ('[17, ""]', False), ('[10, "room"]', False),
                           ('[20, "room"]', False), ('["17", "room"]', False), ('17', False)):
            load_manifest_text.write_text(f'[[run]]\nname = "x"\nfields = "room"\noffset = 10\nticks = 20\nlate_fields = {late}\n')
            try:
                load_manifest(load_manifest_text)
                refused = False
            except SystemExit:
                refused = True
            if refused == good:
                return f"late_fields = {late} was {'refused' if refused else 'accepted'}"
        load_manifest_text.write_text('[[run]]\nname = "x"\nfields = "room"\noffset = 10\nticks = 20\nlate_fields = [17, "room"]\nexpect = { ticks = 3 }\n')
        try:
            load_manifest(load_manifest_text)
            return "late_fields past the ticks a run is expected to match were accepted"
        except SystemExit:
            pass
    lua = setup_lua({"pos": [1, 2, 3], "enemy_dest": [[2, 5, -6]], "enemy_speed": [["20A:2", 7, 8, -9]]}, "10C")
    if 'api:set_re2_enemy_dest("10C:2", 5, -6)' not in lua or 'api:set_re2_enemy_speed("20A:2", 7, 8, -9)' not in lua:
        return f"a setup's enemy memory gave {lua}"
    lua = setup_lua({"pos": [1, 2, 3], "flags": [[4, 5], [3, 7, 0]], "items": [[0, 7, 200]], "equip": 7, "vars": [[31, 1]], "enemy_var": [["608:0", 0, 17677]]})
    if any(line not in lua for line in ("api:set_re2_flag(4, 5)", "api:set_re2_flag(3, 7, false)", "api:set_item_slot(0, 7, 200)", "api:set_equipped(7)",
                                        'api:set_re2_enemy_var("608:0", 0, 17677)', "api:set_re2_var(31, 1)")):
        return f"a setup's flags and inventory gave {lua}"
    return None


def self_test_play_flags() -> str | None:
    """`play_flags_lua`: a title run's record's flags, raised once when play begins; none without them."""
    lua = play_flags_lua({"name": "t", "ui": "title", "record": "--flag 0:10 --flag 1:0x11 --flag 4:2:0"})
    if lua is None or "game:set_re2_flag(0, 10) game:set_re2_flag(1, 17) game:set_re2_flag(4, 2, false)" not in lua:
        return f"play_flags_lua: {lua!r}"
    if play_flags_lua({"name": "t", "ui": "title", "record": ""}) is not None:
        return "play_flags_lua: a record with no --flag raises one"
    return self_test_play_setup()


def self_test_play_setup() -> str | None:
    """A title run's `setup_script` (`play_setup_lua`): the driver has it whole, once and on top of the record's
    flags, a title run without one has no setup, and one with a `setup` table is refused."""
    with tempfile.TemporaryDirectory() as folder:
        script = Path(folder) / "a.lua"
        script.write_text('-- the memory\nlocal api = ...\napi:set_re2_enemy_dest("105:1", 5, -6)\n')
        keys = Path(folder) / "a.txt"
        keys.write_text("0\n")
        run = {"name": "t", "ui": "title", "record": "--flag 1:0", "input": str(keys), "setup_script": str(script)}
        found = run_inputs(run, Path(folder), "t")
        if found != (script, keys, None):
            return f"run_inputs: a title run's setup_script gave {found}"
        if (bare := run_inputs({key: value for key, value in run.items() if key != "setup_script"}, Path(folder), "t")[0]) is not None:
            return f"run_inputs: a title run with no setup_script gave {bare}"
        lua = driver_lua(run, {"pack": "p"}, "title", 10, script, keys, script, script, None, None)
        whole = ('local play_set_up = false\nlocal after_tick_before_setup = after_tick\nfunction after_tick()\n'
                 '    if after_tick_before_setup then after_tick_before_setup() end\n'
                 '    if not play_set_up and mode() == "play" then\n        play_set_up = true\n'
                 '        do -- the memory\nlocal api = game\napi:set_re2_enemy_dest("105:1", 5, -6)\n'
                 '        end\n    end\nend\n')
        flag, chunk = lua.find("game:set_re2_flag(1, 0)"), lua.find(whole)
        if not 0 <= flag < chunk or lua.count("play_set_up = true") != 1:
            return f"play_setup_lua: the driver has the flag at {flag} and the setup at {chunk}"
        if "play_set_up" in driver_lua(run, {"pack": "p"}, "title", 10, script, keys, None, script, None, None):
            return "play_setup_lua: a run with no setup script has one"
        try:
            run_inputs({**run, "setup": {}}, Path(folder), "t")
            return "run_inputs: a title run's setup table was dropped unsaid"
        except SystemExit:
            pass
    return None


def self_test_save_images() -> str | None:
    """The save images' judge (`judge_save_images`) on fake references and arklay's lines: the writes' counts, the
    folder after each write, the files at the end and the reference's own files."""
    with tempfile.TemporaryDirectory() as folder:
        ref = Path(folder) / "ref"

        def reference(svs, counts, extra=()):
            # `sv`: step, init step, state, mode, cursor, top, rows, timer, choice, typed, cnt0, count.
            if ref.exists():
                shutil.rmtree(ref)
            (ref / "saves").mkdir(parents=True)
            (ref / "ref.trace").write_text("".join(f"t={tick} sv={sv}\n" for tick, sv in enumerate(svs)))
            meta = "name: x\n" + ("" if counts else "save: none\n")
            for count in counts:
                image = bytearray(0x800)
                image[0x220:0x222] = count.to_bytes(2, "little")
                name = f"Leon A_{count:02}.BIOHAZARD2"
                (ref / "saves" / name).write_bytes(image)
                meta += f"save: {name} {hashlib.sha256(bytes(image)).hexdigest()}\n"
            for name in extra:
                (ref / "saves" / name).write_bytes(bytes(0x800))
            (ref / "meta.txt").write_text(meta)

        def sv(state, row, count):
            return f"2,0,{state:x},0,{row},0,3,0,0,0,0,{count}"

        def new(count):
            return sv(WRITE_NEW, 0, count)

        def over(row, count):
            return sv(WRITE_OVER, row, count)

        def row(count, differ=None):
            found = {"name": f"Leon A_{count:02}.dat", "count": count}
            if differ is not None:
                found["differ"] = differ
            return found

        def lines(writes, final, kept):
            # `writes`: (count, the folder's counts after it); the reference keeps the counts in `kept`.
            text = ""
            for count, held in writes:
                text += f"save-image {count} " + ("[]" if count in kept else "-") + "\n"
                text += f"save-folder {count} " + json.dumps([row(c) for c in held]) + "\n"
            return text + "save-final " + json.dumps(final) + "\n"

        def final(counts):
            return [row(count, []) for count in counts]

        differ = [{"region": "Player", "offset": 0x500, "ours": "c8", "theirs": "64"}]
        new_then_over = [sv(2, 0, 0), new(1), sv(0x1F, 1, 1), over(1, 2), sv(0, 1, 2)]
        good = lines([(1, [1]), (2, [2])], final([2]), [2])
        three = [sv(2, 0, 0), new(1), new(2), new(3), over(2, 4), over(3, 5)]
        cases = [
            ("a new file then its row overwritten", new_then_over, [2], [], good, True),
            ("the first write missing", new_then_over, [2], [], lines([(2, [2])], final([2]), [2]), False),
            ("a write the original didn't make", new_then_over, [2], [],
             lines([(1, [1]), (2, [2]), (3, [2, 3])], final([2, 3]), [2]), False),
            ("the writes out of order", new_then_over, [2], [], lines([(2, [2]), (1, [1])], final([2]), [2]), False),
            ("the image differs on its write", new_then_over, [2], [],
             good.replace("save-image 2 []", "save-image 2 " + json.dumps(differ)), False),
            ("a mismatch then a match of one count", new_then_over, [2], [],
             good.replace("save-image 2 []", "save-image 2 " + json.dumps(differ) + "\nsave-image 2 []"), False),
            ("the saved game's image differs (its health changed)", new_then_over, [2], [],
             lines([(1, [1]), (2, [2])], [row(2, differ)], [2]), False),
            ("the saved file wasn't compared", new_then_over, [2], [], lines([(1, [1]), (2, [2])], [row(2)], [2]), False),
            ("the overwrite kept the old file too", new_then_over, [2], [],
             lines([(1, [1]), (2, [1, 2])], final([1, 2]), [2]), False),
            ("the write made no file", new_then_over, [2], [], lines([(1, [1]), (2, [])], [], [2]), False),
            ("a file the engine can't load (its RE 2 trailer dropped)", new_then_over, [2], [],
             lines([(1, [1]), (2, [2])], [{"name": "Leon A_02.dat", "error": "no RE 2 trailer"}], [2]), False),
            ("a foreign file beside it", new_then_over, [2], [],
             lines([(1, [1]), (2, [2])], final([2]) + [{"name": "notes.dat", "error": "not a save"}], [2]), False),
            ("an unlisted file in the reference's saves/", new_then_over, [2], ["Leon A_09.BIOHAZARD2"], good, False),
            ("meta.txt lists none of a kept write", new_then_over, [], [], lines([(1, [1]), (2, [2])], final([2]), []),
             False),
            ("three new files, then saves 2 and 1 overwritten", three, [3, 4, 5], [],
             lines([(1, [1]), (2, [2, 1]), (3, [3, 2, 1]), (4, [4, 3, 1]), (5, [5, 4, 3])], final([3, 4, 5]),
                   [3, 4, 5]), True),
            ("the overwrites deleting the other rows", three, [3, 4, 5], [],
             lines([(1, [1]), (2, [2, 1]), (3, [3, 2, 1]), (4, [4, 3, 2]), (5, [5, 4, 3])], final([3, 4, 5]),
                   [3, 4, 5]), False),
            ("a write repeating a count the folder holds", [sv(2, 0, 0), new(1), new(2), over(1, 1)], [1, 1], [],
             lines([(1, [1]), (2, [2, 1]), (1, [1, 1])], final([1, 1]), [1]), False),
            ("a write skipping a count", [sv(2, 0, 0), new(2)], [2], [], lines([(2, [2])], final([2]), [2]), False),
            ("the 65536th write wraps to 0", [sv(2, 0, 65535), new(0)], [0], [],
             lines([(0, [0])], final([0]), [0]), True),
            ("no saves, as the original", [sv(2, 0, 0)], [], [], "save-final []\n", True),
            ("no save-final line", [sv(2, 0, 0)], [], [], "", False),
            ("a save the original didn't make", [sv(2, 0, 0)], [], [], lines([(1, [1])], final([1]), []), False),
        ]
        for label, svs, counts, extra, out_text, ok in cases:
            reference(svs, counts, extra)
            text, problems = judge_save_images(ref, out_text)
            if (not problems) != ok:
                return f"save images, {label}: {text} {problems}"
        reference(new_then_over, [2])
        for damage, label in ((lambda: (ref / "saves" / "Leon A_02.BIOHAZARD2").unlink(), "missing"),
                              (lambda: (ref / "saves" / "Leon A_02.BIOHAZARD2").write_bytes(b"\x01" * 0x800),
                               "not meta.txt's"),
                              (lambda: (ref / "meta.txt").write_text("name: x\n"), "unlisted")):
            reference(new_then_over, [2])
            damage()
            text, problems = judge_save_images(ref, good)
            if not problems:
                return f"save images, the reference's file {label}: {text}"
        # A folder seeded with save 1 (`saves_from`), whose row the one write overwrites; and with saves 1 and 2 in
        # the original's row order, 1 newer, so row 1 is save 1's.
        reference([sv(0x1F, 1, 1), over(1, 2)], [2])
        text, problems = judge_save_images(ref, lines([(2, [2])], final([2]), [2]), [1])
        if problems:
            return f"save images, an overwrite of a seeded save: {text} {problems}"
        reference([sv(0x1F, 1, 2), over(1, 3)], [2, 3])
        text, problems = judge_save_images(ref, lines([(3, [3, 2])], final([2, 3]), [2, 3]), [1, 2])
        if problems:
            return f"save images, seeded rows in write order: {text} {problems}"
        text, problems = judge_save_images(ref, lines([(3, [3, 2])], final([2, 3]), [2, 3]), [2, 1])
        if not problems:
            return f"save images, seeded rows by count: {text}"
        # The seeded start comes from the files' write times, newest first.
        times = Path(folder) / "times"
        times.mkdir()
        for name, when in (("a", 2), ("b", 3), ("c", 1)):
            (times / name).write_bytes(b"")
            # Seconds apart: NTFS keeps a write time in units of 100 ns.
            os.utime(times / name, ns=(when * 1_000_000_000, when * 1_000_000_000))
        if [path.name for path in newest_first(sorted(times.iterdir()))] != ["b", "a", "c"]:
            return "newest_first doesn't order by write time"
    return None


def self_test_no_enemies() -> str | None:
    """A run recorded with `--no-enemies` switches arklay's enemies off after its setup, a table's or a script's (one
    that makes the call too stays valid), with the record's kept slots and room; one recorded without leaves them on."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        source = root / "input.txt"
        source.write_text("0\n")
        script = root / "setup.lua"
        script.write_text('local api = ...\napi:set_re2_no_enemies({"303:1"})\n')
        table = root / "table.lua"
        table.write_text(setup_lua({"pos": [0, 0, 0]}))
        cases = [
            ({"record": "--warp 102:0:0:0:0"}, table, None),
            ({"record": "--no-enemies --warp 102:0:0:0:0"}, table, "game:set_re2_no_enemies({})"),
            ({"record": "--no-enemies --keep-enemy 1 --keep-enemy-in 101:0 --no-enemies-room 0"}, script,
             'game:set_re2_no_enemies({ "1", "101:0" }, 0)'),
            # The recorder's parser takes an option abbreviated.
            ({"record": "--no-enemies --keep-enemy-i 11a:2"}, script, 'game:set_re2_no_enemies({ "11A:2" })'),
            # A slot no enemy is in keeps nothing, and a room no `ROOM` is clears nothing.
            ({"record": "--no-enemies --keep-enemy -1"}, table, "game:set_re2_no_enemies({})"),
            ({"record": "--no-enemies --no-enemies-room 0x100"}, table, None),
        ]
        for extra, setup, want in cases:
            run = {"name": "n", "room": "102", "ticks": 400, **extra}
            lua = driver_lua(run, {"pack": root / "re2.akpak"}, "game", 56, root / "a.trace", source, setup, root, None,
                             None)
            lines = lua.splitlines()
            calls = [line for line in lines if line.startswith("game:set_re2_no_enemies")]
            if calls != ([want] if want else []):
                return f"{extra['record']!r} gave the calls {calls}, not {want}:\n{lua}"
            # Before the first tick, after the setup's own call.
            if want and not lines.index("end") < lines.index(want) < lines.index("mark_authored()"):
                return f"{extra['record']!r}: the switch is not between the setup and the start:\n{lua}"
        # The title's route never applies `--no-enemies` to a `--boot` record.
        if no_enemies_lua({"name": "t", "ui": "title", "record": "--no-enemies"}) is not None:
            return "a title run's record switches its enemies off"
    return None


def self_test_title_voice() -> str | None:
    """A title run with `voice_from_ref` hands the record's voice lengths to its title's `trace_start`, and one with sound
    (the default) its sound device."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        trace = root / "ref.trace"
        trace.write_text("t=0 fgstat=00000020 pro=1,0 prs=-\nt=1 fgstat=00000020 pro=- prs=-\nt=3 fgstat=00000000\n"
                         "t=5 fgstat=00000020\nt=9 fgstat=00000010\n")
        voice = voice_ticks(trace)
        if voice != [2, 4]:
            return f"voice_ticks gave {voice}"
        source = root / "input.txt"
        source.write_text("0\n")
        run = {"name": "t", "ui": "title", "boot": True, "voice_from_ref": True}
        lua = driver_lua(run, {"pack": root / "re2.akpak"}, "title", 10, root / "a.trace", source, None, root,
                         None, voice)
        if "voice_ticks = { 2, 4 }" not in lua or "open_title({ boot = true })" not in lua:
            return f"a title run's driver lacks its voice lengths:\n{lua}"
        if "sound = true" not in lua:
            return f"a title run's driver gives its game no sound device:\n{lua}"
        run = {"name": "t", "ui": "title", "sound": False}
        lua = driver_lua(run, {"pack": root / "re2.akpak"}, "title", 10, root / "a.trace", source, None, root,
                         None, None)
        if "sound = true" in lua:
            return f"a silent title run's driver gives its game a sound device:\n{lua}"
    return None


def self_test_voice_ticks() -> str | None:
    """`record --voice-ticks`: the state `Xa_control` goes by is written so that each line holds for its ticks, whether
    its sound is over sooner or later, and the lines past the file's end go by the sound, but in a rushed record, which
    needs a length for each."""
    recorder = load_recorder()

    class Game:
        """`Xa_control` over a run of ticks: `lines` are (the first tick, the ticks the sound plays)."""

        def __init__(self, lines):
            self.lines, self.state, self.voice, self.over, self.count = dict(lines), 0, False, 0, 0

        def u32(self, address):
            return self.count if address == recorder.XA_COUNT else 0x100 | (0x20 if self.voice else 0)

        def u8(self, _address):
            return self.state

        def write(self, address, data):
            assert address in (recorder.XA_STATE, recorder.XA_COUNT)
            if address == recorder.XA_COUNT:
                self.count = data[0]
            else:
                self.state = data[0]

        def tick(self, tick):
            if self.state == 3:
                self.state, self.voice = 0, False
            elif self.state == 2 and tick >= self.over:
                self.state = 3
            elif self.state == 1:
                self.state = 2
            if tick in self.lines:
                self.state, self.voice, self.over, self.count = 1, True, tick + self.lines[tick], 0

    def held(lines, path, rushed=False):
        game, voice, up = Game(lines), recorder.VoiceTicks(path, rushed), []
        for tick in range(100):
            game.tick(tick)
            up.append(game.voice)
            voice.reached(game, tick)
        starts = [tick for tick in range(1, 100) if up[tick] and not up[tick - 1]]
        return [up.index(False, start) - start for start in starts]

    with tempfile.TemporaryDirectory() as folder:
        file = Path(folder) / "voice.txt"
        file.write_text("7\n12\n2\n")
        lines = [(3, 20), (30, 4), (50, 9), (70, 9)]
        if (alone := held(lines, None)) != [21, 5, 10, 10] or (got := held(lines, str(file))) != [7, 12, 2, 10]:
            return f"voice_ticks: the lines hold for {alone} ticks by the sound and {got} by the file"
        if (got := held(lines[:3], str(file), True)) != [7, 12, 2]:
            return f"voice_ticks: a rushed record's lines hold for {got}"
        if (got := held([(3, 20), (8, 20), (40, 20)], str(file))) != [17, 2]:
            return f"voice_ticks: a line over another, and the next, hold for {got}"
        try:
            held(lines, str(file), True)
            return "voice_ticks: a rushed record takes a line with no length"
        except SystemExit:
            pass
        for text in ("", "7\n1\n"):
            file.write_text(text)
            try:
                recorder.VoiceTicks(str(file))
                return f"voice_ticks: a file of {text!r} is taken"
            except SystemExit:
                pass
        for more, word in (([], "--voice-ticks"), (["--boot"], "--voice-ticks"), (["--sound", "--rush", "2", "--pace", "x"], "--pace")):
            try:
                command = ["record", "--ticks", "2", "--trace", str(Path(folder) / "x"), "--voice-ticks", "x"]
                recorder.record_command(recorder.build_parser().parse_args(command + more))
                return f"voice_ticks: a record with {more} takes it"
            except SystemExit as refused:
                if word not in str(refused):
                    return f"voice_ticks: a record with {more} is refused with {refused}"
    return None


def self_test_gallery_hold() -> str | None:
    """The recorder's hold of a gallery word (`held_gallery_word`): Classic REbirth's write is put back once, and
    the bits the game sets over the record's are kept, before it and after, the last one's all-opened word too."""
    recorder = load_recorder()
    classic, shut = 0xFFFFFFFF, 0xFFFFFFFE
    # The memory a word reads tick by tick, and what it holds and whether it is written on each.
    cases = [
        (0x100, [0, 0x100, classic, 0x100, 0x140], [(0x100, False)] * 2 + [(0x100, True), (0x100, False), (0x140, False)]),
        (0x100, [0x8100, classic, 0x8100], [(0x8100, False), (0x8100, True), (0x8100, False)]),
        (shut, [classic, shut, classic, classic], [(shut, True), (shut, False), (classic, False), (classic, False)]),
        (classic, [classic, classic], [(classic, False), (classic, False)]),
    ]
    for start, memory, want in cases:
        held, put_back, got = start, False, []
        for now in memory:
            held, put_back, write = recorder.held_gallery_word(held, put_back, now, classic)
            got.append((held, write))
        if got != want:
            return f"a gallery word held at {start:#x} over {[f'{now:#x}' for now in memory]} gave {got}"
    return None


def self_test_keys() -> str | None:
    """A key's word: the recorder's virtual key and the reader it patches for one tick (`KbPress`: a letter
    `Kb_get_state`, a paging key `FUN_00432670`), the code put back on the next, and arklay's name for it."""
    recorder = load_recorder()

    class Game:
        def __init__(self):
            self.memory = {address: code for _, address, code, _ in recorder.KB_READERS}
            self.writes = []

        def read(self, address, length):
            return self.memory[address][:length]

        def write(self, address, data):
            self.memory[address] = data
            self.writes.append((address, data[:2]))

    shift = recorder.KB_KEY_SHIFT
    words = [recorder.key_word(word) for word in ("key:q", "key:PageUp", "key:pagedown", "key:End", "key:home")]
    if words != [0x51, 0x21, 0x22, 0x23, 0x24]:
        return f"the keys' words gave {words}"
    game, press, held = Game(), recorder.KbPress(), 0
    for pad in (0x51 << shift, 0x51 << shift, 0x22 << shift, 0, 0x24 << shift):
        press.tick(game, pad, held)
        held = pad
    put = [(address, data[1]) for address, data in game.writes]
    want = [(0x4354D0, 0x51), (0x4354D0, 0xEC), (0x432670, 0x22), (0x432670, 0xEC), (0x432670, 0x24)]
    if put != want:
        return f"the keys' patches gave {[(f'{a:#x}', f'{b:#x}') for a, b in put]}"
    names = [key_button(word) for word in ("key:q", "key:pageup", "key:End", "kbup", "confirm")]
    if names != ["key:Q", "key:PageUp", "key:End", "up", "confirm"]:
        return f"arklay's names for the keys gave {names}"
    return None


@functools.lru_cache(maxsize=None)
def load_recorder():
    spec = importlib.util.spec_from_file_location("oracle_re2", ROOT / "scripts" / "oracle-re2.py")
    recorder = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(recorder)
    return recorder


def self_test_pace() -> str | None:
    """A record's pace: which `.ticks` the runner hands a record (`pace_source`), the recorder's following of
    it (`Pace`), and a record's place beside the reference until it is whole (`record_run`)."""
    silent = ["python3", "oracle-re2.py", "record", "--ticks", "2", "--trace", "ref.trace"]
    sound = silent + ["--sound"]
    with tempfile.TemporaryDirectory() as folder:
        refs = Path(folder)
        stored = (("old", "0 0.0\n1 0.3\n"), ("empty", ""), ("shared", "0 0.0\n1 0.2\n"), ("aside.replaced", "0 0.0\n1 0.4\n"))
        for name, text in stored:
            (refs / name).mkdir()
            (refs / name / "ref.ticks").write_text(text)
        # `boot` keeps its reference under another run's name, and `absent` has none yet.
        manifest = {"old": {"ref": "old"}, "boot": {"ref": "shared"}, "absent": {"ref": "absent"},
                    "rushed": {"ref": "old", "record": "--rush 100 --voice-ticks x"}}
        cases = [
            # A reference recorded again follows its own ticks; a first record sets its own pace.
            ({"ref": "old"}, sound, refs / "old" / "ref.ticks"),
            ({"ref": "new"}, sound, None),
            ({"ref": "empty"}, sound, None),
            # A run that carries another's ticks on follows that run's reference.
            ({"ref": "new", "pace_from": "old"}, sound, refs / "old" / "ref.ticks"),
            ({"ref": "new", "pace_from": "boot"}, sound, refs / "shared" / "ref.ticks"),
            ({"ref": "new", "pace_from": "absent"}, sound, ValueError),
            ({"ref": "new", "pace_from": "shared"}, sound, ValueError),
            # A silent record has no pace to keep, and a `--pace` of the run's own stands: by the command.
            ({"ref": "old", "sound": False}, silent, None),
            ({"ref": "old", "sound": False}, silent + ["--no-enemies", "--sound"], refs / "old" / "ref.ticks"),
            ({"ref": "old", "pace_from": "old"}, silent, ValueError),
            # A `--pace` of the run's own is the one followed, however the recorder's parser lets it be spelt,
            # and the last of two; one that names nothing is refused, as are arguments the recorder refuses.
            ({"ref": "old"}, sound + ["--pace", "x"], Path("x")),
            ({"ref": "old"}, sound + ["--pace=x"], Path("x")),
            ({"ref": "old"}, sound + ["--p", "x"], Path("x")),
            ({"ref": "old"}, sound + ["--pace", "x", "--pace", "y"], Path("y")),
            ({"ref": "old", "sound": False}, silent + ["--soun"], refs / "old" / "ref.ticks"),
            ({"ref": "old", "pace_from": "old"}, sound + ["--pace=x"], ValueError),
            ({"ref": "old"}, sound + ["--pace="], ValueError),
            ({"ref": "old"}, sound + ["--no-such-option"], ValueError),
            # A rushed record keeps no pace, its own stored one either, and no run can follow it.
            ({"ref": "old"}, sound + ["--rush", "100", "--voice-ticks", "x"], None),
            ({"ref": "old", "pace_from": "old"}, sound + ["--rush", "100", "--voice-ticks", "x"], ValueError),
            ({"ref": "new", "pace_from": "rushed"}, sound, ValueError),
            # A reference a stopped swap moved aside is the one a record will find put back.
            ({"ref": "aside"}, sound, refs / "aside" / "ref.ticks"),
        ]
        for run, command, want in cases:
            try:
                got = pace_source(run, refs, command, manifest)
            except ValueError:
                got = ValueError
            if got != want:
                return f"the pace of {run} with {command} is {got}, not {want}"
    recorder = load_recorder()

    class Clock:
        """A clock the held game moves: a hold takes as long as it was asked to, and `slow` more."""

        def __init__(self):
            self.now, self.waits, self.slow = 100.0, [], 0.0

        def __call__(self):
            return self.now

        def hold(self, tid, seconds):
            self.waits.append(round(seconds, 3))
            self.now += seconds + self.slow

    def play(pace, clock, ticks, run=0.01, picture=0.05):
        """Each tick's run, its break and its picture, as the record loops order them."""
        ends = {}
        for tick in ticks:
            pace.release(clock, 0, tick)
            clock.now += run
            pace.reached(tick)
            ends[tick] = round(clock.now - 100.0, 3)
            clock.now += picture
        return ends

    with tempfile.TemporaryDirectory() as folder:
        ticks = Path(folder) / "ref.ticks"
        ticks.write_text("".join(f"{tick} {10.0 + 0.2 * (tick - 5):.4f}\n" for tick in range(5, 10)))
        clock = Clock()
        pace = recorder.Pace(str(ticks), clock)
        # Tick 4 isn't in the log and tick 5 is the first shared; from 6 each tick ends 0.2 s after the last,
        # as stored, though the picture takes 0.05 s here; 10 and 11 are past the log and keep its median.
        ends = play(pace, clock, range(4, 12))
        gaps = [round(ends[tick] - ends[tick - 1], 3) for tick in range(6, 12)]
        if gaps != [0.2] * 6 or pace.late or (pace.stored, pace.stepped, pace.shared) != (4, 2, 5):
            return f"a record following 0.2s ticks ended them {gaps} apart ({pace.stored} stored, {pace.stepped} stepped, {pace.late} late)"
        # The picture of the tick before has what the pace leaves it: 0.2 s less the run and what has passed.
        left = pace.left(12)
        if not 0.13 < left < 0.15:
            return f"the pace leaves the picture after tick 11 {left:.3f}s"
        # A hold that overruns is late, though the wait began in time.
        clock.slow = 0.4
        play(pace, clock, [12])
        if pace.late != 1 or not 0.35 < pace.latest < 0.45:
            return f"a hold that overran by 0.4s: {pace.late} late by {pace.latest:.2f}"
        # A film ran in the stored tick 7 for 19 s and runs here for 5 s: tick 7 still ends a tick after 6 plus
        # this record's film, and the ticks after it 0.2 s apart again, with no wait for the stored film.
        filmed = Path(folder) / "film.ticks"
        filmed.write_text("".join(f"{tick} {10.0 + 0.2 * (tick - 5) + (19.0 if tick >= 7 else 0.0):.4f}\n"
                                  for tick in range(5, 10)) + "film 7 19.0000\n")
        clock = Clock()
        films = recorder.Pace(str(filmed), clock)
        ends = play(films, clock, range(5, 7))
        films.release(clock, 0, 7)
        clock.now += 0.01 + 5.0
        films.film(5.0)
        films.reached(7)
        ends[7] = round(clock.now - 100.0, 3)
        clock.now += 0.05
        ends.update(play(films, clock, range(8, 10)))
        gaps = [round(ends[tick] - ends[tick - 1], 3) for tick in range(6, 10)]
        if gaps != [0.2, 5.2, 0.2, 0.2] or max(clock.waits) > 0.2:
            return f"a film of 19 s stored and 5 s here gave the ticks around it {gaps}, waits {clock.waits}"
        # A film in the first shared tick: the pace starts from its stored time less the film, so the ticks after
        # it are due 0.2 s apart, not in the past.
        first = Path(folder) / "first-film.ticks"
        first.write_text("".join(f"{tick} {29.0 + 0.2 * (tick - 5):.4f}\n" for tick in range(5, 10)) + "film 5 19.0000\n")
        clock = Clock()
        opening = recorder.Pace(str(first), clock)
        opening.release(clock, 0, 5)
        clock.now += 0.01 + 5.0
        opening.film(5.0)
        opening.reached(5)
        ends = {5: round(clock.now - 100.0, 3)}
        clock.now += 0.05
        ends.update(play(opening, clock, range(6, 10)))
        gaps = [round(ends[tick] - ends[tick - 1], 3) for tick in range(6, 10)]
        if gaps != [0.2] * 4 or opening.late:
            return f"a film in the first shared tick gave the ticks after it {gaps}, {opening.late} late"
        # A film between two logged ticks is no part of the ticks worked out between them.
        across = Path(folder) / "across.ticks"
        across.write_text("0 0.0\n4 20.8\nfilm 2 20.0\n")
        spread = [round(recorder.Pace(str(across), Clock()).time(tick), 3) for tick in range(5)]
        if spread != [0.0, 0.2, 0.4, 0.6, 0.8]:
            return f"the ticks across a stored film are {spread}"
        # A tick missing inside the log has its neighbours' time in proportion, not a median tick after the last.
        sparse = Path(folder) / "sparse.ticks"
        sparse.write_text("0 0.0\n3 0.6\n4 0.7\n6 0.9\n")
        holes = recorder.Pace(str(sparse), Clock())
        times = [round(holes.time(tick), 3) for tick in range(-1, 9)]
        # 0.2 a tick from 0 to 3, the log's median tick of 0.1 before its first and after its last.
        if times != [-0.1, 0.0, 0.2, 0.4, 0.6, 0.7, 0.8, 0.9, 1.0, 1.1]:
            return f"a log with ticks 0, 3, 4 and 6 gives the ticks around them {times}"
        # A record that only shares its last tick with the log has still met it; an empty log is refused.
        met = recorder.Pace(str(sparse), Clock())
        met.reached(4)
        try:
            with open(os.devnull, "w") as quiet, contextlib.redirect_stdout(quiet):
                met.report()
        except SystemExit:
            return "a record whose last tick is the log's first shared one is refused"
        empty = Path(folder) / "empty.ticks"
        empty.write_text("")
        try:
            recorder.Pace(str(empty))
            return "an empty pace log is taken for no pace"
        except SystemExit:
            pass
        # A log that holds none of the record's ticks is not a pace followed.
        stray = recorder.Pace(str(ticks), Clock())
        play(stray, stray.clock, range(20, 23))
        try:
            stray.report()
            return "a pace log with none of the record's ticks passes"
        except SystemExit:
            pass
        # The log is read before the record writes anything: it may be the record's own output.
        if "pace = Pace(" not in recorder_source_before_outputs(recorder.record) or \
                "pace = Pace(" not in recorder_source_before_outputs(recorder.record_boot):
            return "a record opens its outputs before it has read its pace"
    return self_test_record_place()


def recorder_source_before_outputs(function) -> str:
    """A record function's source up to where it first opens a file to write."""
    import inspect

    source = inspect.getsource(function)
    return source[: source.index('"w"')]


def self_test_record_place() -> str | None:
    """`record_run` with a stand-in recorder: a failed record leaves the stored reference alone, and a whole one
    replaces all of it and says what pace it followed."""
    import types

    with tempfile.TemporaryDirectory() as folder:
        refs = Path(folder) / "refs"
        old = refs / "scene"
        (old / "frames").mkdir(parents=True)
        (old / "ref.trace").write_text("old\n")
        (old / "ref.ticks").write_text("0 0.0\n1 0.2\n")
        (old / "frames" / "t000009.png").write_text("old")
        run = {"name": "scene", "ref": "scene", "input": "item_take_102.txt", "ticks": 2, "record": "", "frames": [0, 1]}
        args = types.SimpleNamespace(game="game", work=str(Path(folder) / "wine"), out=None, force=True, dry_run=False)
        seen = {}

        def recorder(code):
            def run_it(command, log):
                seen["command"] = command
                trace = Path(command[command.index("--trace") + 1])
                trace.write_text("oracle-trace v1 engine=ref\nt=0 room=1:2 p=0,0,0,0,0,0,200\n")
                trace.with_suffix(".ticks").write_text("0 0.0\n" if code else "0 0.0\n1 0.1\n")
                log.write_text("")
                return code
            return run_it

        global run_recorder
        real = run_recorder
        try:
            run_recorder = recorder(1)
            with open(os.devnull, "w") as quiet, contextlib.redirect_stdout(quiet):
                failed = record_run(run, args, refs, {"scene": run})
            if failed != 1 or (old / "ref.trace").read_text() != "old\n" or (old / "ref.ticks").read_text() != "0 0.0\n1 0.2\n":
                return "a failed record changed the stored reference"
            # A whole record that never meets the run's requires is kept aside, not put in place.
            run_recorder = recorder(0)
            unmet = {**run, "requires": ["p.hp < 0"]}
            with open(os.devnull, "w") as quiet, contextlib.redirect_stdout(quiet):
                refused = record_run(unmet, args, refs, {"scene": unmet})
            if refused != 1 or (old / "ref.trace").read_text() != "old\n" or \
                    (refs / "scene.recording" / "ref.trace").read_text() != "oracle-trace v1 engine=ref\nt=0 room=1:2 p=0,0,0,0,0,0,200\n":
                return "a record that never meets its requires was put in place or not kept"
            with open(os.devnull, "w") as quiet, contextlib.redirect_stdout(quiet):
                done = record_run(run, args, refs, {"scene": run})
        finally:
            run_recorder = real
        pace = seen["command"][seen["command"].index("--pace") + 1]
        if done != 0 or pace != str(old / "ref.ticks"):
            return f"a reference recorded again followed {pace}"
        new = "oracle-trace v1 engine=ref\nt=0 room=1:2 p=0,0,0,0,0,0,200\n"
        if (old / "ref.trace").read_text() != new or (old / "frames").exists() or (refs / "scene.recording").exists():
            return "a whole record did not replace all of the stored reference"
        meta = (old / "meta.txt").read_text()
        if "pace: scene/ref.ticks sha256 " not in meta or ".recording" in meta or list(refs.glob("*.lock")):
            return f"the record's meta.txt does not say what it followed: {meta}"
        # A swap stopped half way: the old reference is back before the next record looks for it.
        aside = refs / "scene.replaced"
        old.rename(aside)
        recover_reference(old)
        if not (old / "ref.trace").is_file() or aside.exists():
            return "a reference moved aside by a stopped swap is not put back"
        stage = refs / "scene.recording"
        stage.mkdir()
        real_rename = Path.rename

        def failing(self, target):
            if self == stage:
                raise OSError("no room")
            return real_rename(self, target)

        Path.rename = failing
        try:
            publish_record(stage, old)
            return "a swap that fails passes"
        except OSError:
            pass
        finally:
            Path.rename = real_rename
        if (old / "ref.trace").read_text() != new:
            return "a failed swap lost the stored reference"
        # A swap stopped after the new record got there: the old one is what is left over.
        shutil.copytree(old, aside)
        (aside / "ref.trace").write_text("older\n")
        recover_reference(old)
        if aside.exists() or (old / "ref.trace").read_text() != new:
            return "the reference a finished swap left aside is not removed"
        # A folder in the reference's place that is no whole record is not chosen over the one aside.
        shutil.copytree(old, aside)
        (old / "meta.txt").unlink()
        try:
            recover_reference(old)
            return "a reference with no meta.txt is taken over the one moved aside"
        except ValueError:
            pass
        with open(os.devnull, "w") as quiet, contextlib.redirect_stdout(quiet):
            refused = record_run(run, args, refs, {"scene": run})
        if refused != 1 or not aside.is_dir():
            return "a record goes ahead over a reference it can't settle"
        shutil.rmtree(aside)
        # One record of a reference at a time, and the lock goes with its holder.
        with reference_lock(old):
            try:
                with reference_lock(old):
                    return "a reference is held twice"
            except ValueError:
                pass
        with reference_lock(old):
            pass
        if os.name != "nt" and list(refs.glob("*.lock")):
            return "a record's lock is left behind"
        # A recorder a signal ended is a failure in a batch's worst code.
        killed = [sys.executable, "-c", "import os, signal; os.kill(os.getpid(), signal.SIGKILL)"]
        if os.name != "nt" and run_recorder(killed, refs / "log") <= 0:
            return "a recorder a signal ended counts as a success"
    return None


def self_test_pictures() -> str | None:
    """The recorder's wait for a tick's picture (`FrameWriter.settled`), on scripted displays: a late picture is
    waited for, a tick that draws what the last drew costs the unchanged wait, a display that never holds still
    is named, and a picture that fails to write fails the record."""
    recorder = load_recorder()
    if recorder.WINDOWS:
        return None  # The Wine recorder's: Windows's own takes its pictures otherwise, and sleeps in steps of 15.6 ms.

    class Picture:
        def __init__(self, pixels):
            self.pixels = pixels

        def tobytes(self):
            return self.pixels

        def save(self, path):
            raise OSError("no room")

    def writer(script):
        frames = object.__new__(recorder.FrameWriter)
        frames.display, frames.unsettled, frames.errors, frames.last = ":0", [], [], b"old"
        frames.drawing = None
        frames.last_frame, frames.pool = ("t", 4), None
        frames.room = threading.BoundedSemaphore(4)
        shown = iter(script)
        frames.grab = lambda xdisplay: Picture(next(shown))
        return frames

    late = writer([b"old", b"old", b"new", b"new", b"new"])
    if late.settled("late").tobytes() != b"new" or late.last != b"new" or late.unsettled:
        return "a picture that arrives late is not waited for"
    same = writer([b"old"] * 100)
    started = time.monotonic()
    if same.settled("same").tobytes() != b"old" or time.monotonic() - started < recorder.FrameWriter.UNCHANGED:
        return "a tick that draws what the last drew does not wait for a late picture"
    if time.monotonic() - started > recorder.FrameWriter.UNCHANGED + 0.1:
        return "the unchanged wait runs past its time"
    # Without the frame wait the drawing threads say when the picture is there; when they can't, the wait is as before.
    told = writer([b"old", b"new"])
    told.drawing = lambda: True
    started = time.monotonic()
    if told.settled("told").tobytes() != b"old" or told.last != b"old" or time.monotonic() - started > recorder.FrameWriter.SETTLE:
        return "a picture whose drawing is done is waited for"
    untold = writer([b"old", b"new", b"new", b"new"])
    untold.drawing = lambda: False
    if untold.settled("untold").tobytes() != b"new":
        return "a picture whose drawing isn't known to be done isn't waited for"
    # Under a stored pace the unchanged wait is what the pace leaves, down to the settle and the still.
    paced = writer([b"old"] * 100)
    waits = []
    paced.settled = lambda stem, unchanged: waits.append(round(unchanged, 3)) or Picture(b"old")
    paced.pool = type("Pool", (), {"submit": lambda self, write, picture, path: paced.room.release()})()
    for number, within in enumerate((None, 1.0, 0.1, 0.0, -2.0), 5):
        paced.take(Path(f"t{number:06d}.png"), within)
    floor = round(recorder.FrameWriter.SETTLE + recorder.FrameWriter.STILL, 3)
    if waits != [recorder.FrameWriter.UNCHANGED, recorder.FrameWriter.UNCHANGED, 0.1, floor, floor]:
        return f"the unchanged waits under a pace were {waits}"
    moving = writer([bytes([n]) for n in range(100)])
    moving.settled("moving")
    if moving.unsettled != ["moving"]:
        return "a display that never holds still is not named"
    # After a tick no picture was taken of, the last picture says nothing about this one's.
    class Pool:
        def submit(self, write, picture, path):
            frames.room.release()

    for name, kept in (("t000005", b"old"), ("t000007", None), ("boot000005", None)):
        frames = writer([b"old"] * 100)
        frames.pool = Pool()
        seen = []
        frames.settled = lambda stem, unchanged: seen.append(frames.last) or Picture(b"old")
        frames.take(Path(name + ".png"))
        if seen != [kept]:
            return f"the picture of {name} after t000004's was told by {seen}, not {kept}"
    # `import`'s failure is the record's, and leaves no older picture under the frame's name.
    with tempfile.TemporaryDirectory() as folder:
        stale = Path(folder) / "t000005.png"
        stale.write_text("old")
        frames = writer([])
        real, recorder.subprocess.run = recorder.subprocess.run, lambda *a, **k: subprocess.CompletedProcess(a, 1, "", "no display")
        try:
            frames.take(stale)
        finally:
            recorder.subprocess.run = real
        if stale.exists() or frames.errors != ["t000005.png: no display"]:
            return f"a failed import left {stale.exists()} and {frames.errors}"
    failed = writer([])
    failed.room.acquire()
    failed.write(Picture(b""), Path("nowhere.png"))
    try:
        failed.check()
    except SystemExit:
        return None
    return "a picture that was not written does not fail the record"


def self_test_drawn() -> str | None:
    """arklay draws the ticks whose frames are compared, and those before a camera or room change that a frame just
    after it may still show; and a run whose frame showed an undrawn one is played again with every tick drawn."""
    with tempfile.TemporaryDirectory() as folder:
        trace = Path(folder, "ref.trace")
        # Camera 1 from tick 10 on, and another room from tick 20.
        trace.write_text("oracle-trace v1 engine=ref\n" + "".join(
            f"t={tick} room={'1:1' if tick < 20 else '1:2'} rng=0 cam={int(tick >= 10)} p=0\n" for tick in range(40)))
        for shots, want in (([], []), ([5, 30], [5, 30]), ([12], [8, 9, 10, 11, 12]), ([9], [8, 9]), ([14], [*range(8, 15)]),
                            ([15], [15]), ([20, 21], [18, 19, 20, 21])):
            if (got := drawn_ticks(trace, shots)) != want:
                return f"for the frames of {shots} arklay draws {got}, not {want}"
    played = []

    def play(run, ctx, draw_all):
        played.append(draw_all)
        return {"notes": [], "undrawn": [] if draw_all else run["undrawn"]}

    global play_run
    real, play_run = play_run, play
    try:
        for undrawn, all_of_them, want in (([], False, [False]), ([3, 4], False, [False, True]), ([], True, [True])):
            played.clear()
            result = run_one({"name": "x", "undrawn": undrawn}, {"draw_all": all_of_them, "out": Path(folder)})
            if played != want or bool(result["notes"]) != (len(want) == 2) or "undrawn" in result:
                return f"a run whose frames {undrawn} showed an undrawn one is played as {played}, not {want}"
    finally:
        play_run = real
    return None


def self_test_rush() -> str | None:
    """A silent run is recorded with `--rush` up to its first picture; the recorder's `Rush` finds Classic REbirth's
    loop by its jump, swaps the frame wait and the draw, and refuses other code; and `drawing_done` waits for the
    threads that draw."""
    recorder = load_recorder()
    warp = {"name": "x", "sound": False, "record": "--warp 500:1:2:3:4:0", "ticks": 1000, "frames": [360, 900]}
    for changes, want in (({}, ["--rush", "328"]), ({"offset": 500}, ["--rush", "344"]), ({"frames": [340, 900]}, ["--rush", "324"]), ({"sound": True}, []),
                          ({"record": "--rush 300 --warp 500:1:2:3:4:0"}, []),
                          ({"record": "--life 40"}, ["--rush", "328"]), ({"frames": []}, ["--rush", "984"]),
                          ({"record": "--sound --warp 500:1:2:3:4:0"}, []), ({"frames": [15, 900]}, []),
                          ({"frames": [16, 900]}, ["--rush", "0"]), ({"ui": "title"}, [])):
        if (got := rush_args(warp | changes)) != want:
            return f"a run with {changes} is recorded with {got}, not {want}"

    base = 0x79620000
    wait, draw = base + recorder.FRAME_WAIT, base + recorder.FRAME_DRAW

    class Code:
        def __init__(self):
            jump = (base + recorder.REBIRTH_WINMAIN - recorder.WINMAIN - 5) & 0xFFFFFFFF
            self.at = {recorder.WINMAIN: b"\xe9" + jump.to_bytes(4, "little"),
                       wait: recorder.FRAME_WAIT_BYTES, draw: recorder.FRAME_DRAW_BYTES}

        def read(self, address, size):
            return self.at.get(address, bytes(size))[:size]

        def u8(self, address):
            return self.read(address, 1)[0]

        def write(self, address, data):
            self.at[address] = data

    code = Code()
    rush = recorder.Rush(code, 328)
    if code.at != Code().at:
        return "--rush patches the game before Classic REbirth's WinMain is in place"
    seen = []
    for tick in (None, 327, 328):
        rush.begin()
        if tick is not None:
            rush.reached(tick)
        seen.append((code.at[wait], code.at[draw]))
    skipping = (recorder.FRAME_WAIT_NEVER, recorder.FRAME_DRAW_NEVER)
    if seen != [skipping, skipping, (recorder.FRAME_WAIT_NEVER, recorder.FRAME_DRAW_BYTES)]:
        return f"--rush left Classic REbirth's loop as {seen}"
    rush = recorder.Rush(code := Code(), 328)
    rush.begin()
    code.at[recorder.CAN_DRAW] = b"\1"
    try:
        rush.begin()
        return "--rush leaves a draw undone that the game waits for"
    except SystemExit:
        pass
    if rush.pictures(-1) or rush.pictures(343) or not rush.pictures(344):
        return "--rush takes a picture before the drawn ticks have settled"
    for address in (recorder.WINMAIN, wait, draw):
        code = Code()
        code.at[address] = bytes(11)
        try:
            recorder.Rush(code, 328).begin()
        except SystemExit:
            if any(code.at[at] != Code().at[at] for at in code.at if at != address):
                return "--rush patched a ddraw.dll it refused"
        else:
            return f"--rush took other code at {address:#x} for Classic REbirth's"
    code = Code()
    recorder.Rush(code, None).begin()
    if code.at != Code().at:
        return "a record without --rush is patched"

    with tempfile.TemporaryDirectory() as folder:
        threads = [Path(folder, name) for name in ("wined3d_cs", "display")]
        for thread in threads:
            thread.mkdir()
        looks = 0

        def look(states: str, turns: int) -> None:
            for thread, state in zip(threads, states):
                (thread / "stat").write_text(f"1 (a (b) c) {state} 0 0")
                (thread / "schedstat").write_text(f"1 2 {turns}")

        def slept(_) -> None:
            nonlocal looks
            looks += 1
            # Drawing, then the display's turn, then both asleep but with a turn between the looks, then at rest.
            look(*[("RS", 1), ("SR", 2), ("SS", 3), ("SS", 4), ("SS", 4)][min(looks, 4)])

        look("RS", 1)
        real_folders, real_sleep = recorder.thread_folders, recorder.time.sleep
        recorder.thread_folders = lambda pid, names=None: [str(threads[0 if names else 1])]
        recorder.time.sleep = slept
        try:
            if not recorder.drawing_done(1, 2, timeout=5) or looks != 4:
                return f"the drawing was taken for done after {looks} looks, not 4"
            look("DS", 1)
            recorder.time.sleep = lambda _: None
            if recorder.drawing_done(1, 2, timeout=0.02):
                return "a thread that never sleeps is taken for idle"
            recorder.thread_folders = lambda pid, names=None: [] if names and "llvmpipe-" in names else [str(threads[1])]
            if recorder.drawing_done(1, 2, timeout=0.02):
                return "a game with no drawing thread is taken for drawn"
        finally:
            recorder.thread_folders, recorder.time.sleep = real_folders, real_sleep
    return None


def self_test_fields() -> str | None:
    """Every screen field reaches the comparison: a trace that differs in one alone diverges in it, when the
    run names it and only then. And a name the comparison doesn't know is refused."""
    tmp = Path(tempfile.mkdtemp(prefix="re2-regress-fields-"))
    try:
        names = list(oracle.SCREEN_FIELDS)

        def write(name: str, changed: str | None) -> Path:
            fields = " ".join(f"{key}={'2' if key == changed else '1'}" for key in names)
            path = tmp / name
            path.write_text(f"oracle-trace v1 engine=test\nt=0 room=1:0 {fields}\n")
            return path

        ref = write("ref.trace", None)
        for key in names:
            ark = write("ark.trace", key)
            named = compare_traces(ref, ark, 0, key)
            if named["fields"] != [key]:
                return f"a changed {key} isn't compared: {named}"
            others = ",".join(name for name in names if name != key)
            if compare_traces(ref, ark, 0, others)["fields"]:
                return f"a changed {key} diverges a run that doesn't name it"

        # An entity's field, by the slot's own spelling, and `Max_life` apart from the rest of `pl`.
        def entity(name: str, x: str, life: str) -> Path:
            path = tmp / name
            path.write_text(f"oracle-trace v1 engine=test\nt=0 room=1:0 e=1,7,{x},0 pl=0,0,{life},3\n")
            return path

        ref = entity("ref.trace", "5", "200")
        cases = [
            ("6", "200", "e1.x", ["e1.x"]),
            ("6", "200", "e1.y,pl", []),
            ("5", "140", "pl", ["plmax"]),
            ("5", "140", "plmax", ["plmax"]),
            ("5", "140", "e1.x", []),
        ]
        for x, life, fields, want in cases:
            got = compare_traces(ref, entity("ark.trace", x, life), 0, fields)["fields"]
            if got != want:
                return f"fields {fields} with x {x} and life {life} gave {got}, not {want}"
        ignored = compare_traces(ref, entity("ark.trace", "5", "140"), 0, "pl", [[0, "plmax"]])
        if ignored["fields"] or ignored["ignored"] != 1:
            return f"an ignored plmax still counts: {ignored}"

        # `fg_status`'s camera lock (0x100), which `fgstat` leaves out: `fglock` alone compares it.
        def status(name: str, word: str) -> Path:
            path = tmp / name
            path.write_text(f"oracle-trace v1 engine=test\nt=0 room=1:0 fgstat={word}\n")
            return path

        ref = status("ref.trace", "10000110")
        for word, fields, want in [
            ("10000010", "fgstat", []), ("10000010", "fglock", ["fglock"]), ("10000010", "fgstat,fglock", ["fglock"]),
            ("10000100", "fglock", []), ("10000100", "fgstat,fglock", ["fgstat"]), ("10000010", "room", []),
        ]:
            got = compare_traces(ref, status("ark.trace", word), 0, fields)["fields"]
            if got != want:
                return f"fields {fields} with fgstat {word} gave {got}, not {want}"
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    known = ("gal", "galv", "p.x", "zm3", "zm*", "om12", "om*", "esp", "espk", "esp4", "e2.x", "e-1.x", "e*", "snd", "pl", "plmax")
    for name in known:
        if not oracle.comparable(name):
            return f"{name} isn't taken as a field"
    for name in ("gall", "p.q", "zm", "omx", "e2.q", "e.x", "e01.x", "e\u00b9.x", "zm03", "om\u00b2", "fgsys", ""):
        if oracle.comparable(name):
            return f"{name!r} is taken as a field"
    try:
        oracle.checked_fields("room,gall")
        return "a list with an unknown field is taken"
    except SystemExit:
        pass
    return None


# At least that many digits: a whole game is over 100,000 ticks.
FRAME_RE = re.compile(r"f(\d{5,})\.bmp")
REF_FRAME_RE = re.compile(r"t(\d{6,})\.png")
# Back-pressure for the streamed frames: once more than BACKLOG_HIGH frames wait unread, arklay is paused (SIGSTOP)
# until the comparers bring the backlog down to BACKLOG_LOW. A frame is 230 KB, so a run holds a few tens of MB.
BACKLOG_HIGH, BACKLOG_LOW = 48, 16
# The frames a streamed run keeps after comparing them, for a failed run's out/<name>.frames: the newest RETAIN_FRAMES
# and the three worst.
RETAIN_FRAMES = 32
FRAME_BYTES = 320 * 240 * 3 + 54
# What `load_game_pack` prints of a pack converted from other sources than the binary's (a `--pack` made before a
# change to games/re2, say): the run would test that pack's scripts, not these.
STALE_PACK = "was converted from other sources than this build's"
STALE_PACK_TEXT = "the pack was converted from other sources than this arklay's: convert it again"
# Set on Ctrl-C, SIGTERM or SIGHUP: every run kills its arklay and stops.
STOP = threading.Event()
LIVE: set = set()  # the arklay processes running now
LIVE_LOCK = threading.Lock()


class Interrupted(Exception):
    pass


def set_paused(proc, paused: bool) -> None:
    """Pause or resume arklay, where the platform can (not on Windows: there the backlog is on the disk, as before)."""
    if hasattr(signal, "SIGSTOP"):
        try:
            proc.send_signal(signal.SIGSTOP if paused else signal.SIGCONT)
        except ProcessLookupError:
            pass


def stream_frames(proc, ref_dir: Path, ark_dir: Path, first: int, last: int, offset: int, variants, ticks: int,
                  comparers=None, workers: int = 1, high: int = BACKLOG_HIGH, low: int = BACKLOG_LOW,
                  retain: int = RETAIN_FRAMES, poll: float = 0.005, watch=None, pictures: Pictures | None = None) -> dict:
    """Like `frame_errors`, but while `proc` (a Popen) runs: each frame is compared as soon as arklay has written it.

    arklay writes a frame to a temporary name and renames it, so a frame that is listed is complete. A frame in
    first..last is compared by `comparers` (a process pool, at most `2 * workers` at once; else in this thread, one a pass);
    frames outside it are only counted. A compared frame is deleted once `retain` newer ones are, unless it is one
    of the three worst. When more than `high` frames are waiting, arklay is paused until `low` are. `watch`, called
    on each pass, is a `TraceWatch` whose `poll` says when to stop arklay early: it is killed (`stop`), and the
    frames it wrote are compared.

    Returns `errors`, what `frame_errors` would give on the whole folder after the run; `outside`, the frames this run
    can't have written (an index of `ticks` or more, or one seen again after it was deleted), which a clean folder
    never has; and `peak`, the largest backlog seen."""
    pending = {}  # index -> future
    results = {}  # tick -> errors per variant
    done = set()  # the indexes taken
    kept = set()  # taken and still on disk
    worst = []  # (plain error, index), the three worst
    outside = []
    paused, peak, newest = False, 0, -1
    try:
        while True:
            if STOP.is_set():
                raise Interrupted()
            if watch is not None and proc.poll() is None and watch.poll():
                watch.stop(proc)
                watch = None
            exited = proc.poll() is not None  # read before listing: once it has exited, every frame is listed
            found = sorted(int(m.group(1)) for e in os.scandir(ark_dir) if (m := FRAME_RE.fullmatch(e.name)))
            queue = []  # in the window, not taken yet: the backlog
            for index in found:
                if index in kept:
                    continue
                if index in pending:
                    queue.append(index)
                    continue
                if index in done or index >= ticks:
                    outside.append(index)
                    (ark_dir / f"f{index:05d}.bmp").unlink()
                elif first <= index + offset <= last:
                    queue.append(index)
                else:
                    done.add(index)
                    kept.add(index)
                    newest = max(newest, index)
            peak = max(peak, len(queue))
            over = exited and not queue  # the frames listed last may still push older ones out below
            if not exited and not paused and len(queue) > high:
                set_paused(proc, True)
                paused = True
            elif paused and len(queue) <= low:
                set_paused(proc, False)
                paused = False
            room = 2 * workers - len(pending) if comparers else 1  # inline, one per pass, so the pause keeps up
            for index in [i for i in queue if i not in pending][: max(0, room)]:
                tick = index + offset
                ref, path = ref_dir / f"t{tick:06d}.png", ark_dir / f"f{index:05d}.bmp"
                given = (ref, path, variants, pictures)
                pending[index] = comparers.submit(frame_error, *given) if comparers else frame_error(*given)
            for index in [i for i, f in pending.items() if comparers is None or f.done()]:
                future = pending.pop(index)
                values = future if comparers is None else future.result()
                done.add(index)
                kept.add(index)
                newest = max(newest, index)
                if values is not None:
                    results[index + offset] = values
                    worst = sorted(worst + [(values[0], index)], reverse=True)[:3]
            spare = {i for _, i in worst}
            for index in [i for i in kept if i <= newest - retain and i not in spare]:
                kept.discard(index)
                (ark_dir / f"f{index:05d}.bmp").unlink(missing_ok=True)
            if over:
                break
            time.sleep(poll)
    finally:
        if paused:
            set_paused(proc, False)
        for future in pending.values():
            if comparers is not None:
                future.cancel()
    errors = [[] for _ in variants]
    for tick in sorted(results):
        for out, value in zip(errors, results[tick]):
            out.append((value, tick))
    return {"errors": errors, "outside": outside, "peak": peak}


def prepare_capture(frames_dir: Path) -> None:
    """An empty capture folder: frames left by an earlier run (a `--keep` run, a dead runner) must not be compared."""
    shutil.rmtree(frames_dir, ignore_errors=True)
    frames_dir.mkdir(parents=True)


def runner_alive(pid: int) -> bool:
    try:
        return b"re2-regress" in Path(f"/proc/{pid}/cmdline").read_bytes()
    except OSError:
        return False


def sweep_capture_roots() -> None:
    """Remove the RAM folders of runners that are gone (SIGKILL, an OOM kill), and kill arklays still writing into them."""
    shm = Path("/dev/shm")
    if not sys.platform.startswith("linux") or not shm.is_dir():
        return
    for root in shm.glob("arklay-regress-*"):
        try:
            pid = int(root.name.rsplit("-", 1)[1])
        except ValueError:
            continue
        if pid != os.getpid() and runner_alive(pid):
            continue
        marker = (str(root) + os.sep).encode()
        for proc_dir in Path("/proc").iterdir():
            if proc_dir.name.isdigit():
                try:
                    if marker in (proc_dir / "cmdline").read_bytes():
                        os.kill(int(proc_dir.name), signal.SIGKILL)
                except (OSError, ProcessLookupError):
                    pass
        shutil.rmtree(root, ignore_errors=True)


def capture_root(out: Path, keep: bool, jobs: int) -> Path:
    """Where this process's capture folders go: /dev/shm (RAM) on Linux when frames aren't kept and it has room for
    every job's bounded backlog, else the out folder."""
    shm = Path("/dev/shm")
    if keep or not sys.platform.startswith("linux") or not os.access(shm, os.W_OK):
        return out
    stat = os.statvfs(shm)
    need = jobs * (BACKLOG_HIGH + RETAIN_FRAMES + 16) * FRAME_BYTES + (64 << 20)
    if stat.f_bavail * stat.f_frsize < need:
        print(f"re2-regress: /dev/shm has under {need >> 20} MB free; the frames go to {out}", flush=True)
        return out
    return shm / f"arklay-regress-{os.getpid()}"


def compare_workers(jobs: int, played: int) -> int:
    """The frame comparers' processes of each of the `played` runs played at once. `--jobs 1` has one, which keeps the
    whole runner to about two cores. Else each run has two, idle for most of a strided run: the longest plays on alone,
    and arklay draws faster than one compares. Fewer runs than jobs share out the jobs, at most four or half the
    cores."""
    shared = min(jobs, 4, (os.cpu_count() or 2) // 2)
    return max(1 if jobs == 1 else 2, shared // max(1, played))


def frame_summary(errors, stride: int = 1) -> dict:
    if not errors:
        return {"count": 0, "mean": 0.0, "worst": []}
    return {
        "count": len(errors),
        "mean": tick_mean(errors, stride),
        "worst": sorted(errors, reverse=True)[:3],
    }


# ---------------------------------------------------------------- one run


def recorded_input(run: dict) -> str:
    """The input file the run's reference is recorded with, by its name in INPUTS."""
    return run.get("record_input") or run["input"].replace("_arklay", "")


def run_inputs(run: dict, out: Path, tag: str) -> tuple[Path | None, Path, str | None]:
    """A run's setup chunk and its input as arklay takes them, written under `out` as `tag`'s where they are made;
    and the name of one that is missing."""
    if "setup" in run and run.get("ui") == "title":
        raise SystemExit(f"{run['name']}: a title run has no `setup` table; its game's memory goes in a `setup_script`")
    if run.get("setup_script"):
        setup = INPUTS / run["setup_script"]
    elif run.get("ui", "game") != "game":
        setup = None
    else:
        setup = out / f"{tag}.setup.lua"
        setup.write_text(setup_lua(run["setup"], str(run.get("room", ""))))
    if run.get("input_shift"):
        input_path = out / f"{tag}.input.txt"
        shift_input(INPUTS / run["input"], input_path, run["input_shift"], run.get("input_drop_early", False))
    else:
        input_path = INPUTS / run["input"]
    for needed in (setup, input_path):
        if needed is not None and not needed.exists():
            return setup, input_path, needed.name
    return setup, input_path, None


def seed_saves(run: dict, ctx: dict, saves_dir: Path) -> str | None:
    """Fill `saves_dir` for a run with `saves_from`: arklay's own saves of the run it names, since the reference's are
    the original's `.BIOHAZARD2` files, which arklay doesn't read. arklay plays that run first, with no trace
    compared and no frames, and each save it keeps takes the name and the time of the reference's file of its count,
    so the list shows the rows the original's record shows. Returns why it couldn't."""
    name, out = run["name"], ctx["out"]
    source = ctx["manifest"].get(run["saves_from"])
    if source is None or source.get("ui", "game") != "game" or not source.get("saves"):
        return f"saves_from: {run['saves_from']} isn't a game run that keeps its saves"
    ref_saves = sorted((ctx["refs"] / source["ref"] / "saves").glob("*.BIOHAZARD2"))
    if not ref_saves:
        return f"saves_from: no saves in the reference {source['ref']} (see: re2-regress.py record {source['name']})"
    tag = f"{name}.seed"
    setup, input_path, missing = run_inputs(source, out, tag)
    if missing:
        return f"saves_from: {missing} is missing"
    driver = out / f"{tag}.driver.lua"
    driver.write_text(driver_lua(source, ctx, "game", source["ticks"] - source.get("offset", 344),
                                 out / f"{tag}.ark.trace", input_path, setup, saves_dir, None, None,
                                 root_stacks=route_changes(source, ctx["refs"] / source["ref"] / "ref.trace")))
    if STOP.is_set():
        raise Interrupted()
    with open(out / f"{tag}.log", "w") as log:
        proc = subprocess.Popen([str(ctx["arklay"]), "script", "--headless", str(driver)], cwd=ROOT, stdout=log,
                                stderr=subprocess.STDOUT, text=True)
        with LIVE_LOCK:
            LIVE.add(proc)
        try:
            wait_for(proc)
        except BaseException:
            proc.kill()
            proc.wait()
            raise
        finally:
            with LIVE_LOCK:
                LIVE.discard(proc)
    log_text = (out / f"{tag}.log").read_text(errors="replace")
    if STALE_PACK in log_text:
        return STALE_PACK_TEXT
    if proc.returncode:
        return f"saves_from: arklay exited {proc.returncode} playing {source['name']} ({tag}.log)"
    final = json_lines(log_text, "save-final")
    made = {row["count"]: row["name"] for row in final[-1][1] if "count" in row} if final else {}
    by_count = {save_count(path): path for path in ref_saves}
    if sorted(made) != sorted(by_count):
        return f"saves_from: arklay kept saves {sorted(made)} playing {source['name']}, the reference {sorted(by_count)}"
    # Each save takes the name and the time of the reference's of its count, so the list shows the original's rows.
    for count, ref_save in by_count.items():
        named = saves_dir / (ref_save.stem + ".dat")
        (saves_dir / made[count]).rename(named)
        times = ref_save.stat()
        os.utime(named, ns=(times.st_atime_ns, times.st_mtime_ns))
    if not ctx["keep"]:
        for path in out.glob(f"{tag}.*"):
            path.unlink()
    return None


def reference_setup(run: dict, ref_dir: Path) -> str | None:
    """`same_record = true`: None when the reference's `meta.txt` shows the run's own `record` arguments and
    input, else what it was recorded with. For runs a script writes (the room sweep), whose setup can change
    under a name that already has a reference: such a reference is another setup's, and comparing with it says
    nothing of arklay."""
    meta_file = ref_dir / "meta.txt"
    meta = dict(line.partition(": ")[::2] for line in meta_file.read_text().splitlines()) if meta_file.is_file() else {}
    wanted = shlex.split(run["record"])
    recorded = shlex.split(meta.get("command", ""))
    if recorded[-len(wanted):] != wanted:
        return f"recorded with `{' '.join(recorded[-len(wanted):])}`, not `{run['record']}`"
    source = INPUTS / recorded_input(run)
    if meta.get("input_sha256") != input_digest(source):
        return f"recorded with another {source.name}"
    return None


def run_one(run: dict, ctx: dict) -> dict:
    """Play a run in arklay and judge it, drawing only the ticks its frames need (`drawn_ticks`); when a frame turned
    out to need another, again with every tick drawn."""
    result = play_run(run, ctx, ctx.get("draw_all", False))
    if undrawn := result.pop("undrawn", None):
        shutil.rmtree(ctx["out"] / f"{run['name']}.frames", ignore_errors=True)
        result = play_run(run, ctx, True)
        result.pop("undrawn", None)
        ticks = ", ".join(str(tick + run.get("offset", 344)) for tick in undrawn[:5]) + (", ..." if undrawn[5:] else "")
        result["notes"].append(f"played twice: a frame showed one that wasn't drawn ({len(undrawn)} did: tick {ticks})")
    return result


def play_run(run: dict, ctx: dict, draw_all: bool) -> dict:
    name = run["name"]
    out: Path = ctx["out"]
    ref_dir: Path = ctx["refs"] / run["ref"]
    result = {"name": name, "problems": [], "notes": [], "text": ""}
    ref_trace = ref_dir / "ref.trace"
    if run.get("unrecordable"):
        # The original doesn't get there from this setup (it hangs, crashes or leaves at once): nothing to compare.
        result["text"] = f"no reference: {run['unrecordable']}"
        if ref_trace.exists():
            # Recorded after all (`record --force`): the mark would hide the run for good.
            result["text"] = f"{run['ref']} is recorded, and the manifest says it can't be ({run['unrecordable']}): drop `unrecordable`"
            result["problems"].append("unrecordable with a reference")
        else:
            result["unrecordable"] = True
        return result
    if not ref_trace.exists():
        result["text"] = f"no reference {run['ref']} (see: re2-regress.py record {name})"
        result["problems"].append("missing reference")
        result["missing"] = True
        return result
    if run.get("same_record"):
        other = reference_setup(run, ref_dir)
        if other:
            result["text"] = f"the reference {run['ref']} isn't this run's: it was {other}"
            result["problems"].append("another setup's reference")
            return result

    offset = run.get("offset", 344)
    ticks = run["ticks"] - offset
    compare_from, why = comparison_start(run)
    if why:
        result["text"] = why
        result["problems"].append(why)
        return result
    unmet = unmet_requirements(run, ref_trace)
    if unmet:
        # A reference that never shows what the run is for would pass without testing it.
        result["text"] = f"the reference never meets its requires: {', '.join(unmet)} (record it again)"
        result["problems"].append("requires not met")
        return result
    misplaced = start_place_fault(run)
    if misplaced:
        result["text"] = misplaced
        result["problems"].append("another start than the record's")
        return result
    fault, note = root_stack_fault(run, ref_trace)
    if fault:
        # The words are one recording's: another's would send a search with no route somewhere else.
        result["text"] = fault
        result["problems"].append("another recording's root_stack")
        return result
    if note:
        result["notes"].append(note)
    screen = run.get("ui", "game")
    setup, input_path, missing = run_inputs(run, out, name)
    if missing:
        result["problems"].append(f"{missing} is missing")
        result["text"] = "setup or input missing"
        return result

    want_frames = bool(run.get("frames")) and (ref_dir / "frames").is_dir()
    shots, drawn, pictures = None, None if draw_all else [], None
    if want_frames:
        wanted = compared_ticks(run, ctx)
        if late := late_pictures(ref_dir, wanted):
            wanted = [tick for tick in wanted if tick not in late]
            result["notes"].append(f"the reference's picture of {', '.join(map(str, late))} is the tick before's, taken "
                                   "late (a hold's end, and the next tick's is the new one): left out")
        shots = tick_ranges([tick - offset for tick in wanted])
        pictures = pictures_folder(ctx["pictures"], ref_dir / "frames")
        if not draw_all:
            drawn = tick_ranges([tick - offset for tick in drawn_ticks(ref_trace, wanted) if tick >= offset])
    ark_trace = out / f"{name}.ark.trace"
    frames_dir = ctx["capture_root"] / f"{name}.frames"
    stream = want_frames and not ctx["keep"]  # compare frames as arklay writes them, and delete each
    # A save folder of its own, empty, as the original's record starts with: the save screen lists
    # it, and a run never writes the user's.
    saves_dir = out / f"{name}.saves"
    if saves_dir.exists():
        shutil.rmtree(saves_dir)
    saves_dir.mkdir(parents=True)
    voice = None
    # A title run's lines are the game's the title starts (a `--boot` record has sound unless the run says not).
    if screen in ("game", "title") and run.get("sound", True) and run.get("voice_from_ref"):
        voice = voice_ticks(ref_trace)
    driver = out / f"{name}.driver.lua"
    films = film_pads(ref_dir) if screen == "game" and run.get("films_from_ref") else None
    driver.write_text(driver_lua(run, ctx, screen, ticks, ark_trace, input_path, setup, saves_dir,
                                 frames_dir if want_frames else None, voice, films, shots, drawn,
                                 route_changes(run, ref_trace)))
    command = [str(ctx["arklay"]), "script", "--headless", str(driver)]
    try:
        if run.get("saves_from"):
            why = seed_saves(run, ctx, saves_dir)
            if why:
                result["text"] = why
                result["problems"].append("stale pack" if why == STALE_PACK_TEXT else why)
                return result
        return finish_run(run, ctx, result, command, frames_dir, want_frames, stream, ticks, offset, compare_from,
                          ref_dir, ref_trace, ark_trace, saves_dir, pictures)
    finally:
        if not ctx["keep"]:
            shutil.rmtree(saves_dir, ignore_errors=True)
        if stream:
            keep_failed_frames(result, frames_dir, out / f"{name}.frames")


def frame_stride(run: dict, ctx: dict) -> int:
    """The run's frame stride: the runner's `--frame-stride`, else the manifest's `frame_stride`, else 1."""
    return ctx.get("frame_stride") or run.get("frame_stride", 1)


def keep_failed_frames(result: dict, frames_dir: Path, dest: Path) -> None:
    """After a streamed run: a failed run's frames that are left (the newest and the worst) go to out/<name>.frames
    for debugging; otherwise the capture folder is removed."""
    if result["problems"] and not STOP.is_set() and frames_dir.is_dir() and any(frames_dir.iterdir()):
        if frames_dir != dest:
            shutil.rmtree(dest, ignore_errors=True)
            shutil.move(frames_dir, dest)
        count = sum(1 for _ in dest.glob("f*.bmp"))
        result["notes"].append(f"kept {count} frames, the newest and the worst, in {dest} (--keep keeps every frame)")
    else:
        shutil.rmtree(frames_dir, ignore_errors=True)


def wait_for(proc, watch=None) -> None:
    """Wait for arklay, stopping early on Ctrl-C, SIGTERM or SIGHUP, or when `watch` (a `TraceWatch`) says."""
    while True:
        try:
            proc.wait(timeout=0.1 if watch is None else 0.02)
            return
        except subprocess.TimeoutExpired:
            if STOP.is_set():
                raise Interrupted() from None
            if watch is not None and watch.poll():
                watch.stop(proc)
                return


def finish_run(run, ctx, result, command, frames_dir, want_frames, stream, ticks, offset, compare_from, ref_dir,
               ref_trace, ark_trace, saves_dir, pictures: Pictures | None = None) -> dict:
    """The rest of `run_one`: play arklay (capturing frames), then compare the trace and the frames."""
    name = run["name"]
    out: Path = ctx["out"]
    first, last = run.get("frames", (0, -1))
    boxes = [tuple(box) for box in run.get("boxes", [])]
    variants = [[], boxes] if boxes else [[]]
    streamed = None
    if want_frames:
        prepare_capture(frames_dir)
    # The trace is compared as arklay writes it, and arklay stopped once the verdict can't change (`TraceWatch`).
    transform = (lambda line: line) if run.get("keep_sound_3") else drop_sound_3_line
    with open(ref_trace, encoding="utf-8") as handle:
        header = handle.readline()
        if not header.startswith("oracle-trace v1"):
            raise SystemExit(f"{ref_trace}: not an oracle trace (header: {header.strip()!r})")
        ref = [oracle.parse_tick(line) for line in map(str.strip, map(transform, handle)) if line]
    # `compare_from`: a reference tick past `offset` the comparison starts at, for a run whose
    # start isn't comparable yet (a scene not ported) but whose rest is.
    judge = TraceJudge(ref, compare_from, run["fields"], run.get("ignore", []), compare_from - offset,
                       run.get("late_fields"))
    watch = TraceWatch(ark_trace, judge, run, transform, ctx["fail_fast"], last + 1 if want_frames else None)
    # The output goes to files, not pipes, so that polling for frames can't leave arklay blocked on a full pipe.
    # arklay writes UTF-8 (a pack's path in a warning, say), whatever the locale's encoding.
    output = {"mode": "w+", "encoding": "utf-8", "errors": "replace"}
    # A trace an earlier run left (`--keep`) must not be read as this one's while arklay starts.
    ark_trace.unlink(missing_ok=True)
    with tempfile.TemporaryFile(**output) as stdout, tempfile.TemporaryFile(**output) as stderr:
        if STOP.is_set():
            raise Interrupted()
        proc = subprocess.Popen(command, cwd=ROOT, stdout=stdout, stderr=stderr, text=True)
        with LIVE_LOCK:
            LIVE.add(proc)
        try:
            if stream:
                streamed = stream_frames(proc, ref_dir / "frames", frames_dir, first, last, offset, variants, ticks,
                                         ctx["comparers"], ctx["workers"], watch=watch, pictures=pictures)
            else:
                wait_for(proc, watch)
        except BaseException:
            proc.kill()
            proc.wait()
            raise
        finally:
            with LIVE_LOCK:
                LIVE.discard(proc)
        stdout.seek(0)
        stderr.seek(0)
        out_text, err_text = stdout.read(), stderr.read()
    result["undrawn"] = [int(tick) for tick in re.findall(r"^undrawn-frame (\d+)$", out_text, re.M)]
    stopped = watch.killed
    watch.finish(stopped)
    (out / f"{name}.log").write_text(out_text + err_text, encoding="utf-8")
    # Checked first, as a stale pack's other scripts can be why arklay failed.
    if STALE_PACK in err_text:
        result["text"] = STALE_PACK_TEXT
        result["problems"].append("stale pack")
        return result
    expect = run.get("expect", "match")
    expect = expect if isinstance(expect, dict) else {}
    failed = bool(proc.returncode) and not stopped
    cmp = judge.result()
    wanted = ticks - (compare_from - offset)
    # What `--results` tells: `short` for a trace of arklay's that ends early, whatever the manifest expects.
    result["trace"] = {key: cmp[key] for key in ("ticks", "matched", "tick", "fields", "counts", "first")}
    result["trace"] |= {"wanted": wanted, "short": not stopped and cmp["ticks"] < wanted and len(ref) >= run["ticks"]}
    if failed:
        result["exit"] = {"code": proc.returncode, "tick": judge.last_ref, "error": err_text.strip()[-2000:]}
        if expect.get("exit") != proc.returncode:
            result["text"] = f"arklay exited {proc.returncode}: {err_text.strip()[-200:]}"
            result["problems"].append("arklay failed")
            return result
        # `expect = { exit = CODE, ticks = N }`: arklay is known to stop with that status after N compared ticks.
        # The ticks, and the trace up to them, are judged below; a fix shows as a run that plays on.
    elif "exit" in expect and not stopped:
        result["problems"].append(f"expected arklay to exit {expect['exit']}, and it played on (update the manifest)")

    text = trace_text(cmp)
    if compare_from != offset:
        text += f" from tick {compare_from}"
    why = judge_trace(run, cmp)
    if stopped:
        text += f" (stopped at tick {judge.last_ref}{', the run failed' if why else ''}; --no-fail-fast plays it out)"
    if failed:
        text = f"arklay exited {proc.returncode} after {cmp['ticks']} ticks; " + text
    if cmp["ticks"] == 0:
        result["problems"].append("no ticks compared")
    elif cmp["ticks"] < wanted and not stopped:
        # compare_pair stops at the shorter trace, so a short one would otherwise pass. `expect`'s `ticks = N`:
        # arklay's own trace is known to end after N compared ticks, which only a whole reference shows.
        if expect.get("ticks") != cmp["ticks"] or len(ref) < run["ticks"]:
            result["problems"].append(f"only {cmp['ticks']} of {wanted} ticks compared (a trace ended early)")
    elif "ticks" in expect and not stopped:
        result["problems"].append(f"expected the trace to end after {expect['ticks']} ticks, and it went on (update the manifest)")
    elif stopped and len(ref) < run["ticks"]:
        # A stopped arklay's trace is short by design; the reference's must still hold the whole run.
        result["problems"].append(f"the reference holds {len(ref)} of the run's {run['ticks']} ticks")
    if stopped:
        result["stopped"] = True
    if why:
        result["problems"].append(why)
        result["notes"] += cmp["detail"]
    if (stopped and why) or failed:
        # The rest wasn't played: the frames and saves it would have judged aren't.
        if not ctx["keep"]:
            ark_trace.unlink(missing_ok=True)
        result["text"] = text
        return result

    if run.get("saves") and run.get("ui", "game") == "game":
        start = []
        if run.get("saves_from"):
            source = ctx["manifest"][run["saves_from"]]
            start = [count for path in newest_first(reference_saves(ctx["refs"] / source["ref"]))
                     if (count := save_count(path)) is not None]
        saves_text, problems = judge_save_images(ref_dir, out_text, start)
        text += f"; {saves_text}"
        result["problems"].extend(problems)

    if run.get("frames"):
        if not want_frames:
            text += "; frames: no reference frames"
            if run.get("boxed_max_mean") is not None and not boxes:
                # A manifest mistake, which recording again wouldn't mend (`judge_means` says it with frames).
                result["problems"].append("boxed_max_mean needs boxes")
            limits = [key for key in ("frame_max_mean", "boxed_max_mean", "frame_windows") if run.get(key) is not None]
            if limits:
                # A limit nothing is held to would let the run pass on its trace alone.
                result["problems"].append(f"the reference has no frames for {' and '.join(limits)}: record it again")
        else:
            if streamed is None:
                errors = frame_errors(ref_dir / "frames", frames_dir, first, last, offset, variants, pictures)
                streamed = {"errors": errors, "outside": []}
            if streamed["outside"]:
                result["problems"].append(f"{len(streamed['outside'])} frames this run didn't write (from f{min(streamed['outside']):05d})")
            streamed = streamed["errors"]
            per_tick = streamed[0]  # (error, tick) for every compared tick of first..last, plain; what frame_windows is judged on
            stride = 1 if strided_reference(ref_dir) else frame_stride(run, ctx)
            plain = frame_summary(per_tick, stride)
            if plain["count"] == 0:
                result["problems"].append("no frames to compare")
            worst = " ".join(f"t{t}:{e:.2f}" for e, t in plain["worst"])
            shown = f" (stride {stride})" if stride > 1 else " (a strided reference's)" if strided_reference(ref_dir) else ""
            text += f"; frames {plain['count']}{shown} mean {plain['mean']:.2f} worst {worst}"
            result["frames"] = {"count": plain["count"], "mean": plain["mean"], "worst": [[t, e] for e, t in plain["worst"]]}
            if boxes:
                boxed = frame_summary(streamed[1], stride)
                text += f" (box blanked {boxed['mean']:.2f})"
            result["problems"].extend(judge_means(run, plain["mean"], boxed["mean"] if boxes else None))
            if run.get("frame_windows"):
                texts, problems = judge_windows(run["frame_windows"], per_tick, stride)
                text += "; windows " + ", ".join(texts)
                result["problems"].extend(problems)
    if not ctx["keep"]:
        ark_trace.unlink(missing_ok=True)
    result["text"] = text
    return result


# ---------------------------------------------------------------- pack


def ensure_pack(args, out: Path, converter: str, want: str, cache: Path | None,
                same_binary=lambda: True) -> tuple[Path, str]:
    """The pack the runs play, and what they are built from for the verified results' key: `--pack`; else the base
    pack, one converted from `--game` or ARKLAY_RE2_ROOT without games/re2's files (SOURCES_ENV), which every arklay
    the runner starts takes from the checkout as it opens the pack. A base pack depends on the converter
    (`converter_id`) and the install alone, so it is kept in the shared cache's `packs/` under a name made of the
    two, and any out folder, worktree or runner with the same converter and install takes it as it is, whatever
    its games/re2; with no cache it is kept in the out folder. `want` is the converter and the scripts the runs
    play (`pack_stamp`); `same_binary` says whether arklay is still the binary `converter` was read from, without
    which a pack it has just converted isn't kept."""
    if args.pack:
        pack = Path(args.pack).expanduser().resolve()
        if not pack.exists():
            raise SystemExit(f"re2-regress: pack {pack} does not exist")
        stat = pack.stat()
        return pack, f"{want}pack {pack.resolve()} {stat.st_size} {stat.st_mtime_ns}\n"
    drop_full_pack(out)
    base = base_stamp(converter)
    local = out / "re2-base.akpak"
    stamp = out / "re2-base.akpak.stamp"
    held = stamp.read_text() if local.exists() and stamp.exists() else ""
    game = args.game or os.environ.get("ARKLAY_RE2_ROOT")
    if not game:
        # No install to convert from: the base pack an earlier run left in the out folder, which says its own.
        if held.startswith(f"{base}game "):
            return local, want + held[len(base):]
        raise SystemExit("re2-regress: no --pack, and no --game or ARKLAY_RE2_ROOT to convert one from")
    # The install is part of what a pack is made from: its rooms, models and sounds. Resolved once, here: the
    # converter runs in another folder, where a relative path would name another install.
    game = Path(game).expanduser().resolve()
    install = f"game {game}\n"
    if held == base + install:
        return local, want + install
    if cache is None:
        print(f"converting {game} to {local} (once for this converter)", flush=True)
        stamp.unlink(missing_ok=True)
        convert_pack(args.arklay, game, local)
        if not same_binary():
            local.unlink(missing_ok=True)
            raise SystemExit(f"re2-regress: {args.arklay} changed while it converted the pack: run the runner again")
        stamp.write_text(base + install)
        return local, want + install
    shared = cache / "packs" / f"{BASE_PREFIX}{hashlib.sha256((base + install).encode()).hexdigest()}.akpak"
    if not take_pack(shared):
        shared.parent.mkdir(parents=True, exist_ok=True)
        with conversion_lock(shared.parent):
            if not take_pack(shared):
                print(f"converting {game} to {shared} (once for this converter: games/re2 is read from the checkout)",
                      flush=True)
                # Under a name of its own until it is whole.
                part = conversion_folder(shared.parent) / f"{shared.name}.{os.getpid()}.part"
                try:
                    convert_pack(args.arklay, game, part)
                    if not same_binary():
                        raise SystemExit(f"re2-regress: {args.arklay} changed while it converted the pack: run the "
                                         "runner again")
                    place_base(part, shared)
                    # A hard link has its file's time, which may be an idle pack's.
                    os.utime(shared)
                finally:
                    part.unlink(missing_ok=True)
                    if part.parent != shared.parent:
                        for left in part.parent.glob(f"{part.name}*"):  # a converter stopped midway leaves its own
                            left.unlink(missing_ok=True)
                        with contextlib.suppress(OSError):
                            part.parent.rmdir()
    prune_packs(shared.parent, shared)
    return shared, want + install


def take_pack(shared: Path) -> bool:
    """Whether the cache holds the pack `shared`, marked as in use if it does."""
    try:
        # Not `touch`: a pack another runner has just pruned must not come back as an empty file.
        os.utime(shared)
    except FileNotFoundError:
        return False
    print(f"re2-regress: the base pack converted earlier by this converter from this install: {shared}", flush=True)
    return True


@contextlib.contextmanager
def conversion_lock(packs: Path):
    """Hold the conversions into the cache's `packs`, waiting while another runner converts: two with the same build
    often start together, and the second then finds its pack there; two with other builds would each take a pack's
    size of memory (`conversion_folder`)."""
    told = False
    while True:
        lock = reference_lock(packs / "conversion")
        try:
            lock.__enter__()
            break
        except ValueError:
            if not told:
                print("re2-regress: waiting for another runner's conversion of a base pack", flush=True)
            told = True
            time.sleep(0.5)
    try:
        yield
    finally:
        lock.__exit__(None, None, None)


def conversion_folder(packs: Path) -> Path:
    """Where a base pack bound for the cache's `packs` is converted: this runner's folder in /dev/shm (RAM) when the
    cache holds a base pack and there is memory to spare for another. A converter built from other sources nearly
    always writes the bytes the cache already has (`place_base`), and 1.5 GB written to a disk only to be dropped
    stalls every other job on it. The folder is one the next runner removes if this one is killed
    (`sweep_capture_roots`). Else `packs` itself."""
    shm = Path("/dev/shm")
    sizes = []
    for path in packs.glob(f"{BASE_PREFIX}*.akpak"):
        with contextlib.suppress(OSError):  # another runner pruned it
            sizes.append(path.stat().st_size)
    if not sizes or not sys.platform.startswith("linux") or not os.access(shm, os.W_OK):
        return packs
    try:
        available = re.search(r"^MemAvailable:\s+(\d+) kB", Path("/proc/meminfo").read_text(), re.M)
    except OSError:
        return packs
    stat = os.statvfs(shm)
    need = max(sizes) + (512 << 20)
    # Twice that of memory: the machine's other jobs need theirs while the pack is made.
    if stat.f_bavail * stat.f_frsize < need or available is None or int(available[1]) << 10 < 2 * need:
        return packs
    folder = shm / f"arklay-regress-{os.getpid()}"
    folder.mkdir(exist_ok=True)
    return folder


def convert_pack(arklay: Path, game: Path, pack: Path) -> None:
    subprocess.run(
        [str(arklay), "pack", "convert", "game", str(game), "--game", "re2", "--out", str(pack)],
        cwd=ROOT, check=True, stdout=subprocess.DEVNULL,
    )


# A base pack's name in the shared cache. A pack there under any other name is one an older runner converted with
# games/re2's files in it, one for each edit.
BASE_PREFIX = "base-"
# A pack of the shared cache, or a part of a conversion, goes once it is unused for PACK_IDLE seconds: a runner
# touches its pack as it takes it and every PACK_TOUCH seconds while it plays.
PACK_IDLE, PACK_TOUCH = 3600, 300


def keep_pack(pack: Path) -> None:
    """Mark the cache's `pack` as in use for as long as this runner lives, so that no other runner prunes it under
    a long batch."""
    def touch():
        while True:
            time.sleep(PACK_TOUCH)
            with contextlib.suppress(OSError):
                os.utime(pack)
    threading.Thread(target=touch, daemon=True).start()


def snapshot_scripts(out: Path, scripts: Path = GAME_SCRIPTS) -> Path:
    """A copy of the checkout's games/re2 for this runner alone, which every arklay it starts takes its scripts
    from (SOURCES_ENV): the files a run plays are then the ones the results' key was made from (`pack_stamp` of the
    copy), whatever is edited in the checkout while the runner plays. It is removed when the runner ends, and one
    a killed runner left is removed by the next where the system says which runners live (`/proc`)."""
    if Path(f"/proc/{os.getpid()}").exists():
        for left in out.glob(f"{SNAPSHOT_PREFIX}*"):
            pid = left.name[len(SNAPSHOT_PREFIX):]
            if not (pid.isdigit() and runner_alive(int(pid))):
                shutil.rmtree(left, ignore_errors=True)
    copy = out / f"{SNAPSHOT_PREFIX}{os.getpid()}"
    shutil.rmtree(copy, ignore_errors=True)
    # Before the copy, so that one cut short is removed too.
    atexit.register(shutil.rmtree, copy, ignore_errors=True)
    shutil.copytree(scripts, copy)
    return copy


SNAPSHOT_PREFIX = ".games-re2."


def base_stamp(converter: str) -> str:
    """What a base pack depends on besides the install: the converter (`converter_id`), and nothing of games/re2."""
    return hashlib.sha256(f"base\n{converter}".encode()).hexdigest() + "\n"


DIGEST_ATTRIBUTE = "user.arklay.blake2b"


def pack_digest(pack: Path, new: bool = False) -> bytes:
    """The digest of a base pack's bytes, kept as an attribute of the file where the file system has them: a pack is
    never changed once it is in the cache, and reading 1.5 GB again for each new build of the converter held the
    disk up for everyone. A `new` pack's is always read from its bytes."""
    kept = getattr(os, "getxattr", None)
    if kept is not None and not new:
        with contextlib.suppress(OSError):
            return kept(pack, DIGEST_ATTRIBUTE)
    with open(pack, "rb") as file:
        digest = hashlib.file_digest(file, "blake2b").hexdigest().encode()
    if kept is not None:
        with contextlib.suppress(OSError):
            os.setxattr(pack, DIGEST_ATTRIBUTE, digest)
    return digest


def place_base(part: Path, shared: Path, digest: bytes | None = None) -> None:
    """Put a newly converted base pack in the cache as `shared`, never over one another runner has placed there
    meanwhile (a hard link fails where the name exists). Two converters whose sources differ elsewhere write the
    same pack, so when the cache already holds these bytes under another name, `shared` becomes a hard link to
    that file and the new copy is dropped: the cache holds one file for each pack that differs."""
    size, digest = part.stat().st_size, digest or pack_digest(part, new=True)
    link = shared.with_name(f"{shared.name}.{os.getpid()}.link")
    for other in shared.parent.glob(f"{BASE_PREFIX}*.akpak"):
        try:
            if other.stat().st_size != size:
                continue
            # Linked first, so that the file compared is the one `shared` becomes, whatever happens to its name.
            os.link(other, link)
            if digest == pack_digest(link):
                with contextlib.suppress(FileExistsError):
                    os.link(link, shared)
                    print(f"re2-regress: it is the base pack {other.name}, byte for byte: one file for both",
                          flush=True)
                return
        except OSError:  # pruned meanwhile, or a file system without hard links
            pass
        finally:
            link.unlink(missing_ok=True)
    if part.parent != shared.parent:
        # Converted in RAM (`conversion_folder`): on the cache's own disk first, for the link.
        local = shared.with_name(f"{shared.name}.{os.getpid()}.part")
        try:
            shutil.copyfile(part, local)
            place_base(local, shared, digest)
        finally:
            local.unlink(missing_ok=True)
        return
    try:
        os.link(part, shared)
    except FileExistsError:
        pass
    except OSError:
        # No hard links here. Where an open file can't be replaced either, another runner's copy of this pack is
        # in place and in use.
        try:
            os.replace(part, shared)
        except OSError:
            if not shared.exists():
                raise


def drop_full_pack(out: Path) -> None:
    """Remove the pack an older runner converted into the out folder (`re2.akpak` with its `.stamp`): it holds its
    own scripts, which no run plays any more."""
    pack, stamp = out / "re2.akpak", out / "re2.akpak.stamp"
    if pack.is_file() and stamp.is_file():
        print(f"re2-regress: removing {pack}, an older runner's pack with the scripts in it", flush=True)
        pack.unlink(missing_ok=True)
        stamp.unlink(missing_ok=True)


def prune_packs(folder: Path, keep: Path) -> None:
    """Remove the shared cache's packs no runner is using (a runner touches its pack as it takes it and every few
    minutes while it plays: `keep_pack`): a base pack other than `keep`, an older runner's pack with the scripts in
    it, and what a conversion that died left (its `.part`, and the converter's own `.tmp`), each once it is unused
    for PACK_IDLE."""
    idle = lambda path: time.time() - path.stat().st_mtime > PACK_IDLE
    for path in (path for kind in ("akpak", "part", "link", "tmp") for path in folder.glob(f"*.{kind}")):
        with contextlib.suppress(OSError):  # another runner may be removing it
            # Looked at twice: a runner may have taken it since the listing.
            if path != keep and idle(path) and idle(path):
                path.unlink()


# ---------------------------------------------------------------- the verified results' cache


def cache_root(args) -> Path:
    """The shared cache: `--cache`, else ARKLAY_RE2_CACHE, else `arklay/re2-regress` in the user's cache folder."""
    text = args.cache or os.environ.get("ARKLAY_RE2_CACHE")
    if text:
        return Path(text).expanduser().resolve()
    base = os.environ.get("XDG_CACHE_HOME") or (os.environ.get("LOCALAPPDATA") if os.name == "nt" else None)
    return (Path(base) if base else Path.home() / ".cache") / "arklay" / "re2-regress"


def checkout_tree(root: Path = ROOT, commit: str = "HEAD") -> str | None:
    """The git tree of the checkout the binary and pack were built from (`HEAD^{tree}`), or None when it has
    changes not committed (a file changed, added or not tracked), or isn't a git checkout: its tree isn't what
    was built."""
    try:
        status = subprocess.run(["git", "--no-optional-locks", "status", "--porcelain"], cwd=root, capture_output=True, text=True, check=True)
        if status.stdout.strip():
            return None
        # A file marked assume-unchanged (a lower-case tag) or skip-worktree (`S`) may differ without git saying so.
        flagged = subprocess.run(["git", "ls-files", "-v"], cwd=root, capture_output=True, text=True, check=True)
        if any(line[:1].islower() or line[:1] == "S" for line in flagged.stdout.splitlines()):
            return None
        return subprocess.run(["git", "rev-parse", f"{commit}^{{tree}}"], cwd=root, capture_output=True, text=True,
                              check=True).stdout.strip() or None
    except (OSError, subprocess.CalledProcessError):
        return None


# What the checkout holds that no replay reads, whatever is in it: the documentation, CI, and `oracle/`, of which a
# verified result's key takes the files its own run plays (`played_files`).
NOT_PLAYED = {"oracle", "docs", ".github", ".claude"}


def played_tree(root: Path = ROOT, commit: str = "HEAD") -> str:
    """The commit's top-level entries by their git ids, less NOT_PLAYED and the top level's notes (`*.md`): what of
    the checkout a verified result stands for, so that a commit that only adds runs, inputs or notes leaves the
    results of the runs before it."""
    listed = subprocess.run(["git", "ls-tree", "-z", commit], cwd=root, capture_output=True, text=True, check=True)
    entries = [entry for entry in listed.stdout.split("\0") if entry]
    kept = []
    for entry in entries:  # `mode kind id<TAB>name`
        about, name = entry.split("\t", 1)
        if name not in NOT_PLAYED and not (name.endswith(".md") and about.split()[1] == "blob"):
            kept.append(entry)
    return hashlib.sha256("\n".join(kept).encode()).hexdigest()


def played_files(run: dict, inputs: Path | None = None) -> dict[str, str | None]:
    """The files under `oracle/` a run's replay reads (`run_inputs`, and the recorded input that `same_record` checks),
    by the manifest's key for each: its contents' digest, or None when it is missing."""
    inputs = inputs or INPUTS
    paths = {key: inputs / run[key] for key in ("input", "setup_script") if run.get(key)}
    if run.get("same_record"):
        paths["record_input"] = inputs / recorded_input(run)
    return {key: file_digest(path) if path.is_file() else None for key, path in paths.items()}


def file_digest(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        while chunk := handle.read(1 << 20):
            digest.update(chunk)
    return digest.hexdigest()


# A reference's files whose contents the verified key holds; of the others (frames, the sound) it holds the name, size
# and time, which a reference never changes once recorded.
REFERENCE_READ = {"meta.txt", "ref.trace", "ref.log", "ref.ticks", "ref.music"}


def files_under(folder: Path, prefix: str = ""):
    """Each file below `folder`, its name from there and its `DirEntry`, whose `stat` Windows answers from the
    listing: asking for each file of a reference on its own took several times as long. None below a folder that
    isn't there."""
    with contextlib.suppress(FileNotFoundError), os.scandir(folder) as entries:
        for entry in entries:
            if entry.is_dir(follow_symlinks=False):
                yield from files_under(Path(entry.path), f"{prefix}{entry.name}/")
            elif entry.is_file():
                yield f"{prefix}{entry.name}", entry


def reference_digest(ref_dir: Path) -> str:
    digest = hashlib.sha256()
    for name, entry in sorted(files_under(ref_dir), key=lambda found: Path(found[0])):
        if name in REFERENCE_READ or name.startswith("saves/"):
            digest.update(f"{name} {file_digest(Path(entry.path))}\n".encode())
        else:
            stat = entry.stat()
            digest.update(f"{name} {stat.st_size} {stat.st_mtime_ns}\n".encode())
    return digest.hexdigest()


def verified_key(run: dict, ref_dirs: list[Path], stride: int, tree: str, build: str, saves_from: dict | None = None,
                 inputs: Path | None = None) -> str:
    """What a verified result stands for: the run's manifest entry (with its defaults and field set) and the input
    and setup files it names, the same of the run `saves_from` names (arklay plays it first), their references' files
    (`reference_digest`), the frame stride, what else of the checkout a run reads (`played_tree`) and the build
    (`pack_stamp`: what build.rs says the binary was built from and how, not its bytes, so another worktree's build of
    the same commit shares it, and games/re2's files; the install the pack was converted from; and the pack when it is
    `--pack`)."""
    key = {
        "run": run,
        "files": played_files(run, inputs),
        "saves_from": saves_from and [saves_from, played_files(saves_from, inputs)],
        "refs": [reference_digest(ref_dir) for ref_dir in ref_dirs],
        "stride": stride,
        "tree": tree,
        "build": build,
    }
    return hashlib.sha256(json.dumps(key, sort_keys=True, default=str).encode()).hexdigest()


def verified_before(cache: Path, keys: list[str]) -> dict | None:
    """The verified result stored under any of `keys`, if there is one."""
    for key in keys:
        try:
            return json.loads((cache / "verified" / f"{key}.json").read_text())
        except (OSError, ValueError):
            continue
    return None


def store_verified(cache: Path, key: str, result: dict) -> None:
    folder = cache / "verified"
    folder.mkdir(parents=True, exist_ok=True)
    part = folder / f"{key}.{os.getpid()}.{threading.get_ident()}.part"
    part.write_text(json.dumps({"name": result["name"], "text": result["text"],
                                "verified": datetime.datetime.now().isoformat(timespec="seconds")}))
    os.replace(part, folder / f"{key}.json")


def pack_stamp(converter: str, scripts: Path = GAME_SCRIPTS) -> str:
    """What a run plays besides the install: the converter (`converter_id`) and every file of `scripts`, the
    runner's copy of games/re2 (`snapshot_scripts`), which arklay reads as it opens the pack (SOURCES_ENV). The
    verified results' key holds it."""
    digest = hashlib.sha256(converter.encode())
    for path in sorted(p for p in scripts.rglob("*") if p.is_file()):
        digest.update(str(path.relative_to(scripts).as_posix()).encode())
        digest.update(path.read_bytes())
    return digest.hexdigest() + "\n"


# The variable that has arklay take games/re2 from a folder instead of the copy built into it: `pack convert` then
# writes a pack without those files (a base pack), and a pack so written takes them from the folder each time it is
# opened, while `load_game_pack` calls a pack with scripts of its own another build's. The runner sets it to its own
# checkout's for every arklay it starts, so an edit to a script needs no new pack and no new build.
SOURCES_ENV = "ARKLAY_RE2_SOURCES"
BUILD_FIELDS = ("source", "profile", "rustc", "target", "features", "config")
# The build input (build.rs's BUILD_INPUTS) that SOURCES_ENV stands in for: no arklay the runner starts reads the
# copy of it built into the binary.
SCRIPTS_INPUT = "games/re2"


def build_inputs(info: dict[str, str] | None) -> dict[str, str] | None:
    """The git id of each input the binary was built from (`info["source"]`), or None when it doesn't say."""
    source = (info or {}).get("source", "unknown")
    try:
        return dict(part.split("=", 1) for part in source.split()) if source != "unknown" else None
    except ValueError:
        return None


def binary_build(arklay: Path) -> dict[str, str] | None:
    """What `arklay --version` says of its build (build.rs): `source`, the git id of each build input as compiled
    (`src=<id> games=<id> ...`), then `profile`, `rustc`, `target` and `features`. None from an arklay too old to
    say, which doesn't read SOURCES_ENV either."""
    try:
        text = subprocess.run([str(arklay), "--version"], capture_output=True, check=True,
                              timeout=60).stdout.decode("utf-8", "replace")
    except (OSError, subprocess.SubprocessError):
        return None
    info = {}
    for line in text.splitlines()[1:]:
        key, sep, value = line.partition(": ")
        if sep and key in BUILD_FIELDS:
            info[key] = value.strip()
    return info if "source" in info else None


def converter_id(arklay: Path, info: dict[str, str] | None) -> str:
    """The converter and the engine, for the base pack's name and the results' key: the build's sources and
    settings when it knows them (so a build of the same sources in another worktree shares both), less the copy of
    games/re2 built in, which SOURCES_ENV replaces with the checkout's; else the binary's bytes."""
    inputs = build_inputs(info)
    if inputs is not None:
        source = " ".join(f"{name}={id_}" for name, id_ in inputs.items() if name != SCRIPTS_INPUT)
        return f"source: {source}\n" + "".join(f"{field}: {info.get(field, '')}\n" for field in BUILD_FIELDS[1:])
    return f"binary {file_digest(arklay)}\n"


def built_from(info: dict[str, str] | None, root: Path = ROOT, commit: str = "HEAD") -> str | None:
    """Why the binary isn't known to be a build of the checkout's `commit`, or None when it is: each build input it
    was compiled from (`info["source"]`, recorded by build.rs from the files themselves) is the commit's
    (`git rev-parse <commit>:<input>`), but for games/re2, which the runs take from the checkout's files whatever
    the binary holds (SOURCES_ENV), and a clean checkout's files are the commit's. A change outside the inputs
    (the docs, the runner), or to a script, leaves what the binary runs the same, so it stays a build of the
    commit."""
    built = build_inputs(info)
    if built is None:
        return "the binary doesn't say what it was built from"
    try:
        names = sorted(name for name in built if name != SCRIPTS_INPUT)
        ids = subprocess.run(["git", "rev-parse", *(f"{commit}:{name}" for name in names)], cwd=root,
                             capture_output=True, text=True, check=True).stdout.split()
    except (OSError, subprocess.CalledProcessError):
        return "the binary's sources can't be checked against the commit"
    changed = [name for name, id_ in zip(names, ids) if built[name] != id_]
    if changed or len(ids) != len(names):
        return f"the binary wasn't built from this commit ({', '.join(changed) or 'its inputs'} differ): build it again"
    return None


class Unreadable(Exception):
    """arklay couldn't read a pack file."""


def pack_text(arklay: Path, pack: Path, command: str) -> str:
    """What `arklay pack <command>` prints of the pack file itself: without SOURCES_ENV, so that the manifest and
    the entries are the file's own and a failure is the file's, not the scripts'."""
    env = {name: value for name, value in os.environ.items() if name != SOURCES_ENV}
    try:
        proc = subprocess.run([str(arklay), "pack", command, str(pack)], capture_output=True, cwd=ROOT, timeout=300,
                              env=env)
    except (OSError, subprocess.SubprocessError) as error:
        raise SystemExit(f"re2-regress: couldn't run arklay on {pack} to check it: {error}")
    if proc.returncode:
        raise Unreadable(" ".join(proc.stderr.decode("utf-8", "replace").strip().splitlines()[-2:]))
    return proc.stdout.decode("utf-8", "replace")


def pack_manifest(info: str) -> dict[str, str]:
    """The manifest fields in `arklay pack info`'s lines (`id` and `kind` from the manifest line)."""
    fields = {}
    for line in info.splitlines():
        if line == "entries:":
            break
        if line.startswith("manifest: "):
            fields["id"], fields["kind"] = (line.split() + [""])[1:3]
        elif line.startswith("  ") and ": " in line:
            key, _, value = line.strip().partition(": ")
            fields[key] = value
    return fields


def check_pack(arklay: Path, pack: Path, given: bool) -> None:
    """Refuse a pack that wouldn't play this checkout's games/re2 and nothing else, whichever way it came
    (converted, taken from the cache, left in the out folder, or `given` with `--pack`): it must be a file arklay
    reads, with RE 2's base manifest, its conversion revision and fingerprint, hold no Lua of its own as it is on
    disk, and `load_game_pack` must not call it another build's. With SOURCES_ENV set, the only pack that isn't is
    this converter's base pack, which takes the scripts from the folder. A pack the runner keeps is removed when
    the file is refused, so that the next runner converts it again; a fault in the scripts (a file the build
    doesn't list, a language line it refuses) stops the runner and leaves the pack."""
    why = None
    seen = binary_identity(pack)
    if not pack.is_file():
        why = "is not a pack file"
    else:
        try:
            fields = pack_manifest(pack_text(arklay, pack, "info"))
            lua = own_lua(pack_text(arklay, pack, "list"))
        except Unreadable as error:
            fields, lua, why = {}, [], f"can't be read ({error})"
        missing = [field for field in ("convert_version", "source_hash") if field not in fields]
        if why:
            pass
        elif fields.get("id") != "re2" or fields.get("kind") != "(base)":
            why = f"is not an RE 2 game pack (manifest {fields.get('id', 'missing')} {fields.get('kind', '')})"
        elif missing:
            why = f"has no {' or '.join(missing)} in its manifest, so nothing says which scripts it holds"
        elif "seed" in fields or "generator_version" in fields:
            # `load_game_pack` doesn't compare a generated (seeded) pack's fingerprint.
            why = "is a generated (seeded) pack, whose scripts load_game_pack doesn't check"
        elif lua:
            why = (f"holds Lua of its own ({lua[0]}{f' and {len(lua) - 1} more' if len(lua) > 1 else ''}: a pack "
                   f"converted without {SOURCES_ENV} set, or by an arklay from before the base pack)")
    if why is None:
        try:
            proc = subprocess.run([str(arklay), "script", "--headless", "-"],
                                  input=f"load_game_pack({lua_str(str(pack))})\n".encode(), capture_output=True,
                                  cwd=ROOT, timeout=300)
        except (OSError, subprocess.SubprocessError) as error:
            raise SystemExit(f"re2-regress: couldn't open {pack} to check it: {error}")
        err = proc.stderr.decode("utf-8", "replace")
        if STALE_PACK in err:
            why = "is another converter's"
        elif proc.returncode:
            tail = "\n".join(err.strip().splitlines()[-5:])
            raise SystemExit(f"re2-regress: arklay couldn't open {pack} with games/re2 (exit {proc.returncode}):\n"
                             f"{tail}")
    if why is None:
        return
    if given:
        fix = ("leave out --pack to have the runner convert one, or convert this one again with "
               f"{SOURCES_ENV} set to the checkout's games/re2 (`arklay pack convert game INSTALL --game re2 --out "
               "PACK`)")
    else:
        # Only the file looked at: another runner may have put a good one in its place since.
        if binary_identity(pack) == seen:
            with contextlib.suppress(OSError):
                pack.unlink()
        fix = "it is removed; build arklay again if it is older than this runner, and run the runner again"
    raise SystemExit(f"re2-regress: {pack} {why}, so a run of it wouldn't test these scripts: {fix}")


def own_lua(listing: str) -> list[str]:
    """The Lua entries in `arklay pack list`'s lines (a size, then the entry)."""
    entries = (line.split(None, 1)[-1].strip() for line in listing.splitlines())
    return [entry for entry in entries if entry.lower().endswith(".lua")]


def binary_identity(arklay: Path) -> tuple | None:
    """A file as it is now: which one, how long and of when (the binary's, and a pack's)."""
    try:
        stat = Path(arklay).stat()
    except OSError:
        return None
    return stat.st_ino, stat.st_size, stat.st_mtime_ns


def head_commit(root: Path = ROOT) -> str | None:
    try:
        return subprocess.run(["git", "rev-parse", "HEAD"], cwd=root, capture_output=True, text=True,
                              check=True).stdout.strip() or None
    except (OSError, subprocess.CalledProcessError):
        return None


def still_verified(arklay: Path, binary_stat, commit: str, tree: str) -> str | None:
    """Why a result can't be kept after all, or None: the binary was replaced (a build ran meanwhile), or the
    checkout moved off the commit or changed."""
    if binary_identity(arklay) != binary_stat:
        return "the binary changed while the runs played"
    if head_commit() != commit or checkout_tree(commit=commit) != tree:
        return "the checkout changed while the runs played"
    return None


def check_out(path: str) -> Path:
    out = Path(path).expanduser().resolve()
    for forbidden in (Path("/tmp"), Path("/var/tmp"), Path("/dev/shm")):
        if out == forbidden or forbidden in out.parents:
            raise SystemExit(f"re2-regress: --out {out} is in {forbidden}, a small RAM disk on the machines this runs on")
    out.mkdir(parents=True, exist_ok=True)
    return out


# ---------------------------------------------------------------- record


def recorder_options(command: list[str]) -> tuple[bool, str | None, bool]:
    """Whether the recorder's `command` records with `--sound`, its `--pace` if it has one, and whether it has a
    `--rush`: read by the recorder's own parser, which takes an option abbreviated and the last of one given twice."""
    said = io.StringIO()
    try:
        with RECORDER_PARSE, contextlib.redirect_stderr(said):
            args = load_recorder().build_parser().parse_args(command[2:])
    except SystemExit:
        reason = (said.getvalue().strip().splitlines() or ["no reason given"])[-1]
        raise ValueError(f"the recorder refuses the record's arguments ({reason})") from None
    return bool(args.sound), args.pace, args.rush is not None


def stored_reference(dest: Path) -> Path:
    """Where the reference `dest` is now: there, or moved aside by a swap that was stopped (`publish_record`),
    which the next record puts back before anything else."""
    replaced = replaced_folder(dest)
    return replaced if replaced.is_dir() and not dest.exists() else dest


def pace_source(run: dict, refs: Path, command: list[str], manifest: dict[str, dict]) -> Path | None:
    """The `.ticks` log a record of `run` follows with `--pace`, or None for a record that sets its own pace.

    With `--sound` a voice line ends by DirectSound's clock, so the ticks it holds for depend on how fast the
    record goes, and with them every scene that waits for a line: a record's pace is part of its reference. A
    run that carries another's ticks on names that run (`pace_from`), and a reference recorded again follows
    its own stored `.ticks`, so that a faster recorder or a busier machine gives the same ticks. A run's first
    record goes as fast as the recorder does. What decides is the recorder's `command` as it will run: a
    `--sound` among the run's own `record` arguments counts, and a `--pace` there is the log the record follows. With
    `--rush` there is no pace to keep: `--voice-ticks` has each line's ticks, and the reference's `.ticks` are no pace
    another run could follow."""
    named = run.get("pace_from")
    sound, own, rushed = recorder_options(command)
    if own == "":
        raise ValueError("the record's --pace names no log")
    if not sound or own is not None or rushed:
        if named:
            raise ValueError("pace_from needs a --sound run without its own --pace or a --rush")
        return Path(own) if own else None
    if named and named not in manifest:
        raise ValueError(f"pace_from names {named}, which is not a run in the manifest")
    if named and "record" in manifest[named] and record_args(manifest[named]).rush is not None:
        raise ValueError(f"pace_from names {named}, whose record runs with --rush and keeps no pace")
    source = refs / (manifest[named]["ref"] if named else run["ref"]) / "ref.ticks"
    held = stored_reference(source.parent) / "ref.ticks"
    if held.is_file() and held.stat().st_size:
        return source
    if named:
        raise ValueError(f"pace_from needs {source} (record {named} with --sound first)")
    return None


def run_recorder(command: list[str], log: Path) -> int:
    """Run the recorder to its end, a Ctrl-C's too: it stops Wine and unloads its sound sink as it goes, and
    `subprocess.run` would kill it a quarter of a second after the Ctrl-C."""
    with open(log, "w") as handle:
        recorder = subprocess.Popen(command, cwd=ROOT, stdout=handle, stderr=subprocess.STDOUT)
        try:
            code = recorder.wait()
        except KeyboardInterrupt:
            # A terminal's Ctrl-C reached the recorder too, and half a second on it holds a second one back
            # until it has stopped everything; a signal sent to the runner alone didn't, so pass it on then (a
            # Windows console's always reaches both). Further Ctrl-Cs change none of this: the grace runs out,
            # the signal is passed on once, and the recorder is waited for.
            relayed = os.name == "nt"
            grace = time.monotonic() + 0.5
            while True:
                try:
                    if not relayed:
                        try:
                            recorder.wait(max(0.0, grace - time.monotonic()))
                        except subprocess.TimeoutExpired:
                            recorder.send_signal(signal.SIGINT)
                        relayed = True
                    recorder.wait()
                    break
                except KeyboardInterrupt:
                    continue
            raise
    # A recorder a signal ended (a negative code) has failed, whatever else a batch's other records did.
    return code if code >= 0 else 128 - code


def record_run(run: dict, args, refs: Path, manifest: dict[str, dict]) -> int:
    """Record the original for a run into the refs dir, with the meta.txt the other references have.

    The record is made beside the reference (`<ref>.recording`) and takes its place only once it is whole: a
    record that fails leaves the stored reference as it was, pace and all, and one that succeeds leaves nothing
    of the old one behind (a frame past a shorter record's end, a silent record's `.ticks`)."""
    name = run["name"]
    if "record" not in run:
        print(f"{name}: the manifest has no record command for this run")
        return 1
    if run.get("unrecordable") and not args.force:
        print(f"{name}: the manifest says the original can't be recorded ({run['unrecordable']}); --force tries again")
        return 1
    game = args.game or os.environ.get("ARKLAY_RE2_ROOT")
    if not game:
        print("record needs --game or ARKLAY_RE2_ROOT: the install holding bio2 1.10.exe")
        return 1
    dest = refs / run["ref"]
    if args.dry_run:
        return record_reference(run, args, refs, manifest, game, dest)
    refs.mkdir(parents=True, exist_ok=True)
    try:
        # Held from the look at what is stored to the swap: one record of a reference at a time.
        with reference_lock(dest):
            recover_reference(dest)
            return record_reference(run, args, refs, manifest, game, dest)
    except ValueError as error:
        print(f"{name}: {error}")
        return 1


def is_path(part: str) -> bool:
    """Whether a part of a shown record command names a file: a reference's or the work folder's (by the placeholders
    standing for them) or one in the checkout, rather than a value such as a `--config` setting."""
    return part.startswith(("$ARKLAY_RE2_REFS", "$WORK")) or (ROOT / part).exists()


def rush_args(run: dict) -> list[str]:
    """The `--rush` of a silent run of play: it goes by without the game's frame wait, and undrawn up to RUSH_SETTLE
    ticks before its first picture and before play starts at `offset` (a menu that opens in play may keep the frame it
    opens over, which must have been drawn). A run whose own `record` arguments give one keeps it."""
    record = record_args(run)
    if run.get("sound", True) or run.get("ui", "game") != "game" or record.sound or record.pace \
            or record.rush is not None:
        return []
    first = min(run.get("offset", 344), run["frames"][0]) if run.get("frames") else run["ticks"]
    until = first - load_recorder().RUSH_SETTLE
    return ["--rush", str(until)] if until >= 0 else []


def record_reference(run: dict, args, refs: Path, manifest: dict[str, dict], game: str, dest: Path) -> int:
    """`record_run` once the reference is this record's to replace."""
    name = run["name"]
    stage = refs / (run["ref"] + ".recording")
    if (stored_reference(dest) / "ref.trace").exists() and not args.force:
        print(f"{name}: {dest / 'ref.trace'} exists (--force records it again)")
        return 1
    if misplaced := start_place_fault(run):
        # Only the replay's: the recording is right, and stands once the setup is put right.
        print(f"{name}: {misplaced}")
    record_input = recorded_input(run)
    input_file = INPUTS / record_input
    work = Path(args.work).expanduser() if args.work else check_out(args.out) / "wine"
    command = [
        sys.executable, str(ROOT / "scripts" / "oracle-re2.py"), "record",
        "--game", game, "--work", str(work),
        # A scratch manifest's inputs (re2-sweep.py --scratch) lie outside the checkout.
        "--input", str(input_file.relative_to(ROOT) if input_file.is_relative_to(ROOT) else input_file),
        "--ticks", str(run["ticks"]), "--trace", str(stage / "ref.trace"),
    ]
    if run.get("sound", True):
        command.append("--sound")
    if run.get("ui", "game") != "game":
        command.append("--boot")
    if run.get("frames") and not getattr(args, "no_frames", False):
        # A strided run's reference is shot on the same rule its replays compare on (`FrameEvents`).
        stride = frame_stride(run, {"frame_stride": getattr(args, "frame_stride", None)})
        command += ["--shot-dir", str(stage / "frames"), "--shot-every", str(stride)]
        if stride > 1:
            command.append("--shot-events")
    # The save screen lists the save folder: it starts empty, or with another reference's saves.
    if run.get("saves_from"):
        source = refs / run["saves_from"] / "saves"
        if not source.is_dir():
            print(f"{name}: saves_from needs {source} (record {run['saves_from']} first)")
            return 1
        command += ["--saves", str(source)]
    if run.get("saves"):
        command += ["--keep-saves", str(stage / "saves")]
    command += choice_args(run) + rush_args(run) + shlex.split(run["record"])
    try:
        pace = pace_source(run, refs, command, manifest)
    except ValueError as error:
        print(f"{name}: {error}")
        return 1
    followed = None
    if pace is not None:
        if recorder_options(command)[1] is None:
            # The stored log itself: the record writes its own in `stage`, and this one stands until that is whole.
            command += ["--pace", str(pace)]
        source = pace if pace.is_absolute() else ROOT / pace
        named = (source.relative_to(refs) if source.is_relative_to(refs) else pace).as_posix()
        digest = hashlib.sha256(source.read_bytes()).hexdigest() if source.is_file() else "unread"
        followed = f"pace: {named} sha256 {digest}"
    # As it reads once the record has taken the reference's place.
    shown = [part if part != game else "$ARKLAY_RE2_ROOT" for part in command]
    shown = [part.replace(str(stage), str(dest)).replace(str(refs), "$ARKLAY_RE2_REFS").replace(str(work), "$WORK") for part in shown]
    # Written with `/` on every system, so that a reference's meta.txt reads the same wherever it was recorded.
    if os.sep != "/":
        shown = [part.replace(os.sep, "/") if is_path(part) else part for part in shown]
    shown[0] = "python3"
    shown[1] = "scripts/oracle-re2.py"
    print(f"{name}: " + " ".join(shlex.quote(part) for part in command), flush=True)
    if args.dry_run:
        return 0
    shutil.rmtree(stage, ignore_errors=True)
    stage.mkdir(parents=True)
    log = stage / "ref.log"
    code = run_recorder(command, log)
    if code:
        print(f"{name}: the record failed (exit {code}, see {log}); the stored reference is as it was")
        return code
    trace = stage / "ref.trace"
    # In pieces: a whole game's trace is 400 MB.
    with open(trace, "rb") as handle:
        trace_md5 = hashlib.file_digest(handle, "md5").hexdigest()
    meta = [
        f"name: {name}",
        f"recorded: {datetime.date.today().isoformat()}",
        f"input: {record_input}",
        f"input_sha256: {input_digest(input_file)}",
        f"trace_md5: {trace_md5}",
        "command: " + " ".join(shlex.quote(part) for part in shown),
    ]
    if followed:
        meta.append(followed)
    if run.get("saves"):
        saves = sorted((stage / "saves").glob("*")) if (stage / "saves").is_dir() else []
        meta += [f"save: {path.name} {hashlib.sha256(path.read_bytes()).hexdigest()}" for path in saves] or ["save: none"]
    (stage / "meta.txt").write_text("\n".join(meta) + "\n")
    unmet = unmet_requirements(run, trace)
    if unmet:
        print(f"{name}: RECORDED BUT NOT WHAT THE RUN IS FOR: the trace never meets its requires "
              f"{', '.join(unmet)}; the record is kept in {stage} for a look, and the stored reference is as it was")
        return 1
    publish_record(stage, dest)
    print(f"{name}: recorded into {dest}")
    fault, _ = root_stack_fault(run, dest / "ref.trace")
    words = route_words(dest / "ref.trace")
    if fault:
        print(f"{name}: {fault}")
    elif words and "setup" in run and "root_stack" not in run["setup"]:
        print(f"{name}: a route search found no route: its setup takes root_stack = [{', '.join(map(str, words))}]")
    return 0


@contextlib.contextmanager
def reference_lock(dest: Path):
    """Hold the reference `dest` for one record: a lock on `<ref>.lock` that the system lets go of when the
    runner ends, however it ends. A reference another record holds is refused."""
    path = dest.with_name(dest.name + ".lock")
    while True:
        try:
            handle = open(path, "a+b")
        except PermissionError:
            if os.name != "nt":
                raise
            # Windows refuses to open a file whose removal by the last holder is still pending: it is gone a moment
            # later.
            time.sleep(0.01)
            continue
        try:
            if os.name == "nt":
                import msvcrt

                handle.seek(0)
                msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl

                fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            handle.close()
            raise ValueError(f"another record of {dest.name} is running ({path} is held)") from None
        # The file the last holder removed as it let go is not the one a new holder would open.
        try:
            current = os.stat(path)
        except OSError:
            current = None
        if os.name == "nt" or (current and os.path.samestat(current, os.fstat(handle.fileno()))):
            break
        handle.close()
    try:
        yield
    finally:
        if os.name != "nt":
            path.unlink(missing_ok=True)
        handle.close()
        if os.name == "nt":
            # Removed once let go, unless another runner has opened it already: Windows refuses to remove a file
            # that is open, so that runner's lock stands.
            with contextlib.suppress(OSError):
                path.unlink()


def replaced_folder(dest: Path) -> Path:
    return dest.with_name(dest.name + ".replaced")


def recover_reference(dest: Path) -> None:
    """Settle what a stopped `publish_record` left: a reference moved aside with nothing in its place is put
    back, and one whose replacement got there is removed. A folder in its place that is no whole record
    (`meta.txt` is a record's last file) is no one's to choose between: that is refused."""
    replaced = replaced_folder(dest)
    if not replaced.is_dir():
        return
    if not dest.exists():
        replaced.rename(dest)
    elif (dest / "meta.txt").is_file():
        shutil.rmtree(replaced)
    else:
        raise ValueError(f"{dest} is not a whole reference and {replaced} holds the one it replaced: remove one")


def publish_record(stage: Path, dest: Path) -> None:
    """Put a whole record in the reference's place. The old one is moved aside first and removed last: if the
    new one doesn't get there, the old one is put back, at once or by the next record's `recover_reference`."""
    recover_reference(dest)
    replaced = replaced_folder(dest)
    if dest.exists():
        dest.rename(replaced)
    try:
        stage.rename(dest)
    except BaseException:
        if replaced.is_dir() and not dest.exists():
            replaced.rename(dest)
        raise
    shutil.rmtree(replaced, ignore_errors=True)


# ---------------------------------------------------------------- main


def self_test_streaming() -> int:
    """Streaming against post-hoc comparison on a fake capture folder that a helper fills frame by frame, as arklay
    does (a temporary name, then a rename), pausing while it is told to: frames outside the window, a missing
    reference frame, boxes, a stale folder, back-pressure, and arklay exiting early or writing nothing."""
    try:
        from PIL import Image
    except ImportError:
        print("re2-regress self-test FAILED: the frame streaming check needs Pillow (pip install Pillow)", file=sys.stderr)
        return 1

    def write_frame(directory: Path, index: int, shade: int = 3):
        temp = directory / f".f{index:05d}.bmp.tmp"
        Image.new("RGB", (320, 240), (index * shade % 256, 60, 20)).save(temp, format="BMP")
        os.replace(temp, directory / f"f{index:05d}.bmp")

    class FakeArklay:
        """What stream_frames needs of a Popen: poll, and SIGSTOP/SIGCONT."""

        def __init__(self, directory: Path, count: int):
            self.running = threading.Event()
            self.running.set()
            self.thread = threading.Thread(target=self.fill, args=(directory, count))
            self.thread.start()

        def fill(self, directory, count):
            for index in range(count):
                self.running.wait()
                write_frame(directory, index)
                time.sleep(0.001)

        def poll(self):
            return None if self.thread.is_alive() else 0

        def send_signal(self, signum):
            (self.running.clear if signum == getattr(signal, "SIGSTOP", None) else self.running.set)()

    def check(what, ok):
        if not ok:
            raise AssertionError(what)

    tmp = Path(tempfile.mkdtemp(prefix="re2-regress-selftest-"))
    comparers = concurrent.futures.ProcessPoolExecutor(2, mp_context=multiprocessing.get_context("spawn"))
    list(comparers.map(time.sleep, (0.2, 0.2)))  # start the workers, which the first pass would otherwise wait for
    try:
        ref_dir, offset, ticks = tmp / "ref", 5, 40
        ref_dir.mkdir()
        for tick in range(offset, offset + ticks):
            if tick != offset + 7:  # a missing reference frame
                Image.new("RGB", (1024, 768), (tick * 5 % 256, 40, 90)).save(ref_dir / f"t{tick:06d}.png")
        variants = [[], [(0, 0, 100, 100)]]
        first, last = offset + 4, offset + 30  # frames 0..3 and 31.. are outside the window
        high, retain = 6, 4
        # a whole run, one that stopped early (inside the window), and one that wrote nothing; each in a folder an
        # earlier run left frames in, with other pictures and indexes past this run's end
        for count in (40, 12, 0):
            post, live = tmp / f"post{count}", tmp / f"live{count}"
            post.mkdir()
            live.mkdir()
            for index in range(count):
                write_frame(post, index)
            want = frame_errors(ref_dir, post, first, last, offset, variants)
            for index in (*range(0, 30, 2), 45, 99):
                write_frame(live, index, shade=7)
            prepare_capture(live)
            for pool in (comparers, None):
                fake = FakeArklay(live, count)
                got = stream_frames(fake, ref_dir, live, first, last, offset, variants, ticks, pool, 2, high, 2, retain, 0.001)
                fake.thread.join()
                check(f"{count} frames: the streamed errors differ from the post-hoc ones", got["errors"] == want)
                check(f"{count} frames: stale frames reported {got['outside']}", got["outside"] == [])
                # (inline, one comparison outlasts several of the helper's frames, so only the pool's pace is checked)
                check(f"{count} frames: the backlog reached {got['peak']}, over {high} + 2", pool is None or not hasattr(signal, "SIGSTOP") or got["peak"] <= high + 2)
                worst = {t - offset for _, t in sorted(want[0], reverse=True)[:3]}
                left = {int(m.group(1)) for e in live.iterdir() if (m := FRAME_RE.fullmatch(e.name))}
                check(f"{count} frames: left {sorted(left)}", left == set(range(max(0, count - retain), count)) | worst)
                check(f"{count} frames: {len(want[0])} compared", len(want[0]) == {40: 26, 12: 7, 0: 0}[count])
                prepare_capture(live)
        # every frame there at the first look: what follows the window goes too, but for the last ones
        for index in range(first - offset):
            write_frame(live, index)
        for index in range(last - offset + 1, 40):
            write_frame(live, index)
        fake = FakeArklay(live, 0)
        fake.thread.join()
        stream_frames(fake, ref_dir, live, first, last, offset, variants, ticks, None, 1, high, 2, retain, 0.001)
        left = sorted(int(m.group(1)) for e in live.iterdir() if (m := FRAME_RE.fullmatch(e.name)))
        check(f"frames listed on the last pass left {left}", left == list(range(40 - retain, 40)))
        prepare_capture(live)
        # the guard: frames this run can't have written (past its last tick) fail it, even in a folder not emptied
        for index in (3, 50, 77):
            write_frame(live, index)
        fake = FakeArklay(live, 0)
        got = stream_frames(fake, ref_dir, live, first, last, offset, variants, ticks, None, 1, high, 2, retain, 0.001)
        fake.thread.join()
        check(f"stale frames reported {got['outside']}", got["outside"] == [50, 77])
        # a whole game's: the frames from 100,000 on, which have a digit more
        prepare_capture(live)
        (tmp / "long").mkdir()
        for tick in (99999, 100000, 100001):
            shutil.copy(ref_dir / f"t{offset:06d}.png", tmp / "long" / f"t{tick:06d}.png")
            write_frame(live, tick)
        fake = FakeArklay(live, 0)
        got = stream_frames(fake, tmp / "long", live, 99999, 100001, 0, variants, 100002, None, 1, high, 2, retain, 0.001)
        fake.thread.join()
        check(f"of a long run's frames {got['errors'][0]} were compared", [tick for _, tick in got["errors"][0]] == [99999, 100000, 100001])
        prepare_capture(live)
        # the kept pictures: the same errors from the PNGs, from the pictures kept, and past a damaged one or a new PNG
        frames = tmp / "refs" / "a" / "frames"
        shutil.copytree(ref_dir, frames)
        for tick, seed in ((offset + 9, 3), (offset + 11, 4)):
            Image.frombytes("RGB", (1024, 768), random.Random(seed).randbytes(1024 * 768 * 3)).save(frames / f"t{tick:06d}.png")
        noisy, post, root = frames / f"t{offset + 9:06d}.png", tmp / "post40", tmp / "pictures" / "0"
        kept = pictures_folder(Pictures(root, True), frames, 0)
        want = Image.open(noisy).convert("RGB").crop((3, 29, 643, 509)).resize((320, 240), Image.BOX).tobytes()
        for what in ("made", "kept"):
            check(f"a picture {what} isn't the frame's", reference_picture(noisy, kept).tobytes() == want)
        plain = frame_errors(frames, post, first, last, offset, variants)
        for pool in (comparers, None):  # the first makes them, and the second finds them
            for index in range(40):
                write_frame(live, index)
            prepare_capture(live)
            fake = FakeArklay(live, 40)
            got = stream_frames(fake, frames, live, first, last, offset, variants, ticks, pool, 2, high, 2, retain, 0.001, pictures=kept)
            fake.thread.join()
            check("other errors with the kept pictures, streamed", got["errors"] == plain)
            check("not a picture kept for each frame", len(list(kept.folder.iterdir())) == 26)
        kept_errors = lambda: frame_errors(frames, post, first, last, offset, variants, kept)
        check("other errors with the kept pictures", kept_errors() == plain)
        # what is kept is what is used: other pixels under the right stamp give other errors
        stored = kept.folder / noisy.stem
        whole = stored.read_bytes()
        stored.write_bytes(whole[:16] + zlib.compress(bytes(320 * 240 * 3), 1))
        check("a kept picture isn't used", kept_errors() != plain)
        for path in kept.folder.iterdir():
            path.write_bytes(whole[:-3] if path.name == noisy.stem else b"")
        check("a damaged picture is used", kept_errors() == plain)
        shutil.copy(frames / f"t{offset + 11:06d}.png", noisy)
        changed = kept_errors()
        check("a new frame's old picture is used", changed != plain and changed == frame_errors(frames, post, first, last, offset, variants))
        check("a new frame's old picture is left", len(list(kept.folder.iterdir())) == 26)
        # none are added where they aren't to be, and those there are used
        stored.write_bytes(whole)
        check("a picture is added where none are to be", frame_errors(frames, post, first, last, offset, variants, Pictures(kept.folder, False)) == changed
              and stored.read_bytes() == whole)
        check("pictures are added on a full disk", pictures_folder(Pictures(root, True), frames, 1 << 60) == Pictures(kept.folder, False))
        # a time before 1970, and the references' other kinds of PNG
        os.utime(noisy, (-5, -5))
        check("a PNG from before 1970 changes the errors", kept_errors() == changed)
        # an 8-bit BMP of black and white alone, as arklay writes a flash between the letterbox bars
        flash, rows = tmp / "flash.bmp", b"".join(bytes([32 <= y < 208]) * 320 for y in range(240))
        header = struct.pack("<2sIIIIiiHHIIiiII", b"BM", 62 + len(rows), 0, 62, 40, 320, 240, 1, 8, 0, len(rows), 0, 0, 2, 0)
        flash.write_bytes(header + b"\0\0\0\0\xff\xff\xff\0" + rows)
        want = bytes(255 * shade for shade in rows for _ in range(3))
        check("a black and white BMP is read as one bit a pixel", arklay_picture(flash).tobytes() == want)
        for mode in ("1", "P", "L"):
            odd = frames / f"odd{mode}.png"
            Image.open(noisy).convert(mode).save(odd)
            want = Image.open(odd).convert("RGB").crop((3, 29, 643, 509)).resize((320, 240), Image.BOX).tobytes()
            check(f"a {mode} PNG's picture is another", reference_picture(odd, None).tobytes() == want)
        # a picture that can't be put in its place (here a folder has its name) leaves nothing behind
        stored.unlink()
        (stored / "x").mkdir(parents=True)
        check("a picture that can't be kept changes the errors", kept_errors() == changed)
        check("a write that failed is left", not list(kept.folder.glob("*.part")))
        shutil.rmtree(stored)
        # what goes: the longest unused past the limit but never the runner's own, a killed runner's part, another
        # version's root unused for long
        def put(path, days):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"x" * 1000)
            for touched in (path,) if path.suffix else (path, path.parent):
                os.utime(touched, (time.time() - days * 86400,) * 2)

        for path, days in ((root / "old" / "x", 9), (root / "older" / "x", 10), (root / "old" / "a.part", 9),
                           (root.parent / "9" / "x", 9), (root.parent / "8" / "x", 1)):
            put(path, days)
        os.utime(root / "old", (time.time() - 9 * 86400,) * 2)
        fits = 3000 + sum(path.stat().st_size for path in kept.folder.iterdir())
        prune_pictures(root, fits + 1000, {"older"}, 3000)
        check("other pictures that fit are removed", kept.folder.exists() and (root / "old").exists())
        # the part's going hasn't made its folder the one used last
        prune_pictures(root, fits, {"older"}, 3000)
        check("a killed runner's part is left", not (root / "old" / "a.part").exists())
        check("the wrong roots are removed", (root.parent / "8").exists() and not (root.parent / "9").exists())
        check("the runner's own pictures are removed", (root / "older").exists())
        check("the pictures used last are removed", kept.folder.exists())
        check("the longest unused past the limit are left", not (root / "old").exists())
        prune_pictures(root, 3999, {"older"}, 3000)
        check("the pictures past the limit are left", [e.name for e in root.iterdir()] == ["older"])
        # who adds any: a runner whose runs' frames all fit, and it keeps its own the next time
        runs = [{"ref": "a", "frames": [first, last], "ticks": offset + ticks, "offset": offset}]
        ctx = {"refs": tmp / "refs"}
        for path in frames.glob("odd*"):
            path.unlink()
        (tmp / "refs" / "a" / "meta.txt").write_text("")
        (tmp / "refs" / "a" / "ref.trace").write_text("")
        count = len(compared_ticks(runs[0], ctx))
        check(f"{count} frames are to be compared", count == 26)
        for what in ("first", "second"):
            given = pictures_root(tmp / "cache", runs, ctx, 26 * PICTURE_BYTES)
            check(f"a {what} runner whose pictures fit adds none", given is not None and given.add)
            held = pictures_folder(given, frames, 0)
            check(f"a {what} runner finds {len(list(held.folder.iterdir()))} pictures", len(list(held.folder.iterdir())) == (26 if what == "second" else 0))
            frame_errors(frames, post, first, last, offset, variants, held)
        check("a runner whose pictures don't fit adds some", pictures_root(tmp / "cache", runs, ctx, 26 * PICTURE_BYTES - 1).add is False)
        check("a runner that adds none removes some", len(list(held.folder.iterdir())) == 26)
        halves = [{**runs[0], "frames": [first, first + 9]}, {**runs[0], "frames": [first + 5, last]}]
        check("the frames of runs that share a reference are miscounted",
              [pictures_root(tmp / "cache", halves, ctx, limit * PICTURE_BYTES).add for limit in (26, 25)] == [True, False])
        # a reference that isn't whole stops no runner: here one with no trace to pick a strided run's frames from
        (tmp / "refs" / "a" / "ref.trace").unlink()
        check("a reference with no trace is counted", pictures_root(tmp / "cache", runs, {**ctx, "frame_stride": 8}) is None)
    except AssertionError as error:
        print(f"re2-regress self-test FAILED: frame streaming: {error}", file=sys.stderr)
        return 1
    finally:
        comparers.shutdown(cancel_futures=True)
        shutil.rmtree(tmp, ignore_errors=True)
    print("re2-regress streaming self-test ok")
    return 0


def run_cached(run: dict, ctx: dict) -> dict:
    """`run_one`, unless the run was verified on these files and this build before (`ctx["verified"]`); an `ok` result is
    stored for the next runner."""
    if ctx["verified"] is None:
        return run_one(run, ctx)
    cache, tree, build, read = ctx["verified"]
    ref_dir = ctx["refs"] / run["ref"]
    if not (ref_dir / "ref.trace").is_file():
        return run_one(run, ctx)
    sources = [ref_dir]
    source = ctx["manifest"].get(run.get("saves_from"))
    if source is not None:
        sources.append(ctx["refs"] / source["ref"])
    key = verified_key(run, sources, frame_stride(run, ctx), tree, build, source)
    found = verified_before(cache, [key]) if read else None
    if found is not None and ctx["still"]() is None:
        return {"name": run["name"], "problems": [], "notes": [], "text": found["text"], "cached": found["verified"]}
    result = run_one(run, ctx)
    # A run stopped once its expected divergence was confirmed wasn't played out: `--no-fail-fast` must not take it.
    if not result["problems"] and not result.get("stopped") and not STOP.is_set():
        why = ctx["still"]()
        if why:
            result["notes"].append(f"not cached: {why}")
            return result
        try:
            store_verified(cache, key, result)
        except OSError as error:
            result["notes"].append(f"not cached: {error}")
    return result


PLAYER: dict = {}  # in a process that plays runs, the runner's `ctx`
PLAYING = threading.Lock()  # held there while a run plays


def follow_runner(stop=None) -> None:
    """For a process of the runner's: leave the signals a terminal sends to the whole group to the runner, and end, a
    run's arklay with it, once the process that started this one has, however it ended. One that plays runs gets
    `stop`, and stops the run in hand once its value is set."""
    # A pool that lost a process ends the others by SIGTERM and waits for them, holding what a run needs to go on. So
    # comparers keep to it; a player ends below, once its run has.
    for name in ("SIGINT", "SIGHUP") if stop is None else ("SIGINT", "SIGHUP", "SIGTERM"):
        if hasattr(signal, name):  # a handler, as arklay would inherit an ignored signal
            signal.signal(getattr(signal, name), lambda *_: None)
    parent = multiprocessing.parent_process()

    def follow():
        stopped = None
        while parent.is_alive():
            if stop is not None and stop.value:
                stop_runs()  # each time round: the run may have started its arklay just now
                stopped = stopped or time.monotonic()
                waited = time.monotonic() - stopped
                if waited > 30 or waited > 5 and PLAYING.acquire(blocking=False):
                    break
            parent.join(0.1)
        stop_runs()
        os._exit(1)

    threading.Thread(target=follow, daemon=True).start()


def end_together() -> None:
    """Have Windows end what this process starts when it ends, however that comes: a job that closes with it."""
    import ctypes
    from ctypes import wintypes

    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.CreateJobObjectW.restype = kernel32.GetCurrentProcess.restype = wintypes.HANDLE
    kernel32.SetInformationJobObject.argtypes = (wintypes.HANDLE, ctypes.c_int, wintypes.LPVOID, wintypes.DWORD)
    kernel32.AssignProcessToJobObject.argtypes = (wintypes.HANDLE, wintypes.HANDLE)
    job = kernel32.CreateJobObjectW(None, None)  # never closed
    # JOBOBJECT_EXTENDED_LIMIT_INFORMATION (9), whose `LimitFlags` (here KILL_ON_JOB_CLOSE) follows two 64-bit times.
    limits = ctypes.create_string_buffer(144 if ctypes.sizeof(ctypes.c_void_p) == 8 else 112)
    struct.pack_into("<I", limits, 16, 0x2000)
    if not job or not kernel32.SetInformationJobObject(job, 9, limits, len(limits)) \
            or not kernel32.AssignProcessToJobObject(job, kernel32.GetCurrentProcess()):
        raise ctypes.WinError(ctypes.get_last_error())


RUNNER_ENV = "ARKLAY_RE2_RUNNER"  # the runner's process id, in the environment of all that its players start


def end_orphans() -> None:
    """Kill the arklays that players of this runner's which died left running, where Linux tells: every player is gone,
    so any process with a run's driver as its last argument and this runner in its environment."""
    if not sys.platform.startswith("linux"):
        return
    mine = f"{RUNNER_ENV}={os.getpid()}".encode()
    for folder in Path("/proc").iterdir():
        if folder.name.isdigit():
            with contextlib.suppress(OSError):
                if (folder / "cmdline").read_bytes().endswith(b".driver.lua\0") and mine in (folder / "environ").read_bytes().split(b"\0"):
                    os.kill(int(folder.name), signal.SIGKILL)


def start_player(ctx: dict, stop) -> None:
    """What a process that plays runs begins with: the runner's `ctx`, and comparers of its own."""
    follow_runner(stop)
    os.environ[RUNNER_ENV] = str(os.getppid())
    if sys.platform == "win32":
        end_together()
    PLAYER.update(ctx)
    if not ctx["keep"]:
        # Its processes start with the first frame. Before Python 3.14 multiprocessing waits for them at the exit
        # ahead of the pool's own end.
        comparers = PLAYER["comparers"] = concurrent.futures.ProcessPoolExecutor(
            ctx["workers"], mp_context=multiprocessing.get_context("spawn"), initializer=follow_runner)
        multiprocessing.util.Finalize(None, comparers.shutdown, exitpriority=100)


def play_here(play, run: dict):
    """`play(run, ctx)` in a process that plays runs, unless the runner has stopped."""
    with PLAYING:
        if STOP.is_set():
            raise Interrupted()
        return play(run, PLAYER)


def play_runs(runs: list[dict], ctx: dict, jobs: int, play=run_cached):
    """Play `runs`, `jobs` at once, and yield each one's result as it ends. Each job is a process of its own: reading
    and comparing the traces is Python's work, which the threads of one process do one at a time. An exception in
    a run, or in whoever takes the results, stops them all."""
    spawn = multiprocessing.get_context("spawn")
    stop = spawn.RawValue("b", 0)  # no lock, which a process that is killed could hold
    pool = concurrent.futures.ProcessPoolExecutor(jobs, mp_context=spawn, initializer=start_player, initargs=(ctx, stop))
    try:
        # The longest runs start first: one begun near the end would play on alone.
        started = {pool.submit(play_here, play, run): run["name"] for run in sorted(runs, key=lambda run: -run["ticks"])}
        # The pool watches the processes it had when it last woke, so not the one that the last task to start one
        # did: nobody would hear of its death. A task more wakes it.
        pool.submit(int)
        for ended in concurrent.futures.as_completed(list(started)):
            try:
                result = ended.result()
            except concurrent.futures.process.BrokenProcessPool as error:
                # The runs in hand are the first of those left.
                names = ", ".join(list(started.values())[:jobs])
                raise SystemExit(f"re2-regress: a process of the runner's died (out of memory?) while these played: {names}") from error
            del started[ended]
            yield result
    except BaseException:
        stop.value = 1
        raise
    finally:
        pool.shutdown(wait=True, cancel_futures=True)
        if stop.value:
            end_orphans()


def start_resource_tracker() -> None:
    """Start multiprocessing's resource tracker with SIGHUP ignored, which it keeps. A hang-up sent to the
    runner's process group otherwise killed the tracker as well as stopping the runner, and the tracker started
    in its place raised `KeyError: '/mp-...'` for every lock the first one had held, burying the runner's own
    `stopped (signal 1)`."""
    hangup = getattr(signal, "SIGHUP", None)
    if hangup is None:
        return
    from multiprocessing import resource_tracker

    before = signal.signal(hangup, signal.SIG_IGN)
    try:
        resource_tracker.ensure_running()
    finally:
        signal.signal(hangup, before)


def on_signal(signum, frame):
    """SIGTERM and SIGHUP stop the runner as Ctrl-C does."""
    raise KeyboardInterrupt(f"signal {signum}")


def stop_runs() -> None:
    """Make every run stop now: each kills its arklay and returns."""
    STOP.set()
    with LIVE_LOCK:
        for proc in list(LIVE):
            proc.kill()


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        return self_test() or self_test_streaming()
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("names", nargs="*", help="`record` first to record, then run names (default: every run)")
    parser.add_argument("--out", required=True, help="output directory (not under /tmp)")
    parser.add_argument("--arklay", default=str(DEFAULT_ARKLAY), help="the arklay binary")
    parser.add_argument("--pack", default=None,
                        help="an RE 2 base pack (converted with ARKLAY_RE2_SOURCES set); default: converted once per "
                        "converter and install into the cache, whatever games/re2 holds")
    parser.add_argument("--game", default=None, help="the RE 2 install (else ARKLAY_RE2_ROOT), to convert a pack or record")
    parser.add_argument("--refs", default=None, help=f"references dir (else ARKLAY_RE2_REFS, else {DEFAULT_REFS})")
    parser.add_argument("--manifest", default=str(MANIFEST))
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument("--keep", action="store_true", help="keep arklay's frames and traces (in --out; else frames go to /dev/shm where there is one)")
    parser.add_argument("--list", action="store_true", help="list the runs and whether their reference exists")
    parser.add_argument("--skip-missing", action="store_true", help="a missing reference is not a failure")
    parser.add_argument("--dry-run", action="store_true", help="record: print the command and stop")
    parser.add_argument("--no-frames", action="store_true", help="record: take no pictures (a replay then compares the trace alone)")
    parser.add_argument("--force", action="store_true", help="record: replace an existing reference")
    parser.add_argument("--work", default=None, help="record: the Wine prefix dir (default: wine under --out)")
    parser.add_argument("--frame-stride", type=int, default=None, metavar="N",
                        help="compare (and record) frames on every Nth reference tick and the event windows, for "
                        "every run, over the manifest's frame_stride; the trace is compared on every tick")
    parser.add_argument("--draw-all", action="store_true",
                        help="have arklay draw every tick, as in play, not only those whose frames are compared; every run "
                             "is then played, none taken from the cache")
    parser.add_argument("--no-fail-fast", action="store_true",
                        help="play every run to its end (else arklay stops once the trace's verdict can't change)")
    parser.add_argument("--no-cache", action="store_true",
                        help="replay runs already verified on these files and this build (and verify them again)")
    parser.add_argument("--results", default=None, metavar="FILE",
                        help="also write each run's result to FILE, a JSON object a line: the first difference in "
                        "full, the ticks each field differs on, the frames' mean, or how arklay failed "
                        "(scripts/re2-sweep.py reads it); every run is then played, none taken from the cache")
    parser.add_argument("--cache", default=None,
                        help="the shared cache of verified results, converted packs and the references' pictures "
                        "(else ARKLAY_RE2_CACHE, else ~/.cache/arklay/re2-regress)")
    args = parser.parse_args()
    if args.frame_stride is not None and args.frame_stride < 1:
        parser.error("--frame-stride must be 1 or more")

    names = args.names
    record = bool(names) and names[0] == "record"
    if record:
        names = names[1:]
    _, runs = load_manifest(Path(args.manifest))
    manifest = {run["name"]: run for run in runs}
    known = set(manifest)
    unknown = [name for name in names if name not in known]
    if unknown:
        raise SystemExit(f"re2-regress: not in the manifest: {', '.join(unknown)}")
    if names:
        runs = [run for run in runs if run["name"] in names]
    out = check_out(args.out)
    refs = refs_dir(args)

    if record:
        if not names:
            raise SystemExit("re2-regress: record needs run names")
        return max(record_run(run, args, refs, manifest) for run in runs)

    if args.list:
        for run in runs:
            have = (refs / run["ref"] / "ref.trace").exists()
            frames = (refs / run["ref"] / "frames").is_dir()
            print(f"{run['name']:24} ref {'yes' if have else 'MISSING':7} frames {'yes' if frames else 'no'}")
        return 0

    # Resolved once: the probe, the conversion, the check, the runs and the re-checks all use this path.
    args.arklay = Path(args.arklay).expanduser().resolve()
    if not args.arklay.exists():
        raise SystemExit(f"re2-regress: {args.arklay} does not exist (cargo build --profile fast-release)")
    for signum in (signal.SIGTERM, getattr(signal, "SIGHUP", None)):
        if signum is not None:
            signal.signal(signum, on_signal)
    # Taken before the probe: a build that replaces the binary while the runs play changes it (`still_verified`).
    binary_stat = binary_identity(args.arklay)
    info = binary_build(args.arklay)
    if info is None:
        raise SystemExit(f"re2-regress: {args.arklay} doesn't say what it was built from, so it is older than "
                         f"{SOURCES_ENV}, which the runner needs: build it again")
    if SCRIPTS_INPUT not in (build_inputs(info) or {SCRIPTS_INPUT: ""}):
        raise SystemExit(f"re2-regress: {args.arklay} was built before the base pack (it packs games/re2 into every "
                         "pack, which this runner would keep through an edit): build it again")
    # Every arklay started from here (the conversion, the check and the runs) takes this checkout's games/re2, as
    # it is now.
    sources = snapshot_scripts(out)
    os.environ[SOURCES_ENV] = str(sources)
    sweep_capture_roots()
    start_resource_tracker()
    jobs = max(1, args.jobs)
    played = max(1, min(jobs, len(runs), 60))  # Windows waits for no more processes than 61
    ctx = {"out": out, "refs": refs, "arklay": args.arklay.resolve(), "keep": args.keep, "comparers": None,
           "capture_root": capture_root(out, args.keep, jobs), "workers": compare_workers(jobs, played),
           "manifest": manifest, "fail_fast": not args.no_fail_fast, "frame_stride": args.frame_stride,
           "draw_all": args.draw_all, "pictures": None}
    cache = cache_root(args)
    try:
        cache.mkdir(parents=True, exist_ok=True)
    except OSError as error:
        print(f"re2-regress: no cache ({error})", flush=True)
        cache = None
    converter = converter_id(args.arklay, info)
    pack, build = ensure_pack(args, out, converter, pack_stamp(converter, sources), cache,
                              lambda: binary_identity(args.arklay) == binary_stat)
    check_pack(args.arklay, pack.resolve(), bool(args.pack))
    ctx["pack"] = pack.resolve()
    if cache is not None and cache in pack.parents:
        keep_pack(pack)
    if cache is not None:
        ctx["pictures"] = pictures_root(cache, runs, ctx)
    # Verified results are kept, and taken, for a clean checkout's tree and a binary built from it only (so another
    # worktree's build of the same commit, such as the merge train's, takes them); `--keep` wants the outputs, and
    # `--no-cache` plays every run (and keeps what passes).
    ctx["verified"] = None
    if cache is not None and not args.keep:
        # One commit for every question, so a checkout that moves meanwhile can't mix two.
        commit = head_commit()
        tree = checkout_tree(commit=commit) if commit else None
        why = built_from(info, commit=commit) if tree is not None else None
        if tree is None:
            print("re2-regress: the checkout has changes not committed: every run is played, and none is cached",
                  flush=True)
        elif why is not None:
            print(f"re2-regress: {why}; every run is played, and none is cached", flush=True)
        else:
            # `--results` wants each run's details, which a result taken from the cache doesn't hold.
            read = not (args.no_cache or args.results or args.draw_all)
            ctx["verified"] = (cache, played_tree(commit=commit), build, read)
            ctx["still"] = functools.partial(still_verified, args.arklay, binary_stat, commit, tree)

    results = []
    results_file = open(args.results, "w", encoding="utf-8") if args.results else None
    ended = play_runs(runs, ctx, played)
    try:
        for result in ended:  # each prints as it ends
            status = "ok" if not result["problems"] else "UNEXPECTED: " + "; ".join(result["problems"])
            if result.get("cached"):
                status += f", verified before ({result['cached']}) on these files and this build"
            print(f"{result['name']:24} {result['text']}  [{status}]", flush=True)
            for note in result["notes"]:
                print(f"    {note}")
            if results_file:
                results_file.write(json.dumps(result) + "\n")
                results_file.flush()
            results.append(result)
    finally:
        ended.close()  # stops the runs left, when it wasn't they that ended this
        if ctx["capture_root"] != out:
            shutil.rmtree(ctx["capture_root"], ignore_errors=True)
        if results_file:
            results_file.close()

    order = {run["name"]: at for at, run in enumerate(runs)}
    results.sort(key=lambda r: order[r["name"]])
    bad = [r for r in results if r["problems"] and not (args.skip_missing and r.get("missing"))]
    cached = sum(1 for r in results if r.get("cached"))
    print(f"\n{len(results) - len(bad)} of {len(results)} runs as expected"
          + (f" ({cached} verified before on these files and this build, not played again: --no-cache plays them)" if cached else "")
          + (f"; unexpected: {', '.join(r['name'] for r in bad)}" if bad else ""))
    return 1 if bad else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt as stop:
        print(f"re2-regress: stopped ({stop or 'Ctrl-C'}); arklay killed and the capture folder removed", file=sys.stderr)
        sys.exit(130)
