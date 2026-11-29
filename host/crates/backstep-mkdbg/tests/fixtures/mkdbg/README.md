# mkdbg's sample bundle

`sample_bundle.json` is mkdbg's own triage bundle fixture,
`tests/fixtures/triage/sample_bundle.json` in
[mkdbg](https://github.com/JialongWang1201/mkdbg) at commit
`31cb2229dcfb4d5de44b29956720c5b09dc60852` (version 1.0.3), unchanged
(SHA-256 `5928b2fb43890c1fcd0527bde3a13d146d1a7ae7c4a1c02a59a2cf2bfeee1701`).
It is MIT-licensed; its copyright notice and licence are in `LICENSE`.
`tests/round_trip.rs` checks that Backstep reads it as mkdbg does and
adds a recording to it without changing anything mkdbg wrote.
