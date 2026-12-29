"""The play pass's input (scripts/re2-sweep.py, oracle/re2.md, "The room sweep"): a player who goes after things.

A run's setup and its input are worked out from the run's seed and the room's own data alone, before either game plays:
the same file goes to both. So nothing here sees the game: a plan walks a modelled body (its turn, its speeds, the
floor's cells) to where the survey says things stand, and what the enemies do to it in play takes it elsewhere. A plan
goes back to fighting, struggling and healing often enough for that not to matter.
"""

from __future__ import annotations

import collections
import hashlib
import math

# What a standing turn, a walk and a run make a tick, measured on the probe pass.
TURN, WALK, RUN = 80, 78, 190
# The cells of a floor (`CELL` of re2-sweep.py).
CELL = 120

# A character's weapons: (item, its rounds' item, the rounds in it, the ticks from a trigger's pull to the next one, how
# long the trigger is held). The new game's own handgun first; the two-slot weapons (0x0E to 0x12) take two slots.
WEAPONS = {
    "leon": ((0x02, 0x14, 18, 15, 4), (0x01, 0, 1, 34, 6), (0x05, 0x16, 8, 32, 4), (0x06, 0x16, 8, 44, 4),
             (0x07, 0x15, 5, 34, 4), (0x08, 0x15, 7, 38, 4), (0x0F, 0x1B, 100, 60, 40), (0x10, 0x17, 100, 60, 40),
             (0x11, 0, 4, 90, 4), (0x12, 0, 100, 90, 75)),
    "claire": ((0x03, 0x14, 13, 15, 4), (0x01, 0, 1, 34, 6), (0x09, 0x18, 6, 40, 4), (0x0A, 0x19, 6, 40, 4),
               (0x0B, 0x1A, 6, 40, 4), (0x0C, 0x1D, 18, 26, 4), (0x0D, 0x14, 6, 16, 4), (0x0E, 0x1C, 100, 50, 30),
               (0x0F, 0x1B, 100, 60, 40), (0x11, 0, 4, 90, 4), (0x12, 0, 100, 90, 75)),
}
TWO_SLOTS = range(0x0E, 0x13)
# Green, red and blue herbs, and the first aid spray.
GREEN, RED, BLUE, SPRAY = 0x26, 0x27, 0x28, 0x23
# A count that is never spent.
ENDLESS = 255
KNIFE = 0x01


class Dice:
    """A stream of numbers from a text, the same on every system and Python."""

    def __init__(self, seed: str) -> None:
        self.seed, self.count = seed, 0

    def below(self, limit: int) -> int:
        self.count += 1
        digest = hashlib.sha256(f"{self.seed}/{self.count}".encode()).digest()
        return int.from_bytes(digest[:8], "little") % limit

    def chance(self, percent: int) -> bool:
        return self.below(100) < percent

    def between(self, low: int, high: int) -> int:
        return low + self.below(high - low + 1)

    def pick(self, options):
        return options[self.below(len(options))]

    def weighted(self, options: list[tuple[int, object]]):
        roll = self.below(sum(weight for weight, _ in options))
        for weight, option in options:
            roll -= weight
            if roll < 0:
                return option
        raise AssertionError("weights")


