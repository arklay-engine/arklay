# `poison_ck`

Tests whether the player is poisoned.

| | |
| --- | --- |
| Opcode | `0x86` |
| Group | Items and the player's state |
| Kind | Condition |
| Size | 1 byte |
| Status | yes |

## Syntax

```c
poison_ck();
```

## Parameters

None.

## Behaviour

Passes while the player is poisoned and fails otherwise. The original's
handler is `Sce_poison_ck` (`0x4E90C0`), which reads `poison_status`.

The partner's poison is not looked at: only the player's counts.

## Example

```c
proc main_13
{
    if (poison_ck())
    {
        nop();
        message_on(0, 44, 0, 0, 255);
        evt_next();
        poison_clr();
    }
    else
    {
        message_on(0, 43, 0, 0, 255);
        evt_next();
        nop();
    }
    evt_end(0);
}
```

Room 408's blue herbs: a poisoned player is told they used the herb and is
cured as the message closes, and a healthy one is told there is no need.
Room 60A's work the same way, and so do the ones in the extra-mode rooms
B00, B16, D01, D08, F07 and F08.

## See also

- [`poison_clr`](poison_clr.md): cures the player.
- [`sce_heal`](sce_heal.md): fills the life and cures in one.
