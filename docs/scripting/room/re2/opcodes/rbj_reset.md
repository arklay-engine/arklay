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

The original's handler is `Rbj_reset`, which also compacts the room file in
memory. The engine doesn't copy that part: it only matters to what a
character's uninitialised memory holds afterwards.

## Example

```c
proc main_21
{
    rbj_reset();
    evt_end(0);
}
```

Illustrative: the instruction's form only. A script sets bank 30's bits first.
