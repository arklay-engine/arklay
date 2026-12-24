#!/usr/bin/env python3
"""Oracle comparator for the arklay differential harness.

``compare`` diffs two ``oracle-trace v1`` files (see oracle/trace-v1.md) emitted
by the C++ reference decomp and by arklay, and reports the first divergent tick
and field plus a per-field mismatch summary.

``pixels`` diffs the per-tick capture frames of both engines
(``f%05d.rgba`` from the reference, ``f%05d.bmp`` from arklay) and reports a
tolerance summary with the worst frames.

Usage:
    python scripts/oracle.py compare REF_TRACE ARK_TRACE [--first N]
        [--context N] [--offset N] [--max-scan N] [--json OUT]
    python scripts/oracle.py pixels REF_DIR ARK_DIR [--report N]
        [--diff-dir DIR]
"""

from __future__ import annotations

import argparse
import json
import re
import struct
import sys
from collections.abc import Iterator
from dataclasses import dataclass, field, replace
from pathlib import Path


@dataclass
class Entity:
    slot: int
    fields: dict[str, str]

    def __str__(self) -> str:
        values = ",".join(self.fields[k] for k in ENTITY_FIELDS)
        return f"{self.slot},{values}"


ENTITY_FIELDS = [
    "id",
    "x",
    "y",
    "z",
    "angle",
    "state",
    "beh",
    "as",
    "hp",
    "hit",
    "status",
    "ticks",
]


@dataclass
class Tick:
    t: int
    room: str
    rng: str
    rseed: str
    fade: str
    player: dict[str, str]
    cam: str
    entities: dict[int, Entity] = field(default_factory=dict)
    frame_hash: str = ""
    # RE2's `mot` field: the player's motion state.
    motion: str | None = None
    character: str | None = None
    splayer: str | None = None
    partner: str | None = None
    partner_enemies: str | None = None
    partner_climb: str | None = None
    music: str | None = None
    zombies: str | None = None
    # RE2's `zp` field: the enemies' hidden parts and `Poly_rgb`.
    zombie_parts: str | None = None
    # RE2's `zd` field: each enemy's `Dest`.
    zombie_dests: str | None = None
    # RE2's `esp` field: `Esp_`'s live count and taken slots.
    effects: str | None = None
    # RE2's `neck` field: the first `NECK_VALUES` of the player's neck, those both engines write.
    neck: str | None = None
    # RE2's `pneck` field: where the player's head is in the world.
    neck_position: str | None = None
    # RE2's `xavol` field: `xa_vol`'s level for the voice channel.
    xa_volume: str | None = None
    # RE2's `movie` field: `fg_system & 0x8200`, `Movie_idx` and `Movie_r0`.
    movie: str | None = None
    # The `snd` field: each sound effect started this tick.
    sound: str | None = None
    # RE2's `inv` field: the inventory's slots and how many the player has.
    inventory: str | None = None
    # RE2's item page: arklay's `ip`, the end of the original's `gi`.
    item_page: str | None = None
    # RE2's message state (`fg_message`): arklay's `msg`, the original's `gi` 6th field.
    message: str | None = None
    # RE2's doors' lock bits (`fg_key`, two words in hex).
    door_locks: str | None = None
    # RE2's `scene` field: `fg_status & 0x10`, arklay's `scene` or the original's `fgstat`.
    scene: str | None = None
    # RE2's `om` field: each room object's `Be_flg`, position, `Cdir_y`, `Push_cnt`, `At_sce_no` and `nFloor`.
    objects: str | None = None
    # RE2's screens' own fields: the title's (`ti`, `tlogo`, `tfade`, a `--boot` record's) and the item box's (`ib`, `box`).
    screen: dict[str, str] = field(default_factory=dict)

    def entity_str(self, slot: int) -> str:
        entity = self.entities.get(slot)
        return "absent" if entity is None else str(entity)


