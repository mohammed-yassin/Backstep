//! Fuzz testing of what Backstep reads from outside: recordings, the text
//! form boards send over a serial port, mkdbg bundles, and MCP requests;
//! and of the replay engine on recordings that parse but say anything.
//!
//! The fuzzer is deterministic and runs on stable Rust on every platform
//! (see `docs/adr/0019-v1-hardening.md`): from seed inputs it makes
//! mutants, at the byte level and through the formats' own structures,
//! and **re-signs** a recording's checksums (each chunk's, the
//! snapshot's, the file's) so that most mutants get past the integrity
//! checks into the code behind them. Each target checks properties, not
//! only that nothing panics:
//!
//! - [`Target::Parse`]: a recording that parses writes back to bytes that
//!   parse to the same recording.
//! - [`Target::Replay`]: replay of any recording that parses ends in a
//!   result or an error, within its instruction limit.
//! - [`Target::Text`]: the serial text form round-trips a recording, and
//!   any damage to it is reported, never mistaken for a recording.
//! - [`Target::Mkdbg`]: a bundle mkdbg would accept keeps everything
//!   mkdbg reads when a recording is attached, and attaching again
//!   changes nothing more.
//! - [`Target::Mcp`]: every request line gets at most one reply, a single
//!   line of JSON-RPC 2.0 with the request's id.
//!
//! `cargo test -p backstep-fuzz` runs each target briefly;
//! `backstep-fuzz <target> --seconds N` runs one for as long as wanted
//! and saves any failing input.

use std::fmt::Write as _;
use std::panic::{self, AssertUnwindSafe};
use std::time::{Duration, Instant};

use backstep_core::crc32::crc32;
use backstep_replay::recording::{self, Recording};

/// The seed inputs, from the repository's test fixtures.
pub mod seeds {
    /// A recording with 94 interrupts from 3 sources (QEMU).
    pub const IRQ_RECORDING: &[u8] =
        include_bytes!("../../backstep-replay/tests/fixtures/irq_ambiguous.bsr");
    /// A recording ended by a `HardFault` (QEMU).
    pub const CRASH_RECORDING: &[u8] =
        include_bytes!("../../backstep-replay/tests/fixtures/irq_crash.bsr");
    /// The firmware both were recorded from.
    pub const ELF: &[u8] = include_bytes!("../../backstep-replay/tests/fixtures/irq_ambiguous.elf");
    /// mkdbg's own sample triage bundle.
    pub const MKDBG_BUNDLE: &str =
        include_str!("../../backstep-mkdbg/tests/fixtures/mkdbg/sample_bundle.json");
    /// A probe crash report in `wire`'s layout.
    pub const CRASH_REPORT: &str = r#"{
  "halt_signal": 11,
  "halt_signal_name": "SIGSEGV",
  "registers": {"r0": "0x00000001", "sp": "0x203fff58", "lr": "0x0000082b", "pc": "0x00001000", "xpsr": "0x80000000"},
  "cfsr": "0x00020000",
  "cfsr_decoded": "INVSTATE — invalid execution state (EPSR)",
  "stack_frames": ["0x08000123"],
  "stack_dump_hex": "00000000",
  "timestamp": "2026-11-29T10:45:01Z",
  "events": [{"event_id": 1, "ts_ms": 10, "msg": "Fault(cpu:HardFault)", "flags": "fault"}]
}"#;
}

/// A small, fast, seedable random number generator (`SplitMix64`).
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    /// A generator from a seed.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number below `n` (0 if `n` is 0).
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            usize::try_from(self.next_u64() % (n as u64)).unwrap_or(0)
        }
    }

    /// True one time in `n`.
    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    /// A 32-bit value, often one that matters at an edge.
    pub fn word(&mut self) -> u32 {
        const EDGES: [u32; 12] = [
            0,
            1,
            2,
            4,
            0x7F,
            0x80,
            0xFF,
            0xFFFF,
            0x7FFF_FFFF,
            0x8000_0000,
            0xFFFF_FFFE,
            0xFFFF_FFFF,
        ];
        if self.one_in(2) {
            EDGES[self.below(EDGES.len())]
        } else {
            u32::try_from(self.next_u64() & 0xFFFF_FFFF).unwrap_or(0)
        }
    }
}

