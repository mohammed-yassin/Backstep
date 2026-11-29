# Backstep and mkdbg

[mkdbg](https://github.com/JialongWang1201/mkdbg) gathers what is known
about a crash into an *incident*: a directory (`.mkdbg/incidents/<id>/`)
with a `bundle.json`. A bundle is either a triage bundle (fault slices,
events, verdicts) or a crash report from mkdbg's probe (the halt signal,
`pc`, `lr`, `sp`, `CFSR`). Backstep reads those bundles, and keeps a
Backstep recording of the same crash with the incident. The design is in
[ADR 0017](adr/0017-mkdbg-bundles.md).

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
