# `sce_line_main`

Tears the background along one line of the screen for one frame, as a bad
picture on a monitor does.

| | |
| --- | --- |
| Opcode | `0x78` |
| Group | Camera, room and screen |
| Kind | Instruction |
| Size | 6 bytes |
| Status | yes |

## Syntax

```c
sce_line_main(y, w0, w1);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `y` | `u8` | The line of the screen, from the top (the screen is 240 lines high). `0` is no line. |
| `w0` | `i16` | Not read. The game's scripts write -1 to -5. |
| `w1` | `i16` | Not read. The game's scripts write 0. |

## Behaviour

The next frame drawn shows seven rows of the picture, from `y` down, moved 2,
3, 4, 4, 4, 3 and 2 pixels to the left. The background, the characters, their
shadows and the effects move. The room's objects, the masks and the text are
drawn over them, unmoved, and the masks over a scene's letterbox bars too: room
612 shows a monitor's frame all over the screen that way. The GPU renderer moves
the background alone. The line is gone on the frame after, so call it once a
tick for one that stays, with another `y` for one that moves. When a tick calls
it more than once, the last call counts.

While a line waits for its frame, so does the message on screen: it types its
next letter, or takes a press, when that frame is drawn. The two frames that a
new camera's picture skips draw nothing, so a message that starts with a
[`cut_chg`](cut_chg.md) under a line starts two ticks later. A camera change
takes the line away.

## Example

```c
proc main_30
{
    save(7, 74);
    for (30)
    {
        work_copy(7, 1, 0);         // write variable 7 into the next instruction's y
        sce_line_main(0, -1, 0);
        calc(0, 0, 7, 1);
        evt_next();
    }
    evt_end(0);
}
```

Illustrative: a line that runs down the screen from row 74, one row a tick.
[`work_copy`](work_copy.md) patches the variable into the `sce_line_main`
that follows it: offset 1, counted from the end of the `work_copy`, skips that
instruction's opcode to its `y`.

## See also

- [`sce_scr_move`](sce_scr_move.md): scrolls the background.
- [`work_copy`](work_copy.md): writes a variable into a later instruction.
- [`sce_line_start`](sce_line_start.md), [`sce_line_end`](sce_line_end.md): the rest of the group.
