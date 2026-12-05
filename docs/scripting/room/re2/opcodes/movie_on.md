# `movie_on`

Plays one of the game's full-motion movies.

| | |
| --- | --- |
| Opcode | `0x6F` |
| Group | Camera, room and screen |
| Kind | Instruction |
| Size | 2 bytes |
| Status | yes |

## Syntax

```c
movie_on(movie);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `movie` | `u8` | The movie's record in the original's movie table (`0x532C28` for Leon, `0x532D00` for Claire). |

## Behaviour

In the game window the film plays over the room, which resumes after it. While
it plays, bit 22 of flag bank 0 is set, so a script can wait for its end with
`ck(0, 22, 1)`. The script goes on in the same tick.

Traces and captures run with room films off, as recordings of the original
do: no film plays, the bit is dropped at once, and the screen holds for two
frames while the sound starts again.

Subtitles for room films aren't drawn. The original's handler is `Movie_on`
(`0x4E8C40`). Record 5, for instance, is `zmovie\r200.bin`, the clip of the
statue in room 200 that the Unicorn Medal starts (proc 8, after
`cut_chg(14)`).

## Example

```c
proc main_08
{
    cut_chg(14);
    movie_on(5);
    evt_end(0);
}
```

Illustrative, after room 200's scene.

## See also

- [`cut_chg`](cut_chg.md): the camera the scene holds around the movie.
