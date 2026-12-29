# `mirror_set`

Turns on the room's mirror and sets where it is.

| | |
| --- | --- |
| Opcode | `0x73` |
| Group | Camera, room and screen |
| Kind | Instruction |
| Size | 8 bytes |
| Status | yes |

## Syntax

```c
mirror_set(axis, at, from, to);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `axis` | `u8` | The axis the plane is across: `0` z, `1` x, `2` y (a floor or a ceiling). |
| `at` | `u16` | Where on that axis the plane lies. The coordinates here are signed, written as unsigned words: `45736` is -19800. |
| `from`, `to` | `u16` | The span of the view's other axis that shows the reflection. A plane across y ignores it. |

## Behaviour

Stores the plane and the span, and sets bit 15 of flag bank 1, which a script
can clear to end the mirror. A room's load clears the bit. The original's
handler is `Mirror_set` (`0x4E8DB0`).

While the bit is set, each character and each effect is drawn a second time,
reflected in the plane, if it is on the camera's side of the plane and the
camera sees its reflection inside the span. Room objects, items and shadows
aren't reflected.

A plane across y shows every character, wherever it stands, and no effects. No
room of the game has one.

A character with a skin drawn over its joints (Leon's third outfit, Ada) shows
the skin wherever it stands.

An enemy in the mirror has the parts that have come off it moved twice a tick:
they fall and burst twice as fast.

## Example

```c
proc init_00
{
    mirror_set(0, 45736, 40536, 46536);
    evt_end(0);
}
```

Room 20E's window: a mirror across z at -19800, over -25000 to -19000.