/// Byte-level mutations: flips, edge values, inserts, deletes, copies,
/// truncation, splices from another input.
pub fn mutate_bytes(rng: &mut Rng, data: &mut Vec<u8>, other: &[u8]) {
    for _ in 0..=rng.below(4) {
        let len = data.len();
        match rng.below(9) {
            0 if len > 0 => {
                let i = rng.below(len);
                data[i] ^= 1 << rng.below(8);
            }
            1 if len > 0 => {
                let i = rng.below(len);
                data[i] = [0, 0xFF, 0x7F, 0x80, b'"', b'{', b'0'][rng.below(7)];
            }
            2 if len >= 4 => {
                // An aligned word: lengths, counts, addresses.
                let i = rng.below(len / 4) * 4;
                data[i..i + 4].copy_from_slice(&rng.word().to_le_bytes());
            }
            3 => {
                let i = rng.below(len + 1);
                let n = 1 + rng.below(16);
                let bytes: Vec<u8> = (0..n)
                    .map(|_| u8::try_from(rng.next_u64() & 0xFF).unwrap_or(0))
                    .collect();
                data.splice(i..i, bytes);
            }
            4 if len > 0 => {
                let i = rng.below(len);
                let n = 1 + rng.below((len - i).min(64));
                data.drain(i..i + n);
            }
            5 if len > 0 => {
                let i = rng.below(len);
                let n = 1 + rng.below((len - i).min(64));
                let copy = data[i..i + n].to_vec();
                let at = rng.below(len + 1);
                data.splice(at..at, copy);
            }
            6 if len > 0 => data.truncate(rng.below(len)),
            7 if !other.is_empty() => {
                let i = rng.below(other.len());
                let n = 1 + rng.below((other.len() - i).min(256));
                let at = rng.below(len + 1);
                let end = (at + n).min(len);
                data.splice(at..end, other[i..i + n].iter().copied());
            }
            _ if len >= 4 => {
                // A word at any alignment.
                let i = rng.below(len - 3);
                data[i..i + 4].copy_from_slice(&rng.word().to_le_bytes());
            }
            _ => {}
        }
    }
}

