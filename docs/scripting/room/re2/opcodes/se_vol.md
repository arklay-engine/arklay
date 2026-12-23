# `se_vol`

Lowers the sound effects' volume, or puts it back: a toggle.

| | |
| --- | --- |
| Opcode | `0x80` |
| Group | Messages, sound and music |
| Kind | Instruction |
| Size | 2 bytes |
| Status | yes |

## Syntax

```c
se_vol(value);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `value` | `u8` | The percent of the effects volume to play effects at. Read only by a call that lowers the volume. |

## Behaviour

The instruction is a toggle on the game's effects volume (the original's
`Se_vol` on `Sfx_vol`):

- A call while the volume is its own keeps that volume aside and sets the
  effects volume to `value` percent of it.
- The next call puts the kept volume back, whatever its `value`.

So `se_vol(20);` and a later `se_vol(100);` lower the effects and restore
them, and a pair `se_vol(0); se_vol(0);` in the middle of such a stretch
restores and then silences.

A room's load forgets the volume kept aside but leaves the effects as low as
they were, so a script should put them back in the room it lowered them in: in
the next room, a first call lowers them again.

While the volume is lowered, every sound effect that starts plays at that
part of its level. At 0 no sound effect starts at all: `se_on`, the enemies'
sounds and the footsteps are skipped, not played silently. Sounds already
playing, the music and the voice lines are not touched.

## Example

```c
se_vol(20);
xa_on(0, 23);
sleep(10, 60);
se_vol(100);
```

Illustrative: the effects play at a fifth of their level under the line.

## See also

- [`se_on`](se_on.md): plays a sound effect.
- [`xa_vol`](xa_vol.md): the voice volume.