def kit(dice: Dice, character: str, knife: bool = True) -> dict:
    """What the run starts with: the new game's handgun in the hand, another weapon or two, their rounds, herbs; the
    life, the poison, the difficulty and `Rnd`'s word. Without `knife` the other weapon isn't one."""
    weapons = [row for row in WEAPONS[character] if knife or row[0] != KNIFE]
    main = dice.pick(weapons[1:]) if dice.chance(80) else weapons[0]
    handgun = weapons[0]
    slots: list[tuple[int, int]] = [(handgun[0], dice.pick((handgun[2], handgun[2], 1, 3, ENDLESS)))]
    if main is not handgun:
        rounds = 1 if main[0] == KNIFE else dice.weighted([(5, main[2]), (2, max(1, main[2] // 3)), (2, ENDLESS)])
        # `Set_item` puts a two-slot weapon in the first two slots and moves the rest down.
        slots.insert(0 if main[0] in TWO_SLOTS else 1, (main[0], rounds))
    held = {item: index for index, (item, _) in enumerate(slots)}
    room = 8 - sum(1 + (item in TWO_SLOTS) for item, _ in slots)
    spare = [(ammo, count) for ammo, count in (((main[1]), dice.between(5, 60)), (handgun[1], dice.between(5, 60))) if ammo]
    if len(spare) == 2 and spare[0][0] == spare[1][0]:
        spare.pop()
    herbs = [(dice.pick((GREEN, GREEN, RED, BLUE, SPRAY)), 1) for _ in range(dice.between(1, 4))]
    slots += (spare + herbs)[:room]
    return {
        "weapon": main, "handgun": handgun, "held": held, "items": slots,
        "life": dice.weighted([(5, 200), (2, 120), (2, 60), (2, 25), (1, 8)]),
        "poison": dice.chance(15),
        "difficulty": dice.weighted([(5, "normal"), (3, "hard"), (2, "easy")]),
        "rnd": dice.below(0x10000),
    }


def cells_of(items: list[tuple[int, int]]) -> list[int]:
    """The inventory slot each item starts at: a two-slot weapon takes the next one too."""
    cells, at = [], 0
    for item, _ in items:
        cells.append(at)
        at += 1 + (item in TWO_SLOTS)
    return cells


def inventory(items: list[tuple[int, int]]) -> list[tuple[int, int, int]]:
    """The first eight inventory slots, each (item, count, mark): `Item_work`'s mark is 1 and 2 on a two-slot weapon's
    halves, which hold one count."""
    slots = []
    for item, count in items:
        slots += [(item, count, 1), (item, count, 2)] if item in TWO_SLOTS else [(item, count, 0)]
    return slots + [(0, 0, 0)] * (8 - len(slots))


def carry(gear: dict, items: tuple[int, ...]) -> None:
    """Put `items` behind the kit's weapons, and drop what no longer fits."""
    weapons = len(gear["held"])
    slots = gear["items"][:weapons] + [(item, 1) for item in items] + gear["items"][weapons:]
    while sum(1 + (item in TWO_SLOTS) for item, _ in slots) > 8:
        slots.pop()
    gear["items"] = slots


class Plan:
    """The input being written, and where its player would be with nobody in the way."""

    def __init__(self, dice: Dice, floor, place: tuple[int, int, int], gear: dict, targets: list[tuple], ticks: int) -> None:
        self.dice, self.floor, self.gear, self.targets, self.ticks = dice, floor, gear, targets, ticks
        self.x, self.z, self.turn = place
        self.steps: list[tuple[int, str]] = []
        self.opened = 0
        self.tick = 0
        self.weapon = gear["handgun"]
        self.slots = dict(zip(range(len(gear["items"])), cells_of(gear["items"])))

    def hold(self, ticks: int, buttons: str = "") -> None:
        if ticks > 0:
            self.steps.append((ticks, buttons))
            self.tick += ticks

    def tap(self, buttons: str, after: int = 8, held: int = 2) -> None:
        self.hold(held, buttons)
        self.hold(after)

    # ---- moving

    def face(self, x: float, z: float) -> None:
        wanted = round(math.atan2(-(z - self.z), x - self.x) * 2048 / math.pi) & 0xFFF
        off = (wanted - self.turn + 0x800 & 0xFFF) - 0x800
        ticks = round(abs(off) / TURN)
        # A left turn takes the heading down.
        self.hold(ticks, "right" if off > 0 else "left")
        self.turn = self.turn + (TURN if off > 0 else -TURN) * ticks & 0xFFF

    def path(self, x: float, z: float) -> list[tuple[float, float]]:
        """The corners of a walk over the floor's cells to the reached cell nearest (x, z)."""
        reached = self.floor.reached
        if not reached:
            return [(x, z)]

        def near(px: float, pz: float) -> tuple[int, int]:
            own = round(px / CELL), round(pz / CELL)
            return own if own in reached else min(reached, key=lambda cell: ((cell[0] * CELL - px) ** 2 + (cell[1] * CELL - pz) ** 2, cell))

        start, goal = near(self.x, self.z), near(x, z)
        came, queue = {start: None}, collections.deque([start])
        while queue and goal not in came:
            ix, iz = queue.popleft()
            for cell in ((ix + 1, iz), (ix - 1, iz), (ix, iz + 1), (ix, iz - 1)):
                if cell in reached and cell not in came:
                    came[cell] = (ix, iz)
                    queue.append(cell)
        if goal not in came:
            return []
        way = [goal]
        while came[way[-1]] is not None:
            way.append(came[way[-1]])
        way.reverse()
        corners, at = [], 0
        while at < len(way) - 1:
            # The furthest cell of the way a straight line reaches.
            to = next((index for index in range(len(way) - 1, at, -1)
                       if self.floor.walk(way[at][0] * CELL, way[at][1] * CELL, way[index][0] * CELL, way[index][1] * CELL)), at + 1)
            corners.append((way[to][0] * CELL, way[to][1] * CELL))
            at = to
        return corners

    def go(self, x: float, z: float, short: float = 0) -> None:
        """Walk or run to (x, z), or `short` of it."""
        run = self.dice.chance(60)
        speed = RUN if run else WALK
        corners = self.path(x, z)[:6]
        for index, (cx, cz) in enumerate(corners):
            distance = math.hypot(cx - self.x, cz - self.z) - (short if index == len(corners) - 1 else 0)
            if distance < CELL:
                continue
            self.face(cx, cz)
            ticks = max(2, round(distance / speed) + 1)
            self.hold(min(ticks, 160), "up run" if run else "up")
            turn = self.turn * math.pi / 2048
            self.x, self.z = self.x + distance * math.cos(turn), self.z - distance * math.sin(turn)
        self.face(x, z)

    # ---- what a player does

    def fight(self) -> None:
        dice = self.dice
        item, _, _, beat, pull = self.weapon
        tilt = dice.weighted([(6, ""), (2, " up"), (2, " down")])
        self.hold(dice.between(10, 20), "aim")
        for _ in range(dice.between(1, 6)):
            if dice.chance(15):
                self.hold(dice.between(3, 14), "aim " + dice.pick(("left", "right")))
            if dice.chance(10):
                self.tap("aim lock", 0)
            if dice.chance(25):
                tilt = dice.pick(("", " up", " down"))
            self.hold(dice.between(4, 9), "aim" + tilt)
            self.hold(pull, "aim fire" + tilt)
            # A shot let go of early now and then, and a trigger pulled again too soon.
            self.hold(max(2, beat - pull - dice.pick((0, 0, 0, 8))), "aim" + tilt)
        self.hold(dice.between(4, 20))

    def struggle(self) -> None:
        dice = self.dice
        for _ in range(dice.between(8, 24)):
            self.hold(dice.between(1, 3), dice.pick(("left", "right", "up", "down", "action", "left action", "right cancel run", "up action")))
            self.hold(dice.below(2))

    def wander(self) -> None:
        dice = self.dice
        for _ in range(dice.between(1, 4)):
            self.hold(dice.between(8, 40), dice.weighted(
                [(4, "up run"), (3, "up"), (3, "down"), (2, "left"), (2, "right"), (2, "up run left"), (2, "up run right"), (1, "up left"), (1, "down right")]))

    def look(self) -> None:
        for _ in range(self.dice.between(1, 3)):
            self.tap("action", self.dice.between(6, 30))

    def cursor(self, cell: int) -> None:
        """From slot 0 to a cell of the grid, two a row."""
        for _ in range(cell // 2):
            self.tap("down", 7)
        if cell % 2:
            self.tap("right", 7)

    def screen(self, commands) -> None:
        self.tap("start", 32, 3)
        commands()
        # The original's one button for cancel and run (arklay binds two: the input presses both) steps back through
        # whatever is open and closes the screen from its first row, wherever the plan and the screen have parted, and
        # does nothing in the room; START would open a closed one again.
        for _ in range(5):
            self.tap("cancel run", 18)

    def command(self, slot: int, downs: int) -> None:
        self.cursor(self.slots[slot])
        self.tap("confirm", 14)
        for _ in range(downs):
            self.tap("down", 7)
        self.tap("confirm", 14)

    def equip(self, item: int) -> None:
        self.screen(lambda: self.command(self.gear["held"][item], 0))
        self.weapon = next(row for row in (self.gear["weapon"], self.gear["handgun"]) if row[0] == item)

    def use(self, item: int) -> None:
        """Use an item where the player stands: what it does shuts the screen."""
        self.tap("start", 32, 3)
        self.command(next(slot for slot, (held, _) in enumerate(self.gear["items"]) if held == item), 0)
        self.hold(34)

    def heal(self) -> None:
        herbs = [slot for slot, (item, _) in enumerate(self.gear["items"]) if item in (GREEN, RED, BLUE, SPRAY)]

        def use() -> None:
            self.command(self.dice.pick(herbs), 0)
            # The condition panel's sweep, or the message that it does nothing.
            self.hold(self.dice.between(50, 90))
            self.tap("confirm", 20)
        if herbs:
            self.screen(use)

    def combine(self) -> None:
        dice, items = self.dice, self.gear["items"]
        if len(items) < 2:
            return
        ammo = next((slot for slot, (item, _) in enumerate(items) if item == self.weapon[1]), None)
        held = self.gear["held"][self.weapon[0]]
        one, other = (ammo, held) if ammo is not None and dice.chance(60) else (dice.below(len(items)), dice.below(len(items)))

        def mix() -> None:
            self.command(one, 2)
            # The target's cursor starts on the item's own cell.
            here, there = self.slots[one], self.slots[other]
            for _ in range(abs(there // 2 - here // 2)):
                self.tap("down" if there > here else "up", 7)
            if there % 2 != here % 2:
                self.tap("right" if there % 2 else "left", 7)
            self.tap("confirm", dice.between(30, 80))
            self.tap("confirm", 24)
            self.tap("cancel run", 16)
        self.screen(mix)

    def visit(self) -> None:
        kind, x, z = self.dice.weighted([(weight, (kind, x, z)) for weight, kind, x, z in self.targets])
        if kind == "enemy":
            self.go(x, z, self.dice.pick((0, 600, 1500, 3000)))
            self.dice.pick((self.fight, self.fight, self.struggle))()
        elif kind == "object":
            self.go(x, z)
            # Into it, long enough for the push, then the action key, which climbs what can be climbed.
            self.hold(self.dice.between(20, 110), "up")
            self.look()
        else:
            self.go(x, z)
            self.look()

    def play(self, opening: tuple = ()) -> list[tuple[int, str]]:
        """The whole run's steps: the weapon first, then `opening`'s (each `hold`'s arguments, or ("use", item)), then
        whatever comes to mind."""
        dice = self.dice
        self.hold(dice.between(2, 20))
        if self.gear["weapon"] is not self.gear["handgun"]:
            self.equip(self.gear["weapon"][0])
        for step in opening:
            if step[0] == "use":
                self.use(step[1])
            else:
                self.hold(*step)
        self.opened = self.tick
        while self.tick < self.ticks - 40:
            act = dice.weighted([(6 if self.targets else 0, self.visit), (7, self.fight), (3, self.struggle), (3, self.wander), (2, self.look),
                                 (2, self.heal), (1, self.combine),
                                 (1, lambda: self.equip(dice.pick(list(self.gear["held"])))),
                                 (1, lambda: self.hold(dice.between(20, 90)))])
            act()
        return self.steps


def input_lines(steps: list[tuple[int, str]], first: int, ticks: int) -> list[str]:
    """The recorder's input file for a plan whose first step is on tick `first` of a run of `ticks`."""
    lines, tick, last = [], first, ""
    for held, buttons in steps:
        if tick >= ticks - 2:
            break
        if buttons != last:
            lines.append(f"{tick} {buttons}".rstrip())
            last = buttons
        tick += held
    if last:
        lines.append(f"{min(tick, ticks - 2)}")
    return lines
