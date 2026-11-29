//! The tools: what an agent can ask about a recording.
//!
//! Every tool names the recording it is about (`elf` and `recording`, or
//! the server's defaults) and, where it matters, the position it is about:
//! the number of instructions executed since the recording's start. The
//! state at a position never changes, so the tools keep no state between
//! calls that the agent has to know about. The server keeps the last
//! recording opened, checked and ready, so the next call on it is quick.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use backstep_emu::memory::WatchKind;
use backstep_emu::Cpu;
use backstep_query::{Context, EventKind};
use backstep_replay::{Stop, Watchpoint};
use serde_json::{json, Map, Value};

use crate::session::{Files, Key, Loaded, Session};

/// The most instructions a step moves.
const MAX_STEP: u64 = 100_000_000;
/// The most bytes a read returns.
const MAX_READ: u32 = 4096;
/// The most events a page of the timeline has.
const MAX_EVENTS: u64 = 1000;
/// How long a run may take before it stops where it got to.
const RUN_LIMIT: Duration = Duration::from_secs(60);
/// The most lines a step moves.
const MAX_LINES: u64 = 10_000;
/// The most instructions one line step searches, either way.
const LINE_LIMIT: u64 = 1 << 22;

/// A tool's definition, as `tools/list` gives it.
pub struct Tool {
    /// Its name.
    pub name: &'static str,
    /// A name for people.
    pub title: &'static str,
    /// What it does, for the model.
    pub description: &'static str,
    /// Its arguments (JSON Schema).
    pub input: Value,
    /// Its result (JSON Schema).
    pub output: Value,
}

/// The arguments every tool takes: which recording.
fn recording_properties() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(
        "elf".into(),
        json!({"type": "string", "description": "Path of the firmware ELF that was recorded. Optional if the server was started with one."}),
    );
    m.insert(
        "recording".into(),
        json!({"type": "string", "description": "Path of the recording (.bsr). Optional if the server was started with one."}),
    );
    m
}

fn schema(properties: &[(&str, Value)], required: &[&str]) -> Value {
    let mut props = recording_properties();
    for (name, s) in properties {
        props.insert((*name).to_string(), s.clone());
    }
    json!({
        "type": "object",
        "properties": props,
        "required": required,
        "additionalProperties": false,
    })
}

fn position_arg(what: &str) -> Value {
    json!({"type": "integer", "minimum": 0, "description": what})
}

fn object(properties: &[(&str, Value)], required: &[&str]) -> Value {
    let props: Map<String, Value> = properties
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect();
    json!({"type": "object", "properties": props, "required": required})
}

fn state_schema() -> Value {
    object(
        &[
            ("position", json!({"type": "integer"})),
            ("end", json!({"type": "integer"})),
            ("location", location_schema()),
            (
                "context",
                json!({"type": "object", "description": "thread (main code), task (FreeRTOS: its name), or handler (exception number and name)"}),
            ),
            (
                "registers",
                json!({"type": "object", "description": "r0-r12, sp, lr, pc, xpsr, msp, psp, primask, basepri, faultmask, control, cfsr: hex strings"}),
            ),
        ],
        &["position", "end", "location", "context", "registers"],
    )
}

fn location_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "address": {"type": "integer"},
            "function": {"type": ["string", "null"]},
            "file": {"type": ["string", "null"]},
            "line": {"type": ["integer", "null"]},
        },
        "required": ["address"],
    })
}

const LOCATION_HELP: &str =
    "A function name (main), a source line (file.c:123), or an address (0x08000400).";
const VARIABLE_HELP: &str =
    "A global variable as in C, with .member and [index] (g_rx.limit, buf[3]), or 0xADDRESS:SIZE.";

