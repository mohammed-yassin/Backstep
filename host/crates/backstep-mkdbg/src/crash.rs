//! A probe crash report in mkdbg's shape: the JSON that mkdbg's `wire`
//! probe writes when a Cortex-M faults (`host/wire_crash.c` in
//! <https://github.com/JialongWang1201/wire>, version 1.0.0), here written
//! from a Backstep replay of the same fault (ADR 0017, part 2).

use std::fmt::Write as _;

use crate::json::quote;

/// mkdbg keeps at most this many bytes of the decoded CFSR (and refuses a
/// bundle with more); `wire` allows 511, so it can write reports mkdbg
/// refuses when many bits are set. Backstep keeps to mkdbg's limit.
pub const DECODED_MAX: usize = 255;

/// Register names, in `wire`'s order.
pub const REGISTERS: [&str; 17] = [
    "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12", "sp", "lr",
    "pc", "xpsr",
];

/// Bytes of stack `wire` reads above the faulting SP.
pub const STACK_BYTES: usize = 256;

/// What a crash report says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashReport {
    /// The GDB signal: 11 (SIGSEGV) for `HardFault`, `MemManage` and
    /// `BusFault`, 4 (SIGILL) for `UsageFault`, as `wire`'s fault handlers
    /// report.
    pub halt_signal: i64,
    /// r0-r12, SP, LR, PC, xPSR of the faulting context (the stacked
    /// values; SP above the exception frame).
    pub registers: [u32; 17],
    /// The Configurable Fault Status Register.
    pub cfsr: u32,
    /// The stack from SP up (at most [`STACK_BYTES`]).
    pub stack: Vec<u8>,
    /// When the report was made (`YYYY-MM-DDTHH:MM:SSZ`).
    pub timestamp: String,
}

/// The signal `wire` reports for a fault exception, if it is one.
#[must_use]
pub fn fault_signal(exception: u32) -> Option<i64> {
    match exception {
        3..=5 => Some(11),
        6 => Some(4),
        _ => None,
    }
}

/// `wire`'s name for a signal (it names neither 4 nor others it does not
/// expect: "UNKNOWN").
#[must_use]
pub fn signal_name(signal: i64) -> &'static str {
    match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        11 => "SIGSEGV",
        15 => "SIGTERM",
        _ => "UNKNOWN",
    }
}

const CFSR_BITS: [(u32, &str, &str); 16] = [
    (1 << 0, "IACCVIOL", "instruction access MPU violation"),
    (1 << 1, "DACCVIOL", "data access MPU violation"),
    (1 << 3, "MUNSTKERR", "MemManage fault on unstacking"),
    (1 << 4, "MSTKERR", "MemManage fault on stacking"),
    (1 << 5, "MLSPERR", "MemManage fault on lazy FP save"),
    (1 << 8, "IBUSERR", "instruction bus error"),
    (1 << 9, "PRECISERR", "precise data bus error"),
    (1 << 10, "IMPRECISERR", "imprecise data bus error"),
    (1 << 11, "UNSTKERR", "bus fault on unstacking"),
    (1 << 12, "STKERR", "bus fault on stacking"),
    (1 << 13, "LSPERR", "bus fault on lazy FP save"),
    (1 << 16, "UNDEFINSTR", "undefined instruction"),
    (1 << 17, "INVSTATE", "invalid execution state (EPSR)"),
    (1 << 18, "INVPC", "integrity check violation on EXC_RETURN"),
    (1 << 19, "NOCP", "coprocessor not available"),
    (1 << 24, "UNALIGNED", "unaligned memory access"),
];

/// The CFSR in words, as `wire` writes it; like `wire` when its buffer is
/// full, the parts that do not fit (here in [`DECODED_MAX`]) are left out.
#[must_use]
pub fn cfsr_decoded(cfsr: u32) -> String {
    if cfsr == 0 {
        return "no fault bits set".to_owned();
    }
    let divbyzero = (1 << 25, "DIVBYZERO", "divide by zero");
    let mut out = String::new();
    for (bit, name, desc) in CFSR_BITS.iter().chain(std::iter::once(&divbyzero)) {
        if cfsr & bit == 0 {
            continue;
        }
        let part = format!(
            "{}{name} \u{2014} {desc}",
            if out.is_empty() { "" } else { "; " }
        );
        if out.len() + part.len() > DECODED_MAX {
            break;
        }
        out.push_str(&part);
    }
    out
}

/// A JSON string as `wire` writes one: only `"` and `\` escaped, the rest
/// (the em dash of the decoded CFSR) as UTF-8.
fn wire_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

