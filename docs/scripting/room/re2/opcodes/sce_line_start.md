# `sce_line_start`

Stands before a torn line's [`sce_line_main`](sce_line_main.md) calls. It
does nothing.

| | |
| --- | --- |
| Opcode | `0x77` |
| Group | Camera, room and screen |
| Kind | Instruction |
| Size | 4 bytes |
| Status | yes |

## Syntax

```c
sce_line_start(f0, w0);
```

## Parameters

| Parameter | Width | Description |
| --- | --- | --- |
| `f0` | `u8` | Not read. The game's scripts write 1. |
| `w0` | `u16` | Not read. The game's scripts write 1. |

## Behaviour

The PC game's handler only steps over the instruction, and so does the
engine. The line is all [`sce_line_main`](sce_line_main.md)'s: neither this
nor [`sce_line_end`](sce_line_end.md) is needed for it.

## Example

See [`sce_line_main`](sce_line_main.md#example).

## See also

- [`sce_line_main`](sce_line_main.md), [`sce_line_end`](sce_line_end.md): the rest of the group.