/// Every tool, in a fixed order.
#[must_use]
#[allow(clippy::too_many_lines)] // the definitions, one after another
pub fn list() -> Vec<Tool> {
    vec![
        Tool {
            name: "recording_summary",
            title: "Recording summary",
            description: "Open a recording of microcontroller firmware and check that it replays exactly \
                (every peripheral load, interrupt and the end state). Returns the target, how many \
                instructions it holds (positions 0 to end), its interrupts and peripheral loads, how it \
                ends, and whether the firmware runs FreeRTOS. Call this first. Positions in every other \
                tool count instructions executed since the start of the recording.",
            input: schema(&[], &[]),
            output: object(
                &[
                    ("elf", json!({"type": "string"})),
                    ("recording", json!({"type": "string"})),
                    ("target", json!({"type": "string"})),
                    ("end", json!({"type": "integer", "description": "the last position"})),
                    ("interrupts", json!({"type": "integer"})),
                    ("peripheral_loads", json!({"type": "integer"})),
                    ("ends_with", json!({"type": "string", "enum": ["end_state", "open_end"]})),
                    ("freertos", json!({"type": "boolean"})),
                    ("end_state", state_schema()),
                ],
                &["elf", "recording", "target", "end", "interrupts", "peripheral_loads", "ends_with", "freertos", "end_state"],
            ),
        },
        Tool {
            name: "list_events",
            title: "Interrupt and fault timeline",
            description: "The recording's timeline: every exception entry (recorded interrupts, faults with \
                their causes such as INVSTATE or PRECISERR, SVC and PendSV) and every return, with \
                positions and source locations, oldest first. For a fault, `previous` is the \
                instruction before it (often the bad branch). Paged: pass offset to continue.",
            input: schema(
                &[
                    ("kind", json!({"type": "string", "enum": ["all", "entries", "faults"], "default": "all",
                        "description": "all events; only exception entries; or only faults"})),
                    ("from", position_arg("Only events at or after this position.")),
                    ("to", position_arg("Only events at or before this position.")),
                    ("offset", json!({"type": "integer", "minimum": 0, "default": 0, "description": "Events to skip (paging)."})),
                    ("limit", json!({"type": "integer", "minimum": 1, "maximum": MAX_EVENTS, "default": 100})),
                ],
                &[],
            ),
            output: object(
                &[
                    ("total", json!({"type": "integer", "description": "events matching, all pages"})),
                    ("offset", json!({"type": "integer"})),
                    ("next_offset", json!({"type": ["integer", "null"]})),
                    ("events", json!({"type": "array", "items": {"type": "object"}})),
                ],
                &["total", "offset", "next_offset", "events"],
            ),
        },
        Tool {
            name: "why_variable",
            title: "Who wrote a variable",
            description: "Who wrote a variable last before a position (the end by default): the \
                instruction, source line, function and context (main code, which interrupt handler, or \
                which FreeRTOS task), with the value before and after. Also every earlier write (the \
                last max_writes of them), writes through the stack pointer (a stack overflow into a \
                global), and lost updates (a race: a write based on a value another context changed in \
                the meantime).",
            input: schema(
                &[
                    ("variable", json!({"type": "string", "description": VARIABLE_HELP})),
                    ("position", position_arg("Ask about this position (default: the end).")),
                    ("max_writes", json!({"type": "integer", "minimum": 0, "default": 10, "description": "Most of the earlier writes to return (the latest ones)."})),
                ],
                &["variable"],
            ),
            output: object(
                &[
                    ("variable", json!({"type": "object"})),
                    ("position", json!({"type": "integer"})),
                    ("value", json!({"type": ["integer", "null"]})),
                    ("last_write", json!({"type": ["object", "null"]})),
                    ("writes", json!({"type": "array"})),
                    ("writes_total", json!({"type": "integer"})),
                    ("reads", json!({"type": "integer"})),
                    ("lost_updates", json!({"type": "array"})),
                ],
                &["variable", "position", "value", "last_write", "writes", "writes_total", "reads", "lost_updates"],
            ),
        },
        Tool {
            name: "get_state",
            title: "Machine state at a position",
            description: "The core at a position (the end by default): the next instruction's source \
                location and function, the context running (main code, a handler, or the FreeRTOS \
                task), and the registers.",
            input: schema(&[("position", position_arg("The position (default: the end)."))], &[]),
            output: state_schema(),
        },
        Tool {
            name: "step",
            title: "Step instructions or source lines",
            description: "Move count steps forwards or backwards from a position and return the state \
                there. A step is one instruction (unit instruction), one source line, entering calls \
                and interrupt handlers (unit line, like GDB's step), or one source line of the same \
                function and context, over calls and interrupts (unit line_over, like GDB's next; it \
                leaves the function when it returns, but not a handler: from a handler it goes on \
                in that handler, so use unit line to follow its return). Backwards, a line step stops at the first \
                instruction of the line before. Stops early at the start or the end of the recording, \
                or (limit) if no other line comes within 4 million instructions.",
            input: schema(
                &[
                    ("position", position_arg("Where to step from.")),
                    ("count", json!({"type": "integer", "minimum": 1, "maximum": MAX_STEP, "default": 1,
                        "description": "Steps: instructions (at most 100,000,000) or lines (at most 10,000)."})),
                    ("direction", json!({"type": "string", "enum": ["forward", "backward"], "default": "forward"})),
                    ("unit", json!({"type": "string", "enum": ["instruction", "line", "line_over"], "default": "instruction"})),
                ],
                &["position"],
            ),
            output: object(
                &[
                    ("from", json!({"type": "integer"})),
                    ("position", json!({"type": "integer"})),
                    ("stopped", json!({"type": "string", "enum": ["count", "start", "end", "limit"]})),
                    ("state", state_schema()),
                ],
                &["from", "position", "stopped", "state"],
            ),
        },
        Tool {
            name: "run",
            title: "Run to a location or a variable access",
            description: "Run forwards or backwards from a position until the code reaches a location \
                (a breakpoint), or until a variable is written (or read, or accessed): a watchpoint. \
                Backwards, it finds the most recent earlier time. Without a condition, runs to the end \
                or the start. Forwards a watched access stops after the instruction that made it; \
                backwards, before it. Returns where it stopped, why, and the state there.",
            input: schema(
                &[
                    ("position", position_arg("Where to run from.")),
                    ("direction", json!({"type": "string", "enum": ["forward", "backward"], "default": "forward"})),
                    ("until_location", json!({"type": "string", "description": LOCATION_HELP})),
                    ("until_variable", json!({"type": "string", "description": VARIABLE_HELP})),
                    ("access", json!({"type": "string", "enum": ["write", "read", "access"], "default": "write",
                        "description": "With until_variable: which accesses stop."})),
                ],
                &["position"],
            ),
            output: object(
                &[
                    ("from", json!({"type": "integer"})),
                    ("position", json!({"type": "integer"})),
                    ("stopped", json!({"type": "string", "enum": ["location", "variable", "start", "end", "time_limit"]})),
                    ("access", json!({"type": "object", "description": "for a variable: the access, the instruction that made it, the value before and after"})),
                    ("state", state_schema()),
                ],
                &["from", "position", "stopped", "state"],
            ),
        },
        Tool {
            name: "read_variable",
            title: "Read a variable",
            description: "A variable's value at a position (the end by default): its address, size, type, \
                value (for up to 8 bytes, little-endian) and bytes in hex (?? for bytes the recording \
                does not know).",
            input: schema(
                &[
                    ("variable", json!({"type": "string", "description": VARIABLE_HELP})),
                    ("position", position_arg("The position (default: the end).")),
                ],
                &["variable"],
            ),
            output: object(
                &[
                    ("variable", json!({"type": "object"})),
                    ("position", json!({"type": "integer"})),
                    ("value", json!({"type": ["integer", "null"]})),
                    ("bytes", json!({"type": "string"})),
                    ("truncated", json!({"type": "boolean"})),
                ],
                &["variable", "position", "value", "bytes", "truncated"],
            ),
        },
        Tool {
            name: "read_memory",
            title: "Read memory",
            description: "Bytes of memory at a position (the end by default), in hex, ?? for bytes the \
                recording does not know. At most 4096 bytes.",
            input: schema(
                &[
                    ("address", json!({"type": "string", "description": "Hex address, 0x20000000."})),
                    ("length", json!({"type": "integer", "minimum": 1, "maximum": MAX_READ})),
                    ("position", position_arg("The position (default: the end).")),
                ],
                &["address", "length"],
            ),
            output: object(
                &[
                    ("address", json!({"type": "string"})),
                    ("length", json!({"type": "integer"})),
                    ("position", json!({"type": "integer"})),
                    ("bytes", json!({"type": "string"})),
                ],
                &["address", "length", "position", "bytes"],
            ),
        },
        Tool {
            name: "list_tasks",
            title: "FreeRTOS tasks",
            description: "The FreeRTOS tasks at a position (the end by default): name, state (running, \
                ready, blocked, suspended, deleted) and TCB address. Only for firmware with FreeRTOS.",
            input: schema(&[("position", position_arg("The position (default: the end)."))], &[]),
            output: object(
                &[
                    ("position", json!({"type": "integer"})),
                    ("tasks", json!({"type": "array", "items": {"type": "object"}})),
                ],
                &["position", "tasks"],
            ),
        },
    ]
}

