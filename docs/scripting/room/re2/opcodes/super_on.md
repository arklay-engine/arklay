# `super_on`

Places the script's work at an offset from a parent body, once.

| | |
| --- | --- |
| Opcode | `0x72` |
| Group | Characters, objects and the work |
| Kind | Instruction |
| Size | 16 bytes |
| Status | yes |

## Syntax

```c
super_on(0, mode, joint, x, y, z, rx, ry, rz);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `_` | `u8` | Padding, not read. Write 0. |
| `mode` | `u8` | The parent, as in [`super_set`](super_set.md): `0x00` the world, `0x40` the player, `0x80\|n` work n, `0xC0\|n` object n. |
| `joint` | `u8` | As in [`super_set`](super_set.md): with bit 7 set, joint `joint & 0x7F` of the player or work; otherwise its matrix. |
| `x`, `y`, `z` | `i16` | The offset on the parent's matrix. |
| `rx`, `ry`, `rz` | `i16` | The offset's rotation. |

## Behaviour

Composes the offset and its rotation on the parent's matrix and writes the
result into the work's position once. The work is turned along the composed
matrix's x axis: an object gets that yaw, and that pitch plus `0x400`; a
character or the player gets the yaw. The work is the task's object, character
or the player. The parent is chosen as [`super_set`](super_set.md) chooses
it, with the same limits.

Unlike `super_set` it doesn't keep the parent, and it leaves an object's world
matrix alone, so a [`super_reset`](super_reset.md) straight after it puts the
object back where it was last drawn (room 409's `main_04`). The original's
handler is `Super_on` (`0x4E5BC0`).

## Example

```c
proc main_20
{
    super_on(0, 64, 0, 353, 0, 39, 0, 0, 0);
    evt_end(0);
}
```

The work is put 353 ahead of the player and 39 to the side, as rooms 601 and
700 do.

## See also

- [`super_set`](super_set.md), [`super_reset`](super_reset.md): its companions.
