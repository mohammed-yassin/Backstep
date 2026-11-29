//! mkdbg incident bundles (milestone M10, `docs/adr/0017-mkdbg-bundles.md`).
//!
//! [mkdbg](https://github.com/JialongWang1201/mkdbg) keeps what it learns
//! about a crash in a JSON *bundle*: a triage bundle (fault slices, events,
//! hypotheses) or a crash report from its probe (`halt_signal`, `pc`, `lr`,
//! `sp`, `cfsr`). This crate reads a bundle the way mkdbg's own readers do,
//! and adds a Backstep recording to it as one more member, `backstep`,
//! leaving every byte mkdbg wrote as it was.
//!
//! mkdbg's readers walk the whole document: its crash summary takes the
//! keys `halt_signal`, `timeout`, `pc`, `lr`, `sp`, `cfsr` and
//! `cfsr_decoded` wherever they are, the last one winning, and refuses the
//! bundle if one has the wrong type; its timeline takes every array under
//! a key `events`. The `backstep` member therefore never uses those names
//! ([`MKDBG_KEYS`]).

pub mod crash;
pub mod json;

use std::fmt;

use json::{Member, Node, Value};

/// Keys mkdbg's readers look for anywhere in a bundle, which the
/// `backstep` member must not use.
pub const MKDBG_KEYS: &[&str] = &[
    "halt_signal",
    "timeout",
    "pc",
    "lr",
    "sp",
    "cfsr",
    "cfsr_decoded",
    "events",
    "event_id",
    "age_ms",
    "ts_ms",
    "registers",
    "stack_frames",
    "timestamp",
];

/// The member Backstep adds.
pub const MEMBER: &str = "backstep";
/// Its schema.
pub const SCHEMA: &str = "backstep-recording/v1";

/// mkdbg's string fields: a register holds `0x` and 8 digits at most
/// (`WIRE_REG_HEX_LEN` - 1), the decoded CFSR 255 characters.
const REG_MAX: usize = 11;
const DECODED_MAX: usize = 255;
/// mkdbg's timeline keeps this many events.
const TIMELINE_MAX: usize = 128;

/// Why a bundle cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundleError {
    /// Not JSON.
    Json(json::ParseError),
    /// Not a JSON object.
    NotAnObject,
    /// A field mkdbg reads has a type or size mkdbg refuses.
    Mkdbg(String),
    /// The `backstep` member is not one this version reads.
    Attachment(String),
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BundleError::Json(e) => write!(f, "not JSON: {e}"),
            BundleError::NotAnObject => f.write_str("not a JSON object"),
            BundleError::Mkdbg(what) => write!(f, "mkdbg would refuse it: {what}"),
            BundleError::Attachment(what) => write!(f, "its `backstep` member: {what}"),
        }
    }
}

impl std::error::Error for BundleError {}

/// The crash summary mkdbg's `replay` shows (from a probe crash report).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Crash {
    /// The signal the target halted with (0: none).
    pub halt_signal: i64,
    /// The probe timed out.
    pub timeout: i64,
    /// Registers as mkdbg stores them: `"0x"` and hex digits.
    pub pc: String,
    /// Link register.
    pub lr: String,
    /// Stack pointer.
    pub sp: String,
    /// Configurable fault status register.
    pub cfsr: String,
    /// CFSR in words.
    pub cfsr_decoded: String,
}

/// One event of mkdbg's timeline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Event {
    /// Its id.
    pub event_id: i64,
    /// Milliseconds before the capture.
    pub age_ms: i64,
    /// Target timestamp, milliseconds.
    pub ts_ms: i64,
    /// Correlation id.
    pub corr_id: String,
    /// Flags (`fault`, `reset`, `stage`...).
    pub flags: String,
    /// Bring-up stage.
    pub stage: String,
    /// The message.
    pub msg: String,
}

impl Event {
    /// mkdbg's rule for a fault event.
    #[must_use]
    pub fn is_fault(&self) -> bool {
        self.flags.contains("fault") || self.msg.contains("Fault")
    }
}

/// A triage bundle's verdict on one fault slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// The slice.
    pub slice_id: i64,
    /// Failure category (`early_resource_fault`, ...).
    pub category: String,
    /// Confidence, percent.
    pub confidence: i64,
    /// Bring-up stage.
    pub stage: String,
}

/// The Backstep recording a bundle names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// The recording file, relative to the bundle's directory.
    pub recording: String,
    /// The recording's own checksum: its trailer, the CRC-32 of every byte
    /// before it.
    pub crc32: u32,
    /// The recording's format version.
    pub format_version: u32,
    /// Target name.
    pub target: String,
    /// CRC-32 of the firmware image it was recorded from.
    pub image_crc32: u32,
    /// Peripheral loads recorded.
    pub peripheral_loads: u64,
    /// Interrupts recorded.
    pub interrupts: u64,
    /// `"state"` (an end state to check) or `"open"` (a reset ended it).
    pub end: String,
}