/// What a call returned: its result, or an error the agent can act on.
pub enum Outcome {
    /// The result.
    Ok(Value),
    /// What went wrong, for the agent.
    Error(String),
}

/// The tools and the recording they last opened.
pub struct Tools {
    elf: Option<PathBuf>,
    recording: Option<PathBuf>,
    max_instructions: u64,
    loaded: Option<Loaded>,
}

type Args = Map<String, Value>;

impl Tools {
    /// Tools that use `elf` and `recording` when a call names none.
    #[must_use]
    pub fn new(elf: Option<PathBuf>, recording: Option<PathBuf>, max_instructions: u64) -> Self {
        Tools {
            elf,
            recording,
            max_instructions,
            loaded: None,
        }
    }

    /// Call the tool `name`. `None` if there is no such tool.
    pub fn call(&mut self, name: &str, args: &Args) -> Option<Outcome> {
        let tool = list().into_iter().find(|t| t.name == name)?;
        Some(match self.dispatch(&tool, args) {
            Ok(v) => Outcome::Ok(v),
            Err(e) => Outcome::Error(e),
        })
    }

    fn dispatch(&mut self, tool: &Tool, args: &Args) -> Result<Value, String> {
        check_arguments(tool, args)?;
        self.open(args)?;
        let loaded = self.loaded.as_mut().ok_or("no recording")?;
        let key = loaded.key().clone();
        loaded.with_dependent_mut(|_, s| match tool.name {
            "recording_summary" => summary(s, &key),
            "list_events" => list_events(s, args),
            "why_variable" => why_variable(s, args),
            "get_state" => {
                let p = position(s, args, "position")?.unwrap_or(s.timeline.end());
                state_at(s, p)
            }
            "step" => step(s, args),
            "run" => run(s, args),
            "read_variable" => read_variable(s, args),
            "read_memory" => read_memory(s, args),
            "list_tasks" => list_tasks(s, args),
            other => Err(format!("{other} is not implemented")),
        })
    }