/// Recompute a recording's checksums after its bytes changed: each
/// chunk's, the snapshot's (over its RAM regions), and the file's, as far
/// as the chunk headers still make sense. Mutants re-signed this way are
/// rejected by the parser's structure checks, not by a checksum.
pub fn resign(data: &mut [u8]) {
    const SNAPSHOT_HEADER: usize = 524;
    const SNAPSHOT_CRC: usize = 520;
    let word = |d: &[u8], at: usize| -> Option<usize> {
        d.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let mut pos = 16;
    while pos + 8 <= data.len().saturating_sub(4) {
        let tag = [data[pos], data[pos + 1], data[pos + 2], data[pos + 3]];
        let Some(len) = word(data, pos + 4) else {
            break;
        };
        let start = pos + 8;
        let Some(end) = start.checked_add(len).filter(|e| e + 4 <= data.len() - 4) else {
            break;
        };
        if &tag == b"SNAP" && len >= SNAPSHOT_HEADER {
            let crc = crc32(&data[start + SNAPSHOT_HEADER..end]);
            data[start + SNAPSHOT_CRC..start + SNAPSHOT_HEADER].copy_from_slice(&crc.to_le_bytes());
        }
        let crc = crc32(&data[start..end]);
        data[end..end + 4].copy_from_slice(&crc.to_le_bytes());
        pos = end + 4;
    }
    if data.len() >= 4 {
        let n = data.len() - 4;
        let crc = crc32(&data[..n]);
        data[n..].copy_from_slice(&crc.to_le_bytes());
    }
}

/// Mutations through the recording's structure: its events, interrupts,
/// RAM, registers, end state; written back with fresh checksums.
pub fn mutate_recording(rng: &mut Rng, rec: &mut Recording) {
    for _ in 0..=rng.below(3) {
        match rng.below(12) {
            0 if !rec.events.is_empty() => {
                let i = rng.below(rec.events.len());
                let e = &mut rec.events[i];
                match rng.below(4) {
                    0 => e.value = rng.word(),
                    1 => e.address = rng.word(),
                    2 => e.pc = rng.word(),
                    _ => e.size = [0, 1, 2, 3, 4, 8, 255][rng.below(7)],
                }
            }
            1 if !rec.events.is_empty() => {
                let i = rng.below(rec.events.len());
                rec.events.remove(i);
            }
            2 if !rec.events.is_empty() => {
                let i = rng.below(rec.events.len());
                let e = rec.events[i];
                rec.events.insert(rng.below(rec.events.len() + 1), e);
            }
            3 if !rec.irqs.is_empty() => {
                let i = rng.below(rec.irqs.len());
                let q = &mut rec.irqs[i];
                match rng.below(6) {
                    0 => q.exception = rng.word() & 0x1FF,
                    1 => q.pc = rng.word(),
                    2 => q.mmio_index = rng.word(),
                    3 => q.stack_hash = rng.word(),
                    4 => q.sp = rng.word(),
                    _ => q.r[rng.below(13)] = rng.word(),
                }
            }
            4 if !rec.irqs.is_empty() => {
                let i = rng.below(rec.irqs.len());
                rec.irqs.remove(i);
            }
            5 if rec.irqs.len() > 1 => {
                let (a, b) = (rng.below(rec.irqs.len()), rng.below(rec.irqs.len()));
                rec.irqs.swap(a, b);
            }
            6 if !rec.snapshot.regions.is_empty() => {
                let r = rng.below(rec.snapshot.regions.len());
                let bytes = &mut rec.snapshot.regions[r].bytes;
                if !bytes.is_empty() {
                    let i = rng.below(bytes.len());
                    bytes[i] = u8::try_from(rng.next_u64() & 0xFF).unwrap_or(0);
                }
            }
            7 if !rec.snapshot.regions.is_empty() => {
                let r = rng.below(rec.snapshot.regions.len());
                rec.snapshot.regions[r].address = rng.word();
            }
            8 => {
                let c = &mut rec.snapshot.cpu;
                match rng.below(4) {
                    0 => c.pc = rng.word(),
                    1 => c.sp = rng.word(),
                    2 => c.xpsr = rng.word(),
                    _ => c.lr = rng.word(),
                }
            }
            9 => rec.end.open = !rec.end.open,
            10 => match rng.below(3) {
                0 => rec.image_len = rng.word(),
                1 => rec.image_start = rng.word(),
                _ => rec.irq_stack_top = rng.word(),
            },
            _ => {
                if rec.dma.len() < 4 {
                    rec.dma.push((rng.word(), rng.word() & 0xFFFF));
                } else {
                    rec.dma.clear();
                }
            }
        }
    }
}

/// What can be fuzzed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The recording parser.
    Parse,
    /// The replay engine, on recordings that parse.
    Replay,
    /// The serial text form.
    Text,
    /// mkdbg bundles.
    Mkdbg,
    /// MCP requests.
    Mcp,
}

impl Target {
    /// Every target.
    pub const ALL: [Target; 5] = [
        Target::Parse,
        Target::Replay,
        Target::Text,
        Target::Mkdbg,
        Target::Mcp,
    ];

    /// Its name on the command line.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Target::Parse => "parse",
            Target::Replay => "replay",
            Target::Text => "text",
            Target::Mkdbg => "mkdbg",
            Target::Mcp => "mcp",
        }
    }
}

/// A failure: the input, and what went wrong (a panic, or a property that
/// did not hold).
#[derive(Debug, Clone)]
pub struct Failure {
    /// The input.
    pub input: Vec<u8>,
    /// What went wrong.
    pub message: String,
}

/// What a run did.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Inputs tried.
    pub executions: u64,
    /// Inputs that were accepted (parsed, imported, ...): how deep the
    /// mutants got.
    pub accepted: u64,
    /// Failures, at most the first 10.
    pub failures: Vec<Failure>,
}

/// The fuzzer for one target.
pub struct Fuzzer {
    target: Target,
    rng: Rng,
    elf: backstep_emu::elf::Elf,
    recordings: Vec<Recording>,
    mcp: backstep_mcp::Server,
}

/// Instructions a fuzzed replay may run.
const REPLAY_LIMIT: u64 = 300_000;