/// A bundle: its text and what mkdbg and Backstep read from it.
#[derive(Debug, Clone)]
pub struct Bundle {
    text: String,
    root: Node,
}

impl Bundle {
    /// Parse a bundle; it must be a JSON object that mkdbg's readers
    /// accept.
    ///
    /// # Errors
    /// [`BundleError`] otherwise.
    pub fn parse(text: String) -> Result<Self, BundleError> {
        let root = json::parse(&text).map_err(BundleError::Json)?;
        if !matches!(root.value, Value::Object(_)) {
            return Err(BundleError::NotAnObject);
        }
        let bundle = Bundle { text, root };
        bundle.crash()?;
        bundle.timeline()?;
        bundle.attachment()?;
        Ok(bundle)
    }

    /// The text, as read.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The parsed document.
    #[must_use]
    pub fn root(&self) -> &Node {
        &self.root
    }

    /// The crash summary, as mkdbg's `load_bundle_summary` reads it: the
    /// keys anywhere in the document, the last one winning.
    ///
    /// # Errors
    /// [`BundleError::Mkdbg`] where mkdbg would refuse the bundle.
    pub fn crash(&self) -> Result<Crash, BundleError> {
        let mut crash = Crash::default();
        scan_crash(&self.root, &mut crash)?;
        Ok(crash)
    }

    /// The timeline, as mkdbg's `load_timeline` reads it: the objects of
    /// every array under a key `events` (not nested in another such
    /// array), those with a message, at most 128.
    ///
    /// # Errors
    /// [`BundleError::Mkdbg`] where mkdbg would refuse the bundle.
    pub fn timeline(&self) -> Result<Vec<Event>, BundleError> {
        let mut events = Vec::new();
        scan_timeline(&self.root, &mut events)?;
        events.truncate(TIMELINE_MAX);
        Ok(events)
    }