impl CrashReport {
    /// `wire`'s heuristic backtrace: words on the stack with the Thumb bit
    /// set inside 0x08000001..=0x08FFFFFF (an STM32's flash), at most 8.
    #[must_use]
    pub fn stack_frames(&self) -> Vec<u32> {
        self.stack
            .chunks_exact(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .filter(|v| v & 1 != 0 && (0x0800_0001..=0x08FF_FFFF).contains(v))
            .take(8)
            .collect()
    }

    /// The report as `wire` writes it, with `generator` in place of its
    /// `wire_version`.
    #[must_use]
    pub fn to_json(&self, generator: &str) -> String {
        let mut out = String::from("{\n");
        let _ = writeln!(out, "  \"halt_signal\": {},", self.halt_signal);
        let _ = writeln!(
            out,
            "  \"halt_signal_name\": \"{}\",",
            signal_name(self.halt_signal)
        );
        out.push_str("  \"registers\": {\n");
        for (i, (name, value)) in REGISTERS.iter().zip(self.registers).enumerate() {
            let comma = if i + 1 < REGISTERS.len() { "," } else { "" };
            let _ = writeln!(out, "    \"{name}\": \"0x{value:08x}\"{comma}");
        }
        out.push_str("  },\n");
        let _ = writeln!(out, "  \"cfsr\": \"0x{:08x}\",", self.cfsr);
        let _ = writeln!(
            out,
            "  \"cfsr_decoded\": {},",
            wire_string(&cfsr_decoded(self.cfsr))
        );
        let frames: Vec<String> = self
            .stack_frames()
            .iter()
            .map(|f| format!("\"0x{f:08x}\""))
            .collect();
        let _ = writeln!(out, "  \"stack_frames\": [{}],", frames.join(", "));
        let dump: String = if frames.is_empty() {
            String::new()
        } else {
            self.stack
                .iter()
                .take(64)
                .fold(String::new(), |mut acc, b| {
                    let _ = write!(acc, "{b:02x}");
                    acc
                })
        };
        let _ = writeln!(out, "  \"stack_dump_hex\": \"{dump}\",");
        let _ = writeln!(out, "  \"timestamp\": {},", quote(&self.timestamp));
        let _ = writeln!(out, "  \"generator\": {}", quote(generator));
        out.push_str("}\n");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Bundle;

    fn report() -> CrashReport {
        let mut stack = vec![0u8; 64];
        stack[8..12].copy_from_slice(&0x0800_1235u32.to_le_bytes());
        stack[20..24].copy_from_slice(&0x2000_0001u32.to_le_bytes()); // not flash
        CrashReport {
            halt_signal: 11,
            registers: std::array::from_fn(|i| 0x1000 + u32::try_from(i).unwrap()),
            cfsr: (1 << 17) | (1 << 9) | (1 << 25),
            stack,
            timestamp: "2026-11-29T10:00:00Z".into(),
        }
    }

    #[test]
    fn mkdbg_reads_the_report() {
        let r = report();
        let b = Bundle::parse(r.to_json("backstep 0.1.0")).unwrap();
        let c = b.crash().unwrap();
        assert_eq!(c.halt_signal, 11);
        assert_eq!(
            (c.sp.as_str(), c.lr.as_str(), c.pc.as_str()),
            ("0x0000100d", "0x0000100e", "0x0000100f")
        );
        assert_eq!(c.cfsr, "0x02020200");
        assert_eq!(
            c.cfsr_decoded,
            "PRECISERR \u{2014} precise data bus error; INVSTATE \u{2014} invalid execution state (EPSR); \
             DIVBYZERO \u{2014} divide by zero"
        );
        assert!(c.cfsr_decoded.len() <= 255);
        assert_eq!(
            b.root()
                .get("stack_frames")
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(b
            .text()
            .contains("\"stack_dump_hex\": \"0000000000000000351200080000"));
    }

    #[test]
    fn the_decoded_cfsr_fits_mkdbg() {
        let all = cfsr_decoded(0xFFFF_FFFF);
        assert!(
            all.len() <= DECODED_MAX && all.starts_with("IACCVIOL"),
            "{all}"
        );
        let b = Bundle::parse(
            CrashReport {
                cfsr: 0xFFFF_FFFF,
                ..report()
            }
            .to_json("g"),
        )
        .unwrap();
        assert_eq!(b.crash().unwrap().cfsr_decoded, all);
        assert!(
            b.text().contains("IACCVIOL \u{2014} instruction"),
            "raw UTF-8, as wire writes it"
        );
        assert_eq!(wire_string("a\"b\\c"), "\"a\\\"b\\\\c\"");
    }

    #[test]
    fn the_layout_is_wires() {
        let text = report().to_json("g");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "{");
        assert_eq!(lines[1], "  \"halt_signal\": 11,");
        assert_eq!(lines[2], "  \"halt_signal_name\": \"SIGSEGV\",");
        assert_eq!(lines[3], "  \"registers\": {");
        assert_eq!(lines[4], "    \"r0\": \"0x00001000\",");
        assert_eq!(lines[20], "    \"xpsr\": \"0x00001010\"");
        assert_eq!(lines[21], "  },");
        let mut no_frames = report();
        no_frames.stack = vec![0; 16];
        assert!(no_frames
            .to_json("g")
            .contains("\"stack_frames\": [],\n  \"stack_dump_hex\": \"\","));
        assert_eq!(cfsr_decoded(0), "no fault bits set");
        assert_eq!(
            (fault_signal(3), fault_signal(6), fault_signal(15)),
            (Some(11), Some(4), None)
        );
        assert_eq!(signal_name(4), "UNKNOWN");
    }
}
