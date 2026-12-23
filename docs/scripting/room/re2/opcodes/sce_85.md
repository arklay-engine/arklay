# `sce_85`

Tests whether nothing stands between two bodies.

| | |
| --- | --- |
| Opcode | `0x85` |
| Group | Unnamed and unused |
| Kind | Condition |
| Size | 6 bytes |
| Status | yes |

## Syntax

```c
sce_85(from, to, height, mask);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `from` | `u8` | A body: 0 the player, 1 the partner, 2 and up the enemies' slots from 0. |
| `to` | `u8` | The other body, numbered the same way. |
| `height` | `u8` | 0 looks at the room from above. Anything else also tests the records' heights. |
| `mask` | `u16` | Which of the room's collision records count, by their id bits. |

## Behaviour

Draws a line between the two bodies' positions and looks for a collision
record in its way, as the original's `Sca_ck_line` does. The condition
passes when no record with a bit of `mask` is on the line. Records of
shapes 1 to 5 and 13 never count. A failure works as for any
[condition](../index.md#conditions).

If the room has no such body, the condition passes. The original looks from
wherever its stand-in for an empty slot is; no room of the game asks.

The opcode has no name in biohazard-utils and none from the original's
handler, so its mnemonic is its number.

## Example

```c
proc main_03
{
    if (sce_85(0, 2, 0, 33792))
    {
        sce_bgm_control(0, 1, 90, 0, 22);
    }
    evt_end(0);
}
```

After Claire's room 109, where the licker's music starts once no wall is between the
player and the enemy in slot 0.

## See also

- [`dir_ck`](dir_ck.md): whether a body faces a point.
- [`sce_81`](sce_81.md): the other unnamed condition.
