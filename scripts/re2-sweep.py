#!/usr/bin/env python3
"""The RE 2 room sweep: a coarse net over every room of the game.

For every room of stages 1 to 7, each character (Leon, Claire) and each scenario (A, and B: flag 1:1), one short
run warps into the room in the original and in arklay with the same setup and the same generated input, and the
regression runner compares the traces. The runs are generated from the install's own room files, not written by
hand: a room's entry point is a door record of another room that leads into it. They live in a manifest of their
own, oracle/re2-sweep.toml and oracle/re2-sweep.d/, which the runner replays with `--manifest`.

  scripts/re2-sweep.py generate --game DIR BATCH...          write the batches' runs (what a run already holds is kept)
  scripts/re2-sweep.py record --out DIR --work DIR BATCH...  record the missing references, several at once
  scripts/re2-sweep.py --scratch DIR chase --out DIR BATCH.. play the play pass's runs with a player that sees the game
  scripts/re2-sweep.py judge --out DIR BATCH...              replay, and write each run's result as its `expect`
  scripts/re2-sweep.py table                                 the results, as Markdown
  scripts/re2-sweep.py batches                               the batches, in the order they are worked
  scripts/re2-sweep.py --self-test                           check the room file reader and the manifest's writer

A batch is `<pass>_<scenario>_<stage>`, such as `idle_a_5`; `idle_a` is every stage of it, `idle` every scenario's.
The passes: `idle` warps and then gives no input for 300 ticks (the room's entry events and its enemies' first
moves); `probe` plays a fixed input after the warp (walk, run, turn, back off, the action button, aim and fire);
`picture` stands the player in each camera's view, for the pictures.
See "The room sweep" in oracle/re2.md.
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import contextlib
import functools
import importlib.util
import io
import json
import math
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
import types
import typing
import zlib
from pathlib import Path

try:
    import fcntl
except ImportError:  # Windows
    fcntl = None
    import ctypes
    import msvcrt
    from ctypes import wintypes

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "oracle" / "re2-sweep.toml"
FOLDER = ROOT / "oracle" / "re2-sweep.d"
INPUTS = ROOT / "oracle" / "inputs-re2"
RUNNER = ROOT / "scripts" / "re2-regress.py"
PLAYER = ROOT / "scripts" / "re2_play.lua"
OPCODES = ROOT / "src" / "scd2" / "opcode.rs"
DEFAULT_REFS = "~/.local/share/arklay/re2-refs"

# Play in the warp's room begins at the original's tick 344 (oracle/re2.md, "Ticks and input").
OFFSET = 344
# `--rush`: the boot and the warp's door without the game's frame wait or pictures. The pictures start 16 ticks on.
RUSH = OFFSET - 16
# `Rnd` as a NORMAL new game leaves it for the warp's door.
RND = 6114
STAGES = "1234567"
# Extreme Battle's files of the same stages, which only the picture and the play pass have runs in, as scenario `x`.
EX_STAGES = "ABCDEFG"
CHARACTERS = {"leon": 0, "claire": 1}
SCENARIOS = ("a", "b")
# Scenario B is the scenario flag, `fg_status`'s bank 1, bit 1.
SCENARIO_B_FLAG = (1, 1)
# The stages in the order they are worked: the rooms the other units reach next, first.
STAGE_ORDER = "5671234"
# Extreme Battle: the mode's two flags, and the script variables of its character and its level.
EX_SCENARIO, EX_FLAGS, EX_CHARACTER_VAR, EX_LEVEL_VAR = "x", ((0, 7), (1, 17)), 30, 31
EX_PASSES = ("picture", "play")
# What it stands at in a run that says no other: the level with most enemies.
EX_LEVEL = 3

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
    # Several runs a room, each named for what it is of the room: `sweep_<room>_<character>_<scenario>_area_<slot>`.
    "area": {},
    # `sweep_<room>_<character>_<scenario>_flag_<bank>_<index>`: the idle run with one flag the room tests flipped.
    "flag": {},
    # `sweep_<room>_<character>_<scenario>_armed_<weapon>`: the player fires at the room's enemies.
    "armed": {},
    # `sweep_<room>_<character>_<scenario>_picture_<cut>`: the player stands in one camera's view, for its pictures
    # (`_picture_<cut>_quiet`: with the flag that stops the room's opening scene).
    "picture": {},
    # `sweep_<room>_<character>_<scenario>_play_<seed>`: a player who goes after things (scripts/re2_play.py).
    "play": {},
}
# The passes with one run a room, a character and a scenario.
SINGLE = ("idle", "probe")

# The area pass's inputs, from the warp's tick. A press, and six more for what it starts: a message's pages, a
# pick-up's question (its cursor starts on yes), a screen's first row.
PRESSES = tuple(OFFSET + 6 + 40 * index for index in range(7))
AREA_INPUTS = {
    # An area that takes the button.
    "sweep_press.txt": [(tick, "action") for tick in PRESSES],
    # A door: the press, and one more for the message of one that stays shut. The rest is the room behind it.
    "sweep_door.txt": [(tick, "action") for tick in PRESSES[:2]],
    # An area that fires on its own: the player walks in (70 a tick), then the presses.
    "sweep_walk.txt": [(OFFSET + 6, "up", 30)] + [(tick, "action") for tick in PRESSES[1:]],
}
# `sweep_walk.txt` walks for 30 ticks, about 70 units each once the walk is under way: a start no further back.
WALK_REACH = 1700
# A door's run goes on through the door (about 55 ticks from the press) and into the room behind it.
DOOR_TICKS = OFFSET + 300
PASSES_TICKS = OFFSET + 300
# The pictures of the passes with thousands of runs: one in 32 ticks.
SPARSE_STRIDE = 32
SURVEY = ROOT / "oracle" / "re2-sweep-survey.toml"

# The flag pass. The partner's flag (`fg_status`'s 0x10000000) is the one bit of banks 0 to 2 that is the story's:
# the rest are the game's own (the character, the scenario, the difficulty, the mode, a cut that changed).
PARTNER_FLAG = (1, 3)
# The rooms that test the partner's flag and place no partner under it (their flag runs' references show none): the
# game never enters them with it up, and with it up their enemies bite and follow a partner that isn't there.
NO_PARTNER = {("21B", "leon"), ("21B", "claire"), ("403", "claire"), ("405", "leon"), ("405", "claire"), ("407", "leon"),
              ("407", "claire"), ("40F", "claire")}
FLAG_CAP = 12
# The banks of a story flag that a trace writes, by bank: the field, and whether it is the bank's words (else its
# bytes in memory's order).
TRACED_BANKS = {1: ("fgstat", True), 3: ("fgscn", False), 4: ("fgcom", False), 8: ("fgitem", False), 31: ("fgkey", True),
                34: ("fgitem2", False)}
# The flags a pre-warp write can't flip, as (bank, first index past them): `fg_room`'s first word goes at the
# room's load, and its second and `fg_use`'s four at `Sce_work_clr`, before the room's first script.
CLEARED_FLAGS = {5: 64, 10: 128}

# The armed pass: each character's handgun, spread weapon and heavy weapon as (name, item, its ammunition, the
# ticks between shots), and the run's length.
WEAPONS = {
    "leon": (("handgun", 0x02, 0x14, 15), ("shotgun", 0x07, 0x15, 30), ("magnum", 0x05, 0x16, 20)),
    "claire": (("handgun", 0x03, 0x14, 15), ("bowgun", 0x0C, 0x1D, 30), ("grenade", 0x09, 0x18, 30)),
}
ARMED_TICKS = OFFSET + 600
# The rooms whose opening scene takes the picture pass's views: by room and character, the camera the scene shows
# on them and the flag that keeps it from starting (from the flag pass's references).
PICTURE_SCENES = {
    ("101", "claire"): (5, (4, 26)),
    ("101", "leon"): (5, (4, 26)),
    ("200", "claire"): (11, (4, 6)),
    ("200", "leon"): (11, (4, 6)),
    ("204", "leon"): (6, (4, 85)),
    ("300", "claire"): (5, (3, 5)),
    ("404", "leon"): (2, (4, 62)),
    ("408", "claire"): (10, (4, 31)),
    ("607", "claire"): (1, (4, 130)),
    ("607", "leon"): (4, (4, 130)),
    ("703", "claire"): (1, (4, 141)),
    ("703", "leon"): (0, (4, 141)),
}
# The picture pass: a run's length and the stride of its pictures (ticks 352 and 368).
PICTURE_TICKS = OFFSET + 26
PICTURE_STRIDE = 16
# How far from the camera the player stands, where the room allows it: near enough to see the light on the body.
PICTURE_DISTANCE = 5000
# An enemy's id is below the scene characters' (0x40 on).
ENEMY_IDS = range(0x10, 0x40)

# What a run keeps across a `generate`: its results.
RESULT_KEYS = ("expect", "matched", "differs", "frame_mean", "reached", "unrecordable")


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


def room_ops(data: bytes, table: dict[int, tuple[int, str]]):
    """Every instruction of a room file's scripts (the init and the main procedure lists, sections 16 and 17), as
    (list, procedure, offset, opcode, width).

    Procedures are walked as the converter's reader does (`parse_list`, `decode_procedure` in src/scd2/reader.rs):
    an instruction lies whole inside its procedure, and a list's last procedure, which has no stored end, stops
    at the first `evt_end` past every block and jump it has opened, so bytes after a script are never read as one."""
    offsets = struct.unpack_from("<23I", data, 8)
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
                yield slot, index, at, op, width
                if last and op == EVT_END and at >= reach:
                    break
                at += width


def room_doors(data: bytes, table: dict[int, tuple[int, str]]) -> list[dict]:
    """The door records of a room file's scripts (`door_aot_set` and `door_aot_set_4p`): where each stands, and
    the room, place, turn and cut it leads to."""
    doors = []
    for _, _, at, op, _ in room_ops(data, table):
        if op == DOOR_AOT_SET:
            fields = struct.unpack_from("<5B8h10B", data, at + 1)
            x, z, w, d = fields[5:9]
            doors.append({"at": at, "floor": fields[3], "stands": (x + w // 2, z + d // 2), "to": fields[9:17]})
        elif op == DOOR_AOT_SET_4P:
            fields = struct.unpack_from("<5B12h10B", data, at + 1)
            xs, zs = fields[5:13:2], fields[6:13:2]
            doors.append({"at": at, "floor": fields[3], "stands": (sum(xs) // 4, sum(zs) // 4), "to": fields[13:21]})
    return doors


CK = 0x21
SCE_EM_SET = (0x44, 0x8E)


def room_flags(data: bytes, table: dict[int, tuple[int, str]]) -> list[tuple[int, int]]:
    """The flags a room's scripts test (`ck`), as (bank, index), in the order they are first tested."""
    flags = []
    for _, _, at, op, _ in room_ops(data, table):
        if op == CK and (data[at + 1], data[at + 2]) not in flags:
            flags.append((data[at + 1], data[at + 2]))
    return flags


IF, ELSE, ENDIF = 0x06, 0x07, 0x08


# The conditions that only test: `ck`, `cmp`, `dir_ck`, `member_cmp`, `sce_key_ck`, `sce_trg_ck`, `keep_item_ck`
# and `poison_ck`.
TESTS = (CK, 0x23, 0x39, 0x3E, 0x4F, 0x50, 0x5E, 0x86)


@functools.cache
def condition_ops() -> frozenset[int]:
    """The opcodes that are an `if`'s conditions (`cond` in the converter's table)."""
    return frozenset(int(op, 16) for op in re.findall(r"cond\(0x([0-9A-Fa-f]{2}), ", OPCODES.read_text()))


# What sets, changes or switches an area, and the model an item's area shows.
AREA_OPS = (0x2C, 0x67, 0x4E, 0x69, DOOR_AOT_SET, 0x68, 0x46, 0x47, 0x2D)


def room_branches(data: bytes, table: dict[int, tuple[int, str]]) -> dict[tuple[int, int], bool]:
    """The flags a room's scripts test, in the order they are first tested, each with whether every test of it
    only decides which areas the room has: an `if` whose branches hold nothing but area instructions (and an
    item's model), as an item's flag keeps a taken item from being set again."""
    procedures: dict[tuple[int, int], list[tuple[int, int, int]]] = {}
    for slot, procedure, at, op, width in room_ops(data, table):
        procedures.setdefault((slot, procedure), []).append((at, op, width))
    flags: dict[tuple[int, int], bool] = {}
    conditions = condition_ops()
    for ops in procedures.values():
        for index, (at, op, width) in enumerate(ops):
            if op != CK:
                continue
            head = index
            while head > 0 and ops[head - 1][1] in conditions:
                head -= 1
            last = next((i for i in range(index, len(ops)) if ops[i][1] not in conditions), len(ops))
            # A condition that does something as it is tested (`sce_item_get` gives an item) is the branch's work.
            areas = head > 0 and ops[head - 1][1] == IF and all(ops[i][1] in TESTS for i in range(head, last))
            if areas:
                # The `if`'s body, and an `else`'s after it.
                end = block_target(data, *ops[head - 1][::2], table[IF][1]) or 0
                while last < len(ops) and ops[last][0] < end:
                    if ops[last][1] == ELSE:
                        end = max(end, block_target(data, *ops[last][::2], table[ELSE][1]) or 0)
                    elif ops[last][1] not in AREA_OPS + (ENDIF,):
                        areas = False
                        break
                    last += 1
            key = (data[at + 1], data[at + 2])
            flags[key] = flags.get(key, True) and areas
    return flags


# ---------------------------------------------------------------- a room's floor

# The player's and Claire's collision radius (`Player_set`, `Pl_init`), and how far ahead of the player the point
# stands that an area is tested with (`Sce_at_check`, 0x4E9150).
RADIUS = {"leon": 0x1C2, "claire": 0x15E}
REACH = 0x26C
FLOOR_HEIGHT = 1800
CELL = 120