PLAYER_FIELDS = ["x", "y", "z", "angle", "beh", "as", "hp"]
# Fields compared only when `--fields` names them.
OPT_IN_FIELDS = {
    "fglock",
    "emspd",
    "esspd",
    "atsce",
    "clk",
    "die",
    "dieview",
    "bolt",
    "box",
    "exb",
    "exbm",
    "exd",
    "exe",
    "exo",
    "ext",
    "fgcom",
    "fgitem",
    "fgitem2",
    "fgkey",
    "fgroom",
    "fgscn",
    "fgstat",
    "fguse",
    "fl",
    "gal",
    "galv",
    "gm",
    "hk",
    "ib",
    "inv",
    "kc",
    "kcj",
    "kcm",
    "ip",
    "map",
    "mapfg",
    "movie",
    "msg",
    "neck",
    "om",
    "opt",
    "pc",
    "pl",
    "pneck",
    "pon",
    "prep",
    "pro",
    "prs",
    "prz",
    "rc",
    "rk",
    "res",
    "rest",
    "rfade",
    "rmus",
    "scene",
    "scv",
    "snd",
    "spc",
    "spe",
    "spl",
    "sv",
    "svs",
    "svb",
    "tfade",
    "tfade2",
    "tfade3",
    "ti",
    "tlogo",
    "tsel",
    "tw",
    "tx",
    "xavol",
    "zd",
    "zo",
    "zp",
}
# A screen's own fields, compared only when named. `gm` (the game mode) is the original's `gi`
# first value (`game_mode`); arklay's `gm` follows only the typewriter's path, so only typewriter
# runs name it.
SCREEN_FIELDS = (
    "atsce",
    "clk",
    "die",
    "dieview",
    "bolt",
    "box",
    "exb",
    "exbm",
    "exd",
    "exe",
    "exo",
    "ext",
    "fgcom",
    "fgitem",
    "fgitem2",
    "fgroom",
    "fgscn",
    "fguse",
    "fl",
    "gal",
    "galv",
    "gm",
    "hk",
    "ib",
    "kc",
    "kcj",
    "kcm",
    "map",
    "mapfg",
    "opt",
    "pc",
    "pl",
    "pon",
    "prep",
    "pro",
    "prs",
    "prz",
    "rc",
    "rk",
    "res",
    "rest",
    "rfade",
    "rmus",
    "scv",
    "sv",
    "svs",
    "svb",
    "tfade",
    "tfade2",
    "tfade3",
    "ti",
    "tlogo",
    "tsel",
    "tw",
    "tx",
    "zo",
)


def normalize_room(stage: str, room: str) -> str:
    """Accept both the 3-digit form (1:106) and the byte form (1:6)."""
    value = int(room, 16)
    if value > 255:
        value &= 0xFF
    return f"{int(stage)}:{value}"


# `neck`'s flags, joint, whether it aims at another work, and the joint's turn: arklay writes no more. A turn is
# compared within a full turn, which is all `Rot_neck` and the joint's matrix read of it: the original's keeps the full
# turns of the pose it blended from.
NECK_VALUES = 5


def neck_values(text: str | None) -> str | None:
    """The values of a `neck` field both engines write."""
    if text is None or text == "-":
        return text
    values = text.split(",")[:NECK_VALUES]
    return ",".join(values[:3] + [str(int(turn) & 0xFFF) for turn in values[3:]])


def normalize_fade(text: str) -> str:
    """An inactive fade (state < 0) only compares as inactive.

    The two engines leave different stale counters once the accumulator has
    run negative (the reference keeps the last step, arklay zeroes it), so
    only the active range compares counter and state.
    """
    counter, state = text.split(":")
    if int(state) < 0:
        return "inactive"
    return f"{counter}:{state}"


def item_page(fields: dict[str, str]) -> str | None:
    """RE2's status screen item page: arklay's `ip`, or the original's `gi`
    without the game mode, the screen's routines and the message state."""
    if "ip" in fields:
        return fields["ip"]
    if "gi" not in fields:
        return None
    parts = fields["gi"].split(",")
    return ",".join([parts[4]] + parts[6:])


def message_state(fields: dict[str, str]) -> str | None:
    """RE2's message state: arklay's `msg`, or the original's `gi` 6th field."""
    if "msg" in fields:
        return fields["msg"]
    if "gi" not in fields:
        return None
    return fields["gi"].split(",")[5]


# `fg_status`'s bits `fgstat` leaves out: those arklay keeps outside its bank, 0x40 (a message or a hit
# holds the game), 0x80 (`pl_mv_05`'s 0xc0), 0x100 (the camera's lock, `camera.locked`) and 0x8000 (the
# get-item window, the status screen or the box); and 0x100000 (the cut change), which the runs' references
# have never been compared on. `fglock` compares 0x100 for the runs that name it: arklay's bank holds that bit
# as the scripts write it and as `Set_room` masks it, but not as the death, the drawer or an enemy locks the camera.
FGSTAT_COMPARED = 0xFFEF7E3F
# `fg_status`'s 0x100, the camera's lock.
FGSTAT_CUT_LOCK = 0x100


