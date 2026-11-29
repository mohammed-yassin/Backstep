# ADR 0019: v1.0 hardening

**Status:** Accepted (M12, part 1: fuzz testing)

## Context

M12 asks for:
- fuzz testing of the recording parser;
- signed releases and a docs site;
- a first replay within 5 minutes of opening the README;
- a second board, given a volunteer with the hardware.

This ADR records how each is done. It is extended as the parts land.

## Fuzz testing

### What reads untrusted input

Backstep reads files and text it did not write:
- recordings, which may be damaged in transit, made by another version,
  or crafted;
- the text a board prints over a serial port;
- mkdbg bundles;
- the MCP requests of an agent.

Behind the recording parser sits the replay engine. A recording that
parses can still say anything: interrupts at impossible positions,
regions over the vector table, peripheral loads that do not match the
code.

### The usual tools are not available here

The usual tool is `cargo fuzz` (libFuzzer), which needs a nightly
toolchain. This project builds on stable Rust (MSRV 1.85), in CI on three
platforms, and in the environment the work is done in, where only the
stable toolchain can be installed. A fuzzer that needs nightly would
neither run in `scripts/ci.sh` nor be tested before it ships.

### Decision: `backstep-fuzz`

The workspace has its own fuzzer, the crate `backstep-fuzz` (not
published). It is deterministic, stable-only, and has no new
dependencies.

**Mutants that get past the checksums.** A recording is protected by a
CRC-32 for each chunk, one for the snapshot's RAM, and one for the file.
A random change is almost always caught by one of them, so a naive fuzzer
never gets past them. The fuzzer makes mutants two ways:
- **Bytes**: flips, edge values (0, 0x7F, 0x80, 0xFF, 0x7FFFFFFF,
  0x80000000, 0xFFFFFFFF), aligned and unaligned words, inserts,
  deletes, copies, truncations, and splices from another recording. Then
  `resign` recomputes every checksum, as far as the chunk headers still
  make sense. One mutant in eight is left unsigned to test the checks
  themselves.
- **Structure**: through `Recording`'s fields:
  - events' values, addresses, sizes, order and number;
  - interrupts' exceptions, positions and keys;
  - RAM bytes and region addresses;
  - registers, the image range, the end kind, DMA buffers.
  These are written with the format's own writer.

About one mutant in six parses. Those exercise the semantic checks and
the replay engine, not the integrity checks.

**Properties, not just "no panic".** A panic in any target is a failure.
Each target also checks a property:

| Target | Input | Property |
|--------|-------|----------|
| `parse` | recording bytes | A recording that parses, written and parsed again, is equal, and writing it is stable. |
| `replay` | recordings that parse | Replay (300,000 instructions at most) ends in a result or an error. For one in eight, a `Timeline` is built, and a seek and a step back work. |
| `text` | the serial text form (`BSREC BEGIN` ... `END`) with console noise | Whatever `import` accepts round-trips through the text form. |
| `mkdbg` | mkdbg bundles: its sample, and a probe crash report | For any bundle mkdbg's readers accept, attaching a recording keeps the crash summary, the timeline and the verdicts. The attachment reads back. Attaching again changes nothing. |
| `mcp` | JSON-RPC lines with tool calls and odd arguments, sometimes damaged | At most one reply, a single line of JSON-RPC 2.0 with a result or an error, and the request's id. |

**Overflow checks.** The `fuzz` build profile is optimised, with overflow
checks and debug assertions. An arithmetic overflow fails, where a
release build would silently wrap.

**Where it runs.**
- `cargo test` (every platform) runs each target briefly, with a fixed
  seed. It checks that no input fails, and that enough mutants are
  accepted to show they get deep. `resign`'s own test checks that a
  re-signed mutant is refused for what it means, not for a checksum.
- `scripts/ci.sh` and the Linux CI job run every target for 60 seconds
  in the `fuzz` profile. The seed comes from the commit, so each commit
  tries other inputs, and a failure is reproduced by running that seed
  again.
- Longer runs: `cargo run --profile fuzz -p backstep-fuzz -- all
  --seconds 3600 --seed N --out failures/`.

**Before this was merged**, every target ran with overflow checks:
- `parse`, `text`, `mkdbg` and `mcp`: 2 minutes each with three seeds;
- `replay`: 15 minutes.

Results are in the pull request.

### What this does not do

There is no coverage guidance. The structure-aware mutations and the
re-signing do the job that coverage feedback does for libFuzzer: they
get inputs past the parts that reject almost everything. A libFuzzer
harness can still be added over the same targets (`Fuzzer::check` per
input) by anyone with nightly.
