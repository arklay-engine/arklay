# `sce_82`

Kills effects: every one, or every one on one matrix.

| | |
| --- | --- |
| Opcode | `0x82` |
| Group | Unnamed and unused |
| Kind | Instruction |
| Size | 3 bytes |
| Status | yes |

## Syntax

```c
sce_82(kind, number);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `kind` | `u8` | `6` kills every effect. Any other value is the kind of matrix whose effects die, with `number`. |
| `number` | `u8` | Which matrix of that kind. |

## Behaviour

With `kind` 6 every effect in the pool dies. Otherwise only those on the
matrix `kind` and `number` name (the original's `Get_matrix`) die; `0, 0`
names the identity matrix, the effects placed in the world. Effects the same
script pass has asked for but not started yet are dropped too.

The opcode has no name in biohazard-utils and none from the original's
handler (`0x4E7160`), so its mnemonic is its number.

## Example

```c
proc main_41
{
    sce_82(0, 0);
    evt_end(0);
}
```

Illustrative: the world's effects die. Room 617 does this before it puts its
glow back.
