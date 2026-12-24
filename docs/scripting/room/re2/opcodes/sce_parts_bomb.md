# `sce_parts_bomb`

Blows a part off the task's character.

| | |
| --- | --- |
| Opcode | `0x7A` |
| Group | Characters, objects and the work |
| Kind | Instruction |
| Size | 16 bytes |
| Status | yes |

## Syntax

```c
sce_parts_bomb(0, part, red, green, blue, angle, along, gain, up, gravity);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `_` | `u8` | Not read. Write 0. |
| `part` | `u8` | The part that bursts. |
| `red` | `u8` | The colour the part takes, `0x80` as it is. |
| `green` | `u8` | Its green. |
| `blue` | `u8` | Its blue. |
| `angle` | `i16` | The direction it flies in, 4096 to a turn. |
| `along` | `i16` | Its speed along that direction. |
| `gain` | `i16` | What is added to `along` each tick: below 0 it slows, to a stop. |
| `up` | `i16` | Its speed down: below 0 it rises. |
| `gravity` | `i16` | What is added to `up` each tick. |

## Behaviour

On an enemy (see [`sce_em_set`](sce_em_set.md)), part `part` takes the colour
and leaves the body from where it was last drawn, from the enemy's next tick
on. It flies for 30 ticks along `angle` and falls by `gravity` through whatever
is in its way, then is gone. A part already in the air starts its 30 ticks
again from where it is, and one that is gone stays gone. The parts under it
fly with it, and stay drawn where it ended.

On any other character the part takes the colour and is gone at once: the port
doesn't fly it, as the original does. On the player, an object or a work the
engine does not model it does nothing, and nothing is logged.

## Example

```c
proc main_1C
{
    work_set(3, 0);
    sce_parts_bomb(0, 12, 64, 16, 16, 851, 100, 10, 0, 20);
    evt_end(0);
}
```

An arm of the character in enemy slot 0 turns dark red and flies off, as in
room 101, the only room that uses this.

## See also

- [`sce_parts_down`](sce_parts_down.md): a zombie drops a part, which falls and rests.
- [`parts_set`](parts_set.md): shows and hides a part.