    /// Open the recording the call names, unless it is the one open.
    fn open(&mut self, args: &Args) -> Result<(), String> {
        let path = |key: &str, default: &Option<PathBuf>| -> Result<PathBuf, String> {
            match args.get(key) {
                Some(Value::String(s)) => Ok(PathBuf::from(s)),
                _ => default.clone().ok_or_else(|| {
                    format!("no {key}: pass {key} (a path), or start the server with `backstep mcp <elf> <recording>`")
                }),
            }
        };
        let key = Key::of(
            &path("elf", &self.elf)?,
            &path("recording", &self.recording)?,
        )?;
        if self.loaded.as_ref().is_some_and(|l| *l.key() == key) {
            return Ok(());
        }
        self.loaded = None; // free the old one first
        self.loaded = Some(Loaded::open(Files::load(key)?, self.max_instructions)?);
        Ok(())
    }
}

/// The arguments against the tool's schema: known names, the right types,
/// the required ones there. Wrong arguments are the agent's to fix, so they
/// are tool errors, not protocol errors.
fn check_arguments(tool: &Tool, args: &Args) -> Result<(), String> {
    let props = tool.input["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    for (name, value) in args {
        let Some(s) = props.get(name) else {
            let known: Vec<&String> = props.keys().collect();
            return Err(format!(
                "{}: unknown argument {name:?}; the arguments are {known:?}",
                tool.name
            ));
        };
        let ok = match s["type"].as_str() {
            Some("string") => value.is_string(),
            Some("integer") => value.as_u64().is_some(),
            _ => true,
        };
        if !ok {
            return Err(format!(
                "{}: {name} must be {}",
                tool.name,
                if s["type"] == "integer" {
                    "a non-negative integer"
                } else {
                    "a string"
                }
            ));
        }
        if let (Some(allowed), Some(v)) = (s["enum"].as_array(), value.as_str()) {
            if !allowed.iter().any(|a| a == v) {
                return Err(format!("{}: {name} must be one of {allowed:?}", tool.name));
            }
        }
        if let (Some(max), Some(v)) = (s["maximum"].as_u64(), value.as_u64()) {
            if v > max {
                return Err(format!("{}: {name} is at most {max}", tool.name));
            }
        }
        if let (Some(min), Some(v)) = (s["minimum"].as_u64(), value.as_u64()) {
            if v < min {
                return Err(format!("{}: {name} is at least {min}", tool.name));
            }
        }
    }
    for r in tool.input["required"].as_array().into_iter().flatten() {
        if let Some(r) = r.as_str() {
            if !args.contains_key(r) {
                return Err(format!("{}: {r} is required", tool.name));
            }
        }
    }
    Ok(())
}

