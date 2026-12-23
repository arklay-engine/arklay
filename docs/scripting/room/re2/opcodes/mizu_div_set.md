# `mizu_div_set`

Sets how many cells of the room's water are drawn in finer pieces around the
characters (*mizu* is water).

| | |
| --- | --- |
| Opcode | `0x5D` |
| Group | Camera, room and screen |
| Kind | Condition |
| Size | 2 bytes |
| Status | yes |

## Syntax

```c
mizu_div_set(count);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `count` | `u8` | The most cells to draw so in a frame. The game's rooms ask for 1 to 6. |

## Behaviour

A room's water is a grid of square cells ([`obj_model_set`](obj_model_set.md)
places it). A cell with a character or a falling box in it is drawn in 13 small
quads instead of one, and with twice as fine a texture. The player's cell comes
first, then the partner's, the boxes' and the enemies'; once `count` cells are
drawn so, the rest stay whole.

A room starts with none, so one that never runs the instruction draws all its
water whole. The condition passes unless `count` is 0.

## Example

```c
proc init_00
{
    obj_model_set(0, 1, 130, 4, 4, 0, 1, 10, 26, -3550, -700, -10800, 0, 1024, 0, 0, 0, 0, 0, 0, 0, 0, 0);
    mizu_div_set(2);
    evt_end(0);
}
```

Room 30A: the water of the sewer, with the cells under two characters in finer
pieces.

## See also

- [`obj_model_set`](obj_model_set.md): places the water, and starts its
  shimmer.
- [`aot_set`](aot_set.md): a water area is an interaction area of kind 7.