    /// The verdicts of a triage bundle (`snapshot.fault_slices[].failure`).
    #[must_use]
    pub fn verdicts(&self) -> Vec<Verdict> {
        let Some(slices) = self
            .root
            .get("snapshot")
            .and_then(|s| s.get("fault_slices"))
            .and_then(Node::as_array)
        else {
            return Vec::new();
        };
        slices
            .iter()
            .filter_map(|s| {
                let f = s.get("failure")?;
                Some(Verdict {
                    slice_id: s.get("slice_id").and_then(Node::as_i64).unwrap_or(0),
                    category: f
                        .get("category")
                        .and_then(Node::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    confidence: f.get("confidence").and_then(Node::as_i64).unwrap_or(0),
                    stage: f
                        .get("stage")
                        .and_then(Node::as_str)
                        .unwrap_or("")
                        .to_owned(),
                })
            })
            .collect()
    }

    /// The Backstep recording the bundle names, if any.
    ///
    /// # Errors
    /// [`BundleError::Attachment`] if the `backstep` member is not one
    /// this version reads.
    pub fn attachment(&self) -> Result<Option<Attachment>, BundleError> {
        let Some(node) = self.root.get(MEMBER) else {
            return Ok(None);
        };
        let bad = |what: &str| BundleError::Attachment(what.to_owned());
        if node.get("schema").and_then(Node::as_str) != Some(SCHEMA) {
            return Err(bad(
                "an unknown schema (this version reads backstep-recording/v1)",
            ));
        }
        let string = |k: &str| {
            node.get(k)
                .and_then(Node::as_str)
                .map(str::to_owned)
                .ok_or_else(|| bad(k))
        };
        let int = |k: &str| node.get(k).and_then(Node::as_i64).ok_or_else(|| bad(k));
        let hex = |k: &str| {
            string(k).and_then(|s| {
                s.strip_prefix("0x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .ok_or_else(|| bad(k))
            })
        };
        let unsigned = |k: &str| int(k).and_then(|v| u64::try_from(v).map_err(|_| bad(k)));
        let end = string("end")?;
        if end != "state" && end != "open" {
            return Err(bad("end"));
        }
        let recording = string("recording")?;
        if recording.is_empty()
            || recording.starts_with('/')
            || recording.split(['/', '\\']).any(|p| p == "..")
        {
            return Err(bad("recording (a path inside the bundle's directory)"));
        }
        Ok(Some(Attachment {
            recording,
            crc32: hex("crc32")?,
            format_version: u32::try_from(int("format_version")?)
                .map_err(|_| bad("format_version"))?,
            target: string("target")?,
            image_crc32: hex("image_crc32")?,
            peripheral_loads: unsigned("peripheral_loads")?,
            interrupts: unsigned("interrupts")?,
            end,
        }))
    }

    /// The bundle's text with `attachment` as its `backstep` member: the
    /// member replaced if there is one, otherwise added after the last
    /// member. Every other byte stays as it was.
    #[must_use]
    pub fn with_attachment(&self, attachment: &Attachment) -> String {
        let Value::Object(members) = &self.root.value else {
            unreachable!("checked in parse");
        };
        let indent = member_indent(&self.text, members);
        let member = attachment_text(attachment, &indent);
        // The last `backstep` member is the one readers take: replace it.
        if let Some(m) = members.iter().rev().find(|m| m.key == MEMBER) {
            return format!(
                "{}{}{}",
                &self.text[..m.start],
                member,
                &self.text[m.node.span.end..]
            );
        }
        let close = self.root.span.end - 1; // the closing brace
        match members.last() {
            Some(last) => {
                let end = last.node.span.end;
                format!(
                    "{},\n{indent}{member}{}",
                    &self.text[..end],
                    &self.text[end..]
                )
            }
            None => format!(
                "{}\n{indent}{member}\n{}",
                &self.text[..close],
                &self.text[close..]
            ),
        }
    }
}

/// The white space before the first member's key on its line (two spaces
/// if the object is empty or on one line).
fn member_indent(text: &str, members: &[Member]) -> String {
    members
        .first()
        .and_then(|m| {
            let line_start = text[..m.start].rfind('\n')? + 1;
            let ws = &text[line_start..m.start];
            ws.chars()
                .all(|c| c == ' ' || c == '\t')
                .then(|| ws.to_owned())
        })
        .unwrap_or_else(|| "  ".to_owned())
}

/// `"backstep": {...}`, indented one level deeper than `indent`.
fn attachment_text(a: &Attachment, indent: &str) -> String {
    let inner = format!("{indent}  ");
    let fields: [(&str, String); 10] = [
        ("schema", json::quote(SCHEMA)),
        ("recording", json::quote(&a.recording)),
        ("crc32", json::quote(&format!("0x{:08x}", a.crc32))),
        ("format_version", a.format_version.to_string()),
        ("target", json::quote(&a.target)),
        (
            "image_crc32",
            json::quote(&format!("0x{:08x}", a.image_crc32)),
        ),
        ("peripheral_loads", a.peripheral_loads.to_string()),
        ("interrupts", a.interrupts.to_string()),
        ("end", json::quote(&a.end)),
        (
            "replay",
            json::quote(&format!("backstep replay <firmware.elf> {}", a.recording)),
        ),
    ];
    let body: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{inner}{}: {v}", json::quote(k)))
        .collect();
    format!(
        "{}: {{\n{}\n{indent}}}",
        json::quote(MEMBER),
        body.join(",\n")
    )
}

fn mkdbg_error(what: String) -> BundleError {
    BundleError::Mkdbg(what)
}

fn int_field(key: &str, node: &Node) -> Result<i64, BundleError> {
    node.as_i64()
        .filter(|v| i32::try_from(*v).is_ok())
        .ok_or_else(|| mkdbg_error(format!("`{key}` is not an int")))
}

fn string_field(key: &str, node: &Node, max: usize) -> Result<String, BundleError> {
    match node.as_str() {
        Some(s) if s.len() <= max => Ok(s.to_owned()),
        Some(_) => Err(mkdbg_error(format!("`{key}` is longer than {max} bytes"))),
        None => Err(mkdbg_error(format!("`{key}` is not a string"))),
    }
}

fn scan_crash(node: &Node, crash: &mut Crash) -> Result<(), BundleError> {
    match &node.value {
        Value::Object(members) => {
            for Member { key, node: v, .. } in members {
                match key.as_str() {
                    "halt_signal" => crash.halt_signal = int_field(key, v)?,
                    "timeout" => crash.timeout = int_field(key, v)?,
                    "pc" => crash.pc = string_field(key, v, REG_MAX)?,
                    "lr" => crash.lr = string_field(key, v, REG_MAX)?,
                    "sp" => crash.sp = string_field(key, v, REG_MAX)?,
                    "cfsr" => crash.cfsr = string_field(key, v, REG_MAX)?,
                    "cfsr_decoded" => crash.cfsr_decoded = string_field(key, v, DECODED_MAX)?,
                    _ => scan_crash(v, crash)?,
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                scan_crash(item, crash)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn scan_timeline(node: &Node, events: &mut Vec<Event>) -> Result<(), BundleError> {
    match &node.value {
        Value::Object(members) => {
            for m in members {
                if m.key == "events" {
                    if let Value::Array(items) = &m.node.value {
                        for item in items {
                            if let Value::Object(fields) = &item.value {
                                read_event(fields, events)?;
                            }
                        }
                        continue;
                    }
                }
                scan_timeline(&m.node, events)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                scan_timeline(item, events)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn read_event(fields: &[Member], events: &mut Vec<Event>) -> Result<(), BundleError> {
    let mut e = Event::default();
    for Member { key, node, .. } in fields {
        match key.as_str() {
            "event_id" => e.event_id = int_field(key, node)?,
            "age_ms" => e.age_ms = int_field(key, node)?,
            "ts_ms" => e.ts_ms = int_field(key, node)?,
            "msg" | "corr_id" | "flags" | "stage" => {
                if let Some(s) = node.as_str() {
                    let field = match key.as_str() {
                        "msg" => &mut e.msg,
                        "corr_id" => &mut e.corr_id,
                        "flags" => &mut e.flags,
                        _ => &mut e.stage,
                    };
                    s.clone_into(field);
                }
            }
            _ => {}
        }
    }
    if !e.msg.is_empty() {
        events.push(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_attachment() -> Attachment {
        Attachment {
            recording: "backstep/recording.bsr".into(),
            crc32: 0xDEAD_BEEF,
            format_version: 5,
            target: "nucleo-f411re".into(),
            image_crc32: 0x0123_4567,
            peripheral_loads: 187,
            interrupts: 126,
            end: "open".into(),
        }
    }

    #[test]
    fn the_member_uses_no_key_mkdbg_reads() {
        let text = attachment_text(&sample_attachment(), "  ");
        let node = json::parse(&format!("{{{text}}}")).unwrap();
        let Value::Object(members) = &node.get(MEMBER).unwrap().value else {
            panic!()
        };
        for m in members {
            assert!(!MKDBG_KEYS.contains(&m.key.as_str()), "{}", m.key);
        }
    }

    #[test]
    fn attach_adds_then_replaces_and_reads_back() {
        for text in [
            "{}",
            "{\"a\": 1}",
            "{\n  \"a\": [1, 2],\n  \"b\": {}\n}\n",
            "\t{\"x\":\"y\"}  ",
        ] {
            let bundle = Bundle::parse(text.to_owned()).unwrap();
            let once = bundle.with_attachment(&sample_attachment());
            let again = Bundle::parse(once.clone()).unwrap();
            assert_eq!(
                again.attachment().unwrap(),
                Some(sample_attachment()),
                "{once}"
            );
            let mut other = sample_attachment();
            other.end = "state".into();
            let twice = again.with_attachment(&other);
            assert_eq!(
                Bundle::parse(twice.clone()).unwrap().attachment().unwrap(),
                Some(other)
            );
            assert_eq!(
                twice.matches("\"backstep\"").count(),
                1,
                "replaced, not added: {twice}"
            );
            // mkdbg's members, before ours, untouched.
            let close = text.rfind('}').unwrap();
            let kept = text[..close].trim_end();
            assert!(once.starts_with(kept), "{once}");
        }
    }

    #[test]
    fn mkdbg_readers_and_their_refusals() {
        let b = Bundle::parse(
            r#"{"a": {"pc": "0x1", "halt_signal": 5}, "pc": "0x08000201", "lr": "0xfffffff9",
                "events": [{"event_id": 1, "msg": "HardFault at 0x1"}, {"event_id": 2}, 7],
                "deep": {"events": [{"msg": "two", "flags": "fault", "x": {"events": 1}}]}}"#
                .to_owned(),
        )
        .unwrap();
        let c = b.crash().unwrap();
        assert_eq!(
            (c.pc.as_str(), c.lr.as_str(), c.halt_signal),
            ("0x08000201", "0xfffffff9", 5)
        );
        let t = b.timeline().unwrap();
        assert_eq!(t.len(), 2, "events without a message are skipped");
        assert!(t[0].is_fault() && t[1].is_fault());
        for bad in [
            r#"{"pc": 1}"#,
            r#"{"x": [{"halt_signal": "5"}]}"#,
            r#"{"sp": "0x1234567890"}"#,
            r#"{"events": [{"event_id": 1.5, "msg": "m"}]}"#,
            "[1]",
            r#"{"halt_signal": 4294967296}"#,
        ] {
            assert!(Bundle::parse(bad.to_owned()).is_err(), "{bad}");
        }
    }

    #[test]
    fn unknown_or_unsafe_attachments_are_refused() {
        let good = Bundle::parse("{}".into())
            .unwrap()
            .with_attachment(&sample_attachment());
        for (from, to) in [
            (SCHEMA, "backstep-recording/v9"),
            ("backstep/recording.bsr", "../x.bsr"),
            ("\"open\"", "\"maybe\""),
            ("0xdeadbeef", "deadbeef"),
        ] {
            let bad = good.replacen(from, to, 1);
            assert!(
                matches!(Bundle::parse(bad.clone()), Err(BundleError::Attachment(_))),
                "{bad}"
            );
        }
    }
}
