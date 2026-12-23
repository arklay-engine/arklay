# `sce_fade_set`

Starts a fade of the screen to or from black, white or another colour.

| | |
| --- | --- |
| Opcode | `0x53` |
| Group | Camera, room and screen |
| Kind | Instruction |
| Size | 6 bytes |
| Status | yes |

## Syntax

```c
sce_fade_set(fade, kind, mask, add);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `fade` | `u8` | Which fade: `0` the screen's own (the one doors use), `1` to `3` overlays drawn over it (the original draws `3` behind the models). Others do nothing. |
| `kind` | `u8` | How the colour goes over the picture: `0` half colour and half picture, `1` added, `2` black, `3` a quarter of it added. Only its low two bits count. |
| `mask` | `u8` | The colour, as the sum of `4` red, `2` green and `1` blue. The game always uses `7`, white. Black needs the `4`. |
| `add` | `i16` | The step a tick. Positive fades out to the colour, negative fades in from it. |

## Behaviour

A fade is a 16-bit accumulator. Divided by 128 it is the fade's level (0 to
255): the opacity of the black, or how bright the colour of the other kinds
is. Each tick adds `add` to it. Once the accumulator is negative it stops
changing and nothing is drawn. `sce_fade_set` starts it, as the original's `Sce_fade_set` does:

- **`add` positive**: the accumulator starts at 0, so the screen fades from
  clear towards the colour, at full level after about `32640 / add` ticks.
  The accumulator then wraps past 32767 to negative, and the fade is gone.
  To hold a level, start a fade with an `add` of 0, which does not step, and
  set it with [`sce_fade_adjust`](sce_fade_adjust.md).
- **`add` negative**: the accumulator starts at `add + 32768` (its top bit
  set, read as the near-full value), so the fade starts full and clears
  over about `32768 / -add` ticks, then the fade ends.

Fade 0 is the session's own fade, which doors also use; a script's write to
it takes effect at the end of the tick, after the scripts. Fades 1 to 3 are
separate overlays, changed at once.

## Example

```c
proc main_29
{
    sce_fade_set(1, 2, 7, 1024);   // to black over about 32 ticks
    sleep(10, 31);
    sce_fade_set(1, 2, 7, 0);      // stop stepping
    sce_fade_adjust(1, 32640);     // and hold it covered
    evt_end(0);
}
```

Illustrative: overlay 1 fades the screen to black in about a second and
holds it there until a later `sce_fade_adjust` with a negative value.

## See also

- [`sce_fade_adjust`](sce_fade_adjust.md): sets a fade's accumulator directly.
