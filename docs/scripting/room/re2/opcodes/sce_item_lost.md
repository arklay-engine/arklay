# `sce_item_lost`

Takes an item away from the player, whatever its count.

| | |
| --- | --- |
| Opcode | `0x62` |
| Group | Items and the player's state |
| Kind | Instruction |
| Size | 2 bytes |
| Status | yes |

## Syntax

```c
sce_item_lost(item);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `item` | `u8` | The item id. |

## Behaviour

Empties the first inventory slot that holds `item`, whatever its count: a
stack goes whole. The inventory is then closed up: the slots after the first
empty one move up by one, and the equipped slot moves with its weapon. That
closing up happens even when the player does not hold `item`, so a gap that
was already there (the EASY start has one) is closed too.

The original's handler is `Sce_Item_lost` (`0x4E8700`).
[`sce_item_ck_lost`](sce_item_ck_lost.md) takes a number off the count
instead.

## Example

```c
proc main_35
{
    sce_item_lost(71);           // the Unicorn Medal is placed in the statue
    set(4, 72, 1);
    evt_end(0);
}
```

Illustrative, after room 200's statue.

## See also

- [`keep_item_ck`](keep_item_ck.md): tests for an item first.
- [`sce_item_ck_lost`](sce_item_ck_lost.md): uses up part of a stack.
- [`sce_item_get`](sce_item_get.md): gives one.
