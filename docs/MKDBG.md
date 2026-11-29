# Backstep and mkdbg

[mkdbg](https://github.com/JialongWang1201/mkdbg) gathers what is known
about a crash into an *incident*: a directory (`.mkdbg/incidents/<id>/`)
with a `bundle.json`. A bundle is either a triage bundle (fault slices,
events, verdicts) or a crash report from mkdbg's probe (the halt signal,
`pc`, `lr`, `sp`, `CFSR`). Backstep reads those bundles, keeps a Backstep
recording of the same crash with the incident, writes the crash report
mkdbg's probe would have written from a recording that ends in a fault,
and checks a crash report against the replay of its recording. The design
is in [ADR 0017](adr/0017-mkdbg-bundles.md).

## Reading a bundle

```console
$ backstep mkdbg show .mkdbg/incidents/irq-timeout-1764400000
bundle .mkdbg/incidents/irq-timeout-1764400000/bundle.json: mkdbg reads
  timeline   3 events
  fault      event 2 at 12045 ms (driver-probe-sensor): Fault(cpu:MemManage)
  triage     slice 0: early_resource_fault, 78% confidence, stage drivers
  backstep   no recording attached
```

`show` reads the bundle the way mkdbg's own readers do: the crash summary
from wherever its keys are, the last one winning; the timeline from every
`events` array; and mkdbg's limits. A bundle mkdbg would refuse is
refused, with the reason. `--json` prints the same as JSON.

## Keeping a recording with an incident

```console
$ backstep mkdbg attach .mkdbg/incidents/irq-timeout-1764400000 run-3.bsr
attached run-3.bsr to .mkdbg/incidents/irq-timeout-1764400000/bundle.json as backstep/run-3.bsr (nucleo-f411re, 187 loads, 126 interrupts, end state)
```

- **The recording** is copied into `backstep/` in the incident.
- **The bundle** gets one more member, `backstep`, which describes the
  recording: its checksum, target, firmware image CRC, counts, and whether
  it ends with an end state or an open end (a flight recording that a
  reset ended).
- **Nothing mkdbg wrote changes**, byte for byte. The member uses none of
  the keys mkdbg's readers look for, so `mkdbg replay` and `mkdbg diff`
  see the bundle as before.
- **Attaching again** replaces the member. A different recording under a
  name already in use is refused.

`show` then checks the attached file against that description. The exit
status is 1 if it is missing or not the recording described. Replay it
as usual:

```console
$ backstep replay firmware.elf .mkdbg/incidents/irq-timeout-1764400000/backstep/run-3.bsr
```

Pass the bundle file itself instead of the incident directory to work
with a bundle anywhere, for example one from `mkdbg capture bundle
--output`.

## A crash report from a recording

A recording that ends in a fault (the capture's fault path stopped it, or
a flight recording stopped in the fault handler) holds everything mkdbg's
probe reads from the halted core. `export` writes it as the probe would:

```console
$ mkdir -p .mkdbg/incidents/crash-1
$ backstep mkdbg export firmware.elf crash.bsr --out .mkdbg/incidents/crash-1
crash: SIGSEGV, pc 0x00001000, lr 0x0000082b, sp 0x203fff58, CFSR 0x00020000 (INVSTATE — invalid execution state (EPSR))
frame: 8 words on the MSP at 0x203fff38, matches the replay
wrote a crash bundle with crash.bsr to .mkdbg/incidents/crash-1/bundle.json as backstep/crash.bsr (qemu-mps2-an386, 50 loads, 44 interrupts, end state)
```

- **The registers are the faulting context's**, read from the exception
  frame at the fault handler's first instruction, as the probe reads
  them: r0–r3, r12, lr, pc and xPSR from the frame, r4–r11 from the core,
  sp above the frame (the FP part and the alignment word included).
  Before writing, Backstep checks them against the replay one instruction
  earlier, where the faulting instruction had not run yet; a frame read
  wrongly is an error, not a report.
- **The layout is the probe's** (`wire`'s crash report): the same keys in
  the same order, hex as `0x%08x`, the same signal numbers (11 for
  HardFault, MemManage and BusFault; 4 for UsageFault) and names,
  `cfsr_decoded` from the same table, the same heuristic backtrace over
  256 bytes of stack. `generator` takes the place of `wire_version`.
- **mkdbg's limits hold**: `cfsr_decoded` is cut at a whole fault name to
  stay within the 255 bytes mkdbg reads.
- **The stack dump holds only what the recording knows.** Memory above
  the stack pointer at the start of a recording was never captured, so a
  fault in a shallow call can leave the dump short or empty.
- **The recording is attached**, as with `attach`. `--out` is a bundle
  file or an incident directory; an existing bundle is never overwritten
  (exit status 2). A recording that does not end in a fault is refused
  (exit status 1).

## Checking a crash report against the replay

```console
$ backstep mkdbg check .mkdbg/incidents/crash-1 firmware.elf
                   bundle       replay
halt_signal            11           11  agree
pc             0x00001000   0x00001000  agree
lr             0x0000082b   0x0000082b  agree
sp             0x203fff58   0x203fff58  agree
cfsr           0x00020000   0x00020000  agree
r0             0x00000001   0x00000001  agree
...
check: the bundle's crash dump and the replay of backstep/crash.bsr agree
```

`check` replays the attached recording to its last fault and compares it
with the bundle's crash dump: mkdbg's crash summary (signal, `pc`, `lr`,
`sp`, `CFSR`) and, if the bundle has the probe's `registers` object, every
register in it. Values the bundle does not have are left out. A crash
report from a probe on the same crash, with the recording attached, should
agree; a value that does not is listed as `DIFFER` and the exit status is
1. The exit status is 2 if the bundle has no crash dump (a triage bundle)
or no recording attached.
