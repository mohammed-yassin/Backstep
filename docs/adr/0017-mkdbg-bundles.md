# ADR 0017: mkdbg incident bundles

**Status:** Accepted (M10, part 1)

## Context

[mkdbg](https://github.com/JialongWang1201/mkdbg) (MIT, C; read at version
1.0.3, commit `31cb222`) does crash forensics for Cortex-M without a debug
probe:
- It keeps an *incident* in `.mkdbg/incidents/<id>/`: its metadata and a
  `bundle.json`.
- `mkdbg replay`, `mkdbg diff` and its dashboard read the bundle.

A bundle is JSON, in one of two shapes, with no version field:
- **a triage bundle** (`tools/triage_bundle.py`): `snapshot` with fault
  slices, their events, features, hypotheses and verdicts (`failure`),
  then `stage`, `dependency` and the paths of its logs;
- **a probe crash report** (the `wire` probe): `halt_signal`, `timeout`,
  `cfsr`, `cfsr_decoded`, `timestamp`, `registers` and `stack_frames`.

mkdbg's C readers (`src/replay.c`) stream the file and look for keys at
any depth:
- The crash summary takes `halt_signal`, `timeout` (integers), `pc`,
  `lr`, `sp`, `cfsr` (strings of at most 11 bytes) and `cfsr_decoded` (at
  most 255) wherever they occur, and the last one wins. A value of another
  type or a longer string makes it refuse the whole bundle.
- The timeline takes the objects of every array under a key `events`,
  with `event_id`, `age_ms` and `ts_ms` as integers and string `msg`,
  `corr_id`, `flags` and `stage`. It keeps those with a message, 128 at
  most.
- An event is a fault if its flags contain `fault` or its message
  contains `Fault`.

M10 asks Backstep to read and write such bundles, with round-trip tests
on mkdbg's own sample files.

## Decision

**Read a bundle as mkdbg does.** The crate `backstep-mkdbg` parses JSON
with its own small reader. That reader keeps the members' order, which
decides which key wins, and every value's byte span. Its crash summary
and timeline follow mkdbg's rules above, limits and refusals included. It
also reads a triage bundle's verdicts. `backstep mkdbg show` prints all of
this.

**Write by adding one member.** A Backstep recording goes into a bundle as
a top-level member, `backstep`:

```json
"backstep": {
  "schema": "backstep-recording/v1",
  "recording": "backstep/run-1.bsr",
  "crc32": "0x1a2b3c4d",
  "format_version": 4,
  "target": "nucleo-f411re",
  "image_crc32": "0x31752b6e",
  "peripheral_loads": 187,
  "interrupts": 126,
  "end": "state",
  "replay": "backstep replay <firmware.elf> backstep/run-1.bsr"
}
```

- `backstep mkdbg attach <bundle|incident> <recording>` copies the
  recording into `backstep/` next to the bundle. A different recording
  under the same name is refused.
- It then replaces the bundle's text with the same text plus that member,
  or with the old `backstep` member replaced. The text goes through a
  temporary file and a rename.
- Every byte mkdbg wrote stays as it was. Nothing else of the bundle is
  re-serialised: number formats, escapes and indentation are mkdbg's.
- **No key mkdbg reads.** The member avoids every key mkdbg's readers find
  at any depth:
  - `pc`, `lr`, `sp`, `cfsr`, `cfsr_decoded`, `halt_signal`, `timeout`;
  - `events`, `event_id`, `age_ms`, `ts_ms`;
  - the probe parser's `registers`, `stack_frames`, `timestamp`.
  Used there, they would overwrite mkdbg's crash summary or make it refuse
  the bundle.
- `crc32` is the recording's own checksum, its trailer. The CRC-32 of the
  whole file would be the same constant for every recording, since a
  recording ends with its checksum.
- `recording` must be a relative path that does not leave the bundle's
  directory.
- `show` checks the attached file against this description.

**Tests on mkdbg's files, without running mkdbg.**
- mkdbg's own `tests/fixtures/triage/sample_bundle.json` is in the tests,
  unchanged, with its licence and SHA-256. So is a probe crash report
  written as mkdbg's `tests/replay_test.c` writes one, padding variant
  included.
- Backstep reads each as mkdbg does: the verdict, the 3 events, the fault
  event, the crash registers.
- After attaching, and attaching again, these hold:
  - mkdbg's bytes are unchanged;
  - the crash summary and timeline are equal;
  - mkdbg's members are equal value for value;
  - there is exactly one `backstep` member.
- The tests do not build or run mkdbg. This project does not run
  third-party code in its tests, so the reference is mkdbg's readers as
  read from its source at that commit. If mkdbg changes them, this ADR and
  the readers are checked against the new commit.

## Consequences

- mkdbg users can keep a Backstep recording with an incident, and anyone
  with Backstep can check it and replay it. mkdbg itself ignores the
  member.
- Part 2 is planned in the other direction: a bundle in mkdbg's
  crash-report shape, written from a Backstep crash recording (the
  faulting registers and CFSR at the fault), and a check of a bundle's
  crash summary against the replay of its attached recording.
- **Coordination with mkdbg's maintainer.** The roadmap asks for an issue
  on mkdbg's repository: to agree on the `backstep` member and on a
  version field for bundles. That is a post on someone else's project, so
  it waits for this project's maintainer to open it or approve it. It is
  pending.
