# `mirror_set`

Sets a mirror's plane. The reflection isn't drawn yet.

| | |
| --- | --- |
| Opcode | `0x73` |
| Group | Camera, room and screen |
| Kind | Instruction |
| Size | 8 bytes |
| Status | partial |

## Syntax

```c
mirror_set(axis, at, from, to);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `axis` | `u8` | The axis the plane is across: `0` z, `1` x, `2` y. |
| `at` | `u16` | Where on that axis the plane lies. The coordinates here are signed, written as unsigned words: `45736` is -19800. |
| `from`, `to` | `u16` | The span of the view's other axis that shows the reflection. |

## Behaviour

Stores the plane and the span, and sets bit 15 of flag bank 1, which a script
can clear to end the mirror. A room's load clears the bit. Nothing draws the
reflection yet, so a room that uses it shows none. The original's handler is
`Mirror_set` (`0x4E8DB0`).

## Example

```c
proc init_00
{
    mirror_set(0, 45736, 40536, 46536);
    evt_end(0);
}
```

Room 20E's window: a mirror across z at -19800, over -25000 to -19000.
