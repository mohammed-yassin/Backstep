# ADR 0018: An MCP server for AI agents

**Status:** Accepted (M11)

## Context

M11 asks for a [Model Context Protocol](https://modelcontextprotocol.io)
server, so that an AI agent can debug a recording: query the timeline,
ask who wrote a variable, and step through the recording. The acceptance
test is scripted MCP clients doing those three things.

Everything the agent needs already exists as a library:
- `backstep-replay`'s `Timeline` moves to any position, forwards or
  backwards, with breakpoints and watchpoints (ADR 0010).
- `backstep-query` answers "who wrote this" and lists the timeline's
  events (ADR 0011). It also finds FreeRTOS tasks (ADR 0015).

What is missing is the protocol. MCP had two eras when this was written
(November 2026):
- **2026-07-28**, the current revision, is stateless:
  - Every request carries its protocol version and the client's
    capabilities in `_meta`.
  - `server/discover` describes the server, and there is no handshake.
  - A server must not use the connection as a session: state that spans
    calls is named by an argument the client passes each time.
- **2025-11-25 and earlier**: an `initialize` request agrees on a version
  for the connection. Most clients in use still speak one of these.

A server that speaks both is "dual-era". The revision describes how such
a server tells the eras apart: by whether a request carries modern
`_meta`.

## Decision

**`backstep mcp [<elf> <recording>]`, on stdio.** The client starts it as
a subprocess. The firmware and recording on the command line are the
default for every tool call; a call can name others. Logs go to stderr,
and only MCP messages go to stdout, one per line. The server exits when
its input closes.

**Dual-era, by the request:**
- A request with `_meta["io.modelcontextprotocol/protocolVersion"]` is
  modern:
  - The only modern version is `2026-07-28`. Any other version gets
    `UnsupportedProtocolVersionError` (-32022), with the supported list.
  - A request without `clientCapabilities` gets -32602.
  - `server/discover`, `tools/list`, `tools/call` and `ping` are served.
    Results carry `resultType: "complete"` and the server's identity in
    `_meta`.
- A request without that metadata is legacy:
  - `initialize` agrees on the version asked for if it is 2025-11-25,
    2025-06-18, 2025-03-26 or 2024-11-05; otherwise on 2025-11-25.
  - Until then, any request but `ping` is refused (-32600) with a message
    saying what to send.
  - What the results carry follows the agreed version: tool titles,
    `outputSchema` and `structuredContent` from 2025-06-18, and tool
    annotations from 2025-03-26.
  - Batches (2025-03-26) are answered as batches.
- `server/discover` without the metadata is an error, and not a modern
  one. A dual-era client probing an old server works the same way here:
  it falls back to `initialize`.

**Our own JSON-RPC, on `serde_json`.**
- The protocol surface a tools-only stdio server needs is small:
  - seven methods and notifications;
  - JSON-RPC's errors;
  - the two eras' rules above.
- An SDK would add a runtime (async, a large dependency tree) and tie the
  server to that SDK's idea of the current revision. MCP changed its
  model within the last year. With our own code, supporting both eras is
  a few lines, and the tests pin exactly what each era gets.

**Stateless tools: a recording and a position.**
- A position is the number of instructions since the recording's start.
  The state at a position never changes, so a position is a complete,
  explicit handle. Every tool that is about a moment takes one:
  - `step` and `run` take a position and return the new one;
  - `get_state`, `read_variable`, `read_memory` and `list_tasks` take
    one, and default to the end.
- There is no "current position" on the server. Two agents, or two
  threads of one conversation, can share a process. This is what the
  2026-07-28 revision asks for ("state ... MUST be referenced by an
  explicit identifier the client passes on each request"). The legacy
  era gets the same tools.
- The server keeps the last recording opened, checked and with its
  checkpoints (`Timeline::new`), so calls on it are quick.
  - A call naming other files replaces it.
  - A file that changed on disk (size or modification time) is opened
    again.
  - Keeping it is a cache, not state: every answer is the same with or
    without it.
- The timeline borrows the recording, and the debug information borrows
  the ELF, so the cache is one self-referential cell (`self_cell`, no
  `unsafe` in this crate).

**The tools** (all read-only, `readOnlyHint: true`):
- `recording_summary`: opens and checks the recording; returns the
  target, the last position, interrupts, peripheral loads, how it ends,
  FreeRTOS or not, and the end state.
- `list_events`: the interrupt and fault timeline (`backstep timeline`).
  It can be filtered (all, entries, faults; a position window) and is
  paged.
- `why_variable`: `backstep why`, with the earlier writes cut to the last
  `max_writes` and `writes_total` added.
- `get_state`: the next instruction's location, the context (main code,
  a handler, or the FreeRTOS task), and the registers, CFSR included.
- `step`: up to 100 million instructions, or up to 10,000 source lines,
  either way (part 2, below).
- `run`: forwards or backwards to a location (a function, `file.c:line`,
  or an address) or a variable access (write, read or either), or to an
  end.
  - Each run stops after 60 seconds at the latest, as `time_limit`, with
    the position it reached.
  - For a watched access it reports the instruction that made it, its
    context, and the value before and after.
- `read_variable` and `read_memory`: at most 4096 bytes. A byte the
  recording does not know is `??`.
- `list_tasks`: FreeRTOS's tasks and their states.

Names are lower-case with underscores. The JSON shapes are the CLI's
`--json` shapes, so the two agree by construction, and the tests check
that they do.

**Errors the model can fix are tool errors.** Following 2025-11-25's
clarification, these come back as `isError: true` with a sentence saying
what is wrong and what is allowed:
- an unknown or mistyped argument, a value out of range;
- a position past the end, a variable or a location that does not
  exist;
- a recording that does not replay.

Only an unknown tool and a malformed request are protocol errors.
Arguments are checked against the tool's own input schema before
anything runs.

**Security.**
- The server reads the files a call names, and nothing else, and never
  writes.
- It runs with the user's permissions, like any stdio server the user
  configures, and listens on no network.
- Every result is computed from the replay. Firmware strings (task
  names) are passed through as data.

**Source-line steps (part 2).** Agents think in lines, not instructions,
so `step` takes a `unit`:
- `instruction` (the default).
- `line`, like GDB's `step`: forwards to the first later position whose
  instruction is on another known source line, entering calls and
  interrupt handlers.
- `line_over`, like GDB's `next`: the same, counting only positions in
  the same context (exception number) and frame (stack pointer not below
  the start's). It passes over calls and interrupts, and leaves the
  function when it returns. From a handler it stays in that handler's
  context, because a stack pointer cannot tell its return from a
  preemption.
- Backwards, a line step stops at the first instruction of the run of
  the line executed before. It replays windows before the position,
  4,096 instructions and then four times larger each time, until the
  run's start is in one.
- A line step gives up (`limit`) after 4 million instructions with no
  other line.
- Lines come from the line table alone (`DebugInfo::line_key`), quick
  enough to look up for every instruction. Code without line information
  (no DWARF, a library without it) never stops a line step.

## Tests

- **`host/crates/backstep-mcp/tests/server.rs`**: runs on every platform
  on the committed fixtures.
  - Both eras: each legacy version's handshake and what its lists and
    results carry; `server/discover`; the version error; the missing
    metadata; legacy requests before `initialize`.
  - JSON-RPC errors, notifications, responses and batches; tool errors
    for bad arguments.
  - The tools against the library:
    - `list_events`, page by page, equals `backstep_query::events`;
    - `why_variable` equals `backstep_query::why`;
    - steps forwards and back return the same states;
    - a forward watch finds why's first write and a backward one its
      last; walking write by write visits every write;
    - breakpoints on a function and on an address, both ways;
    - reads agree with why.
  - Every structured result conforms to the tool's output schema, and
    its text block is the same JSON.
- **`scripts/mcp-test.py`**: a scripted client, in `ci.sh`, on recordings
  made on QEMU. It starts `backstep mcp` as a host would, once as a
  2025-11-25 client and once as a 2026-07-28 client:
  - the timeline equals `backstep timeline --json`, and the crash's fault
    is found;
  - the M6 example bugs and the FreeRTOS race are answered as
    `backstep why --json` answers them;
  - 2000 single steps from the start, and steps of up to 5000 both ways
    at 40 random positions, each state equal to `backstep replay
    --trace`'s;
  - running backwards to the write that corrupted `g_rx.limit`, and
    forwards to its source line;
  - `list_tasks` and task contexts;
  - line steps of both kinds, forwards and backwards, 25 at a time from
    the start and 15 random positions (over 1,500 steps). Each stop is
    the one a second implementation finds from `backstep replay
    --trace`'s states and `arm-none-eabi-addr2line`'s lines, independent
    of the server's DWARF reading;
  - the protocol over a real pipe: the errors, and the exit when input
    closes.

## Consequences

- Any MCP host (Claude Code, desktop assistants, IDE agents) can debug a
  recording with one line of configuration ([MCP.md](../MCP.md)).
- The tools are a thin layer over the libraries, so new queries become
  tools cheaply.
- Our own protocol code has to follow MCP's revisions. The two eras and
  their differences are pinned by the tests, and the server says which
  versions it speaks.
- There is no conformance run with an official MCP SDK as the client.
  It would install and run a third-party package in the test
  environment. The scripted client covers the protocol from the
  revisions' text, and the Rust tests pin each era's messages.