fn position(s: &Session<'_>, args: &Args, name: &str) -> Result<Option<u64>, String> {
    match args.get(name).and_then(Value::as_u64) {
        Some(p) if p > s.timeline.end() => Err(format!(
            "{name} {p} is past the end of the recording (the last position is {})",
            s.timeline.end()
        )),
        p => Ok(p),
    }
}

fn text<'a>(args: &'a Args, name: &str) -> Option<&'a str> {
    args.get(name).and_then(Value::as_str)
}

fn hex(v: u32) -> Value {
    Value::String(format!("0x{v:08x}"))
}

fn seek(s: &mut Session<'_>, p: u64) -> Result<(), String> {
    s.timeline.seek(p).map_err(|e| format!("replay: {e}"))
}

fn word(cpu: &Cpu, a: u32) -> Option<u32> {
    cpu.memory.peek(a, 4)
}

fn context(s: &Session<'_>) -> Context {
    let cpu = s.timeline.cpu();
    if cpu.ipsr != 0 {
        return Context::Handler {
            exception: cpu.ipsr,
            name: backstep_query::exception_name(cpu.ipsr),
        };
    }
    match &s.rtos {
        Some(rtos) => {
            let read = |a: u32| word(cpu, a);
            let tcb = rtos.current(&read);
            if tcb == 0 {
                Context::Thread
            } else {
                Context::Task {
                    tcb,
                    name: rtos.task_name(tcb, &read),
                }
            }
        }
        None => Context::Thread,
    }
}

fn registers(cpu: &Cpu) -> Value {
    let mut m = Map::new();
    for (i, v) in cpu.r.iter().enumerate() {
        let name = match i {
            13 => "sp".to_string(),
            14 => "lr".to_string(),
            15 => "pc".to_string(),
            i => format!("r{i}"),
        };
        m.insert(name, hex(*v));
    }
    m.insert("xpsr".into(), hex(cpu.xpsr()));
    m.insert("msp".into(), hex(cpu.msp()));
    m.insert("psp".into(), hex(cpu.psp()));
    m.insert("primask".into(), hex(u32::from(cpu.primask)));
    m.insert("basepri".into(), hex(u32::from(cpu.basepri)));
    m.insert("faultmask".into(), hex(u32::from(cpu.faultmask)));
    m.insert("control".into(), hex(cpu.control));
    m.insert("cfsr".into(), hex(cpu.scs.cfsr));
    Value::Object(m)
}

/// The state at the timeline's position.
fn state(s: &Session<'_>) -> Value {
    let cpu = s.timeline.cpu();
    json!({
        "position": s.timeline.position(),
        "end": s.timeline.end(),
        "location": s.debug.location(cpu.r[15]),
        "context": context(s),
        "registers": registers(cpu),
    })
}

fn state_at(s: &mut Session<'_>, p: u64) -> Result<Value, String> {
    seek(s, p)?;
    Ok(state(s))
}

fn summary(s: &mut Session<'_>, key: &Key) -> Result<Value, String> {
    let rec = s.rec;
    let target = backstep_replay::target::by_id(rec.target_id).map_or_else(
        || format!("unknown ({})", rec.target_id),
        |t| t.name.to_string(),
    );
    let end = s.timeline.end();
    Ok(json!({
        "elf": key.elf.display().to_string(),
        "recording": key.recording.display().to_string(),
        "target": target,
        "end": end,
        "interrupts": rec.irqs.len(),
        "peripheral_loads": rec.events.len(),
        "ends_with": if rec.end.open { "open_end" } else { "end_state" },
        "freertos": s.rtos.is_some(),
        "end_state": state_at(s, end)?,
    }))
}

fn events<'s>(s: &'s mut Session<'_>) -> Result<&'s Vec<backstep_query::Event>, String> {
    if s.events.is_none() {
        let e = backstep_query::events(&mut s.timeline, &s.debug)
            .map_err(|e| format!("replay: {e}"))?;
        s.events = Some(e);
    }
    Ok(s.events.get_or_insert_with(Vec::new))
}