def status_flags(fields: dict[str, str]) -> str | None:
    """RE2's `fgstat` through `FGSTAT_COMPARED`, on both sides."""
    if "fgstat" not in fields:
        return None
    return f"{int(fields['fgstat'], 16) & FGSTAT_COMPARED:08x}"


def cut_lock(fields: dict[str, str]) -> str | None:
    """RE2's `fglock`: `fgstat`'s `FGSTAT_CUT_LOCK` on both sides, 1 or 0."""
    if "fgstat" not in fields:
        return None
    return str(int(int(fields["fgstat"], 16) & FGSTAT_CUT_LOCK != 0))


def scene(fields: dict[str, str]) -> str | None:
    """RE2's scene bit (`fg_status & 0x10`, the bars): arklay's `scene`, or
    bit 4 of the original's `fgstat`."""
    if "scene" in fields:
        return fields["scene"]
    if "fgstat" not in fields:
        return None
    return str((int(fields["fgstat"], 16) >> 4) & 1)


def game_mode(fields: dict[str, str]) -> None:
    """The original's `gi` first value as arklay's `gm` (its game mode)."""
    if "gi" in fields:
        fields.setdefault("gm", fields["gi"].split(",")[0])


def parse_trace(path: str) -> list[Tick]:
    return list(trace_ticks(path))


def trace_ticks(path: str) -> Iterator[Tick]:
    """A trace's ticks one at a time, for a trace too long to hold whole."""
    with open(path, "r", encoding="utf-8") as handle:
        header = handle.readline().strip()
        if not header.startswith("oracle-trace v1"):
            raise SystemExit(f"{path}: not an oracle trace (header: {header!r})")
        for line in handle:
            line = line.strip()
            if line:
                yield parse_tick(line)


def parse_tick(line: str) -> Tick:
    """One line of a trace, without its newline."""
    tokens = line.split(" ")
    fields: dict[str, str] = {}
    entities: dict[int, Entity] = {}
    player_values: dict[str, str] = {}
    for token in tokens:
        key, _, value = token.partition("=")
        if key == "e":
            parts = value.split(",")
            slot = int(parts[0])
            values = dict(zip(ENTITY_FIELDS, parts[1:]))
            entities[slot] = Entity(slot, values)
        elif key == "p":
            values = value.split(",")
            player_values = dict(zip(PLAYER_FIELDS, values))
        else:
            fields[key] = value
    game_mode(fields)
    stage, _, room = fields["room"].partition(":")
    return Tick(
        t=int(fields["t"]),
        room=normalize_room(stage, room),
        rng=fields.get("rng", "-"),
        rseed=fields.get("rseed", "-"),
        fade=normalize_fade(fields.get("fade", "0:-1")),
        player=player_values,
        cam=fields.get("cam", "-"),
        entities=entities,
        frame_hash=fields.get("f", ""),
        motion=fields.get("mot"),
        character=fields.get("em"),
        splayer=fields.get("es"),
        partner=fields.get("spl"),
        partner_enemies=fields.get("spe"),
        partner_climb=fields.get("spc"),
        music=fields.get("bgm"),
        zombies=fields.get("zm"),
        zombie_parts=fields.get("zp"),
        zombie_dests=fields.get("zd"),
        effects=fields.get("esp"),
        neck=neck_values(fields.get("neck")),
        neck_position=fields.get("pneck"),
        xa_volume=fields.get("xavol"),
        movie=fields.get("movie"),
        sound=fields.get("snd"),
        inventory=fields.get("inv"),
        item_page=item_page(fields),
        message=message_state(fields),
        door_locks=fields.get("fgkey"),
        scene=scene(fields),
        objects=fields.get("om"),
        screen={
            **{key: fields[key] for key in SCREEN_FIELDS if key in fields},
            **({"fgstat": status_flags(fields), "fglock": cut_lock(fields)} if "fgstat" in fields else {}),
            # `Spiral_move`'s eye and target: the original's field goes on with the `Be_flg`s.
            **({"dieview": ",".join(fields["dieview"].split(",")[:6])} if "dieview" in fields else {}),
        },
    )


def character_fields(name: str, row: str) -> list[tuple[str, str]]:
    """A character's row (`em`, `es`) and, where it has them, its three speeds under a name of their own."""
    values = row.split(",")
    return [(name, ",".join(values[:13]))] + ([(f"{name}spd", ",".join(values[13:16]))] if len(values) > 13 else [])


