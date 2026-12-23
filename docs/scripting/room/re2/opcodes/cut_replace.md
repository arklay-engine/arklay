# `cut_replace`

Swaps two camera numbers throughout the room's camera switches.

| | |
| --- | --- |
| Opcode | `0x4B` |
| Group | Camera, room and screen |
| Kind | Instruction |
| Size | 3 bytes |
| Status | yes |

## Syntax

```c
cut_replace(a, b);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `a` | `u8` | A camera. |
| `b` | `u8` | The camera it trades places with. |

## Behaviour

As the original's `Cut_replace`: in every record of the room's camera-switch
table, a camera `a` becomes `b` and a camera `b` becomes `a`, both in the
camera the record is listed under and in the camera it switches to. The
zones' gates (see [`cut_be_set`](cut_be_set.md)) do not move. The effect is
that wherever the room would have shown `a` it now shows `b`, and the other
way round. Doing it twice undoes it.

The change is made after the tick's pass of the scripts, and lasts until the
room is loaded again. A room's load applies what its own passes changed before anything moves, so a door's end and its last stopped tick see it, as the original's do (the original writes the room as the script runs).

The camera on screen stays as it is (with the one exception below), and what happens to its switches depends on which of the two it is:

- **Camera `b` is on screen.** The switches that now read `b` (they were `a`'s) are the ones tested from the next tick on, so the player walks on under `b` with `a`'s old switches. This is the case the opcode is for: a scene shows `b` with [`cut_chg`](cut_chg.md), then swaps it into `a`'s place.
- **Camera `a` is on screen.** No switch is tested any more, and the camera holds wherever the player walks, until something sets the camera: a [`cut_chg`](cut_chg.md), a [`cut_old`](cut_old.md), a door into the room, or a later `cut_replace` whose first camera is the one those dead switches now read (after `cut_replace(4, 14)` under camera 4, a `cut_replace(12, 14)` puts camera 14 on screen). The view quad that decides which characters, shadows, objects and effects are drawn also stays `a`'s own until the next picture loads. Room 20C's scene in scenario B does this when the player walks into it from the south: the camera then stays on the corridor's southern view for as long as the player is in the room.
- **Another camera is on screen.** Its own switches go on as before, with `a` and `b` traded where they lead.

The original (`Cut_replace`, `0x4E5090`) keeps a pointer to the list of switches it tests, which only a change of camera moves, and it is the record under that pointer, not the camera on screen, that the opcode looks at after the swap. arklay does the same.

## Example

```c
proc init_00
{
    if (ck(5, 11, 1))            // the room has changed
    {
        cut_replace(2, 4);       // show camera 4's picture in camera 2's place
    }
    evt_end(0);
}
```

Illustrative: a room with a second version of one camera's background
switches to it once a room flag is set.

## See also

- [`cut_be_set`](cut_be_set.md): turns one switch zone on or off.
