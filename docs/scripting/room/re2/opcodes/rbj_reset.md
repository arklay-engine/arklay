# `rbj_reset`

Drops some of the room's motion banks, so the load picks animations from those left.

| | |
| --- | --- |
| Opcode | `0x6C` |
| Group | Characters, objects and the work |
| Kind | Instruction |
| Size | 1 byte |
| Status | yes |

## Syntax

```c
rbj_reset();
```

## Parameters

None.

## Behaviour

Bit `n` of flag bank 30, for `n` from 0 to 31, drops the room's motion bank
`n` when it is set. As the room's load chooses each body's motion bank, it
takes the last of the banks left for that body. A body with none left keeps
the bank it had.

The original's handler is `Rbj_reset`, whose `Replace_rdt` compacts the room
file in memory: it moves the kept banks down over the dropped ones. Two of its
side effects are followed:

- It shifts flag bank 30's first word left once for each of the room's banks,
  so a script that reads bank 30 afterwards finds the bits moved (out, in a
  room with as many banks as bits set).
- It leaves the room's sound table and tone table pointing at what the
  compaction left after the kept banks, mostly a dropped bank's bytes, until
  the next room loads. Which of the room bank's slots play (`se_on` of kind 2,
  and the footsteps) and the level of an unplaced one then come from those
  bytes, not from the room's sound table. The samples are the room's own.

The room's later models and characters are put in the memory it frees, and an
enemy placed there starts with some of its state as the memory held it.

## Example

```c
proc main_21
{
    rbj_reset();
    evt_end(0);
}
```

Illustrative: the instruction's form only. A script sets bank 30's bits first.
