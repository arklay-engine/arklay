# `sce_81`

Compares how much is left in the weapon in hand with a number.

| | |
| --- | --- |
| Opcode | `0x81` |
| Group | Items and the player's state |
| Kind | Condition |
| Size | 3 bytes |
| Status | yes |

## Syntax

```c
sce_81(comparison, value);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `comparison` | `u8` | `0` `==`, `1` `>`, `2` `>=`, `3` `<`, `4` `<=`, `5` `!=`, `6` passes when `count & value` is not 0. Any other value passes. |
| `value` | `u8` | The number to compare the count with. |

## Behaviour

Reads the count of the inventory slot the player holds: a gun's rounds, the
flamethrower's fuel. With nothing in hand the count is 0. The condition
passes when `count comparison value` holds: `sce_81(1, 0)` passes while
anything is left. A failure works as for any
[condition](../index.md#conditions).

Comparisons 0 to 6 are those of [`cmp`](cmp.md) and
[`member_cmp`](member_cmp.md). A comparison from 7 up always passes here,
where `member_cmp` fails and `cmp` passes when its variable is not 0.

The original's handler is `Sce_81` (`0x4E8660`). The opcode has no name in
biohazard-utils and none from the handler, so its mnemonic is its number.

## Example

```c
proc main_02
{
    work_set(1, 0);
    if (member_cmp(0, 3, 0, 5))
    {
        if (member_cmp(0, 4, 0, 2))
        {
            if (sce_key_ck(1, 32))
            {
                if (sce_81(1, 0))
                {
                    nop();
                    evt_exec(255, 24, 3);
                }
            }
        }
    }
    evt_end(0);
}
```

After room 60A, where the plant burns when the player fires the flamethrower
or the grenade launcher low at it. An empty weapon does not reach the firing
routine (`Routine_1` 5, `Routine_2` 2) unless its ammunition is infinite, so
in ordinary play the count only decides after the shot that spends the last
of it: holding down then, while the shot still plays, starts nothing.

## See also

- [`keep_item_ck`](keep_item_ck.md): whether an item is held at all.
- [`sce_85`](sce_85.md): the other condition named by its number.
