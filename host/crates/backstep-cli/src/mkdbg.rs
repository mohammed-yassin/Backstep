//! `backstep mkdbg`: mkdbg incident bundles (ADR 0017).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use backstep_mkdbg::crash::{fault_signal, CrashReport, REGISTERS, STACK_BYTES};
use backstep_mkdbg::{Attachment, Bundle};
use serde_json::json;

/// A bundle path: a bundle file, or an mkdbg incident directory (its
/// `bundle.json`).
fn bundle_path(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join("bundle.json")
    } else {
        path.to_path_buf()
    }
}

fn load_bundle(path: &Path) -> Result<Bundle, ExitCode> {
    let text = std::fs::read_to_string(path).map_err(|err| {
        eprintln!("backstep: cannot read {}: {err}", path.display());
        ExitCode::from(2)
    })?;
    Bundle::parse(text).map_err(|err| {
        eprintln!("backstep: {}: {err}", path.display());
        ExitCode::from(2)
    })
}

fn directory(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// What a recording file says about itself, for the bundle.
fn describe(bytes: &[u8], recording: &str) -> Result<Attachment, String> {
    let rec = backstep_replay::parse(bytes).map_err(|e| e.to_string())?;
    let version = u32::from_le_bytes(bytes[4..8].try_into().map_err(|_| "too short".to_owned())?);
    let target = backstep_replay::target::by_id(rec.target_id).map_or_else(
        || format!("unknown-{}", rec.target_id),
        |t| t.name.to_string(),
    );
    Ok(Attachment {
        recording: recording.to_owned(),
        crc32: backstep_core::crc32::crc32(&bytes[..bytes.len() - 4]), /* parse() checked it */
        format_version: version,
        target,
        image_crc32: rec.image_crc32,
        peripheral_loads: rec.events.len() as u64,
        interrupts: rec.irqs.len() as u64,
        end: if rec.end.open { "open" } else { "state" }.to_owned(),
    })
}

/// `backstep mkdbg attach`.
pub fn attach(bundle: &Path, recording: &Path) -> Result<ExitCode, ExitCode> {
    let path = bundle_path(bundle);
    let parsed = load_bundle(&path)?;
    attach_to(&path, &parsed, recording, "attached")
}

/// Copy `recording` beside the bundle at `path` and write the bundle with
/// it attached.
fn attach_to(
    path: &Path,
    parsed: &Bundle,
    recording: &Path,
    verb: &str,
) -> Result<ExitCode, ExitCode> {
    let bytes = std::fs::read(recording).map_err(|err| {
        eprintln!("backstep: cannot read {}: {err}", recording.display());
        ExitCode::from(2)
    })?;
    let name = recording
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && n.is_ascii())
        .ok_or_else(|| {
            eprintln!(
                "backstep: {}: the recording needs a plain file name",
                recording.display()
            );
            ExitCode::from(2)
        })?;
    let relative = format!("backstep/{name}");
    let attachment = describe(&bytes, &relative).map_err(|err| {
        eprintln!("backstep: {}: {err}", recording.display());
        ExitCode::from(2)
    })?;
    // The recording goes next to the bundle, in backstep/.
    let dir = directory(path);
    let dest = dir.join("backstep").join(name);
    match std::fs::read(&dest) {
        Ok(existing) if existing == bytes => {}
        Ok(_) => {
            eprintln!(
                "backstep: {} exists and is another recording; rename the one to attach",
                dest.display()
            );
            return Err(ExitCode::from(2));
        }
        Err(_) => {
            std::fs::create_dir_all(dir.join("backstep"))
                .and_then(|()| std::fs::write(&dest, &bytes))
                .map_err(|err| {
                    eprintln!("backstep: cannot write {}: {err}", dest.display());
                    ExitCode::from(2)
                })?;
        }
    }
    // The bundle, replaced whole (a temporary file renamed over it).
    let text = parsed.with_attachment(&attachment);
    let temp = dir.join(format!(
        ".{}.backstep-tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("bundle.json")
    ));
    std::fs::write(&temp, &text)
        .and_then(|()| std::fs::rename(&temp, path))
        .map_err(|err| {
            let _ = std::fs::remove_file(&temp);
            eprintln!("backstep: cannot write {}: {err}", path.display());
            ExitCode::from(2)
        })?;
    println!(
        "{verb} {} to {} as {relative} ({}, {} loads, {} interrupts, {})",
        recording.display(),
        path.display(),
        attachment.target,
        attachment.peripheral_loads,
        attachment.interrupts,
        if attachment.end == "open" {
            "open end"
        } else {
            "end state"
        }
    );
    Ok(ExitCode::SUCCESS)
}