def tick_fields(tick: Tick) -> list[tuple[str, str]]:
    items: list[tuple[str, str]] = [
        ("room", tick.room),
        ("rng", tick.rng),
        ("rseed", tick.rseed),
        ("fade", tick.fade),
        ("cam", tick.cam),
    ]
    for name in PLAYER_FIELDS:
        items.append((f"p.{name}", tick.player.get(name, "?")))
    if tick.motion is not None:
        items.append(("mot", tick.motion))
    if tick.character is not None:
        # Without the speed, which is `emspd`'s: nothing reads what the work's
        # memory or `Joint_move` leaves in `Spd` before `Spl_sce*` sets it.
        items.extend(character_fields("em", tick.character))
    if tick.splayer is not None:
        items.extend(character_fields("es", tick.splayer))
    if tick.partner is not None:
        # Without `Timer2` and `Timer3`, which `Sce_em_set` leaves as the
        # work's memory held them until a state writes them. Without
        # `At_em_flg` (the last) and the touch count (the 8th) too: nothing
        # writes a partner's `At_em_flg`, which stays as the memory held it
        # at the room's load, and its `0x8000` is all that `Spl_Auto` counts
        # the touch by, a count nothing reads.
        values = tick.partner.split(",")
        items.append(("spl", ",".join(values[:7] + values[8:11] + values[13:21])))
    if tick.partner_enemies is not None:
        items.append(("spe", tick.partner_enemies))
    if tick.partner_climb is not None:
        items.append(("spc", tick.partner_climb))
    if tick.music is not None:
        items.append(("bgm", tick.music))
    if tick.neck is not None:
        items.append(("neck", tick.neck))
    if tick.neck_position is not None:
        items.append(("pneck", tick.neck_position))
    if tick.xa_volume is not None:
        items.append(("xavol", tick.xa_volume))
    if tick.movie is not None:
        items.append(("movie", tick.movie))
    if tick.sound is not None:
        items.append(("snd", tick.sound))
    if tick.inventory is not None:
        items.append(("inv", tick.inventory))
    if tick.item_page is not None:
        items.append(("ip", tick.item_page))
    if tick.message is not None:
        items.append(("msg", tick.message))
    if tick.door_locks is not None:
        items.append(("fgkey", tick.door_locks))
    if tick.scene is not None:
        items.append(("scene", tick.scene))
    for key, value in sorted(tick.screen.items()):
        values = value.split(",")
        if key == "pl" and len(values) > 2:
            # `Max_life` on its own, so that a run can leave it out and keep the rest; `pl` names both.
            items.append(("pl", ",".join(values[:2] + values[3:])))
            items.append(("plmax", values[2]))
        else:
            items.append((key, value))
    if tick.zombies not in (None, "-"):
        # Without the speed, which a zombie that's standing leaves stale.
        for row in tick.zombies.split(";"):
            slot, _, values = row.partition(":")
            items.append((f"zm{slot}", ",".join(values.split(",")[:14])))
    if tick.zombie_parts is not None:
        items.append(("zp", tick.zombie_parts))
    if tick.objects not in (None, "-"):
        for row in tick.objects.split(";"):
            slot, _, values = row.partition(":")
            items.append((f"om{slot}", values))
    if tick.zombie_dests is not None:
        items.append(("zd", tick.zombie_dests))
    if tick.effects is not None:
        live, _, rows = tick.effects.partition("/")
        rows = [] if rows == "-" else rows.split(";")
        items.append(("espn", live))
        # The kinds and rows that are out, without their slots: one effect
        # missing on one side moves the slot of every later one.
        items.append(("espk", ",".join(sorted(
            ":".join(row.partition(":")[2].split(",")[2:4]) for row in rows))))
        for row in rows:
            slot, _, values = row.partition(":")
            items.append((f"esp{slot}", values))
    for slot in sorted(tick.entities):
        entity = tick.entities[slot]
        for name in ENTITY_FIELDS:
            items.append((f"e{slot}.{name}", entity.fields.get(name, "?")))
    return items


# The other names `--fields` may hold: a tick's own fields, and the patterns `selected` reads.
NAMED_FIELDS = {
    "room", "rng", "rseed", "fade", "cam", "mot", "em", "es", "emspd", "esspd", "spl", "spe", "spc", "bgm", "neck", "pneck", "xavol",
    "movie", "snd", "inv", "ip", "msg", "fgkey", "fgstat", "fglock", "scene", "zp", "zd", "esp", "espn", "espk", "zm*",
    "om*", "e*", "plmax",
}
# A slot as a trace's key spells it: `tick_fields` writes an entity's from the number it parsed, so `e01.x` names
# nothing.
SLOT = r"(0|[1-9][0-9]*)"