impl Fuzzer {
    /// A fuzzer for `target` from `seed`.
    ///
    /// # Panics
    /// If the built-in seeds do not parse.
    #[must_use]
    pub fn new(target: Target, seed: u64) -> Self {
        let recordings = [seeds::IRQ_RECORDING, seeds::CRASH_RECORDING]
            .iter()
            .map(|d| recording::parse(d).expect("seed recordings parse"))
            .collect();
        let fixtures = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../backstep-replay/tests/fixtures/"
        );
        Fuzzer {
            target,
            rng: Rng::new(seed),
            elf: backstep_emu::elf::Elf::parse(seeds::ELF.to_vec()).expect("seed ELF parses"),
            recordings,
            mcp: backstep_mcp::Server::new(
                Some(format!("{fixtures}irq_ambiguous.elf").into()),
                Some(format!("{fixtures}irq_ambiguous.bsr").into()),
                REPLAY_LIMIT,
            ),
        }
    }

    /// Run `iterations` inputs, or until `time` has passed.
    pub fn run(&mut self, iterations: u64, time: Option<Duration>) -> Report {
        let started = Instant::now();
        let mut report = Report::default();
        let quiet = panic::take_hook();
        panic::set_hook(Box::new(|_| {}));
        while report.executions < iterations && time.is_none_or(|t| started.elapsed() < t) {
            let input = self.input();
            let result = panic::catch_unwind(AssertUnwindSafe(|| self.check(&input)));
            report.executions += 1;
            let message = match result {
                Ok(Ok(accepted)) => {
                    report.accepted += u64::from(accepted);
                    continue;
                }
                Ok(Err(property)) => property,
                Err(p) => format!(
                    "panic: {}",
                    p.downcast_ref::<String>()
                        .cloned()
                        .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_string()))
                        .unwrap_or_default()
                ),
            };
            if report.failures.len() < 10 {
                report.failures.push(Failure { input, message });
            }
        }
        panic::set_hook(quiet);
        report
    }

    /// The next input for the target.
    fn input(&mut self) -> Vec<u8> {
        let rng = &mut self.rng;
        match self.target {
            Target::Parse | Target::Replay => {
                let mut rec = self.recordings[rng.below(self.recordings.len())].clone();
                let mut data = if rng.one_in(2) {
                    mutate_recording(rng, &mut rec);
                    recording::write(&rec)
                } else {
                    recording::write(&rec)
                };
                if self.target == Target::Parse || rng.one_in(4) {
                    let other =
                        recording::write(&self.recordings[rng.below(self.recordings.len())]);
                    mutate_bytes(rng, &mut data, &other);
                    if !rng.one_in(8) {
                        resign(&mut data);
                    }
                }
                data
            }
            Target::Text => {
                let rec = [seeds::IRQ_RECORDING, seeds::CRASH_RECORDING][rng.below(2)];
                let mut text = to_text(rec, rng.below(3)).into_bytes();
                if !rng.one_in(8) {
                    mutate_bytes(
                        rng,
                        &mut text,
                        b"BSREC END BSREC BEGIN BSREC RUN 0123456789abcdef\r\n",
                    );
                }
                text
            }
            Target::Mkdbg => {
                let seed = [seeds::MKDBG_BUNDLE, seeds::CRASH_REPORT][rng.below(2)];
                let mut text = seed.as_bytes().to_vec();
                mutate_bytes(rng, &mut text, "{\"events\":[{\"msg\":\"Fault\",\"event_id\":1}],\"pc\":\"0x1\",\"backstep\":{}}\u{e9}".as_bytes());
                text
            }
            Target::Mcp => mcp_request(rng).into_bytes(),
        }
    }

    /// Check one input: `Ok(true)` if it was accepted, `Ok(false)` if it
    /// was rightly refused, `Err` if a property does not hold. (A panic is
    /// a failure too: [`Fuzzer::run`] catches it. Another fuzzing engine
    /// can call this with its own inputs.)
    ///
    /// # Errors
    /// The property that does not hold.
    pub fn check(&mut self, input: &[u8]) -> Result<bool, String> {
        match self.target {
            Target::Parse => check_parse(input),
            Target::Replay => {
                let Ok(rec) = recording::parse(input) else {
                    return Ok(false);
                };
                let opts = backstep_replay::Options {
                    max_instructions: REPLAY_LIMIT,
                    trace: None,
                };
                let _ = backstep_replay::replay(&self.elf, &rec, opts);
                if self.rng.one_in(8) {
                    if let Ok(mut t) = backstep_replay::Timeline::new(&self.elf, &rec, REPLAY_LIMIT)
                    {
                        let end = t.end();
                        let p =
                            u64::try_from(self.rng.below(usize::try_from(end).unwrap_or(0) + 1))
                                .unwrap_or(0);
                        t.seek(p)
                            .map_err(|e| format!("a checked timeline cannot seek to {p}: {e}"))?;
                        t.step_back()
                            .map_err(|e| format!("a checked timeline cannot step back: {e}"))?;
                    }
                }
                Ok(true)
            }
            Target::Text => check_text(input),
            Target::Mkdbg => check_mkdbg(input),
            Target::Mcp => check_mcp(&mut self.mcp, input),
        }
    }
}

