//! `backstep mkdbg`: mkdbg incident bundles (ADR 0017).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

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
    let dir = directory(&path);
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
        .and_then(|()| std::fs::rename(&temp, &path))
        .map_err(|err| {
            let _ = std::fs::remove_file(&temp);
            eprintln!("backstep: cannot write {}: {err}", path.display());
            ExitCode::from(2)
        })?;
    println!(
        "attached {} to {} as {relative} ({}, {} loads, {} interrupts, {})",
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
