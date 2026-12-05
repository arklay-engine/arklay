# RE 2 scripts

An RE 2 room runs two lists of procedures, `init` and `main`, which the
original keeps in sections 16 and 17 of the room's RDT. Arklay writes them as
an `.akscr` script that starts with `#version 1` and then `#game re2`. The
RE 2 dialect shares its outline with the [RE 1 dialect](../re1/index.md) (procedures,
`name(args);` instructions, structured `if` and loops; see the
[overview](../index.md)), but it is a separate, smaller language with its own
compiler (`src/scd2/akscr.rs`). It has no names, includes or defines: every
operand is a number, written out field by field.

```c
#version 1
#game re2

proc init_00
{
    if (ck(1, 25, 0) && cmp(0, 24, 0, 3))
    {
        set(5, 3, 1);
    }
    else
    {
        gosub(2);
    }
    evt_end(0);
}

proc main_00
{
    while (ck(5, 3, 0))
    {
        evt_next();
    }
    evt_end(0);
}
```

The [differences from RE 1](#differences-from-re-1) are listed at the end of
this page.

## Where the scripts live

`pack convert game` writes each RE 2 room into the folder of its RDT,
`room/<stage><room><disc>/`, with the room's scripts in `room.akscr` next to
`room.xml`. The stage is `1` to `7` or one of the letter stages `a` to `g`,
the room is two hex digits, and the disc is `0` for Leon's files (`Pl0`) and
`1` for Claire's (`Pl1`). So `ROOM1000.RDT` becomes `room/1000/room.akscr`,
and Claire's copy of the same room is `room/1001/room.akscr`: each RDT has
its own script. The conversion decompiles the RDT's lists, compiles the text
back and refuses to write a script that does not give the same lists. A room
that the XML cannot carry exactly stays a raw `room.rdt` with no
`room.akscr`. Its scripts come from the RDT.

The engine compiles `room.akscr` each time it loads the room. A script that
does not compile stops the room loading, with the error under
`compiling room/1000/room.akscr`. A folder with a `room.xml` and no
`room.akscr` loads with no scripts, and so without any of the areas and
doors that the scripts would set up.

To get the script of one RDT without converting the whole game:

```sh
arklay scd export ROOM1000.RDT --out room.akscr   # structured script
arklay scd export ROOM1000.RDT --out room.s       # one line per instruction
```

`scd export` detects that the RDT is RE 2's. The `.s` form (`.version 1`,
`.game re2`, `.init`/`.main`, one `.proc` per procedure, `.db` for trailing
bytes, `;` comments) also reassembles byte for byte, but no command builds it
back yet. `--list` is not supported for RE 2 rooms.

`arklay scd build` and `arklay mod build` compile `.akscr` with the RE 1
compiler only. An RE 2 script fails there with
``line 2, column 1: expected a name, found `#` `` (the `#game` line).

## Replacing a room's script in a mod

A mod replaces an RE 2 room's scripts by shipping that room's
`room/<id>/room.akscr`. The file replaces both lists of the room. A mod
cannot patch a single procedure. Layers resolve the entry as they resolve any
other file, so the highest layer that has the file wins.