fn check_parse(input: &[u8]) -> Result<bool, String> {
    let Ok(rec) = recording::parse(input) else {
        return Ok(false);
    };
    let written = recording::write(&rec);
    match recording::parse(&written) {
        Ok(again) if again == rec => {}
        Ok(_) => return Err("a parsed recording, written and parsed again, differs".into()),
        Err(e) => return Err(format!("a parsed recording, written, does not parse: {e}")),
    }
    if recording::write(&recording::parse(&written).unwrap_or(rec)) != written {
        return Err("writing a recording is not stable".into());
    }
    Ok(true)
}

/// A recording in the text form boards send: `BSREC BEGIN`, hex lines,
/// `BSREC END` and the CRC; `noise` lines of console output around it.
#[must_use]
pub fn to_text(data: &[u8], noise: usize) -> String {
    let mut out = String::new();
    for i in 0..noise {
        let _ = write!(out, "console line {i}\r\nBSREC RUN {i}\r\n");
    }
    let _ = write!(out, "BSREC BEGIN {}\r\n", data.len());
    for line in data.chunks(32) {
        for b in line {
            let _ = write!(out, "{b:02x}");
        }
        out.push_str("\r\n");
    }
    let _ = write!(out, "BSREC END {:08X}\r\n", crc32(data));
    out
}

fn check_text(input: &[u8]) -> Result<bool, String> {
    let text = String::from_utf8_lossy(input);
    let found = backstep_replay::text::import(&text);
    let mut accepted = false;
    for f in &found {
        if let Ok(data) = &f.data {
            accepted = true;
            // What is imported is what a BEGIN/END block in the text
            // encodes, its CRC checked: written out again, it imports to
            // the same bytes.
            let again = backstep_replay::text::import(&to_text(data, 0));
            if again.len() != 1 || again[0].data.as_ref() != Ok(data) {
                return Err(
                    "an imported recording does not round-trip through the text form".into(),
                );
            }
        }
    }
    Ok(accepted)
}

fn check_mkdbg(input: &[u8]) -> Result<bool, String> {
    let Ok(text) = String::from_utf8(input.to_vec()) else {
        return Ok(false);
    };
    let Ok(bundle) = backstep_mkdbg::Bundle::parse(text) else {
        return Ok(false);
    };
    let (crash, timeline, verdicts) = (bundle.crash(), bundle.timeline(), bundle.verdicts());
    let attachment = backstep_mkdbg::Attachment {
        recording: "backstep/run.bsr".into(),
        crc32: 0x1234_5678,
        format_version: 4,
        target: "qemu-mps2-an386".into(),
        image_crc32: 0x9ABC_DEF0,
        peripheral_loads: 1,
        interrupts: 2,
        end: "state".into(),
    };
    let once = bundle.with_attachment(&attachment);
    let attached = backstep_mkdbg::Bundle::parse(once.clone())
        .map_err(|e| format!("a bundle with a recording attached does not parse: {e:?}"))?;
    if attached.crash() != crash
        || attached.timeline() != timeline
        || attached.verdicts() != verdicts
    {
        return Err("attaching a recording changed what mkdbg reads".into());
    }
    if attached.attachment().ok().flatten().as_ref() != Some(&attachment) {
        return Err("the attachment does not read back".into());
    }
    if attached.with_attachment(&attachment) != once {
        return Err("attaching the same recording again changed the bundle".into());
    }
    Ok(true)
}