fn list_events(s: &mut Session<'_>, args: &Args) -> Result<Value, String> {
    let from = position(s, args, "from")?.unwrap_or(0);
    let to = position(s, args, "to")?.unwrap_or(u64::MAX);
    let kind = text(args, "kind").unwrap_or("all").to_string();
    let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0);
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(100);
    let all = events(s)?;
    let matching: Vec<&backstep_query::Event> = all
        .iter()
        .filter(|e| e.position >= from && e.position <= to)
        .filter(|e| match (kind.as_str(), &e.kind) {
            ("entries", EventKind::Entry { .. }) | ("all", _) => true,
            ("faults", EventKind::Entry { fault, .. }) => *fault,
            _ => false,
        })
        .collect();
    let total = matching.len() as u64;
    let page: Vec<&&backstep_query::Event> = matching
        .iter()
        .skip(usize::try_from(offset).unwrap_or(usize::MAX))
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .collect();
    let next = offset + page.len() as u64;
    Ok(json!({
        "total": total,
        "offset": offset,
        "next_offset": if next < total { Some(next) } else { None },
        "events": page,
    }))
}

fn variable(s: &Session<'_>, args: &Args, name: &str) -> Result<backstep_query::Variable, String> {
    let expr = text(args, name).unwrap_or_default();
    if expr.trim().is_empty() {
        return Err(format!("{name} is empty. {VARIABLE_HELP}"));
    }
    s.debug.variable(expr).map_err(|e| e.to_string())
}

fn why_variable(s: &mut Session<'_>, args: &Args) -> Result<Value, String> {
    let var = variable(s, args, "variable")?;
    let at = position(s, args, "position")?;
    let max = usize::try_from(args.get("max_writes").and_then(Value::as_u64).unwrap_or(10))
        .unwrap_or(usize::MAX);
    let answer = backstep_query::why(&mut s.timeline, &s.debug, &var, at)
        .map_err(|e| format!("replay: {e}"))?;
    let mut v = serde_json::to_value(&answer).map_err(|e| e.to_string())?;
    let total = answer.writes.len();
    if let Some(w) = v.get_mut("writes").and_then(Value::as_array_mut) {
        w.drain(..total.saturating_sub(max));
    }
    v["writes_total"] = json!(total);
    Ok(v)
}

fn step(s: &mut Session<'_>, args: &Args) -> Result<Value, String> {
    let from = position(s, args, "position")?.unwrap_or(0);
    let count = args.get("count").and_then(Value::as_u64).unwrap_or(1);
    let backward = text(args, "direction") == Some("backward");
    let over = match text(args, "unit").unwrap_or("instruction") {
        "line" => Some(false),
        "line_over" => Some(true),
        _ => None,
    };
    if let Some(over) = over {
        if count > MAX_LINES {
            return Err(format!("step: count is at most {MAX_LINES} lines"));
        }
        let (mut at, mut stopped) = (from, "count");
        for _ in 0..count {
            let (p, why) = if backward {
                line_back(s, at, over)?
            } else {
                line_forward(s, at, over)?
            };
            at = p;
            if let Some(why) = why {
                stopped = why;
                break;
            }
        }
        let state = state_at(s, at)?;
        return Ok(json!({"from": from, "position": at, "stopped": stopped, "state": state}));
    }
    let end = s.timeline.end();
    let (to, stopped) = if backward {
        match from.checked_sub(count) {
            Some(p) => (p, "count"),
            None => (0, "start"),
        }
    } else {
        match from.checked_add(count).filter(|p| *p <= end) {
            Some(p) => (p, "count"),
            None => (end, "end"),
        }
    };
    let state = state_at(s, to)?;
    Ok(json!({"from": from, "position": to, "stopped": stopped, "state": state}))
}

/// What a line step compares at each position: the source line, the
/// exception number, the stack pointer.
#[derive(Clone, Copy)]
struct Here {
    line: Option<(usize, u32)>,
    ipsr: u32,
    sp: u32,
}

fn here(s: &Session<'_>) -> Here {
    let cpu = s.timeline.cpu();
    Here {
        line: s.debug.line_key(cpu.r[15]),
        ipsr: cpu.ipsr,
        sp: cpu.r[13],
    }
}

/// Whether a line step from `start` can stop at `h`: a known line; for
/// `over`, in the same context and not in a deeper frame (a call: the
/// stack pointer below the start's).
fn counts(h: Here, start: Here, over: bool) -> bool {
    h.line.is_some() && (!over || (h.ipsr == start.ipsr && h.sp >= start.sp))
}