def comparable(name: str) -> bool:
    """Whether `name` is a field the comparison reads from a trace. A name it doesn't know would select nothing,
    and a run that lists it would pass without the field ever being compared."""
    if name in NAMED_FIELDS or name in SCREEN_FIELDS:
        return True
    if name.startswith("p."):
        return name[2:] in PLAYER_FIELDS
    if re.fullmatch(f"(zm|om|esp){SLOT}", name, re.ASCII):
        return True
    entity = re.fullmatch(f"e-?{SLOT}\\.(.+)", name, re.ASCII)
    return bool(entity) and entity.group(2) in ENTITY_FIELDS


def checked_fields(text: str | None) -> list[str] | None:
    """A `--fields` list, each name one the comparison reads."""
    if not text:
        return None
    names = text.split(",")
    unknown = [name for name in names if not comparable(name)]
    if unknown:
        raise SystemExit(f"the comparison has no field {', '.join(unknown)}")
    return names


def selected(key: str, fields: list[str] | None) -> bool:
    """Whether `key` is compared: `None` compares everything but the opt-in
    fields, else a name, `zm*` (every enemy slot's `zm<slot>`) or `e*`. The
    `esp` keys are opt-in: `esp` selects all of them, `espn` and `espk` only
    themselves. So are the room objects' `om<n>`: `om*` selects every one."""
    if key.startswith("esp"):
        return fields is not None and (key in fields or "esp" in fields)
    if key == "plmax":
        return fields is not None and (key in fields or "pl" in fields)
    if key.startswith("om") and key[2:].isdigit():
        return fields is not None and (key in fields or "om*" in fields)
    if fields is None:
        return key not in OPT_IN_FIELDS
    if key in fields:
        return True
    if key.startswith("zm") and key[2:].isdigit() and "zm*" in fields:
        return True
    return key.startswith("e") and "e*" in fields


def untraced_slots(ref: Tick) -> dict[str, str]:
    """The enemy slots a reference shows in play in `e` (as slot + 1) but doesn't list in `zm`, each with its
    id: the recorder that made it didn't trace that id yet (`traced_enemy` in oracle-re2.py), so the reference has
    nothing to compare the other side's rows for it with. `e` and `zm` are read on the same stop and both list a
    work by `Be_flg`'s bit 0, so an id the recorder traced is never in one without the other. `e` lists the first
    16 slots only, so a work in a later one (one an enemy makes: the roaches, the larvae) isn't covered."""
    if ref.zombies is None:
        return {}
    listed = {row.partition(":")[0] for row in ref.zombies.split(";")} if ref.zombies != "-" else set()
    return {
        str(slot - 1): entity.fields.get("id", "")
        for slot, entity in ref.entities.items()
        if slot > 0 and str(slot - 1) not in listed
    }


def drop_untraced(ref: Tick, other: Tick) -> Tick:
    """`other` (the other side's tick of the same moment) without what `untraced_slots` says `ref` can't answer:
    the rows of `zm`, `zp` and `zd` of such a slot when `zm` holds the same id there. The rows are the recorder's
    by id together (`zombie_trace`, `zombie_parts_trace`, `zombie_dest_trace`), and they go from the whole tick,
    before any field is chosen, so a comparison of `zp` or `zd` alone loses them too."""
    slots = untraced_slots(ref)
    if not slots or other.zombies in (None, "-"):
        return other
    gone = {
        slot for slot, _, values in (row.partition(":") for row in other.zombies.split(";"))
        if slot in slots and values.split(",")[0] == slots[slot]
    }
    if not gone:
        return other

    def kept(rows: str | None) -> str | None:
        if rows in (None, "-"):
            return rows
        return ";".join(row for row in rows.split(";") if row.partition(":")[0] not in gone) or "-"

    return replace(other, zombies=kept(other.zombies), zombie_parts=kept(other.zombie_parts),
                   zombie_dests=kept(other.zombie_dests))


