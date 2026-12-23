# `poison_clr`

Cures the player's poisoning.

| | |
| --- | --- |
| Opcode | `0x87` |
| Group | Items and the player's state |
| Kind | Instruction |
| Size | 1 byte |
| Status | yes |

## Syntax

```c
poison_clr();
```

## Parameters

None.

## Behaviour

The poison and its timer are cleared, so no more life is taken; the life
already lost stays lost. The player is also put back to standing: whatever
they were doing ends and the standing animation starts again, now the
healthy one unless the life is low. The original's handler is
`Sce_poison_clr` (`0x4E90E0`).

The instruction runs whether or not the player is poisoned, so on a healthy
player it only restarts the stand. The partner's poison is left alone; see
[`heal_partner`](heal_partner.md).

## Example

```c
proc main_39
{
    poison_clr();
    evt_end(0);
}
```

Illustrative: the instruction's form only. Rooms 408 and 60A, and the
extra-mode rooms B00, B16, D01, D08, F07 and F08, run it after
[`poison_ck`](poison_ck.md) passes.

## See also

- [`poison_ck`](poison_ck.md): tests for poison.
- [`sce_heal`](sce_heal.md): fills the life and cures in one.