def floor_of(y: int) -> int:
    """`nFloor` of a height (src/sca.rs, `floor_of`)."""
    return max(0, min(31, (900 - y) // FLOOR_HEIGHT))


def room_collision(data: bytes) -> tuple[int, int, list[tuple]]:
    """A room file's collision section (6): the quadrants' centre and the records, each (x, z, width, depth, id,
    kind, floors), as `parse_sca` in src/rdt2.rs reads them."""
    offset = struct.unpack_from("<I", data, 8 + 6 * 4)[0]
    if not offset or offset + 16 > len(data):
        return 0, 0, []
    cell_x, cell_z = struct.unpack_from("<2h", data, offset)
    count = max(0, struct.unpack_from("<I", data, offset + 4)[0] - 1)
    count = min(count, (len(data) - offset - 16) // 16)
    return cell_x, cell_z, [struct.unpack_from("<2h4HI", data, offset + 16 + 16 * index) for index in range(count)]


def blocked(collision: tuple, x: float, z: float, floor: int, radius: int) -> bool:
    """Whether a body of `radius` at (x, z) on `floor` stands in one of the room's collision records: the test of
    src/sca.rs (`applies`, `inside_shape`) without its fixed point, which is enough to pick a place to stand. The
    original moves a body that does stand in one."""
    cell_x, cell_z, records = collision
    quadrant = 1 << ((x < cell_x) + 2 * (z < cell_z))
    for left, near, width, depth, ident, kind, floors in records:
        # A record with `NO_PUSH` (0x100) moves nobody.
        if not (kind & quadrant and ident & 0x8000 and not ident & 0x100 and floors & (1 << (floor & 31))):
            continue
        u = (x + radius - left) / (width + 2 * radius)
        v = (z + radius - near) / (depth + 2 * radius)
        if not (0 <= u < 1 and 0 <= v < 1):
            continue
        shape = ident & 0xF
        # A circle of `size` across from (left, near), grown by the body.
        outside = lambda left, near, size: math.hypot(x - left - size // 2, z - near - size // 2) >= size // 2 + radius  # noqa: E731
        # The four right triangles, the diamond, the circle and the two capsules' round ends fill part of their
        # outline; a slope (11) and a curve (13) are ground.
        if (shape == 1 and u + v <= 1) or (shape == 2 and v <= u) or (shape == 3 and v >= u) or (shape == 4 and u + v >= 1) \
                or (shape == 5 and abs(u - 0.5) + abs(v - 0.5) >= 0.5) or shape in (11, 13) \
                or (shape == 6 and outside(left, near, width)) \
                or (shape == 7 and x < left + depth // 2 and outside(left, near, depth)) \
                or (shape == 7 and x >= left + width - depth // 2 and outside(left + width - depth, near, depth)) \
                or (shape == 8 and z < near + width // 2 and outside(left, near, width)) \
                or (shape == 8 and z >= near + depth - width // 2 and outside(left, near + depth - width, width)):
            continue
        return True
    return False


class Floor:
    """The cells of one floor of a room that a body can walk to from the places the game itself puts one."""

    def __init__(self, collision: tuple, floor: int, radius: int, seeds: list[tuple[int, int]]) -> None:
        self.collision, self.floor, self.radius, self.seeds = collision, floor, radius, seeds
        records = collision[2]
        self.bounds = (min((r[0] for r in records), default=0) - 600, min((r[1] for r in records), default=0) - 600,
                       max((r[0] + r[2] for r in records), default=0) + 600, max((r[1] + r[3] for r in records), default=0) + 600)
        self.free: dict[tuple[int, int], bool] = {}
        self.reached: set[tuple[int, int]] = set()
        queue = collections.deque()
        for x, z in seeds:
            # A seed is where the game stands a body, so the nearest free cell is free ground too.
            cell = min((cell for cell in self.around(self.cell(x, z), 3) if self.is_free(cell)),
                       key=lambda cell: math.hypot(cell[0] * CELL - x, cell[1] * CELL - z), default=None)
            if cell is not None and cell not in self.reached:
                self.reached.add(cell)
                queue.append(cell)
        while queue:
            ix, iz = queue.popleft()
            for cell in ((ix + 1, iz), (ix - 1, iz), (ix, iz + 1), (ix, iz - 1)):
                if cell not in self.reached and self.is_free(cell):
                    self.reached.add(cell)
                    queue.append(cell)

    @staticmethod
    def cell(x: float, z: float) -> tuple[int, int]:
        return round(x / CELL), round(z / CELL)

    @staticmethod
    def around(cell: tuple[int, int], reach: int):
        return ((cell[0] + dx, cell[1] + dz) for dx in range(-reach, reach + 1) for dz in range(-reach, reach + 1))

    def is_free(self, cell: tuple[int, int]) -> bool:
        if cell not in self.free:
            x, z = cell[0] * CELL, cell[1] * CELL
            x0, z0, x1, z1 = self.bounds
            self.free[cell] = x0 <= x <= x1 and z0 <= z <= z1 and not blocked(self.collision, x, z, self.floor, self.radius)
        return self.free[cell]

    def stands(self, x: float, z: float) -> bool:
        """Whether a body can be at (x, z): its cell is one a walk reaches (any free cell, on a floor with no seed)."""
        cell = self.cell(x, z)
        return cell in self.reached if self.reached else self.is_free(cell)

    def walk(self, x0: float, z0: float, x1: float, z1: float) -> bool:
        """Whether the straight line between two places is free all the way."""
        steps = max(1, int(math.hypot(x1 - x0, z1 - z0) / CELL) + 1)
        return all(self.stands(x0 + (x1 - x0) * step / steps, z0 + (z1 - z0) * step / steps) for step in range(steps + 1))


def ahead(angle: int, distance: float = REACH) -> tuple[float, float]:
    """The point `distance` ahead of a body turned to `angle` (4096 a turn), from the body: `Rot_vector`'s."""
    turn = angle * math.pi / 2048
    return distance * math.cos(turn), -distance * math.sin(turn)


def turn_to(dx: float, dz: float) -> int:
    """The turn that faces (dx, dz)."""
    return round(math.atan2(-dz, dx) * 2048 / math.pi) & 0xFFF


# ---------------------------------------------------------------- a room's areas

# `SCE` kinds (`Sce_at`'s handlers) and the `Sat` bits `Sce_at_check` tests.
AREA_KINDS = {0: "auto", 1: "door", 2: "item", 3: "normal", 4: "message", 5: "event", 6: "flag change", 7: "water", 8: "move",
              9: "typewriter", 10: "item box", 11: "damage", 12: "status", 13: "drawer", 14: "computer"}
SAT_PLAYER, SAT_PRESS, SAT_AHEAD, SAT_BODY, SAT_CORNERS = 0x01, 0x10, 0x20, 0x40, 0x80


class Area:
    """One slot of the original's area table, from a survey's record (the recorder's `aot=`)."""

    def __init__(self, number: int, record: bytes, objects: dict[int, tuple[int, int]]) -> None:
        self.number, self.record = number, record
        self.kind, self.sat, self.floor, self.attached = record[:4]
        # `Super`: the place counts from a room object's (bit 7 with bit 6 clear) or an enemy's (both set).
        # An object that isn't there moves nothing; an enemy's place isn't the survey's to give. The sum wraps
        # to 16 bits, as the original's does.
        self.known = not self.attached & 0x80 or not self.attached & 0x40
        ox, oz = objects.get(self.attached & 0x3F, (0, 0)) if self.attached & 0x80 and self.known else (0, 0)
        wrap = lambda value: (value + 0x8000 & 0xFFFF) - 0x8000  # noqa: E731
        if self.sat & SAT_CORNERS:
            values = struct.unpack_from("<8h", record, 4)
            self.corners = [(wrap(values[index] + ox), wrap(values[index + 1] + oz)) for index in range(0, 8, 2)]
        else:
            x, z, width, depth = struct.unpack_from("<2h2H", record, 4)
            x, z = wrap(x + ox), wrap(z + oz)
            self.corners = [(x, z), (x + width, z), (x + width, z + depth), (x, z + depth)]
        self.data = record[20:26] if self.sat & SAT_CORNERS else record[12:18]

    def sized(self) -> bool:
        """Whether the area is a place at all: a slot a script keeps for later has no extent."""
        xs, zs = [x for x, _ in self.corners], [z for _, z in self.corners]
        return max(xs) - min(xs) >= CELL / 2 and max(zs) - min(zs) >= CELL / 2

    def centre(self) -> tuple[float, float]:
        return sum(x for x, _ in self.corners) / 4, sum(z for _, z in self.corners) / 4

    def holds(self, x: float, z: float) -> bool:
        signs = [(bx - ax) * (z - az) - (bz - az) * (x - ax) for (ax, az), (bx, bz) in zip(self.corners, self.corners[1:] + self.corners[:1])]
        return all(sign >= 0 for sign in signs) or all(sign <= 0 for sign in signs)

    def targets(self) -> list[tuple[float, float]]:
        """Points of the area to aim for: its middle first, then a lattice over it."""
        (ax, az), (bx, bz), (cx, cz), (dx, dz) = self.corners
        points = [self.centre()]
        for s in (0.5, 0.25, 0.75):
            for t in (0.5, 0.25, 0.75):
                x = (ax * (1 - s) + bx * s) * (1 - t) + (dx * (1 - s) + cx * s) * t
                z = (az * (1 - s) + bz * s) * (1 - t) + (dz * (1 - s) + cz * s) * t
                if (x, z) not in points:
                    points.append((x, z))
        return points

    def what(self) -> str:
        text = AREA_KINDS.get(self.kind, f"kind {self.kind}")
        if self.kind == 2:
            item, count, flag = struct.unpack_from("<3H", self.data)
            text += f" 0x{item:02X}"
        return text


# The turns tried for a place to stand, the four along the axes first.
TURNS = [turn * 256 for turn in (0, 4, 8, 12, 2, 6, 10, 14, 1, 3, 5, 7, 9, 11, 13, 15)]
# How far inside an area the tested point is to be for a place to count as good: the original moves a body its
# walls hold on the warp's last tick, so a place on the area's edge may miss.
DEEP = 200


def fires(area: Area, x: float, z: float, turn: int) -> bool:
    """Whether `Sce_at_check` finds a player at (x, z) turned to `turn` in the area: its body (`Sat & 0x40`) or the
    point 620 ahead of it (`Sat & 0x20`)."""
    if area.sat & SAT_BODY and area.holds(x, z):
        return True
    if area.sat & SAT_AHEAD:
        dx, dz = ahead(turn)
        return area.holds(x + dx, z + dz)
    return False


def stand_at(area: Area, floor: Floor, others: list[Area] = (), hazards: list[Area] = ()) -> tuple[float, float, int, str] | None:
    """Where the player stands to set an area off, and how: (x, z, turn, how). The place is a cell of the floor a
    walk reaches from which the area's test holds: the body in it (`Sat & 0x40`) or the point 620 ahead of the body
    (`Sat & 0x20`), which is how a door or a shelf in a wall is reached. Of those, one whose tested point is well
    inside the area and in none of `others` (the room's other areas), nearest the area's middle. An area that takes
    the button (`Sat & 0x10`) is pressed from there. One that doesn't fires on its own, so the player starts back
    from there, outside it, and walks in, which is how a player meets it, and keeps the pass the original makes
    over the room on the warp's last tick from firing it before play. For the same reason a start in none of
    `hazards` (the room's other areas that fire on their own) is taken before one in some: what such an area does
    on that last tick, arklay, which starts at the tick after, does a tick late."""
    if not area.sized():
        return None
    xs, zs = [x for x, _ in area.corners], [z for _, z in area.corners]
    cx, cz = area.centre()
    reach = REACH + CELL if area.sat & SAT_AHEAD else CELL
    found = []
    for ix in range(math.floor((min(xs) - reach) / CELL), math.ceil((max(xs) + reach) / CELL) + 1):
        for iz in range(math.floor((min(zs) - reach) / CELL), math.ceil((max(zs) + reach) / CELL) + 1):
            x, z = ix * CELL, iz * CELL
            if not floor.stands(x, z):
                continue
            for order, turn in enumerate(TURNS + [turn_to(cx - x, cz - z)]):
                if not fires(area, x, z, turn):
                    continue
                dx, dz = ahead(turn) if area.sat & SAT_AHEAD and not (area.sat & SAT_BODY and area.holds(x, z)) else (0, 0)
                px, pz = x + dx, z + dz
                shallow = not all(area.holds(px + ex, pz + ez) for ex, ez in ((DEEP, 0), (-DEEP, 0), (0, DEEP), (0, -DEEP)))
                # Free ground all round the body, so the original doesn't move it.
                tight = not all(floor.stands(x + ex, z + ez) for ex, ez in ((CELL, 0), (-CELL, 0), (0, CELL), (0, -CELL)))
                shared = any(fires(other, x, z, turn) for other in others)
                hot = bool(area.sat & SAT_PRESS) and any(fires(other, x, z, turn) for other in hazards)
                found.append((hot, shared, shallow, tight, round(math.hypot(px - cx, pz - cz)), order, x, z, turn))
    found.sort()
    if not found:
        # A door the player has just come through stands in its wall: the place the game itself leaves a body at.
        for x, z in floor.seeds:
            for turn in [turn_to(cx - x, cz - z)] + TURNS:
                if fires(area, x, z, turn):
                    return x, z, turn, "press" if area.sat & SAT_PRESS else "inside"
        return None
    if area.sat & SAT_PRESS:
        return *found[0][6:], "press"
    # The places nearest the area's edge first: a walk in from outside ends at one of those. A start in no other
    # area that fires on its own first, then any.
    edge = sorted(found, key=lambda place: (place[1], place[3], not place[2], -place[4], place[5]))[:400]
    for clear in (True, False):
        for *_, x, z, turn in edge:
            dx, dz = ahead(turn, 1.0)
            # Back until the area's test fails, then two steps more, no further than the input walks.
            for back in range(100, WALK_REACH - 150, 100):
                sx, sz = x - dx * back, z - dz * back
                if fires(area, sx, sz, turn):
                    continue
                sx, sz = sx - dx * 150, sz - dz * 150
                if floor.stands(sx, sz) and floor.walk(sx, sz, x, z) and not (clear and any(fires(other, sx, sz, turn) for other in hazards)):
                    return sx, sz, turn, f"walk {back + 150}"
                break
        if not hazards:
            break
    return *found[0][6:], "inside"


def camera_target(data: bytes) -> tuple[int, int] | None:
    """Where the room's first camera looks, on the floor: an entry of last resort."""
    offset = struct.unpack_from("<I", data, 8 + 7 * 4)[0]
    if not data[1] or not offset or offset + 0x20 > len(data):
        return None
    target = struct.unpack_from("<3i", data, offset + 16)
    return target[0], target[2]


def room_files(game: Path, character: str, stages: str = STAGES) -> dict[str, bytes]:
    """The character's room files of `stages`, by room (`50A`)."""
    disc = CHARACTERS[character]
    folder = next((path for path in (game / "data" / f"Pl{disc}" / "Rdt", game / f"Pl{disc}" / "Rdt") if path.is_dir()), None)
    if folder is None:
        die(f"{game} has no data/Pl{disc}/Rdt: --game (or ARKLAY_RE2_ROOT) is the install holding bio2 1.10.exe")
    files = {}
    for path in sorted(folder.iterdir()):
        found = re.fullmatch(rf"ROOM([{stages}][0-9A-F]{{2}}){disc}\.RDT", path.name.upper())
        if found:
            files[found.group(1)] = path.read_bytes()
    return files


def in_quad(corners: list[tuple], x: float, z: float) -> bool:
    signs = [(bx - ax) * (z - az) - (bz - az) * (x - ax) for (ax, az), (bx, bz) in zip(corners, corners[1:] + corners[:1])]
    return (all(sign >= 0 for sign in signs) or all(sign <= 0 for sign in signs)) and any(signs)


class Rooms:
    """A character's room files and what the passes read from them."""

    def __init__(self, game: Path, character: str, stages: str = STAGES) -> None:
        self.character, self.stages = character, stages
        self.table = opcode_table()
        self.files = room_files(game, character, stages)
        # A stub is no room (the retail ROOM7051.RDT).
        self.doors = {room: room_doors(data, self.table) if len(data) >= 100 else [] for room, data in self.files.items()}
        self.floors: dict[tuple, Floor] = {}
        self.zoned: dict[str, list[tuple]] = {}

    def inbound(self, room: str) -> list[tuple]:
        """The places other rooms' doors lead to in `room`, in room order: (source, x, y, z, turn, cut)."""
        found = []
        for source in sorted(self.doors):
            for door in self.doors[source]:
                x, y, z, angle, stage, number, cut, _ = door["to"]
                # -32000 is a place a script fills in, not one to stand at.
                if source != room and stage < len(self.stages) and f"{self.stages[stage]}{number:02X}" == room and -32000 not in (x, y, z):
                    found.append((source, x, y, z, angle, cut))
        return found

    def entries(self) -> dict[str, dict]:
        """Every room and the entry its run warps to: `pos`, `angle`, `cut` and `how`."""
        entries = {}
        for room, data in self.files.items():
            if len(data) < 100:
                continue
            inbound = self.inbound(room)
            if inbound:
                source, x, y, z, angle, cut = inbound[0]
                entries[room] = {"pos": [x, y, z], "angle": angle & 0xFFF, "cut": cut, "how": f"room {source}'s door"}
            elif self.doors[room]:
                door = self.doors[room][0]
                x, z = door["stands"]
                entries[room] = {"pos": [x, -FLOOR_HEIGHT * door["floor"], z], "angle": 0, "cut": 0,
                                 "how": "no door leads here: at the room's own first door"}
            else:
                x, z = camera_target(data) or (0, 0)
                entries[room] = {"pos": [x, 0, z], "angle": 0, "cut": 0,
                                 "how": "no door leads here or out: where the first camera looks"}
            if entries[room]["cut"] >= data[1]:
                entries[room]["cut"] = 0
        return entries

    def floor(self, room: str, floor: int, seeds: list[tuple[int, int, int]]) -> Floor:
        """The walkable cells of one floor of a room, from the places the game stands a body there: `seeds` (x, y,
        z) and the places other rooms' doors lead to."""
        key = (room, floor, tuple(seeds))
        if key not in self.floors:
            places = seeds + [(x, y, z) for _, x, y, z, _, _ in self.inbound(room)]
            self.floors[key] = Floor(room_collision(self.files[room]), floor, RADIUS[self.character],
                                     [(x, z) for x, y, z in places if floor_of(y) == floor])
        return self.floors[key]

    def zones(self, room: str) -> list[tuple]:
        """A room's camera zones (section 8's records, to the 0xFF row): (flag, floor, from, to, corners)."""
        if room in self.zoned:
            return self.zoned[room]
        data = self.files[room]
        at = struct.unpack_from("<I", data, 8 + 8 * 4)[0]
        zones = self.zoned[room] = []
        while at and at + 0x14 <= len(data) and data[at:at + 4] != b"\xff" * 4:
            values = struct.unpack_from("<8h", data, at + 4)
            zones.append((*data[at:at + 4], [(values[index], values[index + 1]) for index in range(0, 8, 2)]))
            at += 0x14
        return zones

    def cut_from(self, room: str, cut: int, x: float, z: float, floor: int) -> int:
        """The cut `Cut_check` shows a body at (x, z) from `cut` (`camera_for_position_on` in src/player.rs): the
        first zone after the cut's header that is on, on the floor and holds the place."""
        zones = self.zones(room)
        header = next((index for index, zone in enumerate(zones) if zone[2] == cut), None)
        if header is None:
            return cut
        for flag, zone_floor, source, to, corners in zones[header + 1:]:
            if source != cut:
                break
            if flag and zone_floor in (floor, 0xFF) and in_quad(corners, x, z):
                return to if to < self.files[room][1] else cut
        return cut

    def cut_at(self, room: str, x: float, z: float, floor: int, fallback: int) -> int:
        """A cut that shows a place: one the zones of another cut lead to from there and its own zones keep, else
        `fallback` (the original changes it on the first tick where its zones say so)."""
        cuts = self.files[room][1]
        led = collections.Counter(to for cut in range(cuts) if (to := self.cut_from(room, cut, x, z, floor)) != cut)
        kept = [cut for cut, _ in led.most_common() if self.cut_from(room, cut, x, z, floor) == cut]
        if fallback in kept or (fallback < cuts and fallback not in led and self.cut_from(room, fallback, x, z, floor) == fallback and not kept):
            return fallback
        return kept[0] if kept else fallback


class Camera:
    """One of a room's cameras: where it stands, its axes and the projection's distance."""

    def __init__(self, record: bytes) -> None:
        self.distance = struct.unpack_from("<H", record, 2)[0] >> 7
        self.origin, self.target = struct.unpack_from("<3i", record, 4), struct.unpack_from("<3i", record, 16)
        dx, dy, dz = (b - a for a, b in zip(self.origin, self.target))
        length, flat = math.hypot(dx, dy, dz) or 1, math.hypot(dx, dz) or 1
        self.ahead = dx / length, dy / length, dz / length
        self.right = dz / flat, -dx / flat
        self.level = dx / flat, dz / flat, flat / length

    def sees(self, x: float, y: float, z: float) -> tuple[float, float, float] | None:
        """Where the camera shows a point: (right and down of the picture's middle at 320 x 240, how far away), or
        None behind it. Good to a pixel or so, which is enough to pick a place to stand."""
        dx, dy, dz = x - self.origin[0], y - self.origin[1], z - self.origin[2]
        fx, fy, fz = self.ahead
        depth = dx * fx + dy * fy + dz * fz
        if depth <= 1:
            return None
        lx, lz, slope = self.level
        return (self.distance * (dx * self.right[0] + dz * self.right[1]) / depth,
                self.distance * (dy * slope - fy * (dx * lx + dz * lz)) / depth, depth)


def cameras(data: bytes) -> list[Camera]:
    """A room's cameras: section 7's records."""
    at = struct.unpack_from("<I", data, 8 + 7 * 4)[0]
    if not at or at + 0x20 * data[1] > len(data):
        return []
    return [Camera(data[at + 0x20 * cut:at + 0x20 * cut + 0x20]) for cut in range(data[1])]


def object_models(data: bytes) -> list[tuple[bytes, bytes]]:
    """A room's object models: section 10's pairs of a texture (a TIM) and a model (an MD1, whose first word is its
    size)."""
    at = struct.unpack_from("<I", data, 8 + 10 * 4)[0]
    models = []
    for index in range(data[2] if at else 0):
        texture, model = struct.unpack_from("<2I", data, at + 8 * index)
        end = texture
        if texture and data[texture:texture + 4] == b"\x10\0\0\0":
            end = texture + 8
            for _ in range(2 if data[texture + 4] & 8 else 1):
                end += struct.unpack_from("<I", data, end)[0]
        size = struct.unpack_from("<I", data, model)[0] if model else 0
        models.append((data[texture:end], data[model:model + size]))
    return models


def looks(data: bytes, found: dict) -> tuple:
    """What a character's file and first visit decide of a room's looks: the cameras (less the offset of their masks),
    the lights, the objects' models, and the enemies and objects the survey found."""
    offsets = struct.unpack_from("<23I", data, 8)
    at, light = offsets[7], offsets[9]
    return ([data[at + 0x20 * cut:at + 0x20 * cut + 28] for cut in range(data[1])], data[light:light + 0x28 * data[1]] if light else b"",
            object_models(data), found["enemies"], found["objects"])


def room_entries(game: Path, character: str) -> dict[str, dict]:
    return Rooms(game, character).entries()


# ---------------------------------------------------------------- the manifest


def batch_names() -> list[str]:
    return [f"{sweep}_{scenario}_{stage}" for sweep in PASSES for scenario in SCENARIOS for stage in STAGE_ORDER] \
        + [f"{sweep}_{EX_SCENARIO}_{stage}" for sweep in EX_PASSES for stage in EX_STAGES]


def expand_batches(words: list[str]) -> list[str]:
    """The batches `words` name: a batch, or a prefix of batches (`idle_a`, `idle`), in working order."""
    picked = []
    for word in words:
        found = [name for name in batch_names() if name == word or name.startswith(word + "_")]
        if not found:
            die(f"no batch {word} (see: re2-sweep.py batches)")
        picked += [name for name in found if name not in picked]
    return picked


def run_name(room: str, character: str, scenario: str, sweep: str, variant: str = "") -> str:
    return f"sweep_{room.lower()}_{character}_{scenario}_{sweep}" + (f"_{variant}" if variant else "")


def run_column(run: dict) -> tuple[str, str]:
    """A run's character and scenario, from its name."""
    _, _, character, scenario = run["name"].split("_")[:4]
    return character, scenario


def make_run(room: str, character: str, scenario: str, sweep: str, entry: dict, variant: str = "", extra: dict | None = None) -> dict:
    """A run that warps to `entry`'s place. `variant` names one of a room's several runs in a pass, and `extra`
    is what such a run holds beside the pass's own keys."""
    x, y, z = entry["pos"]
    setup = {"pos": [x, y, z], "angle": entry["angle"], "health": 200, "rnd": RND, "camera": entry["cut"]}
    record = f"--rush {RUSH} --warp {room}:{x}:{y}:{z}:{entry['angle']}:{entry['cut']}"
    if scenario == "b":
        setup["flags"] = [list(SCENARIO_B_FLAG)]
        record += " --flag {}:{}".format(*SCENARIO_B_FLAG)
    if scenario == EX_SCENARIO:
        setup["flags"] = [list(flag) for flag in EX_FLAGS]
        setup["vars"] = [[EX_CHARACTER_VAR, CHARACTERS[character]], [EX_LEVEL_VAR, entry.get("level", EX_LEVEL)]]
        record += "".join(f" --flag {bank}:{index}" for bank, index in EX_FLAGS)
        record += "".join(f" --var {index}:{value}" for index, value in setup["vars"])
    run = {"name": run_name(room, character, scenario, sweep, variant), "room": room, "entry": entry["how"]}
    if character == "claire":
        run |= {"character": 1, "player": 1}
        record = "--start claire " + record
    extra = PASSES[sweep] | (extra or {})
    # The player in the room at some tick of play: a warp the original throws straight out of is no test of the room.
    return run | extra | {"setup": setup, "requires": [f"room == {compared_room(room)}"], "record": record}


def compared_room(room: str) -> str:
    """A room (`50A`) as the comparison spells a trace's `room`: the traces write the room's number in decimal
    (`5:10`), and `oracle.normalize_room` reads it as hex (`5:16`), on both sides alike."""
    return f"{stage_number(room)}:{int(str(int(room[1:], 16)), 16)}"


def stage_number(room: str) -> int:
    """A room's stage as the traces write it: Extreme Battle's files are the same stages' (`A18` is 1:24)."""
    return (EX_STAGES if room[0] in EX_STAGES else STAGES).index(room[0]) + 1


def traced_room(text: str | None, beside: str = "") -> str:
    """A trace's `room` (`5:10`) as the room's three hex digits (`50A`), or in Extreme Battle (`beside`, the run's own
    room, is one of its files) its letter's (`E0A`)."""
    if not text or ":" not in text:
        return "none"
    stage, _, number = text.partition(":")
    names = EX_STAGES if beside[:1] and beside[0] in EX_STAGES else STAGES
    return (names[int(stage) - 1] if 1 <= int(stage) <= len(names) else f"{int(stage):X}") + f"{int(number):02X}"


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


RUN_KEYS = ("name", "room", "entry", "area", "character", "player", "difficulty", "input", "input_shift", "ticks", "frames", "frame_stride",
            "setup", "requires", "ref", "record", *RESULT_KEYS)


def run_text(run: dict) -> str:
    unknown = set(run) - set(RUN_KEYS)
    if unknown:
        die(f"{run['name']}: the sweep doesn't write the keys {sorted(unknown)}")
    return "\n".join(["", "[[run]]"] + [f"{key} = {toml_value(run[key])}" for key in RUN_KEYS if key in run])


def record_text(run: dict) -> str:
    """The manifest a recording is given: the defaults and the run alone, as the runner takes thousands of runs seconds
    to read. Without `unrecordable`, which an `--again` tries anew: the runner refuses a run that holds it."""
    return MANIFEST.read_text(encoding="utf-8") + run_text({key: value for key, value in run.items() if key != "unrecordable"}) + "\n"


def batch_text(batch: str, runs: list[dict]) -> str:
    sweep, scenario, stage = batch.split("_")
    lines = [
        f"# Generated by scripts/re2-sweep.py (oracle/re2.md, \"The room sweep\"): the {sweep} pass over stage {stage},",
        f"# scenario {scenario.upper()}. `generate` adds runs and keeps what a run holds; `judge` writes the results.",
    ]
    lines += [run_text(run) for run in runs]
    return "\n".join(lines) + "\n"


def batch_path(batch: str) -> Path:
    return FOLDER / f"{batch}.toml"


def write_batch(batch: str, runs: list[dict]) -> None:
    """Replace a batch's file whole: a runner or a sweep command that loads it meanwhile reads the old or the new."""
    path = batch_path(batch)
    scratch = path.with_name(f".{path.name}.{os.getpid()}")
    try:
        scratch.write_text(batch_text(batch, runs), encoding="utf-8", newline="\n")
        for attempt in range(100):
            try:
                os.replace(scratch, path)
                break
            except PermissionError:
                # Windows refuses to replace a file while a reader has it open.
                if fcntl is not None or attempt == 99:
                    raise
                time.sleep(0.05)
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
def windows_lock(path: Path, stopping: threading.Event | None = None):
    """Hold the file `path` against every other process, as `flock` does elsewhere; False when `stopping` is set
    before it is free."""
    with open(path, "a+b") as handle:
        held = False
        while not held and not (stopping is not None and stopping.is_set()):
            handle.seek(0)
            try:
                msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
                held = True
            except OSError:
                time.sleep(0.05)
        try:
            yield held
        finally:
            if held:
                handle.seek(0)
                msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)


@contextlib.contextmanager
def manifest_lock():
    """One writer of the batch files at a time: a `record` writes what it can't record while a `judge` of another
    batch writes its results, as threads of one process or as two processes."""
    with WRITE:
        if fcntl is None:
            # A folder can't be locked there: a file in it is, which git ignores.
            with windows_lock(FOLDER / ".lock"):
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
            batches = expand_batches([word])
            found = [run for batch in batches for run in read_batch(batch)]
            if not found:
                die(f"the batch {batches[0]} has no runs yet (re2-sweep.py generate {batches[0]})")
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


def input_text(name: str, presses: list[tuple]) -> str:
    """One of the area pass's inputs: `presses` as (tick, buttons) or (tick, buttons, ticks held; 2 otherwise)."""
    lines = [f"# Generated by scripts/re2-sweep.py: the room sweep's area pass (oracle/re2.md, \"The room sweep\"), {name}."]
    for tick, buttons, *held in presses:
        lines += [f"{tick} {buttons}", f"{tick + (held[0] if held else 2)}"]
    return "\n".join(lines) + "\n"


def read_survey() -> dict[tuple[str, str, str], dict]:
    """The survey: what the original holds in each room on its first tick of play, by (room, character, scenario)."""
    if not SURVEY.exists():
        return {}
    with open(SURVEY, "rb") as handle:
        return {(entry["room"], entry["character"], entry["scenario"]): entry for entry in tomllib.load(handle).get("room", [])}


def write_survey(survey: dict[tuple[str, str, str], dict]) -> None:
    lines = [
        "# Generated by scripts/re2-sweep.py survey (oracle/re2.md, \"The room sweep\"): what the original holds in each",
        "# room on its first tick of play after the sweep's warp, which the passes with a run per area or per enemy are",
        "# generated from. `pos` is where the warp's door leaves the player, `areas` the area table (the recorder's",
        "# `aot=`: slot, then the record's kind, `Sat`, floor, `Super`, place and data), `objects` each room object's",
        "# slot, x and z, and `enemies` each enemy's slot, id and place.",
    ]
    for key in sorted(survey):
        entry = survey[key]
        lines += ["", "[[room]]"] + [f"{name} = {toml_value(entry[name])}" for name in ("room", "character", "scenario", "pos", "areas", "objects", "enemies")]
    scratch = SURVEY.with_name(f".{SURVEY.name}.{os.getpid()}")
    scratch.write_text("\n".join(lines) + "\n", newline="\n")
    os.replace(scratch, SURVEY)


def survey_entry(trace: Path, room: str) -> dict | None:
    """A survey recording's first tick of play, or None when the original isn't in the room there."""
    areas = None
    with open(trace, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            # The recorder writes the areas when they change.
            found = re.search(r" aot=(\S+)", line)
            areas = found.group(1) if found else areas
            if not line.startswith(f"t={OFFSET} "):
                continue
            tokens = [token.partition("=")[::2] for token in line.split()]
            fields = dict(tokens) | {"aot": areas}
            if traced_room(fields.get("room"), room) != room or areas is None:
                return None
            rows = lambda text: [row for row in text.split(";") if row and row != "-"]  # noqa: E731
            objects = [[int(row.split(":")[0]), *map(int, row.split(":")[1].split(",")[1:4:2])] for row in rows(fields.get("om", "-"))]
            enemies = [[int(values[0]) - 1, *map(int, values[1:5])] for values in (value.split(",") for key, value in tokens if key == "e")]
            return {"pos": [int(value) for value in fields["p"].split(",")[:3]], "areas": rows(fields["aot"]),
                    "objects": objects, "enemies": enemies}
    return None


def scenario_rooms(rooms: Rooms, scenario: str) -> list[str]:
    """The rooms a scenario's several-runs-a-room passes cover: all of scenario A's, and of scenario B's those whose
    scripts test the scenario's flag, since the others would repeat A."""
    return [room for room, data in rooms.files.items() if len(data) >= 100
            and (scenario in ("a", EX_SCENARIO) or SCENARIO_B_FLAG in room_flags(data, rooms.table))]


def survey(args) -> int:
    """Record each room for four ticks of play with the recorder's `--areas`, from its idle run's warp, and write
    what the original holds there on its first tick to `oracle/re2-sweep-survey.toml`."""
    game = Path(args.game or os.environ.get("ARKLAY_RE2_ROOT") or die("survey needs --game or ARKLAY_RE2_ROOT"))
    # A folder of this survey's own, so that two can share `--out`.
    out = Path(args.out).expanduser().resolve() / "survey" / str(os.getpid())
    (out / "m.d").mkdir(parents=True, exist_ok=True)
    known = read_survey()
    todo = {}
    for scenario in args.scenarios:
        for character in CHARACTERS:
            if scenario == EX_SCENARIO:
                # Extreme Battle's rooms have no idle runs.
                for room, entry in Rooms(game, character, EX_STAGES).entries().items():
                    if args.again or (room, character, scenario) not in known:
                        todo[f"survey_{room.lower()}_{character}_x"] = (room, character, scenario), make_run(room, character, scenario, "idle", entry)
                continue
            covered = scenario_rooms(Rooms(game, character), scenario)
            for batch in expand_batches([f"idle_{scenario}"]):
                for run in read_batch(batch):
                    key = (run["room"], character, scenario)
                    if run_column(run)[0] == character and run["room"] in covered and not run.get("unrecordable") \
                            and (args.again or key not in known):
                        todo[f"survey_{run['room'].lower()}_{character}_{scenario}"] = (key, run)
    # A manifest of its own, in the output folder: the survey's recordings are read once and not kept.
    defaults = re.sub(r"(?m)^(ticks|frames|same_record) = .*\n", "", MANIFEST.read_text())
    (out / "m.toml").write_text(defaults.replace("[defaults]\n", f"[defaults]\nticks = {OFFSET + 4}\nframes = [{OFFSET}, {OFFSET + 3}]\n"))
    lines = []
    for name, (key, run) in todo.items():
        lines += ["[[run]]", f"name = {toml_value(name)}", f"room = {toml_value(run['room'])}"]
        lines += [f"{name} = {toml_value(run[name])}" for name in ("character", "player", "requires") if name in run]
        lines += [f"record = {toml_value(run['record'] + ' --areas')}", ""]
    (out / "m.d" / "survey.toml").write_text("\n".join(lines))
    print(f"{len(todo)} rooms to survey, {args.jobs} at a time", flush=True)
    free = [Path(f"{Path(args.work).expanduser()}-{index + 1}") for index in reversed(range(args.jobs))]
    lock, stopping = threading.Lock(), threading.Event()
    failed = []

    def one(name: str) -> None:
        if stopping.is_set():
            return
        key, run = todo[name]
        with lock:
            work = free.pop()
        try:
            with prefix_lease(work, stopping) as held:
                if not held:
                    return
                command = shlex.split(args.via) + [
                    sys.executable, str(RUNNER), "--manifest", str(out / "m.toml"), "--jobs", "1", "--out", str(out / "out"),
                    "--work", str(work), "--refs", str(out / "refs"), "--game", str(game), "--force", "record", name]
                with open(out / f"{name}.log", "w") as log:
                    proc = start_group(command, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT)
                    started = time.monotonic()
                    while proc.poll() is None and not stopping.is_set() and time.monotonic() - started < args.timeout:
                        time.sleep(0.5)
                    if proc.poll() is None or proc.job:
                        stop_group(proc)
            trace = out / "refs" / name / "ref.trace"
            entry = survey_entry(trace, run["room"]) if proc.returncode == 0 and trace.exists() else None
            with lock:
                if entry is None:
                    failed.append(name)
                else:
                    # Read again under the files' lock: another survey may have written rooms meanwhile.
                    with manifest_lock():
                        write_survey(read_survey() | {key: dict(zip(("room", "character", "scenario"), key)) | entry})
                print(f"{name:28} " + (f"{len(entry['areas'])} areas, {len(entry['enemies'])} enemies" if entry else "FAILED"), flush=True)
            shutil.rmtree(out / "refs" / name, ignore_errors=True)
        finally:
            with lock:
                free.append(work)

    pool = concurrent.futures.ThreadPoolExecutor(args.jobs)
    try:
        list(pool.map(one, todo))
    except BaseException:
        for signum in STOP_SIGNALS:
            signal.signal(signum, signal.SIG_IGN)
        stopping.set()
        pool.shutdown(wait=True, cancel_futures=True)
        raise
    pool.shutdown()
    if not failed:
        shutil.rmtree(out, ignore_errors=True)
    print(f"{len(todo) - len(failed)} surveyed" + (f"; failed: {', '.join(failed)}" if failed else ""))
    return 1 if failed else 0


def area_runs(rooms: Rooms, survey: dict, scenario: str, stage: str, entries: dict[str, dict], skipped: collections.Counter,
              flagged: list[dict] = (), refs: Path | None = None) -> list[dict]:
    """The area pass's runs of one character, scenario and stage: for each area of a room that the player can set
    off, as the survey found the room, one run that stands the player where it does and presses. Then the areas a
    flag adds or changes: for each of the room's flag runs (`flagged`) that has a reference, whose trace holds the
    areas as that flag leaves them, a run under the same flag for each area the survey doesn't have alike."""
    character = rooms.character
    runs = []

    def pressed(room: str, found: dict, rows: list[str], flag: dict | None = None) -> None:
        objects = {slot: (x, z) for slot, x, z in found["objects"]}
        areas = [Area(int(row.partition(":")[0]), bytes.fromhex(row.partition(":")[2]), objects) for row in found["areas"]]
        for area in areas:
            if f"{area.number}:{area.record.hex()}" not in rows:
                continue
            if not area.sat & SAT_PLAYER or area.kind == 0:
                skipped["areas the player doesn't set off"] += 1
                continue
            if not area.known:
                skipped["areas that follow an enemy"] += 1
                continue
            if not area.sized():
                skipped["areas with no size"] += 1
                continue
            # A floor byte with its top bit set is any floor: the one the door leaves the player on.
            level = floor_of(found["pos"][1]) if area.floor & 0x80 else area.floor
            floor = rooms.floor(room, level, [tuple(found["pos"])])
            # The areas that would answer instead: a press goes to the first area that holds the player (an auto
            # one aside), and of those that fire on their own the last is the one the player's `At_sce_no` names.
            press = area.sat & SAT_PRESS
            others = [other for other in areas if other.known and other.sat & SAT_PLAYER and other.sat & SAT_PRESS == press
                      and (other.floor & 0x80 or other.floor == level)
                      and (other.number < area.number and other.kind != 0 if press else other.number > area.number)]
            # The other areas that fire on their own and do something: a start in one has the original fire it
            # on the warp's last tick, before play.
            hazards = [other for other in areas if other is not area and other.known and other.sized() and other.sat & SAT_PLAYER
                       and not other.sat & SAT_PRESS and other.kind != 0 and (other.floor & 0x80 or other.floor == level)]
            place = stand_at(area, floor, others, hazards)
            if place is None:
                skipped["areas no walk reaches"] += 1
                continue
            x, z, turn, how = place
            # The height of the nearest place the game itself stands a body on that floor.
            grounds = [(sx, sy, sz) for sx, sy, sz in [tuple(found["pos"])] + [(sx, sy, sz) for _, sx, sy, sz, _, _ in rooms.inbound(room)]
                       if floor_of(sy) == level]
            y = min(grounds, key=lambda ground: math.hypot(ground[0] - x, ground[2] - z))[1] if grounds else -FLOOR_HEIGHT * level
            x, z = round(x), round(z)
            entry = {"pos": [x, y, z], "angle": turn, "cut": rooms.cut_at(room, x, z, level, entries[room]["cut"]),
                     "how": f"area {area.number}, {area.what()}: {how}"}
            door, walk = area.kind == 1, how.startswith("walk")
            ticks = DOOR_TICKS if door else PASSES_TICKS
            extra = {"area": area.number, "input": "sweep_door.txt" if door else "sweep_walk.txt" if walk else "sweep_press.txt",
                     "input_shift": OFFSET, "ticks": ticks, "frames": [OFFSET, ticks - 1], "frame_stride": SPARSE_STRIDE}
            if flag is None:
                runs.append(make_run(room, character, scenario, "area", entry, f"{area.number:02d}", extra))
                continue
            # The flag run's own flag: the last of its setup's, and of its record's.
            bank, index, *clear = flag["setup"]["flags"][-1]
            entry["how"] += f"; flag {bank}:{index} {'cleared' if clear else 'raised'}"
            run = make_run(room, character, scenario, "area", entry, f"{area.number:02d}_{bank}_{index}", extra)
            run["setup"]["flags"] = run["setup"].get("flags", []) + [[bank, index, *clear]]
            run["record"] += f" --flag {bank}:{index}" + ":0" * bool(clear)
            runs.append(run)

    for room in sorted(room for room in scenario_rooms(rooms, scenario) if room[0] == stage):
        found = survey.get((room, character, scenario))
        if found is None:
            skipped["rooms with no survey"] += 1
            skipped[MISSING].append((room, character))
            continue
        pressed(room, found, found["areas"])
        # An area a flag's branch sets or changes, once: under the first flag that shows it.
        seen = set(found["areas"])
        for flag in flagged:
            trace = (reference_of(flag, refs) / "ref.trace") if refs is not None else None
            if flag["room"] != room or run_column(flag)[0] != character or trace is None or not trace.exists():
                continue
            later = survey_entry(trace, room)
            if later is None:
                continue
            rows = [row for row in later["areas"] if row not in seen]
            seen.update(rows)
            pressed(room, later, rows, flag)
    return runs


def new_game_flags(trace: Path) -> dict[str, str] | None:
    """The fields of a reference's first traced tick, before the warp's load: the new game's flag banks, with what
    the run's record raises."""
    try:
        with open(trace, encoding="utf-8", errors="replace") as handle:
            fields = dict(token.partition("=")[::2] for token in next((line for line in handle if line.startswith("t=")), "").split())
    except OSError:
        return None
    return fields if "room" in fields else None


def flag_up(fields: dict[str, str], bank: int, index: int) -> bool | None:
    """Whether a flag is up in a traced tick's fields; a bank no trace writes counts as clear, and one this trace
    lacks (a reference from before the field) is None."""
    if bank not in TRACED_BANKS:
        return False
    name, words = TRACED_BANKS[bank]
    if name not in fields:
        return None
    try:
        if words:
            return bool(int(fields[name][8 * (index >> 5):8 * (index >> 5) + 8], 16) & 0x80000000 >> (index & 31))
        # A word's bit `0x80000000 >> n` in memory's order (`bank_bit` in scripts/re2-regress.py).
        return bool(bytes.fromhex(fields[name])[4 * (index >> 5) + 3 - ((index & 31) >> 3)] & 0x80 >> (index & 7))
    except (ValueError, IndexError):
        return False


def flag_runs(rooms: Rooms, scenario: str, stage: str, entries: dict[str, dict], refs: Path, skipped: collections.Counter) -> list[dict]:
    """The flag pass's runs of one character, scenario and stage: the room's idle run once for each flag its
    scripts test, with that flag flipped from what the new game holds as the room loads."""
    character = rooms.character
    runs = []
    idle = {run["name"]: run for run in read_batch(f"idle_{scenario}_{stage}")}
    for room in sorted(room for room in scenario_rooms(rooms, scenario) if room[0] == stage):
        name = run_name(room, character, scenario, "idle")
        held = new_game_flags(reference_of(idle.get(name, {"name": name}), refs) / "ref.trace")
        if held is None:
            skipped["rooms with no idle reference to read the new game's flags from"] += 1
            skipped[MISSING].append((room, character))
            continue
        flags = []
        for (bank, index), areas in room_branches(rooms.files[room], rooms.table).items():
            if (bank, index) == SCENARIO_B_FLAG:
                continue
            if bank < 3 and (bank, index) != PARTNER_FLAG:
                skipped["tests of the game's own bits (banks 0 to 2 but the partner's)"] += 1
            elif index < CLEARED_FLAGS.get(bank, 0):
                skipped["tests of a flag cleared before the room's scripts run (5:0 to 5:63, bank 10)"] += 1
            elif areas:
                skipped["flags that only decide which areas the room has"] += 1
            else:
                flags.append((bank, index))
        unread = [flag for flag in flags if flag_up(held, *flag) is None]
        skipped["flags of a bank the idle reference was recorded without"] += len(unread)
        flags = [flag for flag in flags if flag not in unread]
        skipped[f"flags past the first {FLAG_CAP} of a room"] += max(0, len(flags) - FLAG_CAP)
        for bank, index in flags[:FLAG_CAP]:
            up = flag_up(held, bank, index)
            entry = entries[room] | {"how": f"{entries[room]['how']}; flag {bank}:{index} {'cleared' if up else 'raised'}"}
            run = make_run(room, character, scenario, "flag", entry, f"{bank}_{index}",
                           {"ticks": OFFSET + 300, "frames": [OFFSET, OFFSET + 299], "frame_stride": SPARSE_STRIDE})
            run["setup"]["flags"] = run["setup"].get("flags", []) + [[bank, index] + [0] * up]
            run["record"] += f" --flag {bank}:{index}" + ":0" * up + " --areas"
            runs.append(run)
    return runs


def armed_runs(rooms: Rooms, survey: dict, scenario: str, stage: str, entries: dict[str, dict], skipped: collections.Counter) -> list[dict]:
    """The armed pass's runs of one character, scenario and stage: for each room whose first visit has an enemy,
    a run for each of the character's three weapons, the player at the room's entry turned to the nearest enemy,
    aiming and firing on a fixed beat."""
    character = rooms.character
    runs = []
    for room in sorted(room for room in scenario_rooms(rooms, scenario) if room[0] == stage):
        found = survey.get((room, character, scenario))
        if found is None:
            skipped["rooms with no survey"] += 1
            skipped[MISSING].append((room, character))
            continue
        x, y, z = found["pos"]
        enemies = [(ex, ez) for _, ident, ex, _, ez in found["enemies"] if ident in ENEMY_IDS]
        if not enemies:
            skipped["rooms with no enemy"] += 1
            continue
        ex, ez = min(enemies, key=lambda place: math.hypot(place[0] - x, place[1] - z))
        entry = entries[room] | {"angle": turn_to(ex - x, ez - z) if (ex, ez) != (x, z) else entries[room]["angle"]}
        for name, weapon, ammunition, beat in WEAPONS[character]:
            run = make_run(room, character, scenario, "armed", entry | {"how": f"{entry['how']}, turned to the nearest enemy; {name}"}, name,
                           {"input": f"sweep_armed_{beat}.txt", "input_shift": OFFSET, "ticks": ARMED_TICKS,
                            "frames": [OFFSET, ARMED_TICKS - 1], "frame_stride": SPARSE_STRIDE})
            run["setup"] |= {"items": [[0, weapon, 200], [1, ammunition, 60]], "equip": weapon}
            run["record"] += f" --equip {weapon} --give 0:{weapon}:200 --give 1:{ammunition}:60"
            runs.append(run)
    return runs


def own_views(rooms: Rooms, survey: dict, room: str, best: dict[int, tuple]) -> tuple[set[int], int]:
    """The cameras of an Extreme Battle room worth a picture, of those with a place in `best`: all of them are the main
    game's room's, so only as many as it takes to have each enemy and object of the room's own in one. Then how many of
    those things none of them shows. An object at the place of one of the main game's counts as that one, though its
    model may be another."""
    character = rooms.character
    main, found = STAGES[EX_STAGES.index(room[0])] + room[1:], survey[room, character, EX_SCENARIO]
    theirs = survey.get((main, character, "a"), {"objects": [], "enemies": []})
    ground = found["pos"][1]
    things = {("object", x, ground, z) for _, x, z in found["objects"] if (x, z) != (0, 0) and [x, z] not in [row[1:] for row in theirs["objects"]]}
    things |= {("enemy", x, y, z) for _, kind, x, y, z in found["enemies"] if [kind, x, y, z] not in [row[1:] for row in theirs["enemies"]]}
    shown = {}
    for cut, camera in enumerate(cameras(rooms.files[room])):
        if cut in best:
            seen = {thing: camera.sees(*thing[1:]) for thing in things}
            shown[cut] = {thing for thing, at in seen.items() if at and abs(at[0]) < 150 and abs(at[1]) < 110 and at[2] < 3 * PICTURE_DISTANCE}
    picked, left = set(), set(things)
    while left and (cut := max(sorted(shown), key=lambda cut: len(shown[cut] & left), default=None)) is not None and shown[cut] & left:
        picked.add(cut)
        left -= shown[cut]
    return picked, len(left)


def picture_runs(rooms: Rooms, survey: dict, scenario: str, stage: str, entries: dict[str, dict], skipped: collections.Counter,
                 other: Rooms | None = None) -> list[dict]:
    """The picture pass's runs of one character, scenario and stage: for each camera of a room that shows a place a
    walk reaches, a short run with the player there. Of the places the camera's own zones keep, one that another
    camera's zones hand to it, else one in the camera's own quad (its first record, which no code of the game's
    tests), clear of the areas that fire on their own, with the whole body in the picture, near its middle and at a
    middling distance. A room that looks as it does in `other`'s files (the character before) has none. Where the
    room's opening scene would take the view (`PICTURE_SCENES`), the run raises the flag that stops it. Extreme Battle's
    rooms have runs for the cameras `own_views` picks."""
    character = rooms.character
    runs = []
    for room in sorted(room for room in scenario_rooms(rooms, scenario) if room[0] == stage):
        found = survey.get((room, character, scenario))
        if found is None:
            skipped["rooms with no survey"] += 1
            skipped[MISSING].append((room, character))
            continue
        theirs = survey.get((room, other.character, scenario)) if other is not None and scenario != EX_SCENARIO else None
        if theirs is not None and room in other.files and looks(rooms.files[room], found) == looks(other.files[room], theirs):
            skipped[f"rooms that look as {other.character}'s do"] += 1
            continue
        objects = {slot: (x, z) for slot, x, z in found["objects"]}
        areas = [Area(int(row.partition(":")[0]), bytes.fromhex(row.partition(":")[2]), objects) for row in found["areas"]]
        hazards = [area for area in areas if area.known and area.sized() and area.sat & SAT_PLAYER and not area.sat & SAT_PRESS and area.kind != 0]
        grounds = [tuple(found["pos"])] + [(x, y, z) for _, x, y, z, _, _ in rooms.inbound(room)]
        zoned = {zone[2] for zone in rooms.zones(room)}
        views = [(cut, camera) for cut, camera in enumerate(cameras(rooms.files[room])) if cut in zoned]
        quads: dict[int, list[tuple]] = {}
        led: dict[int, set[int]] = {}
        for _, _, source, to, corners in rooms.zones(room):
            if source not in quads:
                quads[source] = corners
            elif source != to:
                led.setdefault(to, set()).add(source)
        best: dict[int, tuple] = {}
        for level in sorted({floor_of(y) for _, y, _ in grounds}):
            floor = rooms.floor(room, level, [tuple(found["pos"])])
            places = [(x, y, z) for x, y, z in grounds if floor_of(y) == level]
            here = [area for area in hazards if area.floor & 0x80 or area.floor == level]
            for ix, iz in sorted(floor.reached):
                if (ix + iz) % 2:
                    continue
                x, z = ix * CELL, iz * CELL
                y = min(places, key=lambda ground: math.hypot(ground[0] - x, ground[2] - z))[1]
                for cut, camera in views:
                    feet = camera.sees(x, y, z)
                    if feet is None:
                        continue
                    far = abs(math.log(feet[2] / PICTURE_DISTANCE))
                    # Too far or too near already, however well it stands in the picture.
                    held, first = best.get(cut), 0 if cut in led else 1
                    if held is not None and held[:3] == (first, 0, False) and held[3] <= far:
                        continue
                    head = camera.sees(x, y - 1600, z)
                    if head is None:
                        continue
                    whole = all(abs(across) < 130 and abs(down) < 110 for across, down, _ in (feet, head))
                    score = (not whole, far + math.hypot(feet[0], (feet[1] + head[1]) / 2) / 160)
                    if held is not None and held[:2] == (first, 0) and held[2:4] <= score:
                        continue
                    if rooms.cut_from(room, cut, x, z, level) != cut:
                        continue
                    tight = not all((ix + dx, iz + dz) in floor.reached for dx, dz in ((1, 0), (-1, 0), (0, 1), (0, -1)))
                    turn = turn_to(camera.origin[0] - x, camera.origin[2] - z)
                    # A place no other camera's zones hand to this one may be behind a wall: no zone leads to a camera
                    # a script picks.
                    if any(rooms.cut_from(room, source, x, z, level) == cut for source in led.get(cut, ())):
                        strange = 0
                    else:
                        strange = 1 if in_quad(quads[cut], x, z) else 2
                    place = (strange, 2 * any(fires(area, x, z, turn) for area in here) + tight, *score, x, y, z, turn)
                    if cut not in best or place < best[cut]:
                        best[cut] = place
        count = rooms.files[room][1]
        skipped["cameras that show no place a walk reaches"] += sum(cut not in best for cut in range(count))
        if scenario == EX_SCENARIO:
            picked, unseen = own_views(rooms, survey, room, best)
            skipped["enemies and objects of the room's own that no camera with a place shows"] += unseen
            skipped["cameras that show the main game's room alone"] += len(best) - len(picked)
            best = {cut: best[cut] for cut in picked}
        for cut, (strange, poor, hidden, _, x, y, z, turn) in sorted(best.items()):
            how = f"camera {cut}"
            if strange:
                how += ", which no zone leads to" + " from here" * (cut in led) + ", outside its own quad" * (strange == 2)
            how += ", in an area that fires on its own" * (poor >= 2) + ", the body partly out of the picture" * hidden
            shown, flag = PICTURE_SCENES.get((room, character), (cut, None))
            quiet = shown != cut
            how += f"; flag {flag[0]}:{flag[1]} raised" if quiet else ""
            entry = {"pos": [x, y, z], "angle": turn, "cut": cut, "how": how}
            run = make_run(room, character, scenario, "picture", entry, f"{cut:02d}" + "_quiet" * quiet,
                           {"ticks": PICTURE_TICKS, "frames": [OFFSET, PICTURE_TICKS - 1], "frame_stride": PICTURE_STRIDE})
            if quiet:
                run["setup"].setdefault("flags", []).append(list(flag))
                run["record"] += f" --flag {flag[0]}:{flag[1]}"
            runs.append(run)
    return runs


@functools.cache
def play_module():
    spec = importlib.util.spec_from_file_location("re2_play", ROOT / "scripts" / "re2_play.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# The play pass: a run's length, and what a place to go after counts for (an enemy's most, a door's least).
PLAY_TICKS = (1500, 3000)
PLAY_WEIGHTS = {"enemy": 6, "object": 3, "item": 3, "event": 2, "message": 1, "door": 1, "water": 2}
# What sets a scene off: a few steps forward, the action key at what stands there and at its question, or an item used
# from the status screen and its messages.
PLAY_STEP = ((75, "up"),)
PLAY_ANSWER = ((2, "action"), (62, ""), (2, "action"), (66, ""), (2, "action"), (30, ""))
PLAY_PLUG = (("use", 84), (36, "action"), (4, ""), (36, "action"), (4, ""), (36, "action"))


class Scene(typing.NamedTuple):
    """A fight that a room's bare warp doesn't start: what it is, the place, the turn and the cut to start from, the flags
    raised and the variables set, the ticks its scene takes before the fight, which the run has on top of its own, the
    steps that start it (`re2_play.Plan.play`), and the items it needs."""

    what: str
    pos: tuple[int, int, int]
    angle: int
    cut: int
    flags: tuple = ()
    variables: tuple = ()
    wait: int = 0
    opening: tuple = ()
    items: tuple = ()


# By room and scenario, and by character where only one has the fight or they start apart. A seed takes its room's six
# times in ten.
PLAY_SCENES = {
    "40A a": Scene("the alligator's corridor", (2000, -1800, -23000), 1128, 10),
    "40A b": Scene("the alligator's corridor", (2000, -1800, -23000), 1128, 10),
    "507 b": Scene("Mr. X's room", (-18500, -14400, -24024), 0, 0, opening=PLAY_ANSWER),
    "509 a": Scene("G2's lift", (8430, 0, -10000), 2048, 2, flags=((4, 99),)),
    "509 b": Scene("G3's shaft", (-3670, 0, -14172), 2048, 0, flags=((4, 99),)),
    "602 b leon": Scene("Mr. X's way in", (-10500, 0, -18500), 3072, 0, flags=((34, 43),), wait=2400, opening=PLAY_STEP),
    "604 b leon": Scene("Mr. X's shutter", (-14000, -18000, -11500), 1024, 3, wait=900, opening=PLAY_STEP),
    "604 b claire": Scene("Mr. X's shutter", (-14000, -18000, -15500), 3072, 6, wait=900, opening=PLAY_STEP),
    "612 b claire": Scene("Mr. X's way in", (-21500, 0, -9500), 3720, 1, flags=((34, 43),), wait=1800, opening=PLAY_STEP),
    "617 a leon": Scene("G4's platform", (-9600, 0, -5400), 0, 0, opening=PLAY_ANSWER),
    "617 a claire": Scene("G4's platform", (-9240, 0, -6360), 3049, 7, opening=PLAY_ANSWER),
    # Its scripts ask nothing of the scenario, so it has runs in A alone, and scenario B is part of the setup.
    "702 a": Scene("the Super Tyrant's lift", (-26400, 0, -26200), 2048, 0, flags=(SCENARIO_B_FLAG, (4, 160)), variables=((35, 300),),
                   wait=400, opening=PLAY_PLUG, items=(84, 85)),
    "704 a": Scene("G5's train", (20066, 0, -23376), 2048, 12, flags=((4, 137),), variables=((35, 300),), wait=1500),
}
# In a plan: the tick of play its scene's opening ends on.
SCENE_OPENED = "# The scene's opening ends on tick"
# `poison_status` is this many words before the script variables, and every poisoning hit writes 5400 there.
POISON_VAR, POISON_TIMER = "-9454:5400", 30


def parked(x: int, y: int, z: int) -> bool:
    """Whether an enemy stands nowhere until a script fetches it: at 32000 either way, or at one number on all three axes
    (20000, -30000)."""
    return x == y == z or 32000 in (abs(x), abs(y), abs(z))


def object_parked(x: int, z: int) -> bool:
    """`parked` for an object, of which the survey has no height: the origin is one more such place."""
    return parked(x, 0, z) or x == z and x in (20000, -30000)


def play_runs(rooms: Rooms, survey: dict, scenario: str, stage: str, entries: dict[str, dict], seeds: range,
              skipped: collections.Counter) -> list[tuple[dict, str]]:
    """The play pass's runs of one character, scenario and stage, each with its input's text: for each room whose
    first visit has an enemy, an object or water, a run for each seed. The seed picks what the run starts with, where
    in the room, for how long, and all of the input."""
    play, character, made = play_module(), rooms.character, []
    for room in sorted(room for room in scenario_rooms(rooms, scenario) if room[0] == stage):
        found = survey.get((room, character, scenario))
        if found is None:
            skipped["rooms with no survey"] += 1
            continue
        objects = {slot: (x, z) for slot, x, z in found["objects"]}
        areas = [Area(int(row.partition(":")[0]), bytes.fromhex(row.partition(":")[2]), objects) for row in found["areas"]]
        # An object at the origin and a parked one or enemy are ones a script moves in later. The room is played all the same.
        enemies = [(x, y, z) for _, ident, x, y, z in found["enemies"] if ident in ENEMY_IDS]
        things = [("enemy", x, z, floor_of(y)) for x, y, z in enemies if not parked(x, y, z)]
        level = floor_of(found["pos"][1])
        things += [("object", x, z, level) for x, z in objects.values() if not object_parked(x, z)]
        things += [("water", *map(round, area.centre()), level if area.floor & 0x80 else area.floor)
                   for area in areas if area.kind == 7 and area.known and area.sized()]
        scene = PLAY_SCENES.get(f"{room} {scenario} {character}") or PLAY_SCENES.get(f"{room} {scenario}")
        if not things and not enemies and scene is None:
            skipped["rooms with no enemy, object or water"] += 1
            continue
        things += [(AREA_KINDS[area.kind], *map(round, area.centre()), level if area.floor & 0x80 else area.floor)
                   for area in areas if AREA_KINDS.get(area.kind) in ("item", "event", "message", "door") and area.known and area.sized()
                   and area.sat & SAT_PLAYER]
        partner = scenario != EX_SCENARIO and (room, character) not in NO_PARTNER and PARTNER_FLAG in room_branches(rooms.files[room], rooms.table)
        for seed in seeds:
            dice = play.Dice(f"{room} {character} {scenario} {seed}")
            gear = play.kit(dice, character)
            entry = dict(entries[room])
            # A stream of its own, so that a room with neither a scene nor a level has the seed's run unchanged.
            side = play.Dice(f"{room} {character} {scenario} {seed} scene")
            if scenario == EX_SCENARIO:
                entry["level"] = side.between(1, 3)
            staged = scene is not None and side.chance(60)
            # A scene can start on another floor than the room's warp.
            start = scene.pos if staged else tuple(found["pos"])
            level = floor_of(start[1])
            floor = rooms.floor(room, level, [start])
            near = [(kind, x, z) for kind, x, z, on in things if on == level]
            if staged:
                entry |= {"pos": list(scene.pos), "angle": scene.angle, "cut": scene.cut, "how": scene.what}
                # A boss is a long fight: a weapon that hurts it, and often more life than the game gives.
                if gear["weapon"][0] == play.KNIFE:
                    gear = play.kit(play.Dice(f"{room} {character} {scenario} {seed} gun"), character, knife=False)
                gear["life"] = side.weighted([(2, gear["life"]), (3, 1000), (2, 2000)])
                play.carry(gear, scene.items)
            elif near and floor.reached and dice.chance(70):
                # Somewhere the room's walks reach, a few steps from one of its things: an enemy more often than not.
                foes = [thing for thing in near if thing[0] == "enemy"]
                first = foes if foes and dice.chance(65) else near
                kind, x, z = dice.weighted([(PLAY_WEIGHTS[kind], (kind, x, z)) for kind, x, z in first])
                far = dice.between(900, 4500)
                around = sorted(floor.reached, key=lambda cell: (abs(math.hypot(cell[0] * CELL - x, cell[1] * CELL - z) - far), cell))
                clear = [cell for cell in around if all(floor.stands((cell[0] + dx) * CELL, (cell[1] + dz) * CELL)
                                                        for dx, dz in ((1, 0), (-1, 0), (0, 1), (0, -1)))][:12] or around[:1]
                cell = dice.pick(clear)
                at = cell[0] * CELL, cell[1] * CELL
                ground = min([tuple(found["pos"])] + [(sx, sy, sz) for _, sx, sy, sz, _, _ in rooms.inbound(room) if floor_of(sy) == level],
                             key=lambda place: math.hypot(place[0] - at[0], place[2] - at[1]))[1]
                angle = dice.below(4096)
                if kind == "enemy" and dice.chance(70):
                    angle = round(math.atan2(at[1] - z, x - at[0]) * 2048 / math.pi) + dice.between(-300, 300) & 0xFFF
                entry |= {"pos": [at[0], ground, at[1]], "angle": angle, "cut": rooms.cut_at(room, *at, level, entry["cut"]),
                          "how": f"{round(math.hypot(at[0] - x, at[1] - z))} from the {kind} at {x}, {z}"}
            ticks = OFFSET + dice.between(*PLAY_TICKS) + (scene.wait if staged else 0)
            name = run_name(room, character, scenario, "play", str(seed))
            weapon = f"weapon 0x{gear['weapon'][0]:02X}"
            how = [entry["how"]] + [f"level {entry.get('level')}"] * ("level" in entry) + [gear["difficulty"], weapon, f"life {gear['life']}"] + ["poisoned"] * gear["poison"]
            with_partner = partner and dice.chance(40)
            run = make_run(room, character, scenario, "play", entry | {"how": ", ".join(how + ["the partner's flag"] * with_partner)}, str(seed),
                           {"input": f"{name}.txt", "input_shift": OFFSET, "ticks": ticks, "frames": [OFFSET, ticks - 1], "frame_stride": SPARSE_STRIDE})
            items = [[slot, *row] for slot, row in enumerate(play.inventory(gear["items"]))]
            run["setup"] |= {"health": gear["life"] - gear["poison"], "rnd": gear["rnd"], "items": [[slot, item, count] for slot, item, count, _ in items],
                             "equip": gear["handgun"][0]}
            run["record"] += f" --life {gear['life']} --rnd {gear['rnd']} --equip-load {gear['handgun'][0]}"
            run["record"] += "".join(f" --give {slot}:{item}:{count}" + f":{mark}" * bool(mark) for slot, item, count, mark in items)
            if staged:
                run["setup"]["flags"] = run["setup"].get("flags", []) + [list(flag) for flag in scene.flags]
                run["setup"]["vars"] = run["setup"].get("vars", []) + [list(row) for row in scene.variables]
                run["record"] += "".join(f" --flag {bank}:{index}" for bank, index in scene.flags)
                run["record"] += "".join(f" --var {index}:{value}" for index, value in scene.variables)
            if gear["poison"]:
                run["setup"]["poison"] = POISON_TIMER
                run["record"] += f" --var={POISON_VAR}"
            if with_partner:
                run["setup"]["flags"] = run["setup"].get("flags", []) + [list(PARTNER_FLAG)]
                run["record"] += " --flag {}:{}".format(*PARTNER_FLAG)
            if gear["difficulty"] != "normal":
                run["difficulty"] = gear["difficulty"]
            x, _, z = entry["pos"]
            plan = play.Plan(dice, floor, (x, z, entry["angle"]), gear, [(PLAY_WEIGHTS[kind], kind, tx, tz) for kind, tx, tz in near], ticks - OFFSET)
            steps = plan.play(scene.opening if staged else ())
            text = "\n".join([f"# Generated by scripts/re2-sweep.py: the room sweep's play pass (oracle/re2.md, \"The room sweep\"), seed {seed}.",
                              *[f"{SCENE_OPENED} {plan.opened}"] * staged, *play.input_lines(steps, OFFSET, ticks)]) + "\n"
            made.append((run, text))
    return made


def armed_text(beat: int) -> str:
    """The armed pass's input for a weapon that fires every `beat` ticks: from the tenth tick of play, aim held and
    the trigger pulled for the last five ticks of each beat; every 120 ticks the gun is lowered for four, since a
    raised gun stays on its target and auto-aim takes the nearest enemy only as it is raised."""
    lines = [f"# Generated by scripts/re2-sweep.py: the room sweep's armed pass (oracle/re2.md, \"The room sweep\"): aim held, a shot",
             f"# every {beat} ticks, the gun lowered and raised again every 120."]
    last = ""
    for tick in range(OFFSET + 10, ARMED_TICKS - 2):
        phase = (tick - OFFSET - 10) % 120
        buttons = "" if phase < 4 else "aim fire" if phase % beat >= beat - 5 else "aim"
        if buttons != last:
            lines.append(f"{tick} {buttons}".rstrip())
            last = buttons
    return "\n".join(lines + [f"{ARMED_TICKS - 2}"]) + "\n"


# In a pass's skip counts: the rooms that couldn't be generated for want of the survey or a reference, whose
# runs a `generate` leaves as they are.
MISSING = "kept"


def recorded(refs: Path, run: dict, held: contextlib.ExitStack) -> bool:
    """Whether a run has a reference, or a recording of one under way. Asked before a run is replaced or dropped,
    under the runner's own lock on the reference, which `held` keeps until the manifest is written: a recording
    can't start on the old run meanwhile. (A runner that had read the old run before then records it all the
    same; its reference says another `record` than the run's, and `same_record` has it refused.) What a failed
    recording left beside the reference (`<name>.recording`) is no reference."""
    found = False
    # The one its `ref` names and its own name's: the run made in its place would be on that one.
    for dest in sorted({reference_of(run, refs), refs / run["name"]}):
        try:
            held.enter_context(runner().reference_lock(dest))
        except ValueError:
            return True
        except OSError:
            # No folder to lock in: no reference either.
            return False
        found |= dest.exists() or dest.with_name(dest.name + ".replaced").exists()
    return found


def use_scratch(folder: Path) -> None:
    """Work on a manifest of its own under `folder` in place of the repository's: the play pass's many seeds, of which
    `keep` brings over the few worth holding on to."""
    global MANIFEST, FOLDER
    head = MANIFEST.read_text(encoding="utf-8")
    MANIFEST, FOLDER = folder / MANIFEST.name, folder / FOLDER.name
    FOLDER.mkdir(parents=True, exist_ok=True)
    (folder / "inputs").mkdir(exist_ok=True)
    if not MANIFEST.exists() or MANIFEST.read_text(encoding="utf-8") != head:
        MANIFEST.write_text(head, encoding="utf-8", newline="\n")


CHASED = "played by scripts/re2_play.lua"


def chase(args) -> int:
    """Play runs of the play pass in arklay with a player that sees the game (scripts/re2_play.lua) and write the
    buttons it pressed as their inputs, in place of the plans it started from. A run so played already is left."""
    if not args.scratch:
        die("chase rewrites a scratch manifest's inputs: re2-sweep.py --scratch DIR chase --out DIR play")
    regress, play, out = runner(), play_module(), Path(args.out).expanduser().resolve()
    out.mkdir(parents=True, exist_ok=True)
    args.arklay, args.pack = Path(args.arklay or regress.DEFAULT_ARKLAY).expanduser().resolve(), None
    runs = [run for run in selected_runs(args.names) if CHASED not in (INPUTS / run["input"]).read_text().partition("\n")[0]]
    if any("weapon 0x" not in run["entry"] for run in runs):
        die("only the play pass's runs are chased")
    sources = regress.snapshot_scripts(out)
    os.environ[regress.SOURCES_ENV] = str(sources)
    converter = regress.converter_id(args.arklay, regress.binary_build(args.arklay))
    pack, _ = regress.ensure_pack(args, out, converter, regress.pack_stamp(converter, sources), regress.cache_root(args))
    failed = 0
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for name, error in pool.map(lambda run: chase_run(run, args.arklay, pack, out, regress, play), runs):
            failed += error is not None
            print(f"{name:34} {error or 'played'}", flush=True)
    print(f"{len(runs) - failed} played, {failed} failed")
    return 1 if failed else 0


def chase_run(run: dict, arklay: Path, pack: Path, out: Path, regress, play) -> tuple[str, str | None]:
    """`chase`'s for one run: its name, and what went wrong if anything did."""
    name, source = run["name"], INPUTS / run["input"]
    text = source.read_text()
    whole = {"character": 0, "player": 0, "sound": False, "ref": name} | run
    setup, planned, missing = regress.run_inputs(whole, out, name)
    if missing:
        return name, f"{missing} is missing"
    # The refs folder is asked for a reference's `rk` words, of which a run to be recorded has none.
    script = regress.driver_lua(whole, {"pack": pack, "refs": out}, "game", run["ticks"] - OFFSET, out / f"{name}.ark.trace", planned, setup,
                                out / f"{name}.saves", None, None)
    weapon = int(re.search(r"weapon 0x(..)", run["entry"])[1], 16)
    beat, pull = next(row[3:] for row in play.WEAPONS["claire" if whole["character"] else "leon"] if row[0] == weapon)
    script = script.removesuffix(regress.DRIVER_LOOP) + "".join(
        f"local {key} = {value}\n" for key, value in (("SEED", zlib.crc32(name.encode()) & 0x7FFFFFFF), ("FROM", equipped_at(text)),
                                                      ("PULL", pull), ("BEAT", beat)))
    driver, log = out / f"{name}.driver.lua", out / f"{name}.log"
    driver.write_text(script + PLAYER.read_text(encoding="utf-8"), encoding="utf-8", newline="\n")
    with open(log, "w") as handle:
        try:
            done = subprocess.run([str(arklay), "script", "--headless", str(driver)], cwd=ROOT, stdout=handle, stderr=subprocess.STDOUT,
                                  timeout=600, check=False).returncode
        except subprocess.TimeoutExpired:
            done = "no end in 600 s"
    pads = [line.split()[1:] for line in log.read_text(errors="replace").splitlines() if line.startswith("pad ")]
    if done or not pads:
        return name, f"failed ({done}): see {log}"
    source.write_text(chased_input(text, pads), newline="\n")
    return name, None


def equipped_at(text: str) -> int:
    """The tick of play from which the player may leave a plan: past a scene's opening, which the plan names, or the status
    screen it opens with to take its weapon, whose fifth cancel is its last."""
    if opened := re.search(rf"^{SCENE_OPENED} (\d+)$", text, re.M):
        return int(opened[1])
    lines = [line.split() for line in text.splitlines() if line and not line.startswith("#")]
    if not lines or "start" not in lines[0][1:]:
        return 0
    return [int(line[0]) for line in lines if "cancel" in line[1:]][:5][-1] - OFFSET + 20


def chased_input(text: str, pads: list[list[str]]) -> str:
    """The input file of the buttons a player pressed in place of the plan `text`: a row for each tick of play they
    changed on."""
    head = text.partition("\n")[0].removesuffix(".")
    return "\n".join([f"{head}, {CHASED}.", *(" ".join([str(int(tick) + OFFSET), *buttons]) for tick, *buttons in pads)]) + "\n"


def generate_play(args) -> int:
    """Write the play pass's runs for `--seeds`, and their inputs, into the scratch manifest. A run it holds stays."""
    if not args.scratch:
        die("the play pass is generated into a manifest of its own: re2-sweep.py --scratch DIR generate --seeds 0:4 play")
    game = Path(args.game or os.environ.get("ARKLAY_RE2_ROOT") or die("generate needs --game or ARKLAY_RE2_ROOT"))
    first, _, last = args.seeds.partition(":")
    seeds = range(int(first), int(last or int(first) + 1))
    files = {stages: {character: Rooms(game, character, stages) for character in CHARACTERS} for stages in (STAGES, EX_STAGES)}
    survey = read_survey()
    for batch in expand_batches(args.batches):
        _, scenario, stage = batch.split("_")
        rooms = files[EX_STAGES if scenario == EX_SCENARIO else STAGES]
        entries = {character: rooms[character].entries() for character in CHARACTERS}
        skipped: collections.Counter = collections.Counter()
        with manifest_lock():
            runs = {run["name"]: run for run in read_batch(batch)}
            held = len(runs)
            for character in CHARACTERS:
                for run, text in play_runs(rooms[character], survey, scenario, stage, entries[character], seeds, skipped):
                    if run["name"] not in runs:
                        path = FOLDER.parent / "inputs" / run["input"]
                        path.write_text(text, newline="\n")
                        runs[run["name"]] = run | {"input": path.as_posix()}
            write_batch(batch, sorted(runs.values(), key=lambda run: (run["room"], run["name"])))
        print(f"{batch}: {len(runs)} runs ({len(runs) - held} new)" + "".join(f"; {count} {what}" for what, count in sorted(skipped.items())))
    return 0


def keep(args) -> int:
    """Bring runs of the scratch manifest into the repository's, each with its input and its result."""
    if not args.scratch:
        die("keep takes the runs of a --scratch manifest")
    global MANIFEST, FOLDER
    runs = selected_runs(args.names)
    MANIFEST, FOLDER = ROOT / "oracle" / MANIFEST.name, ROOT / "oracle" / FOLDER.name
    known = {run["name"] for batch in batch_names() for run in read_batch(batch)}
    if held := [run["name"] for run in runs if run["name"] in known]:
        die(f"the repository's manifest holds these already: {', '.join(held)}")
    for run in runs:
        source = Path(run["input"])
        shutil.copyfile(source, INPUTS / source.name)
        _, _, _, scenario, sweep = run["name"].split("_")[:5]
        batch = f"{sweep}_{scenario}_{run['room'][0]}"
        with manifest_lock():
            held = {kept["name"]: kept for kept in read_batch(batch)} | {run["name"]: run | {"input": source.name}}
            write_batch(batch, sorted(held.values(), key=lambda kept: (kept["room"], kept["name"])))
    print(f"{len(runs)} runs kept (their references are still the scratch folder's: copy them to the references folder)")
    return 0


def generate(args) -> int:
    if any(batch.startswith("play") for batch in args.batches):
        if not all(batch.startswith("play") for batch in args.batches):
            die("the play pass is generated on its own, into a --scratch manifest")
        return generate_play(args)
    if args.scratch:
        die("only the play pass is generated into a --scratch manifest")
    game = Path(args.game or os.environ.get("ARKLAY_RE2_ROOT") or die("generate needs --game or ARKLAY_RE2_ROOT"))
    refs = refs_dir(args)
    files = {stages: {character: Rooms(game, character, stages) for character in CHARACTERS} for stages in (STAGES, EX_STAGES)}
    survey = read_survey()
    FOLDER.mkdir(exist_ok=True)
    # A reference holds its input's checksum: the same bytes on every system.
    (INPUTS / PROBE_INPUT).write_text(probe_text(), newline="\n")
    for name, presses in AREA_INPUTS.items():
        (INPUTS / name).write_text(input_text(name, presses), newline="\n")
    for beat in sorted({beat for weapons in WEAPONS.values() for *_, beat in weapons}):
        (INPUTS / f"sweep_armed_{beat}.txt").write_text(armed_text(beat), newline="\n")
    for batch in expand_batches(args.batches):
        sweep, scenario, stage = batch.split("_")
        rooms = files[EX_STAGES if scenario == EX_SCENARIO else STAGES]
        entries = {character: rooms[character].entries() for character in CHARACTERS}
        skipped: collections.Counter = collections.Counter()
        skipped[MISSING] = []
        made = []
        if sweep in SINGLE:
            for room in sorted({room for found in entries.values() for room in found if room[0] == stage}):
                made += [make_run(room, character, scenario, sweep, entries[character][room]) for character in CHARACTERS if room in entries[character]]
        else:
            for character in CHARACTERS:
                if sweep == "area":
                    made += area_runs(rooms[character], survey, scenario, stage, entries[character], skipped,
                                      read_batch(f"flag_{scenario}_{stage}"), refs)
                elif sweep == "flag":
                    made += flag_runs(rooms[character], scenario, stage, entries[character], refs, skipped)
                elif sweep == "picture":
                    if scenario == EX_SCENARIO:
                        # One character's: the other's files have the same rooms, but for two rooms' object models.
                        made += picture_runs(rooms[character], survey, scenario, stage, entries[character], skipped) if character == "leon" else []
                        continue
                    made += picture_runs(rooms[character], survey, scenario, stage, entries[character], skipped,
                                         rooms["leon"] if character == "claire" else None)
                else:
                    made += armed_runs(rooms[character], survey, scenario, stage, entries[character], skipped)
            made.sort(key=lambda run: (run["room"], run["name"]))
        # Held from the read: a `record` that marks a run meanwhile isn't written over.
        with manifest_lock(), contextlib.ExitStack() as held:
            before = {run["name"]: run for run in read_batch(batch)}
            runs = []
            for run in made:
                old = before.get(run["name"])
                if old is not None:
                    # A recorded run's entry is its reference's, never moved under it. The entry is the `record`
                    # arguments: the setup's place is the reference's once `judge` has seen it.
                    same = all(old.get(key) == run.get(key) for key in ("record", "input", "ticks"))
                    if not same and (not args.force or recorded(refs, old, held)):
                        # A reference is never replaced, and the run's name is its reference's, with its `ref`'s beside it.
                        print(f"{run['name']}: the room files now give another entry; the run's is kept ("
                              + (f"it has a reference, {' or '.join(str(path) for path in sorted({reference_of(old, refs), refs / old['name']}))}, recorded from the old one: only once "
                                 "that is removed, here and wherever it was sent, does --force replace the run"
                                 if args.force else "--force replaces it and drops its result") + ")")
                        run = old
                    elif same:
                        run |= {key: old[key] for key in ("setup", "ref", *RESULT_KEYS) if key in old}
                runs.append(run)
            # A run the room no longer gives stays while it has a reference.
            # So does one of a room this `generate` had nothing to make runs from.
            missing = set(skipped.pop(MISSING))
            names = {run["name"] for run in runs}
            runs += [old for name, old in before.items()
                     if name not in names and ((old["room"], run_column(old)[0]) in missing or recorded(refs, old, held))]
            if sweep not in SINGLE:
                runs.sort(key=lambda run: (run["room"], run["name"]))
            write_batch(batch, runs)
        print(f"{batch}: {len(runs)} runs ({len(runs) - len(before.keys() & {run['name'] for run in runs})} new)"
              + "".join(f"; {count} {what}" for what, count in sorted(skipped.items())))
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


def reference_of(run: dict, refs: Path) -> Path:
    """A run's reference: its own name's, or the one its `ref` names. A reference is never replaced, so one recorded
    again for a field its first recording didn't write yet is another beside it."""
    return refs / run.get("ref", run["name"])


def reference_state(run: dict, refs: Path) -> str | None:
    """None for a run with no reference, "ok" for one whose reference was recorded with the run's own `record`
    arguments and input, else what it was recorded with (the runner's `same_record` check): a run must not be
    judged against the recording of another entry."""
    folder = reference_of(run, refs)
    if not (folder / "ref.trace").exists():
        return None
    return runner().reference_setup(manifest_defaults() | run, folder) or "ok"


def reference_whole(run: dict, refs: Path) -> bool:
    """Whether a reference's trace ends with the run's last tick, on a whole line: a copy cut short would be
    judged as an arklay that differs or stops there."""
    last = manifest_defaults()["ticks"] if "ticks" not in run else run["ticks"]
    with open(reference_of(run, refs) / "ref.trace", "rb") as handle:
        handle.seek(0, os.SEEK_END)
        handle.seek(max(0, handle.tell() - 262144))
        tail = handle.read()
    lines = tail.splitlines(keepends=True)
    if not lines or not lines[-1].endswith(b"\n"):
        return False
    # A play run that `end_plays` ended has the rest of its recording after its last tick.
    end = re.match(rb"t=(\d+) ", lines[-1])
    return end is not None and (int(end[1]) >= last - 1 if "_play_" in run["name"] else int(end[1]) == last - 1)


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


class WindowsJob:
    """A job object with `proc` in it, and so every process it starts from then on: Windows keeps no groups, and a
    tree by its parents' numbers can take in a stranger whose parent's number has been used again. Closing the job, or
    this process's end, ends what is left in it."""

    KILL_ON_CLOSE = 0x2000
    EXTENDED_LIMITS = 9

    def __init__(self, proc: subprocess.Popen) -> None:
        self.kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        self.kernel32.CreateJobObjectW.restype = wintypes.HANDLE
        self.kernel32.CreateJobObjectW.argtypes = (wintypes.LPVOID, wintypes.LPCWSTR)
        self.kernel32.SetInformationJobObject.argtypes = (wintypes.HANDLE, ctypes.c_int, wintypes.LPVOID, wintypes.DWORD)
        self.kernel32.AssignProcessToJobObject.argtypes = (wintypes.HANDLE, wintypes.HANDLE)
        self.kernel32.CloseHandle.argtypes = (wintypes.HANDLE,)
        self.handle = self.kernel32.CreateJobObjectW(None, None)
        # JOBOBJECT_EXTENDED_LIMIT_INFORMATION, whose `LimitFlags` follows two 64-bit times.
        limits = ctypes.create_string_buffer(144 if ctypes.sizeof(ctypes.c_void_p) == 8 else 112)
        struct.pack_into("<I", limits, 16, self.KILL_ON_CLOSE)
        if not self.handle or not self.kernel32.SetInformationJobObject(self.handle, self.EXTENDED_LIMITS, limits, len(limits)) \
                or not self.kernel32.AssignProcessToJobObject(self.handle, int(proc._handle)):
            error = ctypes.WinError(ctypes.get_last_error())
            self.close()
            if proc.poll() is None:
                proc.kill()
                raise error

    def close(self) -> None:
        if self.handle:
            self.kernel32.CloseHandle(self.handle)
        self.handle = None


def start_group(command: list[str], **options) -> subprocess.Popen:
    """A process in a group of its own (on Windows a job, `proc.job`), which `stop_group` ends whole."""
    proc = subprocess.Popen(command, start_new_session=True, **options)
    proc.job = None if hasattr(os, "killpg") else WindowsJob(proc)
    return proc


def stop_group(proc: subprocess.Popen, grace: float = 30.0) -> None:
    """End a recording: Ctrl-C to its process group, so that the recorder stops Wine and its display, then a kill
    for what is left of the group once the grace is spent. The group, not its leader, is waited for: a `--via`
    wrapper can exit before the recorder it started."""
    if not hasattr(os, "killpg"):
        # The call, the runner's recorder and its game.
        proc.job.close()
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
        attempt = Attempt(self.refs / (run.get("ref", run["name"]) + ".recording"))
        alone = self.out / f"{run['name']}.record.toml"
        alone.write_text(record_text(run), encoding="utf-8")
        command = shlex.split(args.via) + [
            sys.executable, str(RUNNER), "--manifest", str(alone), "--jobs", "1", "--out", str(self.out),
            "--work", str(work), "--refs", str(self.refs), *(["--game", args.game] if args.game else []),
            *(["--no-frames"] if args.no_frames else []), "record", run["name"]]
        started = time.monotonic()
        stalled = None
        with open(log, "w") as handle:
            if self.stopping.is_set():
                return "failed", "stopped"
            proc = start_group(command, cwd=ROOT, stdout=handle, stderr=subprocess.STDOUT)
            try:
                # A recording is hung when it has written nothing for `--timeout` seconds, however long it has run:
                # a busy machine slows a record without stopping its ticks.
                seen, since = attempt.progress(), time.monotonic()
                while proc.poll() is None and not self.stopping.is_set():
                    time.sleep(0.2)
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
                if proc.poll() is None or group_alive(proc.pid) or proc.job:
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
            return "unrecordable", f"the warp doesn't leave the player in the room: at tick {tick} the original is in room {traced_room(room, run['room'])}"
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
                    (self.out / f"{name}.record.toml").unlink(missing_ok=True)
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
    if fcntl is None:
        with windows_lock(Path(f"{work}.lease"), stopping) as held:
            yield held
        return
    with open(f"{work}.lease", "w") as handle:
        held = False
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

    The player's place and turn are not handed over: they stay the warp's, the door's place. On the last tick
    before play (`OFFSET - 1`) the original already makes a pass over the room, which pushes the player out of
    what the door's place stands in (room 102's: 270 units west, and 3 more on the first tick of play) and runs
    the areas the player stands in (a damage area hits there). arklay's start makes that pass itself as its
    first tick begins (oracle/re2.md, "Ticks and input"), from the door's place as the original does, so a setup
    that gave it the place after the pass would have it pushed, and hit, twice. The cut stays the door record's:
    where the original shows another by then, a script of the room's has set it (room 200's entry scene, cut
    11), and arklay's does too.

    Each enemy work's `Dest` (`zd`) and speeds (`zm`'s last three) are those of two ticks before play: the room is
    loaded by then, and the tick before play is already a pass over the room's enemies (a zombie's `Root_ck`
    writes its `Dest` there). Neither is set as an enemy is placed: the work starts as whatever lay at `Mem_top`,
    which after a warp is what the new game's room 100 and the way from it left there. arklay follows that memory
    from a new game's rooms, but its run starts in the room, so the setup hands it over (`set_re2_enemy_dest`,
    `set_re2_enemy_speed`). What a door on from there loads is placed over that same memory, so its works' are handed
    over too, under the room's name, as the first tick of its load that shows them has them. But a run that comes
    back to a room finds what its own works left there, which arklay's must leave too: a slot that holds what it held
    as the player left, or a work put where one of the run's was, is handed nothing (`Placements`)."""
    room = "{}:{}".format(stage_number(run["room"]), int(run["room"][1:], 16))
    setup: dict = {}
    arrived = False
    shown, entered, left, before, lives, loaded = "none", 0, {}, {}, set(), set()
    works = Placements(run["room"])
    start: dict[str, tuple] = {}  # the works the warp's load placed (`wm`: id, address, bytes), by slot
    with open(trace, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            fields = dict(token.partition("=")[::2] for token in line.split(" "))
            tick = fields.get("t")
            if (tick or "").isdigit() and int(tick) >= run.get("ticks", math.inf):
                break  # past a play run's game over
            if tick == str(OFFSET - 2) and fields.get("room") == room:
                start |= traced_works(fields)
                works.enter()
                for slot, work in start.items():
                    works.put(slot, *work)
                works.load(fields)
            # The `Life` of an enemy whose init doesn't set it is the work's memory too, in the run's room and in
            # one a door leads on to from it: as the reference first shows it there.
            arrived = arrived or (tick is not None and tick.isdigit() and int(tick) >= OFFSET - 2 and fields.get("room") == room)
            now = traced_room(fields.get("room"), run["room"])
            if now not in ("none", shown):
                # The room's number changes ahead of its works: until they do, they are the last room's.
                if arrived:
                    works.leave(shown, before)
                shown, entered, left = now, int(tick or 0), before
                works.enter()
            last_zm = before.get("zm") or "-"
            before = {field: fields.get(field) for field in ("zm", "zd", "em", "es")}
            if "wm" in fields and now != "none":
                for slot, work in traced_works(fields).items():
                    if arrived and int(tick) > OFFSET - 2:
                        # A load's, or a work an enemy made in play: each is the next placed in its slot, in turn.
                        works.put(slot, *work, room=now)
                    elif fields.get("room") == room:
                        # What the warp's load placed: the last work a slot showed before play.
                        start[slot] = work
            if arrived and now != "none":
                # A scene character's `D_life_u` (`em`: enemy slot 0, `es`: the partner's work, slot 32) is such
                # memory too, but for the five ids whose inits clear it (and which clear what a setup gives). So the first tick that shows
                # one in a slot has it, whether the room's load placed it or an event later.
                for field, slot in (("em", 0), ("es", 32)):
                    values = (fields.get(field) or "").split(",")
                    if len(values) > 12 and values[12].isdigit() and (now, slot) not in lives and before[field] != left.get(field):
                        lives.add((now, slot))
                        if int(values[12]):
                            setup.setdefault("enemy_life_u", []).append([slot if now == run["room"] else f"{now}:{slot}", int(values[12])])
                rows = fields.get("zm", "-")
                # Once a visit: a run that comes back to a room is handed over what each load of it was put on.
                if entered >= OFFSET and entered not in loaded and int(tick) < entered + LOAD_TICKS and rows not in ("-", left.get("zm")):
                    loaded.add(entered)
                    works.load(fields, room=now)
                    for slot, turn in vine_turns(rows):
                        setup.setdefault("enemy_var", []).append([f"{now}:{slot}", VINE_YAW, turn])
            if arrived and now == run["room"] and tick == str(OFFSET):
                # A vine the start's last load pass grew has not moved yet either (room 60B's script, 7:21). One in a
                # slot below its ivy's is placed before the ivy's own first move, so from the ivy of the tick before.
                for slot, turn in vine_turns(fields.get("zm", "-"), last_zm):
                    setup.setdefault("enemy_var", []).append([f"{now}:{slot}", VINE_YAW, turn])
            if arrived and now != "none" and "zm=" in line:
                for row in fields.get("zm", "-").split(";"):
                    slot, _, values = row.partition(":")
                    values = values.split(",")
                    if len(values) >= 14 and values[0].isdigit() and int(values[0]) in LIFE_VARS:
                        pair = f"{now}:{slot}"
                        if all(pair != seen for seen, _, _ in setup.get("enemy_var", [])):
                            setup.setdefault("enemy_var", []).append([pair, LIFE_VARS[int(values[0])], int(values[13])])
    for key, rows in works.given().items():
        setup.setdefault(key, []).extend(rows)
    # What `kara_rootck2`'s frame held where a route search with no route reads it: the session's stack, which
    # the recorder writes on each tick such a search runs (`rk`). One recorded before it did hands over none.
    words = runner().route_words(trace)
    if words:
        setup["root_stack"] = words
    return setup


class Placements:
    """The works a run's rooms are given, in turn, and what the memory under each held. A setup's values wait by room and
    slot for the next work placed there that takes them, whichever it is, so a later work's are handed over only where
    each before it in the slot is given its own, a 0 too."""

    def __init__(self, room: str) -> None:
        self.start, self.placed = room, []
        self.now: dict[str, dict] = {}  # the room's works, by slot
        self.held: set[int] = set()  # where the works since the room's load are
        self.ours: set[int] = set()  # and those of the run's rooms before it
        self.gone: dict[str, dict[str, tuple]] = {}  # each left room's last `zm` row, `Dest` and speeds, by slot
        self.left: dict[int, tuple] = {}  # and those of each work whose address the recorder gave

    def enter(self) -> None:
        self.ours |= self.held
        self.now, self.held = {}, set()

    def leave(self, room: str, fields: dict) -> None:
        if fields.get("zm") not in (None, "-"):
            self.gone[room] = rows = work_rows(fields)
            self.left |= {self.now[slot]["at"]: row for slot, row in rows.items() if "at" in self.now.get(slot, {})}

    def new(self, room: str | None, slot: str) -> dict:
        work = {"pair": int(slot) if room is None else f"{room}:{slot}", "room": room or self.start, "slot": slot}
        self.placed.append(work)
        self.now[slot] = work
        return work

    def put(self, slot: str, kind: int, address: int, data: bytes, room: str | None = None) -> None:
        """A work the recorder's `wm` shows. `Set_enemy_work` may take back a dead one of the room's, which keeps its
        own and takes nothing a setup gives."""
        if address not in self.held:
            self.held.add(address)
            work = self.new(room, slot)
            work["at"] = address
            work["ours"] = any(abs(address - other) < len(data) for other in self.ours)
            if not work["ours"]:
                work["vars"] = work_memory(kind, data)

    def load(self, fields: dict, room: str | None = None) -> None:
        """What a load's first tick shows of the works it placed. One on a place the run's own works had is told by
        its address, whichever slot had it (a reference without `wm`: by the slot), and is given only what another
        write has put there since; one that lies across such a place, nothing."""
        gone = self.gone.get(room or self.start, {})
        for slot, (values, dest, speed) in work_rows(fields).items():
            work = self.now.get(slot) or self.new(room, slot)
            last = self.left.get(work["at"]) if "at" in work else gone.get(slot)
            if last is None and work.get("ours"):
                continue
            if last is None or last[1] != dest:
                work["dest"] = dest
            if last is None or last[2] != speed:
                work["speed"] = speed
            if last is None:
                work["vars"] = work.get("vars", []) + clip_memory(values)

    def given(self) -> dict[str, list]:
        """The setup's `enemy_dest`, `enemy_speed` and `enemy_var`."""
        setup: dict[str, list] = {"enemy_dest": [], "enemy_speed": [], "enemy_var": []}
        rows, short = [], set()
        for work in self.placed:
            pair = work["room"], work["slot"]
            given = dict(work.get("vars", []))
            for key in ("dest", "speed"):
                if work.get(key) is None:
                    short.add((pair, key))
                elif (pair, key) not in short:
                    setup["enemy_" + key].append([work["pair"], *work[key]])
            # (A work before this one in the slot that isn't given this variable would take it.)
            rows += [(pair, index, value) for index, value in given.items() if (pair, index) not in short]
            short |= {(pair, index) for index in range(64) if index not in given}
        for at, (pair, index, value) in enumerate(rows):
            # 0 is what a work given nothing starts with: said only where the slot's next would be taken for it.
            if value or any(later[:2] == (pair, index) and later[2] for later in rows[at + 1:]):
                setup["enemy_var"].append(["{}:{}".format(*pair), index, value])
        return {key: rows for key, rows in setup.items() if rows}


def traced_works(fields: dict) -> dict[str, tuple[int, int, bytes]]:
    """The works a traced tick shows first (`wm`), by slot: the id, the address and the bytes."""
    split = (row.partition(":")[::2] for row in fields.get("wm", "").split(";") if ":" in row)
    works = ((slot, values.split(",")) for slot, values in split)
    return {slot: (int(ident), int(address, 16), bytes.fromhex(data)) for slot, (ident, address, data) in works}


def work_rows(fields: dict) -> dict[str, tuple[list[str], list[int] | None, list[int] | None]]:
    """A traced tick's enemies by slot: the `zm` row, `Dest` (`zd`) and the speeds (`zm`'s last three)."""
    dests = dict(row.partition(":")[::2] for row in (fields.get("zd") or "-").split(";") if ":" in row)
    rows = {}
    for row in (fields.get("zm") or "-").split(";"):
        slot, _, values = row.partition(":")
        if values:
            values = values.split(",")
            rows[slot] = (values, [*map(int, dests[slot].split(","))] if slot in dests else None,
                          [*map(int, values[14:17])] if len(values) >= 17 else None)
    return rows


def clip_memory(values: list[str]) -> list[tuple[int, int]]:
    """The script variables that give an enemy's first clip its memory, from its `zm` row on a load's tick: an eating
    dog (`Em_20`, `Type` 5) and room 603's arm (`Em_2C`) play clip 0 from the `Move_cnt` and `Hokan_flg` their work's
    memory held, which their init has moved on by one, and the arm keeps its `Life` too. A count of 0 there is a clip
    that came round, which doesn't say from where: it is handed over as 0."""
    if len(values) < 14:
        return []
    kind, count, blend, form, life = (int(values[index]) for index in (0, 10, 11, 12, 13))
    if not (kind == 0x2C or (kind == 0x20 and form & 0xFF == 5)):
        return []
    index = 1 if kind == 0x2C else 25
    return ([(0, life)] if kind == 0x2C else []) + [(index, max(count - 1, 0)), (index + 1, blend + 1 if blend else 0)]


def work_memory(kind: int, work: bytes) -> list[tuple[int, int]]:
    """The script variables of an enemy that its init leaves as the memory under its work held them, from the
    recorder's `wm` (the work on the first tick its slot shows it): nothing for an id with none. A work placed in play
    while the enemies stand still shows before its first run, `Routine_0` still 0."""
    ran = work[0x04] != 0
    word = lambda at: struct.unpack_from("<h", work, at)[0]  # noqa: E731
    if 0x10 <= kind <= 0x1F:
        # The wait before a zombie's next spit (`+0x23E`), which `Em_Zombie` has counted down by one (0 was 0 or 1,
        # which it plays alike).
        return [(2, work[0x23E] + (1 if ran and work[0x23E] else 0))]
    if kind == 0x27 and ran:
        # An embryo's last six turns, which `Em_27` has moved down by one, its turn of now behind them.
        return [(index + 1, word(at)) for index, at in enumerate((0x218, 0x21A, 0x21C, 0x21E, 0x224))]
    return []


def vine_turns(rows: str, ivy_rows: str | None = None) -> list[tuple[str, int]]:
    """Each ivy's vine (`Em_2F`) of a load's `zm` rows, and its turn from its ivy's, unless it is 0: the vine's
    init places it by a turn (`+0x220`) that only its first move sets, so a load shows what its memory held. Its
    ivy is the nearest, as the vine hangs on it; with another ivy close to that one there is no telling. The ivies
    are those of `ivy_rows` where a move may have turned them after the vine was placed."""
    split = ((slot, values.split(",")) for slot, _, values in (row.partition(":") for row in rows.split(";")))
    works = [(slot, [int(value) for value in values]) for slot, values in split if len(values) >= 14]
    if ivy_rows is None:
        ivies = [values for _, values in works if values[0] in (0x2E, 0x39)]
    else:
        split = (row.partition(":")[2].split(",") for row in ivy_rows.split(";"))
        ivies = [[int(value) for value in values] for values in split if len(values) >= 14 and values[0] in ("46", "57")]
    turns = []
    for slot, (kind, x, _, z, turn, *rest) in works:
        if kind == 0x2F and 0 < rest[7] & 0xFF < 0x20 and rest[:4] == [1, 0, 0, 0] and ivies:
            ivy = min(ivies, key=lambda other: math.dist((other[1], other[3]), (x, z)))
            alone = sum(math.dist((other[1], other[3]), (ivy[1], ivy[3])) < 1500 for other in ivies) == 1
            if alone and (turn - ivy[4]) & 0xFFF:
                turns.append((slot, (turn - ivy[4]) & 0xFFF))
    return turns


# The script variable `enemy/2f/enemy.lua` keeps a vine's turn from its ivy's in.
VINE_YAW = 5
# The enemies whose init leaves `Life` as the work's memory held it, and the script variable their port keeps it
# in: the lab's power unit (`Em_3F`, rooms 608 and 611) and the arm of its fuse machine (`Em_3E`, room 60D).
LIFE_VARS = {0x3E: 0, 0x3F: 0}
# A door's load shows its room's enemies a tick or two after the room's number, and they stand still for 18 more.
LOAD_TICKS = 8
HANDED_OVER = ("pos", "angle", "enemy_dest", "enemy_speed", "enemy_life_u", "enemy_var", "root_stack")


def door_place(run: dict) -> dict:
    """The place and turn a run's `record` warps to: what its setup starts as."""
    x, y, z, angle = re.search(r"--warp [0-9A-Fa-f]{3}:(-?\d+):(-?\d+):(-?\d+):(-?\d+)", run["record"]).groups()
    return {"pos": [int(x), int(y), int(z)], "angle": int(angle)}


def game_end(trace: Path) -> int | None:
    """The tick the original's game over hands back to the title on (`Die_move_end` lowers `fg_system`'s 0x40000000, a
    game in play), or None: a game started in a room has no title to go back to, so a run is compared up to it."""
    with open(trace, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            tick, _, rest = line.partition(" ")
            if tick.startswith("t=") and int(tick[2:]) >= OFFSET and (found := re.search(r"\bfgsys=(\w+)", rest)):
                if not int(found.group(1), 16) & 0x40000000:
                    return int(tick[2:])
    return None


def end_plays(runs: list[dict], refs: Path) -> None:
    """End each play run at its reference's return to the title, if it dies."""
    ends = {run["name"]: end for run in runs if "_play_" in run["name"]
            and (end := game_end(reference_of(run, refs) / "ref.trace")) is not None and end < run["ticks"]}
    for run in runs:
        if run["name"] in ends:
            run |= {"ticks": ends[run["name"]], "frames": [OFFSET, ends[run["name"]] - 1]}
    if ends:
        update_runs({run["name"]: {"ticks": run["ticks"], "frames": run["frames"]} for run in runs if run["name"] in ends})


def seed_memory(runs: list[dict], refs: Path) -> set[str]:
    """Write into each recorded run's setup what its reference hands over, where the manifest doesn't hold it yet.
    A run whose setup changes loses its results with it: they were another start's. Returns those runs' names."""
    changes = {}
    for run in runs:
        trace = reference_of(run, refs) / "ref.trace"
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


def area_reached(run: dict, trace: Path) -> str:
    """Whether an area run's reference set its area off: "no", "yes" (the player's `At_sce_no`, the trace's
    `atsce`, names the area on some tick of play in the run's room), or for a door the room its run ends in when
    it isn't its own. A press whose area shares its place with one that fires on its own reads "no": the trace
    holds the last area of the tick, which is the other's."""
    slot, room, last = f"{run['area']:02x}", run["room"], None
    hit = False
    with open(trace, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            tick, _, rest = line.partition(" ")
            if not tick.startswith("t=") or int(tick[2:]) < OFFSET:
                continue
            found = re.search(r" room=(\S+)", line)
            last = traced_room(found.group(1), run["room"]) if found else last
            hit = hit or (last == room and f" atsce={slot} " in line)
    if not hit:
        return "no"
    return f"room {last}" if last != room and run.get("input") == "sweep_door.txt" else "yes"


def picture_reached(run: dict, trace: Path) -> str:
    """The cameras a picture run's reference shows on the ticks of its pictures: "yes" for the run's own alone, else
    which (`camera 5`, or `camera 0, camera 2`): a scene of the room's entry may have taken the picture's place."""
    seen: list[str] = []
    with open(trace, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            tick, _, _ = line.partition(" ")
            if not tick.startswith("t=") or int(tick[2:]) < OFFSET or int(tick[2:]) % PICTURE_STRIDE:
                continue
            fields = dict(token.partition("=")[::2] for token in line.split())
            shown = f"camera {fields.get('cam')}" if traced_room(fields.get("room"), run["room"]) == run["room"] else "another room"
            if shown not in seen:
                seen.append(shown)
    return "yes" if seen == [f"camera {run['setup']['camera']}"] else ", ".join(seen) or "no"


def armed_reached(run: dict, trace: Path) -> str:
    """What an armed run's reference saw of the fight in the run's room: `hit` (an enemy's life fell), `down` (one's
    fell below zero), `hurt` and `dead` (the player's), or "no"."""
    seen: set[str] = set()
    lives: dict[str, int] = {}
    with open(trace, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            tick, _, rest = line.partition(" ")
            if not tick.startswith("t=") or int(tick[2:]) < OFFSET:
                continue
            fields = [token.partition("=")[::2] for token in rest.split()]
            if traced_room(dict(fields).get("room"), run["room"]) != run["room"]:
                lives.clear()
                continue
            for name, value in fields:
                values = value.split(",")
                if name == "p" and len(values) > 6:
                    slot, life = "player", int(values[6])
                elif name == "e" and len(values) > 9 and int(values[1]) in ENEMY_IDS:
                    slot, life = values[0], int(values[9])
                else:
                    continue
                if life < lives.get(slot, life):
                    seen.add("hurt" if slot == "player" else "hit")
                    if life < 0 or (slot == "player" and life == 0):
                        seen.add("dead" if slot == "player" else "down")
                lives[slot] = life
    return ", ".join(word for word in ("hit", "down", "hurt", "dead") if word in seen) or "no"


def short(value: str, limit: int = 72) -> str:
    return value if len(value) <= limit else value[:limit - 3] + "..."


# The problems a replay's result may hold that are the result itself: what the manifest expected and didn't get.
VERDICT_PROBLEMS = ("expected ", "only ", "arklay failed")
EXPECT_KEYS = ("expect", "matched", "differs", "frame_mean", "reached")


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
    reached = {run["name"]: area_reached(run, reference_of(run, refs) / "ref.trace") for run in runs if "area" in run}
    reached |= {run["name"]: armed_reached(run, reference_of(run, refs) / "ref.trace") for run in runs if "_armed_" in run["name"]}
    reached |= {run["name"]: picture_reached(run, reference_of(run, refs) / "ref.trace") for run in runs if "_picture_" in run["name"]}
    end_plays(runs, refs)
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
            changes[name] = keys | {"reached": reached.get(name)}
    try:
        for name in update_runs(changes, records):
            unjudged[name] = "the run was generated again meanwhile"
            del changes[name]
        for name in names:
            # The first pass's differing runs leave their worst frames: the manifest holds what is kept of them.
            shutil.rmtree(out / f"{name}.frames", ignore_errors=True)
        fresh = came_out_new(changes, before)
        if fresh and not args.no_check:
            # Once more against what was written: every run is now as the manifest expects, or its result isn't
            # stable and is taken out again, so that the manifest holds only results a replay confirms.
            checked = replay(args, fresh, out / f"check-{tag}.jsonl", ["--no-cache"])
            for name in fresh:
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
          + (f"; {len(fresh)} not as the manifest had them, each replayed again" if fresh and not args.no_check else ""))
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
        return "recorded" if refs is not None and (reference_of(run, refs) / "ref.trace").exists() else "-"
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
    for sweep in PASSES:
        runs = [run for batch in batch_names() if batch.startswith(sweep + "_") for run in read_batch(batch)]
        judged = [run for run in runs if run.get("expect") is not None or run.get("unrecordable")]
        if not judged:
            continue
        played = {run_column(run) for run in runs}
        columns = [(character, scenario) for scenario in (*SCENARIOS, EX_SCENARIO) for character in CHARACTERS
                   if scenario != EX_SCENARIO or (character, scenario) in played]
        heading = "| " + " | ".join(f"{character.title()} {scenario.upper()}" for character, scenario in columns) + " |\n|---|" + "---|" * len(columns)
        print(f"### The {sweep} pass\n")
        print("| Stage " + heading)
        count = lambda found: f"{sum(1 for run in found if run.get('expect') == 'match')} / {len(found)}" if found else "-"  # noqa: E731
        for stage in [*STAGES, *sorted({run["room"][0] for run in runs} - set(STAGES))]:
            print(f"| {stage} | " + " | ".join(count([run for run in judged if run["room"][0] == stage and run_column(run) == column]) for column in columns) + " |")
        print("| all | " + " | ".join(f"**{count([run for run in judged if run_column(run) == column])}**".replace("**-**", "-") for column in columns) + " |")
        print("\nRuns that match, of those judged (a run with no reference counts as judged and not matching).\n")
        if sweep == "area":
            pressed = [run for run in judged if run.get("reached", "no") != "no"]
            doors = [run for run in pressed if run["reached"].startswith("room")]
            print(f"Of the {len(judged)} runs judged, the original's player set the run's area off in {len(pressed)} "
                  f"(a door's led on to its room in {len(doors)}); in the others the press found nothing there on a first "
                  "visit, and the run is a press at that place.\n")
        if sweep == "armed":
            saw = lambda word: sum(1 for run in judged if word in run.get("reached", "no").split(", "))  # noqa: E731
            print(f"Of the {len(judged)} runs judged, the original's shots took life from an enemy in {saw('hit')} and "
                  f"brought one down in {saw('down')}; the player lost life in {saw('hurt')} and died in {saw('dead')}.\n")
        if sweep == "picture":
            own = sum(1 for run in judged if run.get("reached") == "yes")
            print(f"Of the {len(judged)} runs judged, {own} show the run's own camera on both pictures; in the others the room's "
                  "entry moves on to another (their `reached` says which).\n")
        print("| Room " + heading)
        for room in sorted({run["room"] for run in runs}):
            cells = []
            for column in columns:
                found = [run for run in runs if run["room"] == room and run_column(run) == column]
                if sweep in SINGLE:
                    cells.append(cell(found[0] if found else None, refs))
                    continue
                found = [run for run in found if run.get("expect") is not None or run.get("unrecordable")]
                # Each run that doesn't match by what it is of the room: `06` is area 6's, `4:55` flag 4:55's.
                odd = [run["name"].split("_", 5)[5].replace("_", ":") for run in found if run.get("expect") != "match"]
                cells.append((count(found) + (f" ({', '.join(odd)})" if odd else "")) if found else "")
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


def came_out_new(changes: dict[str, dict], before: dict[str, dict]) -> list[str]:
    """The judged runs that need a second replay. A run that came out as the manifest already had it, on the same
    setup, has repeated its result."""
    return [name for name, keys in changes.items() if {key: keys.get(key) for key in EXPECT_KEYS} != before[name]]


def merge_runs(base: list[dict], ours: list[dict], theirs: list[dict]) -> tuple[list[dict], list[str]]:
    """Two versions of a batch that come from `base`, merged a run at a time: the runs, and the names of those both
    changed, each its own way. A run is one thing here: a result goes with the setup it was judged on. What both
    changed stays as `ours`, to be judged again; one `ours` took out is kept as `theirs`."""
    old, left, right = ({run["name"]: run for run in runs} for runs in (base, ours, theirs))
    merged, both = {}, []
    for name in left.keys() | right.keys():
        was, mine, other = old.get(name), left.get(name), right.get(name)
        if mine == was:
            merged[name] = other
        elif other in (was, mine):
            merged[name] = mine
        else:
            both.append(name)
            merged[name] = mine or other
    # In their order, each run only `ours` has after the one it follows there.
    order = [run["name"] for run in theirs]
    for index, run in enumerate(ours):
        if run["name"] not in right:
            order.insert(order.index(ours[index - 1]["name"]) + 1 if index else 0, run["name"])
    return [merged[name] for name in order if merged[name] is not None], sorted(both)


def merge(args) -> int:
    """`git merge`'s driver for a batch's file: the result goes into `ours`. Its status is 1 for runs both sides
    changed, and 129 when it can't merge: git takes 1 to 128 for a conflict, and stops the merge on more."""
    try:
        texts = [Path(path).read_text(encoding="utf-8") for path in (args.base, args.ours, args.theirs)]
        runs, both = merge_runs(*(tomllib.loads(text).get("run", []) for text in texts))
        head = texts[1].split("\n[[run]]", 1)[0].rstrip("\n")
        text = "\n".join([head] + [run_text(run) for run in runs]) + "\n"
        Path(args.ours).write_text(text, encoding="utf-8", newline="\n")
    except (Exception, SystemExit) as error:
        print(f"re2-sweep: can't merge {args.ours}: {error}", file=sys.stderr)
        return 129
    if both:
        print(f"re2-sweep: both sides changed {len(both)} runs, left as ours; judge them again: {' '.join(both)}", file=sys.stderr)
    return 1 if both else 0


# ---------------------------------------------------------------- self-test


def picture_places() -> list:
    """What the picture pass makes of a made-up room, for the self-test: each run's place and `entry`, then how many
    runs Claire has with the same file and with another model in it, then what a scene that shows camera 1 makes of
    Leon's names and `record`s, then the cameras Extreme Battle's file of it has runs for: with nothing of its own, with an
    object that stands nowhere and one too far off, with an object only camera 0 shows beside one of the main game's, and
    with an enemy only camera 1 shows beside one of the main game's. The room is a floor of 7,200 by 4,800 with three cameras
    6,000 from its middle: 0's zones lead to 1 on the right, 1's to 0 on the left, and none to 2, whose own
    quad is the far end."""
    camera = lambda x, z: struct.pack("<2H6iI", 0, 300 << 7, x, -1500, z, 0, -800, 0, 0)  # noqa: E731
    box = lambda x0, z0, x1, z1: (x0, z0, x1, z0, x1, z1, x0, z1)  # noqa: E731
    zone = lambda source, to, *corners: struct.pack("<4B8h", 1, 0xFF, source, to, *corners)  # noqa: E731
    whole = box(-3600, -2400, 3600, 2400)
    # As in the game's files, a camera's first record names another camera without leading to it.
    zones = [zone(0, 0, *whole), zone(0, 1, *box(1200, -2400, 3600, 2400)), zone(1, 2, *whole),
             zone(1, 0, *box(-3600, -2400, -1200, 2400)), zone(2, 0, *box(-3600, 1200, 3600, 2400)), b"\xff" * 0x14]
    sight = camera(0, -6000) + camera(6000, 0) + camera(0, 6000)

    def data(model: bytes) -> bytes:
        parts = {7: sight, 8: b"".join(zones), 10: b"", 1: struct.pack("<I", 4 + len(model)) + model}
        at, offsets, body = 100, [0] * 23, b""
        parts[10] = struct.pack("<2I", 0, 100 + len(sight) + len(parts[8]) + 8)
        for section in (7, 8, 10, 1):
            offsets[section] = at + len(body)
            body += parts[section]
        return bytes([0, 3, 1, 0, 0, 0, 0, 0]) + struct.pack("<23I", *offsets) + body

    def rooms(character: str, model: bytes) -> Rooms:
        made = object.__new__(Rooms)
        made.character, made.table, made.doors, made.zoned = character, {}, {"100": [], "A00": []}, {}
        made.files = {"100": data(model), "A00": data(model)}
        cells = {(ix, iz) for ix in range(-30, 31) for iz in range(-20, 21)}
        made.floors = {(room, 0, ((0, 0, 0),)): types.SimpleNamespace(reached=cells) for room in made.files}
        return made

    # An area that fires on its own, over the middle of what 0's zones hand to 1.
    trap = struct.pack("<4B2h2H6B", 5, SAT_PLAYER | SAT_BODY, 0, 0, 1000, -500, 1000, 1000, 0, 0, 0, 0, 0, 0).hex()
    found = {"pos": [0, 0, 0], "areas": [f"3:{trap}"], "objects": [], "enemies": []}
    survey = {("100", character, "a"): found for character in CHARACTERS}
    entries = {"100": {"pos": [0, 0, 0], "angle": 0, "cut": 0, "how": ""}}
    make = lambda mine, other=None: picture_runs(mine, survey, "a", "1", entries, collections.Counter(), other)  # noqa: E731
    leon = rooms("leon", b"one")
    PICTURE_SCENES[("100", "leon")] = (1, (4, 26))
    quiet = [(run["name"].partition("_picture_")[2], run["setup"].get("flags"), run["record"].endswith(" --flag 4:26")) for run in make(leon)]
    del PICTURE_SCENES[("100", "leon")]

    def extreme(objects: list, enemies: list) -> list[int]:
        theirs = {"enemies": [[0, 0x20, 0, 0, 5500]], "objects": [[4, 0, -5500]]}
        seen = {("100", "leon", "a"): found | theirs, ("A00", "leon", "x"): found | {"areas": [], "objects": objects, "enemies": enemies}}
        rows = {"A00": entries["100"]}
        return [run["setup"]["camera"] for run in picture_runs(leon, seen, "x", "A", rows, collections.Counter())]

    own = [extreme([], []), extreme([[2, 0, 0], [3, 0, 20000]], []), extreme([[0, 0, 5500], [1, 0, -5500]], []),
           extreme([], [[3, 0x20, 0, 0, 5500], [1, 0x22, -5500, 0, 0]])]
    return [(run["setup"]["pos"], run["setup"]["camera"], run["entry"]) for run in make(leon)] + [
        len(make(rooms("claire", model), leon)) for model in (b"one", b"two")] + quiet + own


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
    # Extreme Battle's: its files' letters for the stage, the mode's flags, and its character and level.
    extreme = make_run("E0A", "claire", "x", "play", entry | {"level": 2}, "0")
    if extreme["requires"] != ["room == 5:16"] or traced_room("5:10", "E0A") != "E0A" or extreme["setup"]["vars"] != [[30, 1], [31, 2]] \
            or not extreme["record"].endswith(" --flag 0:7 --flag 1:17 --var 30:1 --var 31:2") or not extreme["record"].startswith("--start claire --rush 328 --warp E0A:"):
        print(f"re2-sweep self-test FAILED: an Extreme Battle run is {extreme}", file=sys.stderr)
        return 1
    # `record --again`: the runner is given the run without the mark it would refuse, and with its other keys.
    again = tomllib.loads(record_text(run | {"unrecordable": "the original hangs"}))["run"]
    if again != [run]:
        print(f"re2-sweep self-test FAILED: a run recorded again is given to the runner as {again}", file=sys.stderr)
        return 1
    # `stop_group` ends what the call started too: the pipe closes once nobody holds it.
    sleeper = [sys.executable, "-c", "import time; print('up', flush=True); time.sleep(60)"]
    proc = start_group([sys.executable, "-c", f"import subprocess; subprocess.run({sleeper!r})"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    up, started = proc.stdout.readline().strip(), time.monotonic()
    stop_group(proc)
    if up != b"up" or proc.stdout.read() or time.monotonic() - started > 20:
        print("re2-sweep self-test FAILED: a stopped call's own process is left running", file=sys.stderr)
        return 1
    proc.stdout.close()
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
            "t=342 room=5:10 cam=3 p=10,0,20,512,1,0,200 em=70,1,0,2,1024,4,6,0,0,0,1,0,234,-2258,129,-451 es=65,1,0,2,0,4,6,0,0,0,1,0,0,1,2,3 zm=0:31,1,0,2,87,1,1,1,0,0,30,14,6,65,-7,8,9;2:31,1,0,2,87,1,1,1,0,0,30,14,6,65,1,2,3 zd=0:100,-200\n"
            "t=343 room=5:10 cam=4 p=-260,0,25,500,1,0,200 zm=0:31,1,0,2,103,1,1,1,0,0,30,14,6,65,0,0,0 zd=0:1,1\n"
            "t=344 room=5:10 cam=4 p=-263,0,26,500,1,0,200 zm=- zd=-\n"
            "t=400 room=6:8 cam=4 p=-263,0,26,500,1,0,200 zm=0:63,-9059,-300,-9005,1024,2,0,0,0,0,1,0,16384,17677 zd=-\n"
            "t=401 room=6:8 cam=4 p=-263,0,26,500,1,0,200 zm=0:63,-9059,-300,-9005,1024,2,0,0,0,0,1,0,16384,5 zd=-\n"
            "t=402 cam=4 zm=1:63,-9059,-300,-9005,1024,2,0,0,0,0,1,0,16384,7 zd=-\n"
            "t=403 room=6:8 cam=4 p=-263,0,26,500,1,0,200 zm=- zd=- snd=- rk=0:0,150000,14373f8,1,1e0,0,41000800,2,ffffffff\n"
            "t=410 room=6:8 cam=4 p=-263,0,26,500,1,0,200 zm=- zd=- snd=- rk=0:1,2,3,4,5,6,7,8,9\n")
        words = [0, 0x150000, 0x14373F8, 1, 480, 0, 0x41000800, 2, 0xFFFFFFFF]
        want = {"enemy_dest": [[0, 100, -200]], "enemy_speed": [[0, -7, 8, 9], [2, 1, 2, 3]], "enemy_life_u": [[0, 234]],
                "enemy_var": [["608:0", 0, 17677]], "root_stack": words}
        got = handed_over({"room": "50A"}, trace)
        trace.with_name("late.trace").write_text(
            "t=342 room=1:0 zm=0:63,1,2,3,4,2,0,0,0,0,1,0,16384,9\nt=343 room=6:8 cam=1\n"
            "t=344 room=6:8 zm=0:63,-9059,-300,-9005,1024,2,0,0,0,0,1,0,16384,17677;1:62,32000,0,32000,1024,2,0,0,0,0,1,0,16384,108\n")
        late = handed_over({"room": "608"}, trace.with_name("late.trace"))
        if late != {"enemy_var": [["608:0", 0, 17677], ["608:1", 0, 108]]}:
            print(f"re2-sweep self-test FAILED: a reference with no player on the tick before play hands over {late}", file=sys.stderr)
            return 1
        # Through a door: the works its load places, not the last room's still shown under the new number, and a
        # character an event places later.
        trace.with_name("door.trace").write_text(
            "t=342 room=4:1 em=71,1,0,2,0,4,6,0,0,0,1,0,9 zm=1:31,1,0,2,87,1,1,1,0,0,30,14,6,65,1,2,3 zd=1:7,8\n"
            "t=385 room=2:10 em=71,1,0,2,0,4,6,0,0,0,1,0,9 zm=1:31,1,0,2,87,1,1,1,0,0,30,14,6,65,1,2,3 zd=1:7,8\n"
            "t=386 room=2:10 zm=2:31,1,0,2,87,1,1,1,0,0,30,14,6,65,4,5,6 zd=2:97,-5\n"
            "t=404 room=2:10 em=80,1,0,2,0,4,6,0,0,0,1,0,255 zm=2:31,1,0,2,87,1,1,1,0,0,30,14,6,65,0,0,0 zd=2:0,0\n")
        through = handed_over({"room": "401"}, trace.with_name("door.trace"))
        if through != {"enemy_dest": [[1, 7, 8], ["20A:2", 97, -5]], "enemy_speed": [[1, 1, 2, 3], ["20A:2", 4, 5, 6]],
                       "enemy_life_u": [[0, 9], ["20A:0", 255]]}:
            print(f"re2-sweep self-test FAILED: a reference through a door hands over {through}", file=sys.stderr)
            return 1
        # What an init leaves of a work (`wm`), here a zombie's wait before a spit and an embryo's turns, and a dog's and
        # an arm's first clip.
        def work(at: int = 0, *words: int, ran: int = 1) -> str:
            data = bytearray(0x248)
            data[4] = ran
            struct.pack_into(f"<{len(words)}h", data, at, *words)
            return data.hex()

        def handed(*lines: str, wanted: dict) -> bool:
            trace.with_name("work.trace").write_text("\n".join(lines) + "\n")
            works = handed_over({"room": "502"}, trace.with_name("work.trace"))
            if works != wanted:
                print(f"re2-sweep self-test FAILED: the works a reference shows are handed over as {works}, not {wanted}", file=sys.stderr)
            return works == wanted

        row = "1,0,2,87,1,1,1,0,0,30,14,6,65"
        dog, arm = "1:32,1,0,2,87,1,12,0,0,0,14,0,5,87,0,0,0", "2:44,1,0,2,779,1,0,0,0,0,4,173,16384,-7172,1,2,3"
        zombie, embryo = work(0x23E, 71), work(0x218, 5, 6, 7, -8, 0, 0, 9, 100)
        load = f"t=342 room=5:2 zm=0:31,{row},1,0,0 zd=0:5,6"
        away = "t=400 room=5:3 zm=- zd=-", "t=500 room=5:2 zm=- zd=-"
        good = handed(
            f"t=0 room=1:0 wm=0:31,900,{work()}", f"t=41 room=5:2 wm=0:31,902c3c,{zombie};3:39,903d00,{embryo}",
            f"t=342 room=5:2 zm={dog};{arm} zd=-",
            wanted={"enemy_speed": [[1, 0, 0, 0], [2, 1, 2, 3]],
                    "enemy_var": [["502:0", 2, 72], ["502:3", 1, 5], ["502:3", 2, 6], ["502:3", 3, 7], ["502:3", 4, -8], ["502:3", 5, 9],
                                  ["502:1", 25, 13], ["502:2", 0, -7172], ["502:2", 1, 3], ["502:2", 2, 174]]})
        # Back in its room, a run finds what its own works left (the same address, `Dest` and speeds): arklay's must
        # leave it too. What something else has written there since is handed over, behind the first load's 0.
        good &= handed(
            f"t=41 room=5:2 wm=0:31,902c3c,{zombie}", load, f"t=399 room=5:2 zm=0:31,{row},7,8,9 zd=0:97,-5", *away,
            f"t=501 room=5:2 zm=0:31,{row},7,8,9 zd=0:97,-5 wm=0:31,902c3c,{zombie}",
            wanted={"enemy_dest": [[0, 5, 6]], "enemy_speed": [[0, 1, 0, 0]], "enemy_var": [["502:0", 2, 72]]})
        good &= handed(
            f"t=41 room=5:2 wm=0:31,902c3c,{work()}", load, *away,
            f"t=501 room=5:2 zm=0:31,{row},4,5,6 zd=0:97,-5 wm=0:31,903000,{zombie}",
            wanted={"enemy_dest": [[0, 5, 6], ["502:0", 97, -5]], "enemy_speed": [[0, 1, 0, 0], ["502:0", 4, 5, 6]],
                    "enemy_var": [["502:0", 2, 0], ["502:0", 2, 72]]})
        # A slot's new work where another slot's was as the player left finds that one's, and one across it something of
        # neither.
        two = f"t=41 room=5:2 wm=0:31,902c3c,{work()};1:31,903000,{work()}"
        first = f"t=342 room=5:2 zm=0:31,{row},1,0,0;1:31,{row},2,0,0 zd=0:5,6;1:7,8"
        gone = f"t=399 room=5:2 zm=0:31,{row},11,12,13;1:31,{row},21,22,23 zd=0:97,-5;1:55,66"
        for address in ("902c3c", "902d00"):
            good &= handed(two, first, gone, *away, f"t=501 room=5:2 zm=1:31,{row},11,12,13 zd=1:97,-5 wm=1:31,{address},{zombie}",
                           wanted={"enemy_dest": [[0, 5, 6], [1, 7, 8]], "enemy_speed": [[0, 1, 0, 0], [1, 2, 0, 0]]})
        # One the last pass before play places is placed by arklay's start too.
        good &= handed("t=342 room=5:2 zm=- zd=-", f"t=343 room=5:2 zm=- wm=4:31,904000,{zombie}", f"t=400 room=5:2 zm=- wm=4:31,905000,{work(0x23E, 30)}",
                       wanted={"enemy_var": [["502:4", 2, 72], ["502:4", 2, 31]]})
        # A licker in the slot first would take the zombie's; a dead work taken back takes nothing; a work placed while
        # the enemies stand still hasn't counted down.
        good &= handed(f"t=41 room=5:2 wm=0:36,902c3c,{work()}", "t=342 room=5:2 zm=- zd=-", *away,
                       f"t=501 room=5:2 zm=- wm=0:31,903000,{zombie}", wanted={})
        good &= handed("t=342 room=5:2 zm=- zd=-", f"t=350 room=5:2 zm=- wm=4:31,904000,{work(0x23E, 71, ran=0)}",
                       f"t=380 room=5:2 zm=- wm=4:31,904000,{work(0x23E, 30)}", wanted={"enemy_var": [["502:4", 2, 71]]})
        if not good:
            return 1
        # A play run ends where its game over hands back to the title, and its loads after that aren't its own.
        trace.with_name("over.trace").write_text("t=343 room=5:2 fgsys=80000880\nt=344 room=5:2 fgsys=40020800\nt=600 room=5:2 fgsys=00020800\nt=601 room=1:0 fgsys=0\n")
        if game_end(trace.with_name("over.trace")) != 600 or game_end(trace.with_name("work.trace")) is not None \
                or handed_over({"room": "502", "ticks": 350}, trace.with_name("work.trace")):
            print("re2-sweep self-test FAILED: a play run isn't ended at its game over", file=sys.stderr)
            return 1
        vines = vine_turns("0:47,8900,0,-24422,3568,1,0,0,0,0,1,7,24576,-1;1:46,-10215,0,-24644,2648,1,0,0,0,0,1,0,24578,122;"
                           "2:46,-9148,0,-22456,1368,1,0,0,0,0,1,0,24578,98;3:47,-10516,-1106,-23722,4003,1,0,0,0,0,5,7,24592,-1;"
                           "4:47,-9890,-1106,-23089,1368,1,0,0,0,0,15,7,24592,-1;5:47,-25816,-22000,-30106,2144,1,0,0,0,0,1,7,8225,-1")
        # Neither one that hasn't run its init yet or has moved, nor one with two ivies about it.
        ivy, vine = "1:46,-10215,0,-24644,2648,1,0,0,0,0,1,0,24578,122", "3:47,-10516,-1106,-23722,4003,1,0,0,0,0,5,7,24592,-1"
        unsure = [vine_turns(";".join(rows)) for rows in ([ivy, vine.replace(",1,0,0,0,0,5", ",0,0,0,0,0,5")],
                                                          [ivy, vine.replace(",1,0,0,0,0,5", ",1,1,0,0,0,5")],
                                                          [ivy, ivy.replace("1:46,-10215", "2:46,-9715"), vine], [ivy, "3:47,1"])]
        if vines != [("3", 1355)] or any(unsure):
            print(f"re2-sweep self-test FAILED: the vines a load shows are handed over as {vines}", file=sys.stderr)
            return 1
        # A vine the run's own start grew, still to move on the first tick of play, on which its ivy turns.
        turned = ivy.replace(",2648,", ",2700,")
        trace.with_name("vine.trace").write_text(f"t=343 room=6:11 zm={ivy}\n" + "".join(
            f"t={tick} room=6:11 zm={turned};{vine}\n" for tick in (344, 345)))
        grown = handed_over({"room": "60B"}, trace.with_name("vine.trace"))
        if grown != {"enemy_var": [["60B:3", VINE_YAW, 1355]]}:
            print(f"re2-sweep self-test FAILED: a start with a grown vine hands over {grown}", file=sys.stderr)
            return 1
        refs = Path(tmp) / "refs"
        (refs / "y").mkdir(parents=True)
        with contextlib.ExitStack() as held:
            seen = [recorded(refs, run, held) for run in ({"name": "x", "ref": "y"}, {"name": "y", "ref": "z"}, {"name": "v"})]
            if seen != [True, True, False]:
                print(f"re2-sweep self-test FAILED: a run's two references count as its recording: {seen}", file=sys.stderr)
                return 1
        if reference_of({"name": "x"}, Path("r")) != Path("r/x") or reference_of({"name": "x", "ref": "y"}, Path("r")) != Path("r/y"):
            print("re2-sweep self-test FAILED: a run's reference", file=sys.stderr)
            return 1
        if door_place(run) != {"pos": [-1200, -1800, 3400], "angle": 3680} or got != want \
                or handed_over({"room": "500"}, trace) != {"root_stack": words}:
            print(f"re2-sweep self-test FAILED: a reference hands over {got}", file=sys.stderr)
            return 1
    # The flags a script tests: 8:3 and 4:6 only decide areas (an `if` over an area, and one over nothing); 4:5's
    # `else` sets a flag.
    aot, endif, sets = bytes([0x2C]) + bytes(19), bytes([ENDIF, 0]), bytes([0x22, 4, 9, 1])
    test = lambda bank, index, value: bytes([CK, bank, index, value])  # noqa: E731
    block = lambda op, body: struct.pack("<BBH", op, 0, len(body)) + body  # noqa: E731
    tests = block(IF, test(8, 3, 0) + aot + endif) + block(IF, test(4, 5, 1) + aot + bytes(4))[:-4] + block(ELSE, sets + endif) \
        + block(IF, test(8, 3, 1) + test(4, 6, 0) + endif) + evt_end
    found = room_branches(bytes(header) + struct.pack("<H", 2) + tests, table)
    # A condition that gives an item as it is tested is no test of the areas.
    gives = block(IF, test(3, 9, 1) + bytes([0x76, 0x35, 1]) + aot + endif) + evt_end
    found |= room_branches(bytes(header) + struct.pack("<H", 2) + gives, table)
    if found != {(8, 3): True, (4, 5): False, (4, 6): True, (3, 9): False}:
        print(f"re2-sweep self-test FAILED: the flags read as {found}", file=sys.stderr)
        return 1
    # The play pass: a seed's kit and input are its own and the same each time, its lines go up to the run's end, and a
    # plan walks round what stands between its player and an enemy.
    play = play_module()
    yard = Floor((0, 0, [(-3000, -3000, 6000, 1000, 0x8000, 0x000F, 1), (-500, -500, 1000, 3500, 0x8000, 0x000F, 1),
                         (-3000, 3000, 6000, 1000, 0x8000, 0x000F, 1), (-4000, -3000, 1000, 7000, 0x8000, 0x000F, 1),
                         (3000, -3000, 1000, 7000, 0x8000, 0x000F, 1)]), 0, RADIUS["leon"], [(-2000, 2000)])

    def played(seed: str) -> list[str]:
        dice = play.Dice(seed)
        return play.input_lines(play.Plan(dice, yard, (-2000, 2000, 0), play.kit(dice, "leon"), [(1, "enemy", 2000, 2000)], 1500).play(), 344, 1844)
    lines = played("a")
    ticks = [int(line.split()[0]) for line in lines]
    way = play.Plan(play.Dice("w"), yard, (-2000, 2000, 0), play.kit(play.Dice("w"), "leon"), [], 1500).path(2000, 2000)
    slots = play.inventory([(0x0F, 100), (0x02, 18)])
    if lines != played("a") or lines == played("b") or ticks != sorted(set(ticks)) or not 344 < ticks[0] < 1700 < ticks[-1] < 1843 \
            or len(lines[-1].split()) != 1 or play.Dice("a").below(1000) != 407 or len(way) < 2 or min(z for _, z in way) > -900 \
            or slots[:3] != [(0x0F, 100, 1), (0x0F, 100, 2), (0x02, 18, 0)] or len(slots) != 8:
        print(f"re2-sweep self-test FAILED: the play pass's input: {lines[:3]} to {lines[-1:]}, way {way}, slots {slots}, "
              f"dice {play.Dice('a').below(1000)}", file=sys.stderr)
        return 1
    # A scene's items go behind the kit's weapons, and are used where they lie once the weapon is in the hand.
    gear = play.kit(play.Dice("scene"), "leon", knife=False)
    gear |= {"weapon": play.WEAPONS["leon"][6], "held": {0x0F: 0, 0x02: 1}, "items": [(0x0F, 100), (0x02, 18)] + [(play.GREEN, 1)] * 5}
    play.carry(gear, (84, 85))
    steps = play.Plan(play.Dice("scene"), yard, (-2000, 2000, 0), gear, [], 400).play((("use", 84), (7, "action")))
    before = [buttons for _, buttons in steps[:steps.index((7, "action"))] if buttons]
    if gear["items"] != [(0x0F, 100), (0x02, 18), (84, 1), (85, 1)] + [(play.GREEN, 1)] * 3 \
            or before[-5:] != ["start", "down", "right", "confirm", "confirm"]:
        print(f"re2-sweep self-test FAILED: a scene's items are {gear['items']}, its opening ends on {before[-6:]}", file=sys.stderr)
        return 1
    # An area in a wall, pressed with the point 620 ahead of the player in it from the free ground beside the wall.
    wall = (0, 0, [(0, 0, 1000, 1000, 0x8000, 0x000F, 1)])
    floor = Floor(wall, 0, RADIUS["leon"], [(-520, 500)])
    shelf = Area(3, struct.pack("<4B2h2H16x", 2, SAT_PLAYER | SAT_PRESS | SAT_AHEAD, 0, 0, 0, 300, 400, 400), {})
    place = stand_at(shelf, floor)
    if place is None or place[3] != "press" or not floor.stands(*place[:2]) or not fires(shelf, *place[:3]) or shelf.holds(*place[:2]) \
            or stand_at(Area(4, bytes(28), {}), floor) is not None or blocked(wall, -480, 500, 0, 450) or not blocked(wall, -360, 500, 0, 450):
        print(f"re2-sweep self-test FAILED: the place to press an area in a wall is {place}", file=sys.stderr)
        return 1
    # A capsule's round end leaves its outline's corner free, and a record that pushes nobody is no wall.
    capsule = lambda ident: (0, 0, [(0, 0, 2000, 400, ident, 0x000F, 1)])  # noqa: E731
    if blocked(capsule(0x8007), -400, -400, 0, 450) or not blocked(capsule(0x8000), -400, -400, 0, 450) \
            or not blocked(capsule(0x8007), 1000, -400, 0, 450) or blocked(capsule(0x8100), 1000, 200, 0, 450) \
            or blocked((0, 0, [(5045, -27966, 1905, 6650, 0x8008, 0x000F, 8)]), 5400, -21000, 3, 450):
        print("re2-sweep self-test FAILED: a capsule's corner or a record that doesn't push", file=sys.stderr)
        return 1
    with tempfile.TemporaryDirectory() as tmp:
        trace = Path(tmp) / "ref.trace"
        trace.write_text("oracle-trace v1 engine=ref\nt=0 room=1:0 fgsys=00000000 fgstat=40000000 fgstop=00000000 fgscn=0000000000000001 "
                         "fgcom=00000000 fgroom=00000000 fgitem=00000000 fgitem2=00 fgkey=0000000000000002 aot=-\n"
                         "t=340 room=5:0 aot=3:02310000\n"
                         "t=344 room=5:0 p=1,0,2,0,1,0,200 e=1,31,5,0,5,0,1,1,0,65,0,0,0 atsce=ff x\n"
                         "t=345 room=5:0 p=1,0,2,0,1,0,190 e=1,31,5,0,5,0,1,1,0,-3,0,0,0 atsce=03 x\n"
                         "t=346 room=5:1 p=1,0,2,0,1,0,0 atsce=05 x\n")
        # The recorder writes the areas when they change: the survey takes the table as the first tick of play has it.
        surveyed = survey_entry(trace, "500")
        if surveyed != {"pos": [1, 0, 2], "areas": ["3:02310000"], "objects": [], "enemies": [[0, 31, 5, 0, 5]]} or survey_entry(trace, "501"):
            print(f"re2-sweep self-test FAILED: the survey reads {surveyed}", file=sys.stderr)
            return 1
        held = new_game_flags(trace)
        door = {"area": 3, "room": "500", "input": "sweep_door.txt"}
        got = (area_reached(door, trace), area_reached(door | {"input": "sweep_press.txt"}, trace), area_reached(door | {"area": 5}, trace),
               area_reached(door | {"room": "501", "area": 5}, trace), armed_reached({"room": "500"}, trace), armed_reached({"room": "501"}, trace))
        # A word's flags count from its top bit, and a bank written as bytes holds each word's low byte first.
        up = held is not None and [flag for flag in ((1, 0), (1, 1), (3, 39), (3, 63), (31, 62), (31, 63), (6, 0)) if flag_up(held, *flag)]
        if up != [(1, 1), (3, 39), (31, 62)] or got != ("room 501", "yes", "no", "yes", "hit, down, hurt", "no"):
            print(f"re2-sweep self-test FAILED: a reference's flags {up}, and what its run reached {got}", file=sys.stderr)
            return 1
    ticks = [int(line.split()[0]) for line in armed_text(30).splitlines() if not line.startswith("#")]
    if ticks != sorted(set(ticks)) or ticks[0] <= OFFSET or ticks[-1] >= ARMED_TICKS:
        print(f"re2-sweep self-test FAILED: the armed input's ticks {ticks}", file=sys.stderr)
        return 1
    if expand_batches(["idle_a"])[:3] != ["idle_a_5", "idle_a_6", "idle_a_7"] or len(batch_names()) != 14 * len(PASSES) + 14 or expand_batches(["play_x"])[0] != "play_x_A":
        print(f"re2-sweep self-test FAILED: the batches {batch_names()}", file=sys.stderr)
        return 1
    # Each side's judging of its own runs is kept, a run each added has its place, one a side took out is gone, and
    # what both judged differently stays as ours.
    sides = [[{"name": name, "expect": expect} for name, expect in side.items()]
             for side in ({"a": 1, "b": 1, "c": 1, "d": 1}, {"a": 2, "b": 1, "e": 1, "c": 2, "d": 1}, {"a": 1, "b": 2, "c": 3, "f": 1})]
    got = merge_runs(*sides)
    if ({run["name"]: run["expect"] for run in got[0]}, got[1]) != ({"a": 2, "b": 2, "e": 1, "c": 2, "f": 1}, ["c"]) \
            or [run["name"] for run in got[0]] != ["a", "b", "e", "c", "f"]:
        print(f"re2-sweep self-test FAILED: two versions of a batch merge as {got}", file=sys.stderr)
        return 1
    # A run one side took out and the other judged is kept as judged, and named.
    kept, gone = {"name": "a", "expect": 1}, {"name": "a", "expect": 2}
    for sides in ([kept], [gone], []), ([kept], [], [gone]):
        if merge_runs(*sides) != ([gone], ["a"]):
            print(f"re2-sweep self-test FAILED: a run judged and taken out merges as {merge_runs(*sides)}", file=sys.stderr)
            return 1
    with tempfile.TemporaryDirectory() as folder:
        def merged(*sides: str) -> tuple[int, str]:
            paths = [Path(folder, name) for name in ("base", "ours", "theirs")]
            for path, text in zip(paths, sides):
                path.write_text(text, encoding="utf-8", newline="\n")
            with contextlib.redirect_stderr(io.StringIO()):
                status = merge(argparse.Namespace(**dict(zip(("base", "ours", "theirs"), map(str, paths)))))
            return status, paths[1].read_bytes().decode()

        def batch(*expects: str) -> str:
            return "\n".join(["# A batch."] + [run_text({"name": name, "room": "100", "expect": expect})
                                               for name, expect in zip("ab", expects)]) + "\n"

        old, mine, other = batch("match", "match"), batch("x", "match"), batch("match", "y")
        got = [merged(old, old, other), merged(old, mine, other), merged(old, mine, batch("z", "y")), merged(old, mine, "[")]
        if got != [(0, other), (0, batch("x", "y")), (1, batch("x", "y")), (129, mine)]:
            print(f"re2-sweep self-test FAILED: a batch's files merge as {got}", file=sys.stderr)
            return 1
    same = {"expect": "match", "matched": "300/300"}
    held = dict.fromkeys(EXPECT_KEYS) | same
    if came_out_new({"a": same, "b": same | {"matched": "1/300"}, "c": same}, {"a": held, "b": held, "c": dict.fromkeys(EXPECT_KEYS)}) != ["b", "c"]:
        print("re2-sweep self-test FAILED: which judged runs are played again", file=sys.stderr)
        return 1
    if not all(parked(*place) for place in ((32000, 0, 29000), (-2915, -32000, -14478), (20000, 20000, 20000))) or parked(-20808, 0, -4543):
        print("re2-sweep self-test FAILED: a parked enemy isn't told from one that stands in its room", file=sys.stderr)
        return 1
    if [object_parked(*place) for place in ((0, 0), (20000, 20000), (-32000, 5), (-4100, -4100), (0, 900))] != [True, True, True, False, False]:
        print("re2-sweep self-test FAILED: a parked object isn't told from one that stands in its room", file=sys.stderr)
        return 1
    # A plan that opens with the status screen is left once that is shut, one that doesn't at once.
    plan = "# Generated.\n363 start\n366\n398 confirm\n400\n" + "".join(f"{tick} cancel run\n{tick + 2}\n" for tick in range(430, 550, 20)) + "560 aim\n"
    got = equipped_at(plan), equipped_at("# Generated.\n350 up\n"), chased_input(plan, [["0"], ["19", "aim", "fire"]])
    got = *got, equipped_at(plan.replace("363", f"{SCENE_OPENED} 412\n363"))
    if got != (186, 0, "# Generated, played by scripts/re2_play.lua.\n344\n363 aim fire\n", 412):
        print(f"re2-sweep self-test FAILED: a chased input is {got}", file=sys.stderr)
        return 1
    # A camera at the origin that looks along +x: a point ahead of it, one to its right and below, one behind.
    level = Camera(struct.pack("<2H6iI", 0, 200 << 7, 0, 0, 0, 1000, 0, 0, 0))
    # One that looks down at 45 degrees: the point it looks at is the picture's middle, and one farther off is above it.
    steep = Camera(struct.pack("<2H6iI", 0, 200 << 7, 0, -1000, 0, 0, 0, 1000, 0))
    got = (level.sees(1000, 0, 0), level.sees(1000, 500, 250), level.sees(-1, 0, 0),
           [round(value, 6) for value in steep.sees(0, 0, 1000)[:2]], steep.sees(0, 0, 2000)[1] < 0 < steep.sees(0, 0, 500)[1])
    if got != ((0, 0, 1000), (-50, 100, 1000), None, [0, 0], True):
        print(f"re2-sweep self-test FAILED: the cameras show {got}", file=sys.stderr)
        return 1
    with tempfile.TemporaryDirectory() as tmp:
        trace = Path(tmp) / "ref.trace"
        trace.write_text("oracle-trace v1 engine=ref\n" + "".join(
            f"t={tick} room=1:1 cam={cut}\n" for tick, cut in ((OFFSET, 0), (OFFSET + 8, 2), (OFFSET + 9, 0), (OFFSET + 24, 5))))
        got = [picture_reached({"room": room, "setup": {"camera": cut}}, trace) for room, cut in (("101", 2), ("102", 2))]
        trace.write_text(f"t={OFFSET + 8} room=1:1 cam=2\nt={OFFSET + 24} room=1:1 cam=2\n")
        got.append(picture_reached({"room": "101", "setup": {"camera": 2}}, trace))
    if got != ["camera 2, camera 5", "another room", "yes"]:
        print(f"re2-sweep self-test FAILED: the cameras a picture run reached are {got}", file=sys.stderr)
        return 1
    # Camera 0 where 1's zones hand it the player, 1 beside the area that fires, 2 in its own quad.
    got = picture_places()
    if got != [([-1200, 0, -1200], 0, "camera 0"), ([1320, 0, -600], 1, "camera 1"), ([0, 0, 1200], 2, "camera 2, which no zone leads to"), 0, 3,
               ("00_quiet", [[4, 26]], True), ("01", None, False), ("02_quiet", [[4, 26]], True), [], [], [0], [1]]:
        print(f"re2-sweep self-test FAILED: the picture pass's places are {got}", file=sys.stderr)
        return 1
    print("re2-sweep self-test ok")
    return 0


# ---------------------------------------------------------------- main


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--scratch", default=None, metavar="DIR",
                        help="work on a manifest of its own in DIR, not the repository's: the play pass's seeds")
    commands = parser.add_subparsers(dest="command", required=True)

    command = commands.add_parser("keep", help="bring runs of a --scratch manifest into the repository's")
    command.add_argument("names", nargs="+", help="run names")
    command.set_defaults(func=keep)

    command = commands.add_parser("generate", help="write batches' runs from the install's room files")
    command.add_argument("--seeds", default="0:1", metavar="FIRST:END", help="the play pass's seeds, a run each for every room")
    command.add_argument("batches", nargs="+")
    command.add_argument("--game", default=None, help="the RE 2 install (else ARKLAY_RE2_ROOT)")
    command.add_argument("--force", action="store_true", help="replace a run whose entry the room files now give differently")
    command.add_argument("--refs", default=None, help=f"references dir (else ARKLAY_RE2_REFS, else {DEFAULT_REFS})")
    command.set_defaults(func=generate)

    command = commands.add_parser("chase", help="play a --scratch manifest's play runs in arklay with a player that sees the game")
    command.add_argument("names", nargs="+", help="batches or run names")
    command.add_argument("--out", required=True, help="output directory (not under /tmp)")
    command.add_argument("--arklay", default=None, help="the binary to play in (else the checkout's own, as the runner's)")
    command.add_argument("--game", default=None, help="the RE 2 install (else ARKLAY_RE2_ROOT)")
    command.add_argument("--cache", default=None, help="the runner's shared cache")
    command.add_argument("--jobs", type=int, default=1)
    command.set_defaults(func=chase)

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
    command.add_argument("--no-frames", action="store_true",
                         help="take no pictures: the traces are all that is judged, and on Windows such a record runs without the game's pace")
    command.set_defaults(func=record)

    command = commands.add_parser("survey", help="record what the original holds in each room, for the passes with a run per area")
    command.add_argument("scenarios", nargs="+", choices=(*SCENARIOS, EX_SCENARIO))
    command.add_argument("--out", required=True, help="output directory (not under /tmp)")
    command.add_argument("--work", required=True, help="the Wine prefixes' base, as record's")
    command.add_argument("--game", default=None, help="the RE 2 install (else ARKLAY_RE2_ROOT)")
    command.add_argument("--jobs", type=int, default=3)
    command.add_argument("--timeout", type=int, default=150, help="seconds one recording may take")
    command.add_argument("--via", default="", metavar="COMMAND", help="run each recording through a machine's job queue")
    command.add_argument("--again", action="store_true", help="survey the rooms the file already holds too")
    command.set_defaults(func=survey)

    command = commands.add_parser("judge", help="replay the runs and write their results into the manifest")
    shared(command, 2)
    command.add_argument("--no-check", action="store_true", help="don't replay once more against the results written")
    command.set_defaults(func=judge)

    command = commands.add_parser("table", help="the results as Markdown")
    command.add_argument("--refs-state", action="store_true", help="show a run with a reference and no result as `recorded`")
    command.add_argument("--refs", default=None)
    command.set_defaults(func=table)

    command = commands.add_parser("merge", help="merge two versions of a batch's file a run at a time (git's merge driver)")
    command.add_argument("base", help="the version both come from (%%O)")
    command.add_argument("ours", help="the current version, which the result replaces (%%A)")
    command.add_argument("theirs", help="the other version (%%B)")
    command.set_defaults(func=merge)

    command = commands.add_parser("batches", help="the batches in working order, and how far each is")
    command.set_defaults(func=batches)

    args = parser.parse_args()
    if getattr(args, "game", None):
        # Resolved here: the runner and the recorder start in the checkout, where a relative path would name
        # another install.
        args.game = str(Path(args.game).expanduser().resolve())
    if args.scratch:
        use_scratch(Path(args.scratch).expanduser().resolve())
    for signum in STOP_SIGNALS[1:]:
        signal.signal(signum, on_signal)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