/// The attached recording against the bundle's description of it: `None`
/// if they agree.
fn check_attachment(dir: &Path, a: &Attachment) -> Option<String> {
    let file = dir.join(&a.recording);
    let bytes = match std::fs::read(&file) {
        Ok(b) => b,
        Err(err) => return Some(format!("cannot read {}: {err}", file.display())),
    };
    match describe(&bytes, &a.recording) {
        Ok(found) if &found == a => None,
        Ok(_) => Some(format!(
            "{} is not the recording the bundle describes",
            file.display()
        )),
        Err(err) => Some(format!("{}: {err}", file.display())),
    }
}

/// `backstep mkdbg show`.
pub fn show(bundle: &Path, as_json: bool) -> Result<ExitCode, ExitCode> {
    let path = bundle_path(bundle);
    let b = load_bundle(&path)?;
    let crash = b.crash().map_err(|_| ExitCode::from(2))?;
    let timeline = b.timeline().map_err(|_| ExitCode::from(2))?;
    let verdicts = b.verdicts();
    let attachment = b.attachment().map_err(|_| ExitCode::from(2))?;
    let dir = directory(&path);
    let problem = attachment.as_ref().and_then(|a| check_attachment(&dir, a));
    let fault = timeline.iter().find(|e| e.is_fault());
    if as_json {
        let out = json!({
            "bundle": path.display().to_string(),
            "crash": (crash != backstep_mkdbg::Crash::default()).then(|| json!({
                "halt_signal": crash.halt_signal, "timeout": crash.timeout, "pc": crash.pc,
                "lr": crash.lr, "sp": crash.sp, "cfsr": crash.cfsr, "cfsr_decoded": crash.cfsr_decoded,
            })),
            "timeline": timeline.iter().map(|e| json!({
                "event_id": e.event_id, "ts_ms": e.ts_ms, "age_ms": e.age_ms, "stage": e.stage,
                "flags": e.flags, "msg": e.msg, "fault": e.is_fault(),
            })).collect::<Vec<_>>(),
            "verdicts": verdicts.iter().map(|v| json!({
                "slice_id": v.slice_id, "category": v.category, "confidence": v.confidence, "stage": v.stage,
            })).collect::<Vec<_>>(),
            "backstep": attachment.as_ref().map(|a| json!({
                "recording": dir.join(&a.recording).display().to_string(),
                "target": a.target, "format_version": a.format_version,
                "peripheral_loads": a.peripheral_loads, "interrupts": a.interrupts, "end": a.end,
                "intact": problem.is_none(), "problem": problem,
            })),
        });
        println!("{out}");
    } else {
        println!("bundle {}: mkdbg reads", path.display());
        if crash != backstep_mkdbg::Crash::default() {
            println!(
                "  crash      signal {}{}, pc {}, lr {}, sp {}, CFSR {}{}",
                crash.halt_signal,
                if crash.timeout != 0 {
                    " (timed out)"
                } else {
                    ""
                },
                crash.pc,
                crash.lr,
                crash.sp,
                crash.cfsr,
                if crash.cfsr_decoded.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", crash.cfsr_decoded)
                }
            );
        }
        println!("  timeline   {} events", timeline.len());
        if let Some(e) = fault {
            println!(
                "  fault      event {} at {} ms ({}): {}",
                e.event_id, e.ts_ms, e.stage, e.msg
            );
        }
        for v in &verdicts {
            println!(
                "  triage     slice {}: {}, {}% confidence, stage {}",
                v.slice_id, v.category, v.confidence, v.stage
            );
        }
        match &attachment {
            None => println!("  backstep   no recording attached"),
            Some(a) => {
                let file = dir.join(&a.recording);
                println!(
                    "  backstep   {}: {}, {} loads, {} interrupts, {}",
                    file.display(),
                    a.target,
                    a.peripheral_loads,
                    a.interrupts,
                    if a.end == "open" {
                        "open end (a reset ended it)"
                    } else {
                        "end state"
                    }
                );
                match &problem {
                    None => println!(
                        "             intact; replay: backstep replay <firmware.elf> {}",
                        file.display()
                    ),
                    Some(p) => println!("             PROBLEM: {p}"),
                }
            }
        }
    }
    Ok(if problem.is_some() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

/// The fault the recording ends in, as `wire` would report it: the last
/// fault exception entered, with the faulting context's registers from its
/// exception frame and the CFSR as the core set it.
fn crash_report(
    elf_path: &PathBuf,
    rec_path: &PathBuf,
    max_instructions: u64,
) -> Result<(CrashReport, String), ExitCode> {
    let rec = super::load_recording(rec_path)?;
    let elf = super::load_elf(elf_path)?;
    let debug = backstep_query::DebugInfo::new(&elf);
    let mut t = super::checked_timeline(&elf, &rec, max_instructions)?;
    let events = backstep_query::events(&mut t, &debug).map_err(|err| {
        eprintln!("backstep: {err}");
        ExitCode::from(1)
    })?;
    let Some((position, exception)) = events.iter().rev().find_map(|e| match e.kind {
        backstep_query::EventKind::Entry {
            exception,
            fault: true,
            ..
        } => Some((e.position, exception)),
        _ => None,
    }) else {
        eprintln!(
            "backstep: {}: no fault in the recording",
            rec_path.display()
        );
        return Err(ExitCode::from(1));
    };
    t.seek(position).map_err(|err| {
        eprintln!("backstep: {err}");
        ExitCode::from(1)
    })?;
    let cpu = t.cpu();
    // At the handler's first instruction: LR holds EXC_RETURN, which says
    // which stack the frame is on and whether it has the FP part.
    let exc_return = cpu.r[14];
    let base = if exc_return & 4 != 0 {
        cpu.psp()
    } else {
        cpu.msp()
    };
    let word = |a: u32| cpu.memory.peek(a, 4).unwrap_or(0);
    let frame: Vec<u32> = (0..8).map(|i| word(base.wrapping_add(4 * i))).collect();
    let words = if exc_return & 0x10 != 0 { 8 } else { 26 };
    let pad = (frame[7] >> 9) & 1;
    let sp = base.wrapping_add(4 * (words + pad));
    let mut registers = [0u32; 17];
    registers[..4].copy_from_slice(&frame[..4]);
    registers[4..12].copy_from_slice(&cpu.r[4..12]);
    registers[12] = frame[4];
    registers[13] = sp;
    registers[14] = frame[5];
    registers[15] = frame[6];
    registers[16] = frame[7];
    // The frame must hold the state the replay had one instruction
    // earlier: a faulting instruction does not complete, so that is the
    // faulting context. A frame read wrongly (PSP, the FP part, the
    // alignment word) shows here.
    let cfsr = cpu.scs.cfsr;
    let stack: Vec<u8> = (0..u32::try_from(STACK_BYTES).unwrap_or(0))
        .map_while(|i| cpu.memory.peek(sp.wrapping_add(i), 1))
        .map(|b| b.to_le_bytes()[0])
        .collect();
    t.seek(position.saturating_sub(1)).map_err(|err| {
        eprintln!("backstep: {err}");
        ExitCode::from(1)
    })?;
    let before = t.cpu();
    let mut expected = [0u32; 17];
    expected[..16].copy_from_slice(&before.r);
    expected[16] = before.xpsr();
    let mut frame_xpsr = registers;
    frame_xpsr[16] &= !(1 << 9); // the alignment flag is the frame's, not the context's
    if frame_xpsr != expected {
        let diff: Vec<String> = REGISTERS
            .iter()
            .zip(frame_xpsr.iter().zip(expected))
            .filter(|(_, (a, b))| *a != b)
            .map(|(n, (a, b))| format!("{n} 0x{a:08x} (frame) vs 0x{b:08x} (replay)"))
            .collect();
        eprintln!(
            "backstep: the fault's exception frame disagrees with the replay: {}",
            diff.join(", ")
        );
        return Err(ExitCode::from(1));
    }
    let frame = format!(
        "{} words on the {} at 0x{base:08x}{}{}",
        words,
        if exc_return & 4 != 0 { "PSP" } else { "MSP" },
        if words == 26 {
            ", with the FP part"
        } else {
            ""
        },
        if pad != 0 { ", aligned" } else { "" },
    );
    let report = CrashReport {
        halt_signal: fault_signal(exception).unwrap_or(0),
        registers,
        cfsr,
        stack,
        timestamp: utc_now(),
    };
    Ok((report, frame))
}

/// Now, as `YYYY-MM-DDTHH:MM:SSZ`.
fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// `backstep mkdbg export`.
pub fn export(
    elf: &PathBuf,
    recording: &PathBuf,
    out: &Path,
    max_instructions: u64,
) -> Result<ExitCode, ExitCode> {
    let path = bundle_path(out);
    if path.exists() {
        eprintln!(
            "backstep: {} exists; to keep the recording with that bundle use `backstep mkdbg attach`",
            path.display()
        );
        return Err(ExitCode::from(2));
    }
    let (report, frame) = crash_report(elf, recording, max_instructions)?;
    let text = report.to_json(&format!("backstep {}", backstep_core::VERSION));
    let parsed = Bundle::parse(text).map_err(|err| {
        eprintln!("backstep: the report does not read back: {err}");
        ExitCode::from(2)
    })?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|err| {
            eprintln!("backstep: cannot create {}: {err}", dir.display());
            ExitCode::from(2)
        })?;
    }
    println!(
        "crash: {}, pc 0x{:08x}, lr 0x{:08x}, sp 0x{:08x}, CFSR 0x{:08x} ({})",
        backstep_mkdbg::crash::signal_name(report.halt_signal),
        report.registers[15],
        report.registers[14],
        report.registers[13],
        report.cfsr,
        backstep_mkdbg::crash::cfsr_decoded(report.cfsr)
    );
    println!("frame: {frame}, matches the replay");
    attach_to(&path, &parsed, recording, "wrote a crash bundle with")
}

