# `sce_em_set2`

[`sce_em_set`](sce_em_set.md) with a chance: on the room's first visit a random draw decides whether the character is there.

| | |
| --- | --- |
| Opcode | `0x8E` |
| Group | Characters, objects and the work |
| Kind | Instruction |
| Size | 24 bytes |
| Status | yes |

## Syntax

```c
sce_em_set2(0, slot, id, type_lo, type_hi, floor, sound_type, model_type, dead_flag, x, y, z, dir, start, start_flags, chance, extra);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `_` to `start_flags` | as `sce_em_set` | The fields of [`sce_em_set`](sce_em_set.md), in the same order. |
| `chance` | `u8` | The chance the character is placed: it is when a random draw, scaled to 0 to 99, is under this. |
| `extra` | `u8` | Not read. |

## Behaviour

On the room's first visit (the map doesn't mark the room as visited yet) one
random number is drawn against `chance`, and the bit `dead_flag` is set in
one of two banks:

- when the draw is under `chance`, in bank 38 (beside enemy bank 6) or bank 39
  (beside enemy bank 7), which records that the character was placed;
- otherwise in the enemy flag bank itself, so the character counts as dead and
  is left out.

On later visits nothing is drawn, and the flags decide. The rest is
[`sce_em_set`](sce_em_set.md).

## Example

```c
proc init_01
{
    sce_em_set2(0, 1, 16, 0, 0, 0, 1, 0, 13, 4200, 0, -2600, 0, 0, 0, 50, 0);
    evt_end(0);
}
```

Illustrative: a zombie in enemy slot 1 with dead flag 13, there on half of
first visits. A script can write the chance over with
[`work_copy`](work_copy.md).

## See also

- [`sce_em_set`](sce_em_set.md): places a character without the draw.
