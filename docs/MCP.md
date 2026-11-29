# Debugging recordings with an AI agent (MCP)

`backstep mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server. An AI agent in Claude Code, a desktop assistant or an IDE can use
it to debug a recording the way you would in GDB. It can:
- read the interrupt and fault timeline;
- ask who wrote a variable;
- look at the machine anywhere in the recording;
- step and run, forwards and backwards.

Everything the agent sees is computed from the replay, which is checked
against the recording first.

The design is in [ADR 0018](adr/0018-mcp-server.md).

## Setting it up

The server runs on stdio: the agent's host starts it as a subprocess.
Pass the firmware and a recording to make them the default for every
tool call:

```console
$ claude mcp add backstep -- backstep mcp build/firmware.elf crash.bsr
```

Hosts that read a JSON configuration take the same command:

```json
{
  "mcpServers": {
    "backstep": {
      "command": "backstep",
      "args": ["mcp", "build/firmware.elf", "crash.bsr"]
    }
  }
}
```

Without the two paths, the agent names them in each call (`elf` and
`recording`, relative to the directory the server runs in). That lets one
server work with several recordings. The server keeps the last recording
it opened ready, and opens a file again if it changes on disk.

Then ask the agent, for example: *"The firmware crashed in this
recording. Find out why."*

## Positions

A **position** is the number of instructions executed since the start
of the recording, from 0 to the end (`recording_summary` gives it).
- The state at a position never changes.
- The server has no "current position": `step` and `run` take the
  position to start from and return the one they stopped at, and the
  agent carries it forward.
- `get_state`, `read_variable` and `read_memory` default to the end.

## The tools

| Tool | What it does |
|------|--------------|
| `recording_summary` | Opens and checks the recording: target, last position, interrupts, peripheral loads, how it ends (end state, or an open end after a reset), FreeRTOS or not, the state at the end. |
| `list_events` | The interrupt and fault timeline, as `backstep timeline`: entries (with fault causes, nesting, tail-chaining) and returns, with source locations. `kind`: `all`, `entries` or `faults`; `from` and `to` positions; paged with `offset` and `limit`. |
| `why_variable` | Who wrote a variable last before a position, as `backstep why`: the instruction, line, function and context, the value before and after, earlier writes (`max_writes`), writes through the stack pointer, lost updates. |
| `get_state` | The state at a position: the next instruction's location, the context (main code, a handler, or the FreeRTOS task), the registers and CFSR. |
| `step` | `count` steps forwards or backwards from a position. A step is one instruction (`unit` `instruction`), one source line entering calls and interrupt handlers (`line`, like GDB's `step`), or one line of the same function and context (`line_over`, like GDB's `next`). Backwards, a line step stops at the first instruction of the line before. |
| `run` | Forwards or backwards from a position until a location is reached (`until_location`: `main`, `file.c:123`, `0x08000400`) or a variable is accessed (`until_variable`, with `access` `write`, `read` or `access`). A watched access reports the instruction that made it and the value before and after. |
| `read_variable` | A variable at a position: address, size, type, value, bytes. |
| `read_memory` | Up to 4096 bytes at a position, in hex; `??` for bytes the recording does not know. |
| `list_tasks` | FreeRTOS's tasks at a position: names, states, the one running. |

Variables are written as in C, on globals: `g_rx.limit`, `buf[3]`,
`0x20000010:4`.

All tools are read-only. Mistakes are returned to the agent as tool
errors that say what is wrong, so it can correct itself. Examples: a
position past the end, an unknown variable, an argument with a typo.

## An example

The buffer overrun from the [GDB walkthrough](GDB.md), in tool calls (the
registers are left out):

```text
why_variable {"variable": "g_rx.limit", "max_writes": 0}
→ "value": 356,
  "last_write": {"position": 33673, "before": 300, "after": 356,
                 "at": {"function": "rx_isr", "file": "demo_overrun.c", "line": 81},
                 "context": {"kind": "handler", "exception": 24, "name": "IRQ8"}, ...}

run {"position": 39058, "direction": "backward", "until_variable": "g_rx.limit"}
→ "stopped": "variable", "position": 33673,
  "state": {"location": {"function": "rx_isr", "file": "demo_overrun.c", "line": 81},
            "context": {"name": "IRQ8", ...}, ...}
```

From there the agent can step backwards line by line through the handler
(`step` with `unit` `line_over` and `direction` `backward`) to see how the
index ran past the end of the buffer.

## Protocol versions

The server speaks the current revision, **2026-07-28**: requests carry
`_meta` with the protocol version and the client's capabilities, and
`server/discover` describes the server. It also speaks the earlier
revisions with an `initialize` handshake: **2025-11-25**, **2025-06-18**,
**2025-03-26** and **2024-11-05**. Each client gets what its version
defines; for example, structured results and output schemas only from
2025-06-18. Logs go to stderr; the server exits when its input closes.