def compare_pair(ref: list[Tick], ark: list[Tick], ref_offset: int, ark_offset: int,
                 first: int, context: int, fields: list[str] | None = None) -> dict:
    """Compare the two traces at the given start offsets."""
    length = min(len(ref) - ref_offset, len(ark) - ark_offset)
    first_divergences: list[dict] = []
    mismatch_counts: dict[str, int] = {}
    first_divergent_index: int | None = None
    matched_ticks = 0

    for i in range(length):
        left = ref[ref_offset + i]
        right = ark[ark_offset + i]
        left_fields = {k: v for k, v in tick_fields(left) if selected(k, fields)}
        right_fields = {k: v for k, v in tick_fields(drop_untraced(left, right)) if selected(k, fields)}
        keys = sorted(set(left_fields) | set(right_fields))
        differences = [
            (key, left_fields.get(key, "absent"), right_fields.get(key, "absent"))
            for key in keys
            if left_fields.get(key, "absent") != right_fields.get(key, "absent")
        ]
        if differences:
            if first_divergent_index is None:
                first_divergent_index = i
            for key, _, _ in differences:
                mismatch_counts[key] = mismatch_counts.get(key, 0) + 1
            if len(first_divergences) < first:
                first_divergences.append(
                    {
                        "index": i,
                        "ref_t": left.t,
                        "ark_t": right.t,
                        "differences": differences,
                    }
                )
        else:
            matched_ticks += 1

    context_rows: list[dict] = []
    if first_divergent_index is not None and context > 0:
        start = max(0, first_divergent_index - context)
        end = min(length, first_divergent_index + context + 1)
        for i in range(start, end):
            left = ref[ref_offset + i]
            right = ark[ark_offset + i]
            context_rows.append(
                {
                    "index": i,
                    "ref": tick_line(left),
                    "ark": tick_line(right),
                }
            )

    return {
        "length": length,
        "matched_ticks": matched_ticks,
        "first_divergent_index": first_divergent_index,
        "first_divergences": first_divergences,
        "mismatch_counts": dict(
            sorted(mismatch_counts.items(), key=lambda item: -item[1])
        ),
        "context": context_rows,
        "ref_offset": ref_offset,
        "ark_offset": ark_offset,
    }


def tick_line(tick: Tick) -> str:
    entities = " ".join(f"e={tick.entity_str(slot)}" for slot in sorted(tick.entities))
    player = ",".join(tick.player.get(name, "?") for name in PLAYER_FIELDS)
    return (
        f"t={tick.t} room={tick.room} rng={tick.rng} rseed={tick.rseed} "
        f"fade={tick.fade} p={player} cam={tick.cam} {entities} f={tick.frame_hash}"
        + ("" if tick.effects is None else f" esp={tick.effects}")
    )


def find_best_alignment(ref: list[Tick], ark: list[Tick], max_scan: int) -> dict:
    """Try start offsets to find the one with the longest identical prefix."""
    best: dict | None = None
    for offset in range(max_scan + 1):
        if offset >= len(ref) or offset >= len(ark):
            break
        length = min(len(ref) - offset, len(ark) - offset)
        matched = 0
        for i in range(length):
            if [item for item in tick_fields(ref[offset + i]) if selected(item[0], None)] \
                    == [item for item in tick_fields(ark[i]) if selected(item[0], None)]:
                matched += 1
            else:
                break
        if best is None or matched > best["matched"]:
            best = {"offset": offset, "matched": matched}
    return best or {"offset": 0, "matched": 0}


def read_rgba_capture(path: Path) -> tuple[int, int, bytes]:
    """Read the reference's ``RE1CAP <w> <h>\\n`` + RGBA capture (top-down)."""
    data = path.read_bytes()
    newline = data.index(b"\n")
    header = data[:newline].decode("ascii").split()
    if header[0] != "RE1CAP":
        raise SystemExit(f"{path}: not a RE1CAP capture")
    width, height = int(header[1]), int(header[2])
    pixels = data[newline + 1:]
    if len(pixels) != width * height * 4:
        raise SystemExit(f"{path}: expected {width * height * 4} pixel bytes, got {len(pixels)}")
    return width, height, pixels


