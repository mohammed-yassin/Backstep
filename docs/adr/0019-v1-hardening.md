# ADR 0019: v1.0 hardening

**Status:** Accepted (M12, parts 1 to 3: fuzz testing, the quick start, signed releases and the docs site)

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

## A first replay in 5 minutes

### What a new user has

Before the quick start, a first replay meant:
- an Arm toolchain, to build a firmware image;
- QEMU, to run it and record it;
- the host tools, built from source.

On a fresh machine, installing the toolchain and QEMU alone can take
longer than 5 minutes. None of it is needed to see what Backstep does.

### Decision: ship a firmware image and its recording

`examples/quickstart/` holds the overrun demo's ELF and a recording of it
failing on QEMU. The README's first section is four commands:
1. clone;
2. `cargo install` the CLI;
3. `backstep replay`;
4. `backstep why g_rx.limit`, which names the overrunning store in the
   interrupt handler.

That needs only Rust and Git. Then GDB, the MCP server, and recording
your own firmware are one line each.

- **No build paths in a committed binary.** The image is built by `make
  quickstart` with `-fdebug-prefix-map` (the firmware directory becomes
  `firmware`). The ELF holds no path from the machine that built it, and
  GDB run from the repository's root finds the sources.
- **The files cannot drift from the source.** `scripts/make-quickstart.sh`
  makes both files again. The test builds and records the demo afresh and
  checks that it gives the same answer as the committed files.

### The 5 minutes are measured

`scripts/quickstart-test.py` (in `scripts/ci.sh`, firmware section):
- runs the README's quick start block as written, with a fresh build
  directory and install root;
- fails if it takes more than 300 seconds from the clone to the answer;
- checks what was printed, and that the output the README shows is what
  the commands print.

The one change is that the clone's files come from the commit under test
(`git archive HEAD`), not from GitHub. Building `backstep` from scratch
is most of the time: 76 to 83 seconds on the development machine, under
load. A release binary will save even that once releases are published.

## Signed releases

Every release archive and its `SHA256SUMS` gets a build provenance
attestation from `actions/attest-build-provenance`. The attestation is a
Sigstore signature, made with GitHub's OIDC identity for the release
workflow, the repository and the tagged commit.

- **No signing key.** There is nothing for the maintainer to generate,
  store, rotate or lose. A user checks a download with
  `gh attestation verify <file> --repo mohammed-yassin/Backstep`, and that
  also proves it was built by the release workflow from a commit in this
  repository. This works for public repositories on every GitHub plan.
- **Tested before any release.** A pull request that changes the release
  workflow or the changelog runs it as a dry run. The dry run now signs
  its archives and checks every signature with `gh attestation verify
  --signer-workflow`, as a user would. Only the publishing step waits for
  a tag.
- **Pending: the maintainer.** Tags and releases are pushed by the
  maintainer: the first signed release is the next tag.

## The docs site

The documentation is Markdown in the repository: the README, the guides
in `docs/`, the ADRs, the changelog. It reads well on GitHub, but a site
gives one place with navigation.

**Decision: our own small generator.** `scripts/docs-site.py` (Python's
standard library only) renders those files to plain HTML pages:
- a sidebar for the guides, the reference and the decisions;
- no JavaScript, and nothing fetched from elsewhere.

It renders the subset of Markdown the docs use. A site generator such as
mdBook would add a tool to install everywhere the checks run, and the
environment the work is done in cannot install it.

**The build is also a check of the docs.** It fails on:
- a link to a file that does not exist;
- a link to a heading that is not in the page it points to;
- a page in `docs/` or `docs/adr/` that is not in the navigation.

It runs in `scripts/ci.sh` and the Linux CI job, so a broken link cannot
be merged. A self-test pins how each Markdown construct renders, and
that broken links are reported. Links to other files in the repository
(sources, scripts, examples) go to them on GitHub.

**Publishing.** `.github/workflows/pages.yml` builds the site from every
push to main. It publishes with GitHub Pages once the maintainer turns
Pages on (Source: GitHub Actions) and sets the repository variable
`DOCS_SITE` to `pages`. Both are settings that only the maintainer can
change: this is pending.

## A second board

The criterion names a second board "given a volunteer with hardware".
- Supporting a board means recording on it, so it needs the board.
- QEMU emulates no nRF52840: its nRF machine is the Cortex-M0 micro:bit.

This is pending, and stays open for a volunteer. The NUCLEO-F411RE
checks queued in `docs/HARDWARE_VERIFICATION.md` show what a second
board's checks would be.

