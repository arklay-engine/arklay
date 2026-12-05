# `sce_heal`

Heals the player fully and cures the poison.

| | |
| --- | --- |
| Opcode | `0x83` |
| Group | Items and the player's state |
| Kind | Instruction |
| Size | 1 byte |
| Status | yes |

## Syntax

```c
sce_heal();
```

## Parameters

None.

## Behaviour

The player's life goes back to its maximum, and the poison and its timer are
cleared. The original's handler is `Sce_heal` (`0x4E8FB0`).

## Example

```c
proc main_3A
{
    sce_heal();
    evt_end(0);
}
```

Illustrative: the instruction's form only. Room 410's scene uses it as Ada
takes over.

## See also

- [`heal_partner`](heal_partner.md): heals the partner.
