# `col_chg_set`

Changes how the colours of an object step.

| | |
| --- | --- |
| Opcode | `0x45` |
| Group | Camera, room and screen |
| Kind | Instruction |
| Size | 5 bytes |
| Status | yes |

## Syntax

```c
col_chg_set(mode, count, speed, steps);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `mode` | `u8` | How it steps: `0` holds the step `steps` names, `1` counts up once and stays on the last, `2` goes round, `3` goes up and back down, starting up, and `4` the same, starting down. |
| `count` | `u8` | The ticks counted so far. `0` starts from the first step. |
| `speed` | `u8` | The ticks a step lasts. |
| `steps` | `u8` | How many steps there are. |

## Behaviour

Acts on the object the task has in hand ([`work_set`](work_set.md)`(4, slot)`).
The object must have been placed with a colour change, by the third to fifth
operands of [`obj_model_set`](obj_model_set.md); for one that was not, nothing
happens.

Each step draws the object with the next palette made from its texture, up to
the four that were made when the room was entered. How many were made does not
change with `steps`: a step past them starts again from the first. In room 615
the palette changes on every second step.

## Example

```c
proc main_07
{
    work_set(4, 6);
    col_chg_set(1, 0, 20, 7);
    evt_end(0);
}
```

Room 615 of Claire's game: as the machine makes the vaccine, the vial (object 6)
fills with colour over seven steps of 20 ticks, a new palette every second one,
and stays on the last.

## See also

- [`obj_model_set`](obj_model_set.md): places the object, and starts its colour
  change.
- [`work_set`](work_set.md): chooses the object.