def read_bmp(path: Path) -> tuple[int, int, bytes]:
    """Read an 8-bit indexed or 24-bit BMP into top-down RGB bytes (3/pixel)."""
    data = path.read_bytes()
    if data[:2] != b"BM":
        raise SystemExit(f"{path}: not a BMP")
    offset = struct.unpack_from("<I", data, 10)[0]
    header_size = struct.unpack_from("<I", data, 14)[0]
    width, height = struct.unpack_from("<ii", data, 18)
    depth = struct.unpack_from("<H", data, 28)[0]
    if depth not in (8, 24, 32):
        raise SystemExit(f"{path}: unsupported BMP depth {depth}")
    top_down = height < 0
    height = abs(height)
    palette: list[tuple[int, int, int]] = []
    if depth == 8:
        colors = struct.unpack_from("<I", data, 46)[0] or 256
        palette_start = 14 + header_size
        for index in range(colors):
            b, g, r, _ = data[palette_start + index * 4: palette_start + index * 4 + 4]
            palette.append((r, g, b))
    stride = ((width * depth // 8) + 3) & ~3
    rows: list[bytes] = []
    for row in range(height):
        source = offset + row * stride
        line = bytearray()
        if depth == 8:
            for column in range(width):
                line += bytes(palette[data[source + column]])
        else:
            step = depth // 8
            for column in range(width):
                b, g, r = data[source + column * step: source + column * step + 3]
                line += bytes((r, g, b))
        rows.append(bytes(line))
    if not top_down:
        rows.reverse()
    return width, height, b"".join(rows)


def rgba_to_rgb(pixels: bytes) -> bytes:
    """Drop the alpha channel of a top-down RGBA buffer."""
    out = bytearray(len(pixels) // 4 * 3)
    for i in range(0, len(pixels), 4):
        out[i // 4 * 3: i // 4 * 3 + 3] = pixels[i:i + 3]
    return bytes(out)


def write_ppm(path: Path, width: int, height: int, rgb: bytes) -> None:
    with open(path, "wb") as handle:
        handle.write(f"P6\n{width} {height}\n255\n".encode("ascii"))
        handle.write(rgb)


def pixel_diff(ref_rgb: bytes, ark_rgb: bytes, width: int, height: int) -> dict:
    """Per-frame diff metrics between two RGB buffers."""
    total = width * height
    differing = 0
    beyond = {8: 0, 32: 0}
    total_error = 0
    max_delta = 0
    worst_x = worst_y = 0
    for i in range(0, len(ref_rgb), 3):
        delta = 0
        for channel in range(3):
            difference = abs(ref_rgb[i + channel] - ark_rgb[i + channel])
            delta = max(delta, difference)
            total_error += difference
        if delta > 0:
            differing += 1
            for threshold in beyond:
                if delta > threshold:
                    beyond[threshold] += 1
        if delta > max_delta:
            max_delta = delta
            pixel = i // 3
            worst_x, worst_y = pixel % width, pixel // width
    return {
        "total": total,
        "differing": differing,
        "beyond_8": beyond[8],
        "beyond_32": beyond[32],
        "mean_error": total_error / (total * 3),
        "max_delta": max_delta,
        "worst_x": worst_x,
        "worst_y": worst_y,
    }


def pixels_command(args: argparse.Namespace) -> int:
    ref_dir = Path(args.ref_dir)
    ark_dir = Path(args.ark_dir)
    ref_files = {int(p.stem[1:]): p for p in ref_dir.glob("f*.rgba")}
    ark_files = {int(p.stem[1:]): p for p in ark_dir.glob("f*.bmp")}
    ticks = sorted(set(ref_files) & set(ark_files))
    if not ticks:
        raise SystemExit("no matching capture frames")
    missing_ref = sorted(set(ark_files) - set(ref_files))
    missing_ark = sorted(set(ref_files) - set(ark_files))

    diff_dir = Path(args.diff_dir) if args.diff_dir else None
    if diff_dir:
        diff_dir.mkdir(parents=True, exist_ok=True)

    rows: list[dict] = []
    for tick in ticks:
        ref_w, ref_h, ref_pixels = read_rgba_capture(ref_files[tick])
        ark_w, ark_h, ark_pixels = read_bmp(ark_files[tick])
        if (ref_w, ref_h) != (ark_w, ark_h):
            raise SystemExit(
                f"frame {tick}: size mismatch ref {ref_w}x{ref_h} ark {ark_w}x{ark_h}"
            )
        ref_rgb = rgba_to_rgb(ref_pixels)
        metrics = pixel_diff(ref_rgb, ark_pixels, ref_w, ref_h)
        metrics["tick"] = tick
        rows.append(metrics)

    identical = sum(1 for row in rows if row["differing"] == 0)
    print(f"frames: {len(rows)} compared, {identical} byte-identical RGB")
    if missing_ref:
        print(f"missing in ref: {missing_ref[:10]}")
    if missing_ark:
        print(f"missing in ark: {missing_ark[:10]}")
    print(f"{'tick':>6} {'diff%':>7} {'>8':>6} {'>32':>6} {'mean':>7} {'max':>4}  worst")
    for row in sorted(rows, key=lambda r: -r["differing"])[: args.report]:
        percent = 100.0 * row["differing"] / row["total"]
        print(
            f"{row['tick']:>6} {percent:>6.2f}% {row['beyond_8']:>6} "
            f"{row['beyond_32']:>6} {row['mean_error']:>7.3f} {row['max_delta']:>4}  "
            f"({row['worst_x']},{row['worst_y']})"
        )
    worst = max(rows, key=lambda r: r["differing"])
    print(
        f"\nworst frame {worst['tick']}: {100.0 * worst['differing'] / worst['total']:.2f}% "
        f"differing, mean error {worst['mean_error']:.3f}/255"
    )
    if diff_dir:
        tick = worst["tick"]
        ref_w, ref_h, ref_pixels = read_rgba_capture(ref_files[tick])
        ark_w, ark_h, ark_pixels = read_bmp(ark_files[tick])
        ref_rgb = rgba_to_rgb(ref_pixels)
        amplified = bytearray()
        for i in range(len(ref_rgb)):
            amplified.append(min(255, abs(ref_rgb[i] - ark_pixels[i]) * 8))
        write_ppm(diff_dir / f"diff_f{tick:05d}.ppm", ref_w, ref_h, bytes(amplified))
        write_ppm(diff_dir / f"ref_f{tick:05d}.ppm", ref_w, ref_h, ref_rgb)
        write_ppm(diff_dir / f"ark_f{tick:05d}.ppm", ark_w, ark_h, ark_pixels)
        print(f"wrote diff/ref/ark PPMs for frame {tick} to {diff_dir}")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    compare = sub.add_parser("compare", help="compare two oracle traces")
    compare.add_argument("ref_trace")
    compare.add_argument("ark_trace")
    compare.add_argument("--first", type=int, default=5)
    compare.add_argument("--context", type=int, default=3)
    compare.add_argument("--offset", type=int, default=None,
                         help="force this start offset for the reference trace")
    compare.add_argument("--ark-offset", type=int, default=0)
    compare.add_argument("--max-scan", type=int, default=600,
                         help="scan this many start offsets for the best alignment")
    compare.add_argument("--json", dest="json_out", default=None)
    compare.add_argument("--fields", default=None,
                         help="comma-separated fields to compare (room, cam, p.x, ..., zm0, e*; "
                              "zm* selects every enemy slot's zm<slot>; "
                              "the opt-in esp, or espn/espk alone, compare the effect pool; "
                              "the opt-in om<n>, or om* for all, compare the room objects); "
                              "default: every field")

    pixels = sub.add_parser("pixels", help="compare the capture frame directories")
    pixels.add_argument("ref_dir")
    pixels.add_argument("ark_dir")
    pixels.add_argument("--report", type=int, default=10,
                        help="show this many worst frames")
    pixels.add_argument("--diff-dir", default=None,
                        help="write ref/ark/diff PPMs for the worst frame here")
    args = parser.parse_args()

    if args.command == "pixels":
        return pixels_command(args)

    ref = parse_trace(args.ref_trace)
    ark = parse_trace(args.ark_trace)
    print(f"ref: {len(ref)} ticks, ark: {len(ark)} ticks")

    scan = args.max_scan if args.offset is None else args.offset
    alignment = find_best_alignment(ref, ark, scan)
    if args.offset is not None:
        alignment = {"offset": args.offset, "matched": alignment["matched"]}
    print(
        f"alignment: ref offset {alignment['offset']} matches ark offset "
        f"{args.ark_offset} for {alignment['matched']} consecutive ticks"
    )

    result = compare_pair(
        ref, ark, alignment["offset"], args.ark_offset, args.first, args.context,
        checked_fields(args.fields),
    )
    result["alignment_scan"] = alignment

    if result["first_divergent_index"] is None:
        print(f"MATCH: {result['length']} ticks identical")
    else:
        index = result["first_divergent_index"]
        print(
            f"first divergence at aligned index {index} "
            f"(ref t={ref[alignment['offset'] + index].t}, "
            f"ark t={ark[args.ark_offset + index].t})"
        )
        for divergence in result["first_divergences"]:
            print(f"\n-- aligned index {divergence['index']} --")
            for key, left, right in divergence["differences"]:
                print(f"  {key}: ref={left} ark={right}")
        print("\nmismatch counts (top 20):")
        for key, count in list(result["mismatch_counts"].items())[:20]:
            print(f"  {count:6d}  {key}")

    if result["context"]:
        print("\ncontext:")
        for row in result["context"]:
            print(f"  [{row['index']}] ref {row['ref']}")
            print(f"  [{row['index']}] ark {row['ark']}")

    if args.json_out:
        with open(args.json_out, "w", encoding="utf-8") as handle:
            json.dump(result, handle, indent=2)
        print(f"\nwrote {args.json_out}")

    return 0 if result["first_divergent_index"] is None else 1


if __name__ == "__main__":
    sys.exit(main())