/// One line forwards: the first later position on another line.
fn line_forward(
    s: &mut Session<'_>,
    from: u64,
    over: bool,
) -> Result<(u64, Option<&'static str>), String> {
    seek(s, from)?;
    let start = here(s);
    for _ in 0..LINE_LIMIT {
        if s.timeline.step().map_err(|e| format!("replay: {e}"))? == Stop::End {
            return Ok((s.timeline.position(), Some("end")));
        }
        let h = here(s);
        if counts(h, start, over) && h.line != start.line {
            return Ok((s.timeline.position(), None));
        }
    }
    Ok((s.timeline.position(), Some("limit")))
}

/// One line backwards: the first instruction of the run of the line
/// executed before `from`'s (in the same frame, for `over`). Replays
/// windows before `from`, growing them until the run's start is in one.
fn line_back(
    s: &mut Session<'_>,
    from: u64,
    over: bool,
) -> Result<(u64, Option<&'static str>), String> {
    seek(s, from)?;
    let start = here(s);
    let mut window = 4096u64;
    loop {
        let lo = from.saturating_sub(window);
        seek(s, lo)?;
        let mut seen = Vec::with_capacity(usize::try_from(from - lo).unwrap_or(0));
        while s.timeline.position() < from {
            seen.push(here(s));
            s.timeline.step().map_err(|e| format!("replay: {e}"))?;
        }
        // The latest position on another line, then back to where that
        // line's run begins (positions that do not count are passed over:
        // no line, a call, an interrupt).
        let found = seen
            .iter()
            .rposition(|h| counts(*h, start, over) && h.line != start.line)
            .map(|q| {
                let line = seen[q].line;
                let mut first = q;
                for i in (0..q).rev() {
                    if !counts(seen[i], start, over) {
                        continue;
                    }
                    if seen[i].line != line {
                        return (first, true);
                    }
                    first = i;
                }
                (first, false)
            });
        let offset = |i: usize| lo + i as u64;
        match found {
            Some((first, true)) => return Ok((offset(first), None)),
            Some((first, false)) if lo == 0 => return Ok((offset(first), None)),
            None if lo == 0 => return Ok((0, Some("start"))),
            _ if window >= LINE_LIMIT => {
                return Ok(match found {
                    Some((first, _)) => (offset(first), Some("limit")),
                    None => (from, Some("limit")),
                });
            }
            _ => window *= 4,
        }
    }
}

/// The breakpoint addresses for a location: a function, a line, an address.
fn location_addresses(s: &Session<'_>, location: &str) -> Result<Vec<u32>, String> {
    let l = location.trim();
    if let Some(h) = l.strip_prefix("0x").or_else(|| l.strip_prefix("0X")) {
        let a = u32::from_str_radix(h, 16).map_err(|_| format!("bad address {l:?}"))?;
        return Ok(vec![a & !1]);
    }
    if let Some((file, line)) = l.rsplit_once(':') {
        if let Ok(line) = line.parse::<u32>() {
            let found = s.debug.line_addresses(file, line);
            if found.is_empty() {
                return Err(format!(
                    "no code for {l} in the debug information (a line with no code, a file not in the \
                     firmware, or an ELF without debug information)"
                ));
            }
            return Ok(found);
        }
    }
    s.debug
        .function_address(l)
        .map(|a| vec![a])
        .ok_or_else(|| format!("no function {l:?} in the firmware's symbol table. {LOCATION_HELP}"))
}

