# `sce_line_end`

Stands after a torn line's [`sce_line_main`](sce_line_main.md) calls. It does
nothing.

| | |
| --- | --- |
| Opcode | `0x79` |
| Group | Camera, room and screen |
| Kind | Instruction |
| Size | 1 byte |
| Status | yes |

## Syntax

```c
sce_line_end();
```

## Parameters

None.

## Behaviour

The PC game's handler only steps over the instruction, and so does the
engine. A torn line ends by itself after one frame.

## Example

See [`sce_line_main`](sce_line_main.md#example).

## See also

- [`sce_line_start`](sce_line_start.md), [`sce_line_main`](sce_line_main.md): the rest of the group.