Because `arklay mod build` cannot compile RE 2 scripts yet (it tries to
compile any `room/<id>/*.akscr` as RE 1), load the mod as a
[mod source directory](../../../mods.md#building-a-mod): pass the
directory to `--mod`, or put it in a `mods/` directory that discovery scans.
A directory layer's files are read as they are, and the engine compiles the
script when the room loads.

```text
mods/leon-100/
    manifest.toml          kind = "mod", base = "re2"
    room/1000/room.akscr   Leon's room 100
```

A script applies only to a room that is loaded from its `room.xml`. If the
room comes from a `room.rdt` (a room the conversion kept as an RDT, or one a
layer replaces with an RDT), its scripts come from that RDT and the engine
ignores `room.akscr`.

## A script's layout

```text
#version 1
#game re2

proc init_00 { ... }
proc init_01 { ... }
proc main_00 { ... }
proc main_01 { ... }
proc main_02 { ... }
```

- Both directive lines must come before the first token, in either order.
  `#version` takes only `1` and `#game` only `re2`. No other `#` line is
  accepted.
- `proc init_NN` is procedure `NN` of the init list and `proc main_NN` is
  procedure `NN` of the main list. `NN` is hexadecimal (`main_0A`, then
  `main_0B`). Each list's procedures must be dense and ascending from `00`,
  and every `init` procedure comes before the first `main` one. Either list
  may be empty.
- `//` starts a comment that runs to the end of the line. There are no block
  comments. Apart from the `#` lines, the layout is free: a statement can
  span several lines.
- A procedure is its statements and nothing else. The compiler adds no
  `evt_end`, so end every procedure with `evt_end(0);` yourself.

In a stored list, a procedure runs from its offset to the next procedure's.
The last procedure's end is not stored: a reader ends it at its first
`evt_end` outside every block. So end the last procedure of each list with
an `evt_end` at its top level, as the original's RDTs do. Without it, the
list does not read back the same from its bytes. The compiler does not check
this.

### What runs when

The port's scheduler follows `Sce_scheduler`. It has 14 task slots, and each
task runs one procedure until a `sleep`, `evt_next` or `wsleeping` gives up
the tick, or until the procedure ends.

- **`init_00`** runs once while the room loads, before the room is shown.
  It runs in task 0 until it ends. A sleep in it lasts that many passes, not
  ticks, and the init stops after 256 passes in any case. The other init
  procedures run only if `init_00` reaches them with `gosub` or
  `evt_chain`.
- **`main_00`** then starts in task 0 and runs one pass during the load,
  up to its first `sleep`, `evt_next` or end.
- **`main_01`** starts again from its beginning in task 0 at every tick of
  play. This replaces whatever task 0 was running, so code that must keep
  running across ticks belongs in another task.
- **The other main procedures** run when something starts them: an
  interaction area of kind 5 (an event area, whose data gives the task and the
  procedure), or `evt_exec`, `evt_chain` or `gosub`.
- A task that `init_00` starts with `evt_exec` does not run during the init.
  It first runs in the load's pass, alongside `main_00`, and it runs the
  *main* procedure with that number. The port only starts it when the
  number is also an *init* procedure's (it checks the number against the
  list running at the time), so with the usual single `init_00`, only
  `evt_exec(task, 0, 0)` starts a task from the init. This is a known gap,
  not the original's behaviour.

Within a tick the tasks run in slot order, so a task that `evt_exec` starts in
a later slot runs in the same tick. A task can run at most 65,536
instructions in one tick. After that the port stops it for the tick, so that
a script that waits for a state the engine never reaches cannot hang the game.

## Instructions

```c
name(operand, operand, ...);
```

