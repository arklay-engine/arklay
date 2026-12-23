# `sce_item_ck_lost`

Uses up some of an item the player holds, and takes the item away when none is left.

| | |
| --- | --- |
| Opcode | `0x88` |
| Group | Items and the player's state |
| Kind | Instruction |
| Size | 3 bytes |
| Status | yes |

## Syntax

```c
sce_item_ck_lost(item, uses);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `item` | `u8` | The item id. |
| `uses` | `u8` | How many to take off the item's count. |

## Behaviour

Finds the first inventory slot that holds `item` and takes `uses` off its
count. When that leaves a count of 0 the slot is emptied. The inventory is
then closed up: the slots after the first empty one move up by one, and the
equipped slot moves with its weapon.

If the player does not hold `item`, nothing happens. It is not a condition,
so a script that must know whether the item is held tests
[`keep_item_ck`](keep_item_ck.md) first.

The count is a byte and the subtraction wraps: taking more than the slot
holds leaves a large count, not an empty slot. The original's handler is
`Sce_item_ck_lost` (`0x4E8750`).

[`sce_item_lost`](sce_item_lost.md) takes the whole slot whatever its count.

## Example

```c
proc main_06
{
    if (keep_item_ck(31))
    {
        sce_item_ck_lost(31, 1);
        message_on(0, 13, 0, 0, 255);
    }
    evt_end(0);
}
```

Illustrative, after room 401's event, which takes one of item 31 from Leon.
Room 601 takes one of item 98 the same way.

## See also

- [`keep_item_ck`](keep_item_ck.md): tests for an item.
- [`sce_item_lost`](sce_item_lost.md): takes the whole slot.
- [`sce_item_get`](sce_item_get.md): gives an item.