/// A request line: mostly well-formed JSON-RPC with a tool call and odd
/// arguments, sometimes damaged.
fn mcp_request(rng: &mut Rng) -> String {
    let tools = [
        "recording_summary",
        "list_events",
        "why_variable",
        "get_state",
        "step",
        "run",
        "read_variable",
        "read_memory",
        "list_tasks",
        "nope",
    ];
    let values = [
        serde_json::json!(0),
        serde_json::json!(1),
        serde_json::json!(-1),
        serde_json::json!(236_432),
        serde_json::json!(236_433),
        serde_json::json!(u64::MAX),
        serde_json::json!(1.5),
        serde_json::json!("g_interrupts"),
        serde_json::json!("0x20000174"),
        serde_json::json!("0xffffffff"),
        serde_json::json!("timer0_isr"),
        serde_json::json!("x.c:0"),
        serde_json::json!("backward"),
        serde_json::json!("line"),
        serde_json::json!(null),
        serde_json::json!([]),
        serde_json::json!({}),
        serde_json::json!(""),
    ];
    let keys = [
        "position",
        "count",
        "direction",
        "unit",
        "variable",
        "until_location",
        "until_variable",
        "access",
        "address",
        "length",
        "kind",
        "offset",
        "limit",
        "from",
        "to",
        "max_writes",
        "elf",
    ];
    let mut args = serde_json::Map::new();
    for _ in 0..rng.below(4) {
        let k = keys[rng.below(keys.len())];
        // Keep within what one call may cost: a count of instructions at
        // most the recording's length.
        let mut v = values[rng.below(values.len())].clone();
        if k == "count" && v.as_u64().is_some_and(|c| c > 300_000) {
            v = serde_json::json!(300_000);
        }
        args.insert(k.into(), v);
    }
    let meta = if rng.one_in(2) {
        let version = ["2026-07-28", "2025-01-01"][rng.below(2)];
        serde_json::json!({"io.modelcontextprotocol/protocolVersion": version,
                           "io.modelcontextprotocol/clientCapabilities": {}})
    } else {
        serde_json::json!({})
    };
    let method = [
        "tools/call",
        "tools/list",
        "server/discover",
        "initialize",
        "ping",
        "x",
    ][rng.below(6)];
    let id = match rng.below(3) {
        0 => serde_json::json!(rng.below(100)),
        1 => serde_json::json!("s"),
        _ => serde_json::json!(null),
    };
    let mut line = serde_json::json!({
        "jsonrpc": "2.0", "id": id, "method": method,
        "params": {"name": tools[rng.below(tools.len())], "arguments": args, "_meta": meta,
                   "protocolVersion": "2025-06-18"},
    })
    .to_string()
    .into_bytes();
    if rng.one_in(4) {
        mutate_bytes(rng, &mut line, b"{}[]\":,0");
    }
    String::from_utf8_lossy(&line).replace('\n', " ")
}

fn check_mcp(server: &mut backstep_mcp::Server, input: &[u8]) -> Result<bool, String> {
    let line = String::from_utf8_lossy(input);
    let Some(reply) = server.handle_line(&line) else {
        return Ok(false);
    };
    if reply.contains('\n') {
        return Err("a reply is more than one line".into());
    }
    let r: serde_json::Value =
        serde_json::from_str(&reply).map_err(|e| format!("a reply is not JSON: {e}"))?;
    let replies = match &r {
        serde_json::Value::Array(a) => a.clone(),
        one => vec![one.clone()],
    };
    for one in &replies {
        if one["jsonrpc"] != "2.0" || (one.get("result").is_some() == one.get("error").is_some()) {
            return Err(format!("not a JSON-RPC 2.0 response: {one}"));
        }
    }
    if let (Ok(request), serde_json::Value::Object(_)) =
        (serde_json::from_str::<serde_json::Value>(&line), &r)
    {
        if let Some(id) = request
            .get("id")
            .filter(|id| id.is_string() || id.is_number())
        {
            if request["jsonrpc"] == "2.0"
                && request
                    .get("method")
                    .is_some_and(serde_json::Value::is_string)
                && r["id"] != *id
            {
                return Err(format!(
                    "the reply's id {} is not the request's {id}",
                    r["id"]
                ));
            }
        }
    }
    Ok(r.get("result")
        .is_some_and(|x| x.get("isError") != Some(&serde_json::json!(true))))
}