An instruction is its mnemonic from the [opcode table](#opcodes) with one
number for **every** operand field of the opcode, padding bytes included, in
the order of the bytes. `ck(1, 25, 0)` is the bytes `21 01 19 00`. An opcode
without operands is written `name();`.

- A number is decimal (`25`, `-3`) or hexadecimal (`0x19`, `-0x10`). A
  leading `+` and doubled signs are errors.
- An 8-bit field takes `-128` to `255` and a 16-bit field takes `-32768` to
  `65535`, so either way of writing the bits fits: `-1` and `0xFFFF` give the
  same word. A 16-bit field is stored little-endian.
- There are no names: no `TRUE`/`FALSE`, no constants, no `#define`, and no
  `|` to combine values. Compute the value and write it as a number.

The fourteen block opcodes (`if`, `else`, `endif`, `for`, `next`, `while`,
`ewhile`, `do`, `edwhile`, `switch`, `case`, `default`, `eswitch`, `for2`)
cannot be written as plain instructions, because their lengths depend on what
they enclose. Write them with the [structured forms](#blocks), which compute
the lengths, or with an `@` in front (`@if(0, 6);`), which writes the opcode
with the operands as given, lengths included, and checks nothing. The
decompiler uses the `@` form for any block whose stored lengths or padding are
not what the structured form would compile to. `break`, `goto`, `gosub` and
`return` are ordinary instructions: `break(0);`, not `break;`.

### Trailing bytes

```c
proc main_03
{
    evt_end(0);
    raw(0xED, 0x47);
}
```

`raw(...)` gives bytes that follow a procedure's last instruction, as some of
the original's procedures have. It must be the procedure's last statement
and may appear only once in it. Each value must be a byte. The last
procedure of a list cannot have trailing bytes, because a reader ends that
procedure at its closing `evt_end`.

## Blocks

Each structured form compiles to a fixed byte pattern, given below in the
`.s` mnemonics. A length `L` is a 16-bit byte count from the end of the
instruction that holds it. The decompiler recognises a block only when its
bytes match the pattern exactly: every padding operand 0, and every length
pointing exactly at the closing instruction.

Blocks may nest. The compiler accepts up to 256 levels, and the decompiler
writes up to 64 as structured blocks and anything deeper as `@` instructions.

### `if` and `else`

```c
if (ck(5, 3, 0) && cmp(0, 16, 2, 4))
{
    set(5, 3, 1);
}
```

compiles to `if(0, L)`, the conditions, the body and `endif(0)`, where `L`
runs to the end of the `endif`.

```c
if (ck(5, 3, 0))
{
    set(5, 3, 1);
}
else
{
    gosub(2);
}
```

compiles to `if(0, L)`, the conditions, the body, `else(0, J)`, the `else`
body, and two `nop()` bytes. `L` runs to the end of the `else` instruction,
so a failed condition goes into the `else` body. `J` is a signed jump
counted from the *start* of the `else` instruction to the end of the two
`nop` bytes. There is no `endif`. The two `nop` bytes are how the original's
scripts close an `else`, and they are part of the pattern.

- The conditions are instructions joined by `&&`. `||` is an error in an
  `if`, and there is no `!`. To test the opposite, use the operand that
  selects it (`ck(.., .., 0)` for a clear bit, `cmp` with comparison 5 for
  "not equal").
- `if ()` with no condition is allowed, and its body always runs.
- `else if` is not accepted. Write `else { if (...) { ... } }`.
- The head is a list of instructions, not an expression. The compiler takes
  any instruction there, but only the [condition opcodes](#conditions) can
  fail. When it decompiles, the head is every condition opcode that follows
  the `if` within its reach, so a condition at the start of the body comes
  back as part of the head. The bytes and the behaviour are the same.

### `while`

```c
while (ck(5, 3, 0))
{
    evt_next();
}
```

compiles to `while(C, L)`, the condition, the body and `ewhile(0)`. `C` is
the byte length of the condition region (at most 255) and `L` runs to the end
of the `ewhile`. The condition is tested before each pass, and `ewhile` jumps
back to the `while`.

### `do` ... `while`

```c
do
{
    evt_next();
}
while (ck(5, 4, 1));
```

compiles to `do(0, L)`, the body, `edwhile(C)` and the condition. `L` runs to
the end of the condition. The body runs once, then again for as long as the
condition holds. The statement ends with `;`.

### Several conditions in a loop

A `while` or `do` condition may join several conditions with `&&` and `||`:

```c
while (ck(1, 2, 0) || ck(1, 3, 0) && ck(1, 4, 0))
{
    evt_next();
}
```

The condition region is the first condition, then a 16-bit join word before
each further one (0 for `&&`, 1 for `||`), as the executable's `While_main`
reads it. Every condition runs, from left to right, with no precedence and no
short cut. The example above means `(a || b) && c`. The retail scripts never
use this form, so the decompiler writes it as `@while(...)` or
`@edwhile(...)` followed by the instructions the bytes decode to. A join word
decodes as `nop(); nop();` (`&&`) or `evt_end(0);` (`||`). The bytes still
round-trip.

### `for` and `for2`

```c
for (30)
{
    evt_next();
}
for2 (16)
{
    gosub(4);
}
```

`for (count)` compiles to `for(0, L, count)`, the body and `next(0)`, with
`L` running from the end of the 6-byte `for` to the end of the `next`. The
body runs `count` times (a 16-bit count). `for (0)` skips it.

`for2 (variable)` compiles to `for2(0, L, 0, variable)`, the body and
`next(0)`. The count is the value of script variable `variable`, read once
when the loop starts.

### `switch`

```c
switch (16)
{
    case (1)
    {
        cut_chg(2);
        break(0);
    }
    case (2)
    {
    }
    default
    {
        cut_chg(0);
    }
}
```

`switch (variable)` tests the value of script variable `variable` (8-bit
operand). It compiles to `switch(variable, L)`, then each `case (value)` as
`case(0, Lc, value)` followed by its body (with `Lc` running from the end of
the 6-byte `case` to the end of its body), then `default(0)` and its body if
there is one, and `eswitch(0)`. `L` runs to the end of the `eswitch`.

- A `case` value is 16-bit. The `switch` jumps to the first `case` whose
  value matches, or else to `default`, or else past the block.
- `default` must be the last section. A switch can have no sections at all.
- As in C, a `case` body runs on into the next section unless it ends in
  `break(0);`: a `case` or `default` instruction does nothing when the flow
  reaches it.

### `break`, `goto`, `gosub`, `return`

- `break(0);` leaves the innermost `for`, `for2`, `while`, `do` or `switch`,
  and also a `sleep` or `wsleep` wait in progress. It jumps to the end of the
  block and drops any `if` opened inside it. Outside a loop it does nothing.
- `gosub(N);` calls procedure `N` of the list that is running and comes back
  to the instruction after the call. Calls nest at most four deep, and a
  deeper `gosub` is skipped.
- `return(0);` and `evt_end(0);` both return to the caller, or end the task
  when the procedure was not called.
- `goto(if_depth, loop_depth, 0, jump);` jumps by `jump` bytes, counted from
  the start of the `goto`, and keeps `if_depth + 1` open `if`s and
  `loop_depth + 1` open loops (255 for none). There are no labels, so the
  byte distance must be worked out by hand. The decompiler writes it as a
  plain instruction.

## Conditions

These opcodes can fail: `ck`, `cmp`, `dir_ck`, `member_cmp`, `sce_key_ck`,
`sce_trg_ck`, `mizu_div_set`, `keep_item_ck`, `sce_item_get`, `sce_81`,
`sce_85` and `poison_ck`. Where a condition fails decides what happens:

- In an `if` head, or anywhere in an `if` body, a failure jumps to the end
  of the innermost open `if`: into its `else` body if it has one, otherwise
  past its `endif`. The rest of the head is not evaluated. A condition in a
  body therefore works like RE 1's `require(...)`.
- In a `while` or `do` condition, a failure only makes the condition false.
- Anywhere else, a failure ends the task's tick. The next tick goes on with
  the instruction after the condition.

The condition opcodes the engine does not model yet (`mizu_div_set`,
`sce_81`, `sce_85`, `poison_ck`) always pass, and so does `sce_item_get`.

## Flags and variables

`ck(bank, index, value)` tests a flag bit, and passes when the bit is set and
`value` is non-zero, or when the bit is clear and `value` is 0.
`set(bank, index, op)` clears the bit when `op` is 0, sets it when `op` is 1
and toggles it when `op` is 7. Any other `op` does nothing.

There are 40 banks of 256 bits each. A bank number from 40 up reads as clear
and ignores writes. Bit `index` is `0x80000000 >> (index & 31)` of the
bank's 32-bit word `index >> 5`, so the bits are numbered from the most
significant bit of each word, as in the original's `Flg_addr`. Saves keep
every bank. Some banks have a meaning the engine itself reads or writes:

| Bank | What the engine uses in it |
|---|---|
| 0 | `fg_system`: bit 26 Easy, bit 25 censorship off |
| 1 | `fg_status`: bit 0 the player is Claire, bit 1 scenario B, bit 26 a voice line is playing, bit 27 a scene is running. The engine sets bits 0 and 1 on every room entry. |
| 2 | `fg_stop`: bit 7 holds the player's input, bit 3 holds the effects |
| 5 | `fg_room`: the room's own bits. The first 32 are cleared on every room entry. |
| 6, 7 | enemy flags (`sce_em_set`'s "dead" flag). Stages 1 to 3 use bank 6 unless bit 6 of bank 1 is set. The rest use bank 7. Bank 7 also holds the rooms visited, for the map. |
| 8 | items picked up (an item area's flag) |
| 11 | `fg_message`: a question's answer |
| 13 to 28 | a camera's mask groups: bank `13 + camera`, bit `group`. All are set on every room entry, and a script clears a bit to hide that group. |
| 30 | the motion banks [`rbj_reset`](opcodes/rbj_reset.md) drops |
| 38, 39 | the characters [`sce_em_set2`](opcodes/sce_em_set2.md) has placed, beside banks 6 and 7 |

There are 256 script variables of 16 bits each. `cmp` treats them as signed.

| Variable | Meaning |
|---|---|
| 0, 1 | the interaction area in front of the player and the area the player stands in, set by the area probe |
| 24, 25, 26 | the stage (from 0), the room and the camera on screen. Reads come from the engine. |
| 29 | `sce_rnd`'s random number |

`cmp(0, variable, comparison, value)` compares the variable, as a signed
number, with `value` using comparison `0` `==`, `1` `>`, `2` `>=`, `3` `<`,
`4` `<=` or `5` `!=`. Comparison `6` passes when `variable & value` is not
zero, and any other comparison passes when the variable is not zero.
`calc(0, operation, variable, value)` and `calc2(operation, variable,
source)` change a variable by a constant or by another variable, with
operation `0` add, `1` subtract, `2` multiply, `3` divide, `4` remainder,
`5` or, `6` and, `7` xor, `8` not, `9` shift left, `10` shift right, or
`11` arithmetic shift right. Division and remainder are signed, and dividing
by 0 leaves the variable as it is.

## Opcodes

Every opcode, 0x00 to 0x8E, has a page of its own, with its operands, what
it does, how far the port runs it, and an example: see
[RE 2 opcodes](opcodes/index.md), which lists them by purpose.

## A worked example

This script shows the common patterns. The area coordinates and the trigger
byte (`0x01`) are placeholders. Copy the real ones from one of the room's own
`aot_set`s.

```c
#version 1
#game re2

proc init_00
{
    // Area 2: an event area (kind 5) that runs main procedure 2 in the first
    // free task (10): data is the task word, a padding byte, the procedure.
    if (ck(5, 4, 0))
    {
        aot_set(2, 5, 0x01, 0, 0, -1200, 4400, 1500, 1200, 10, 0, 0, 2, 0, 0);
    }
    evt_end(0);
}

proc main_00
{
    evt_end(0);
}

proc main_01
{
    // Restarted every tick.
    evt_end(0);
}

proc main_02
{
    set(5, 4, 1);                // once only
    aot_reset(2, 0, 0, 0, 0, 0, 0, 0, 0);
    set(2, 7, 1);                // hold the player's input
    cut_chg(3);
    sleep(10, 30);
    message_on(0, 5, 0, 0, 0);
    wsleep();
    wsleeping();
    cut_old();
    set(2, 7, 0);
    evt_end(0);
}
```

## Round trips

- **Bytes to text to bytes.** Any procedure lists decompile to a script that
  compiles back to identical bytes, including blocks with unusual lengths
  (written with `@`), undecodable bytes (written with `raw`) and blocks
  nested deeper than the decompiler structures. The tests check this on
  random bytes. All 501 retail RE 2 rooms decompile with every block
  structured. `pack convert game` checks the round trip for every room it writes.
- **Text to bytes to text.** This gives back the canonical form, not the
  same text. Comments and layout are lost, a condition at the start of an
  `if` body moves into the head, and a loop with several conditions comes
  back as `@` instructions. Compiling the result again gives the same bytes.
- The decompiler writes every operand as a decimal number, except trailing
  bytes, which it writes as hexadecimal. It names nothing.

## Compiler errors

Errors give the line (not the column) and stop the compilation. The most
common ones:

| Error | Cause |
|---|---|
| ``the script must start with `#version 1` and `#game re2` `` | A token before both directives, or a directive missing |
| `` unsupported `#version 2`; expected 1 `` / `` `#game re1` is not re2 `` / ``unknown directive `#define ...` `` | Any other `#` line |
| ``unexpected `!` `` | A character outside the grammar: `!`, a single `\|`, `=`, `"` and so on |
| `` `main_1G` is not `init_NN` or `main_NN` `` | A bad procedure name |
| ``expected `proc main_01`; procedures must be dense and ascending`` | A procedure number skipped or out of order |
| `` `proc init_00` must come before the main procedures `` | An `init` procedure after a `main` one |
| ``unknown instruction `msg_on` `` | A mnemonic the opcode table does not have |
| `` `endif` is a block opcode; use its structured form or `@endif(...)` `` | A block opcode written as a plain instruction |
| `` `ck` takes 3 operands, got 2 `` | Every operand field must be given |
| ``operand 1 of `cmp` (256) does not fit its 8-bit field`` | A value out of range |
| ``an `if` condition joins with `&&` only`` | `\|\|` in an `if` |
| ``expected `{`, found `if` `` | `else if`. Nest the `if` inside an `else` block instead. |
| ``expected `(`, found `;` `` | `break;` or `return;`. Write `break(0);` and `return(0);`. |
| `` `default` must be the switch's last section `` | A `case` after `default` |
| `` `raw(...)` must be the procedure's last statement `` | A statement, or a second `raw`, after `raw` |
| `the block is N bytes, over 65535` / `the else block is over 32767 bytes` / `the condition is N bytes, over 255` | A block or condition region too long for its length field |
| `blocks nest more than 256 deep` | Nesting deeper than the compiler accepts |
| `main procedure 1F starts at byte N, past the list's 64 KiB` | The list's offset table is 16-bit |
| `the last main procedure cannot have trailing bytes` | `raw` in a list's last procedure |

## Differences from RE 1

The two dialects look alike, but they differ in ways that are easy to trip
over:

- **`ck` and `set` read their last operand the other way round.** In RE 2,
  `ck(bank, bit, 1)` passes when the bit is set, and `set(.., .., 7)`
  toggles. In RE 1, `TRUE` is 0 and `TOGGLE` is 2.
- **No names and no preprocessor.** RE 2 scripts have no `#include`,
  `#define`, `#if`, `*.akinc` files, engine constants, `TRUE`/`FALSE` or `|`.
  Every operand, padding included, is a number.
- **No implicit end.** RE 1 closes every block with an implicit `end 0`
  unless the section says `noreturn`. RE 2 adds nothing and has no
  `noreturn`, so write `evt_end(0);` at the end of each procedure.
- **Numbered procedures, no events.** RE 2 has no event VM and no `event`
  sections: the main procedures, run as tasks, take that role. Procedures are
  `init_NN` and `main_NN`, and are called with `gosub(N)`, not `name();`.
- **Instructions in the place of keywords.** RE 2 writes `return(0);`,
  `break(0);` and `sleep(10, ticks);`, has no `require` (a condition in an
  `if` body does the same) and no `wait_message()` (`wsleep(); wsleeping();`).
- **Smaller `if`.** RE 2 has no `else if`, no `!` and no `||` in an `if`.
  The `&&`/`||` of a loop condition are evaluated left to right with no
  precedence.
- **`@name(...)` instead of `asm { }`.** Raw forms are single instructions
  with explicit operands. There is no embedded `.s` block.
- **One script per RDT.** Leon's and Claire's rooms are separate files, and
  there are no merged variants, region tests, `when` or `nopad`.
- **Generated, not checked in.** The RE 1 scripts are maintained as source
  under `games/re1/room/`. The RE 2 scripts are written by `pack convert game` from
  the install, and the repository has none.
- **Tooling.** `scd build` and `mod build` take only RE 1 scripts. Errors
  give a line but not a column.