fn parse_hex(s: &str) -> Option<u32> {
    s.strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .and_then(|h| u32::from_str_radix(h, 16).ok())
}

/// A value of the bundle's crash dump.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dumped {
    /// Not in the bundle.
    Absent,
    /// There, but not a 32-bit hex value.
    Unreadable,
    /// The value.
    Value(u32),
}

/// A register as mkdbg stores it (empty when absent).
fn field(s: &str) -> Dumped {
    match (s.is_empty(), parse_hex(s)) {
        (true, _) => Dumped::Absent,
        (false, Some(v)) => Dumped::Value(v),
        (false, None) => Dumped::Unreadable,
    }
}

/// A value as `check` prints it: the signal in decimal, as mkdbg shows
/// it, the rest as registers.
fn display(name: &str, v: u32) -> String {
    if name == "halt_signal" {
        v.to_string()
    } else {
        format!("0x{v:08x}")
    }
}

/// `backstep mkdbg check`.
pub fn check(bundle: &Path, elf: &PathBuf, max_instructions: u64) -> Result<ExitCode, ExitCode> {
    let path = bundle_path(bundle);
    let b = load_bundle(&path)?;
    let Some(attachment) = b.attachment().map_err(|_| ExitCode::from(2))? else {
        eprintln!(
            "backstep: {}: no Backstep recording attached",
            path.display()
        );
        return Err(ExitCode::from(2));
    };
    let dir = directory(&path);
    if let Some(problem) = check_attachment(&dir, &attachment) {
        eprintln!("backstep: {problem}");
        return Ok(ExitCode::from(1));
    }
    let crash = b.crash().map_err(|_| ExitCode::from(2))?;
    // mkdbg's crash summary, then the probe's registers if the bundle has
    // them (a `registers` object at the top, as `wire` writes it).
    let signal = match u32::try_from(crash.halt_signal) {
        Ok(0) => Dumped::Absent,
        Ok(v) => Dumped::Value(v),
        Err(_) => Dumped::Unreadable,
    };
    let mut rows: Vec<(&str, Dumped)> = vec![
        ("halt_signal", signal),
        ("pc", field(&crash.pc)),
        ("lr", field(&crash.lr)),
        ("sp", field(&crash.sp)),
        ("cfsr", field(&crash.cfsr)),
    ];
    if let Some(regs) = b.root().get("registers") {
        for name in REGISTERS
            .iter()
            .filter(|n| !matches!(**n, "pc" | "lr" | "sp"))
        {
            let value = regs.get(name).map_or(Dumped::Absent, |v| {
                v.as_str()
                    .and_then(parse_hex)
                    .map_or(Dumped::Unreadable, Dumped::Value)
            });
            rows.push((name, value));
        }
    }
    if rows.iter().all(|(_, value)| *value == Dumped::Absent) {
        eprintln!(
            "backstep: {}: no crash summary to check (not a probe crash report)",
            path.display()
        );
        return Err(ExitCode::from(2));
    }
    let (report, _) = crash_report(elf, &dir.join(&attachment.recording), max_instructions)?;
    let replayed = |name: &str| match name {
        "halt_signal" => u32::try_from(report.halt_signal).unwrap_or(0),
        "cfsr" => report.cfsr,
        _ => REGISTERS
            .iter()
            .position(|r| *r == name)
            .map_or(0, |i| report.registers[i]),
    };
    let mut differ = 0;
    println!("{:<12} {:>12} {:>12}", "", "bundle", "replay");
    for (name, value) in &rows {
        let r = replayed(name);
        let (ok, shown) = match value {
            Dumped::Absent => continue,
            Dumped::Unreadable => (false, "unreadable".to_owned()),
            Dumped::Value(v) => (*v == r, display(name, *v)),
        };
        differ += usize::from(!ok);
        println!(
            "{name:<12} {shown:>12} {:>12}  {}",
            display(name, r),
            if ok { "agree" } else { "DIFFER" }
        );
    }
    if differ == 0 {
        println!(
            "check: the bundle's crash dump and the replay of {} agree",
            attachment.recording
        );
        Ok(ExitCode::SUCCESS)
    } else {
        println!("check: {differ} values differ between the bundle and the replay");
        Ok(ExitCode::from(1))
    }
}