fn run(s: &mut Session<'_>, args: &Args) -> Result<Value, String> {
    let from = position(s, args, "position")?.unwrap_or(0);
    let backward = text(args, "direction") == Some("backward");
    let (location, var) = (text(args, "until_location"), text(args, "until_variable"));
    if location.is_some() && var.is_some() {
        return Err("run: give until_location or until_variable, not both".into());
    }
    let breakpoints = match location {
        Some(l) => location_addresses(s, l)?,
        None => Vec::new(),
    };
    let watch = match var {
        Some(_) => {
            let v = variable(s, args, "until_variable")?;
            let kind = match text(args, "access").unwrap_or("write") {
                "read" => WatchKind::Read,
                "access" => WatchKind::Access,
                _ => WatchKind::Write,
            };
            Some((
                v.clone(),
                Watchpoint {
                    address: v.address,
                    len: v.size,
                    kind,
                },
            ))
        }
        None => None,
    };
    seek(s, from)?;
    for &a in &breakpoints {
        s.timeline.add_breakpoint(a);
    }
    if let Some((_, w)) = watch {
        s.timeline.add_watchpoint(w);
    }
    let started = Instant::now();
    let mut interrupt = || started.elapsed() > RUN_LIMIT;
    let result = if backward {
        s.timeline.run_back(&mut interrupt)
    } else {
        s.timeline.run(&mut interrupt)
    };
    for &a in &breakpoints {
        s.timeline.remove_breakpoint(a);
    }
    if let Some((_, w)) = watch {
        s.timeline.remove_watchpoint(w);
    }
    let stop = result.map_err(|e| format!("replay: {e}"))?;
    let to = s.timeline.position();
    let mut out = json!({"from": from, "position": to});
    out["stopped"] = json!(match stop {
        Stop::Breakpoint => "location",
        Stop::Watch(_) => "variable",
        Stop::Start => "start",
        Stop::Interrupted => "time_limit",
        Stop::End | Stop::Step => "end",
    });
    if let (Stop::Watch(hit), Some((v, _))) = (stop, &watch) {
        // Forwards the access's instruction has run; backwards it is next.
        let at = if backward { to } else { to - 1 };
        let read = |s: &mut Session<'_>, p: u64| -> Result<Option<u64>, String> {
            seek(s, p)?;
            Ok(value(&s.timeline.read_memory(v.address, v.size)))
        };
        let before = read(s, at)?;
        let after = read(s, at + 1)?;
        seek(s, at)?;
        let cpu = s.timeline.cpu();
        out["access"] = json!({
            "write": hit.write,
            "address": hit.address,
            "size": hit.size,
            "position": at,
            "at": s.debug.location(cpu.r[15]),
            "context": context(s),
            "before": before,
            "after": after,
        });
    }
    out["state"] = state_at(s, to)?;
    Ok(out)
}

/// Little-endian value of up to 8 known bytes.
fn value(bytes: &[Option<u8>]) -> Option<u64> {
    if bytes.len() > 8 {
        return None;
    }
    bytes
        .iter()
        .rev()
        .try_fold(0u64, |acc, b| b.map(|b| (acc << 8) | u64::from(b)))
}

fn hex_bytes(bytes: &[Option<u8>]) -> String {
    bytes
        .iter()
        .map(|b| b.map_or_else(|| "??".to_string(), |b| format!("{b:02x}")))
        .collect()
}

fn read_variable(s: &mut Session<'_>, args: &Args) -> Result<Value, String> {
    let var = variable(s, args, "variable")?;
    let p = position(s, args, "position")?.unwrap_or(s.timeline.end());
    seek(s, p)?;
    let len = var.size.min(MAX_READ);
    let bytes = s.timeline.read_memory(var.address, len);
    Ok(json!({
        "variable": var,
        "position": p,
        "value": value(&bytes),
        "bytes": hex_bytes(&bytes),
        "truncated": len < var.size,
    }))
}

fn read_memory(s: &mut Session<'_>, args: &Args) -> Result<Value, String> {
    let raw = text(args, "address").unwrap_or_default().trim();
    let address = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .ok_or_else(|| format!("read_memory: address must be hex, as 0x20000000 (got {raw:?})"))?;
    let len =
        u32::try_from(args.get("length").and_then(Value::as_u64).unwrap_or(0)).unwrap_or(MAX_READ);
    let p = position(s, args, "position")?.unwrap_or(s.timeline.end());
    seek(s, p)?;
    let bytes = s.timeline.read_memory(address, len);
    Ok(json!({"address": hex(address), "length": len, "position": p, "bytes": hex_bytes(&bytes)}))
}

fn list_tasks(s: &mut Session<'_>, args: &Args) -> Result<Value, String> {
    let p = position(s, args, "position")?.unwrap_or(s.timeline.end());
    seek(s, p)?;
    let rtos = s
        .rtos
        .as_ref()
        .ok_or("list_tasks: this firmware has no FreeRTOS (no pxCurrentTCB and ready lists in its debug information)")?;
    let cpu = s.timeline.cpu();
    let read = |a: u32| word(cpu, a);
    let current = rtos.current(&read);
    let tasks: Vec<Value> = rtos
        .tasks(&read)
        .into_iter()
        .map(|t| {
            json!({
                "name": t.name,
                "state": t.state,
                "tcb": hex(t.tcb),
                "number": t.number,
                "current": t.tcb == current,
            })
        })
        .collect();
    Ok(json!({"position": p, "tasks": tasks}))
}
