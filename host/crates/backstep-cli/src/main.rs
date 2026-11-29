//! `backstep` command-line tool.
//!
//! `info`, `crc32`, `import` (recordings a board sent as text, back into
//! files), `inspect` (a recording's contents), `replay` (re-run
//! a recording on the emulator and check it), `gdb` (debug a recording
//! with GDB, forwards and backwards), `why` (who wrote a variable) and
//! `timeline` (interrupts and faults).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

mod mkdbg;

/// Record and replay microcontroller firmware, including stepping backwards.
#[derive(Debug, Parser)]
#[command(name = "backstep", version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show version and supported targets.
    Info,
    /// Print the CRC-32 of a file, as computed by the on-device recorder.
    Crc32 {
        /// File to checksum.
        file: PathBuf,
    },
    /// Turn the recordings a board sent over its serial port as text
    /// (between `BSREC BEGIN` and `BSREC END`) back into files: run-N.bsr
    /// after a `BSREC RUN N` line, recording.bsr otherwise.
    ///
    /// Exit status: 0 all rebuilt, 1 some damaged or not recorded, 2 none
    /// found or unreadable.
    Import {
        /// The captured console output.
        capture: PathBuf,
        /// Where to write the recordings.
        #[arg(long, default_value = ".")]
        out_dir: PathBuf,
    },
    /// Check a recording's integrity and summarise it.
    Inspect {
        /// Recording file (.bsr).
        recording: PathBuf,
    },
    /// Re-run a recording on the emulator and check that it reproduces the
    /// recorded execution: every peripheral load and the end state.
    ///
    /// Exit status: 0 reproduced, 1 diverged, 2 unusable input.
    Replay {
        /// The firmware ELF that was recorded.
        elf: PathBuf,
        /// Recording file (.bsr).
        recording: PathBuf,
        /// Write the register state before every instruction here
        /// (QEMU `-d cpu` format).
        #[arg(long)]
        trace: Option<PathBuf>,
        /// Give up after this many instructions.
        #[arg(long, default_value_t = 100_000_000)]
        max_instructions: u64,
    },
    /// Debug a recording with GDB: check it as `replay` does, then serve
    /// the GDB remote protocol. GDB can step, continue, use breakpoints
    /// and watchpoints, and run backwards (reverse-step, reverse-continue,
    /// reverse-next, reverse-finish).
    ///
    /// In GDB: `target remote localhost:<port>`, or with `--stdio`:
    /// `target remote | backstep gdb --stdio <elf> <recording>`.
    Gdb {
        /// The firmware ELF that was recorded.
        elf: PathBuf,
        /// Recording file (.bsr).
        recording: PathBuf,
        /// TCP port to listen on (localhost only).
        #[arg(long, default_value_t = 3333)]
        port: u16,
        /// Talk to GDB on stdin and stdout instead of TCP.
        #[arg(long)]
        stdio: bool,
        /// Give up checking the recording after this many instructions.
        #[arg(long, default_value_t = 100_000_000)]
        max_instructions: u64,
    },
    /// Who wrote a variable: the last write before the end of the
    /// recording (or a position), with its source line, function and
    /// context (main code or which interrupt), the value before and after,
    /// every earlier write, and lost updates (a write based on a value
    /// another context changed in the meantime: a race).
    ///
    /// The variable is a global's name with any `.member` and `[index]`
    /// (`g_rx.limit`, `buf[3]`), or `0xADDRESS:SIZE`.
    Why {
        /// The firmware ELF that was recorded (with debug information).
        elf: PathBuf,
        /// Recording file (.bsr).
        recording: PathBuf,
        /// The variable.
        variable: String,
        /// Ask about this position instead of the end.
        #[arg(long)]
        at: Option<u64>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
        /// Give up checking the recording after this many instructions.
        #[arg(long, default_value_t = 100_000_000)]
        max_instructions: u64,
    },
    /// The interrupt and fault timeline: every exception entry (recorded
    /// interrupts, faults with their causes, and the exceptions software
    /// raises) and return, with positions and source locations.
    Timeline {
        /// The firmware ELF that was recorded.
        elf: PathBuf,
        /// Recording file (.bsr).
        recording: PathBuf,
        /// Print JSON.
        #[arg(long)]
        json: bool,
        /// Give up checking the recording after this many instructions.
        #[arg(long, default_value_t = 100_000_000)]
        max_instructions: u64,
    },
    /// Serve the Model Context Protocol on stdin and stdout, so that an AI
    /// agent can debug recordings: the interrupt and fault timeline, who
    /// wrote a variable, the state at any position, and stepping and
    /// running forwards and backwards.
    ///
    /// Give the firmware and the recording here to make them the default
    /// for every tool call; a call can name others. In Claude Code:
    /// `claude mcp add backstep -- backstep mcp firmware.elf run.bsr`.
    Mcp {
        /// The firmware ELF that was recorded (the default for tool calls).
        elf: Option<PathBuf>,
        /// Recording file (.bsr) (the default for tool calls).
        recording: Option<PathBuf>,
        /// Give up checking a recording after this many instructions.
        #[arg(long, default_value_t = 100_000_000)]
        max_instructions: u64,
    },
    /// mkdbg incident bundles (<https://github.com/JialongWang1201/mkdbg>):
    /// read one as mkdbg does, or add a Backstep recording to one.
    Mkdbg {
        #[command(subcommand)]
        action: MkdbgAction,
    },
}

#[derive(Debug, Subcommand)]
enum MkdbgAction {
    /// What mkdbg reads in a bundle (the probe's crash summary, the
    /// timeline, the triage verdicts) and the Backstep recording it names,
    /// checked against the file.
    ///
    /// Exit status: 0 fine, 1 the attached recording is missing or not the
    /// one described, 2 not a bundle mkdbg reads.
    Show {
        /// The bundle (bundle.json), or an mkdbg incident directory.
        bundle: PathBuf,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Add a recording to a bundle: copied into `backstep/` next to it and
    /// described in the bundle's `backstep` member. Nothing mkdbg wrote
    /// changes; attaching again replaces the member.
    Attach {
        /// The bundle (bundle.json), or an mkdbg incident directory.
        bundle: PathBuf,
        /// Recording file (.bsr).
        recording: PathBuf,
    },
    /// Write a crash bundle as mkdbg's probe writes one (signal, the
    /// faulting registers, CFSR, stack), from the fault a recording ends
    /// in, with the recording attached.
    ///
    /// Exit status: 0 written, 1 no fault in the recording or it does not
    /// replay, 2 unusable input or the bundle exists.
    Export {
        /// The firmware ELF that was recorded.
        elf: PathBuf,
        /// Recording file (.bsr) that ends in a fault.
        recording: PathBuf,
        /// The bundle to write (a file, or an incident directory for its
        /// bundle.json); it must not exist yet.
        #[arg(long)]
        out: PathBuf,
        /// Give up checking the recording after this many instructions.
        #[arg(long, default_value_t = 100_000_000)]
        max_instructions: u64,
    },
    /// Check a bundle's crash dump (mkdbg's crash summary, and the probe's
    /// registers) against the replay of the recording attached to it.
    ///
    /// Exit status: 0 they agree, 1 they differ or the recording does not
    /// check out, 2 no crash dump or no recording to check.
    Check {
        /// The bundle (bundle.json), or an mkdbg incident directory.
        bundle: PathBuf,
        /// The firmware ELF that was recorded.
        elf: PathBuf,
        /// Give up checking the recording after this many instructions.
        #[arg(long, default_value_t = 100_000_000)]
        max_instructions: u64,
    },
}

fn read(path: &PathBuf) -> Result<Vec<u8>, ExitCode> {
    std::fs::read(path).map_err(|err| {
        eprintln!("backstep: cannot read {}: {err}", path.display());
        ExitCode::from(2)
    })
}

fn import(capture: &PathBuf, out_dir: &std::path::Path) -> Result<ExitCode, ExitCode> {
    let text = String::from_utf8_lossy(&read(capture)?).into_owned();
    let found = backstep_replay::text::import(&text);
    if found.is_empty() {
        eprintln!(
            "backstep: {}: no recording (BSREC BEGIN ... BSREC END) in it",
            capture.display()
        );
        return Err(ExitCode::from(2));
    }
    let unnumbered = found.iter().filter(|f| f.run.is_none()).count();
    let mut bad = 0;
    for (i, f) in found.iter().enumerate() {
        let name = match f.run {
            Some(n) => format!("run-{n}.bsr"),
            None if unnumbered == 1 => "recording.bsr".to_string(),
            None => format!("recording-{}.bsr", i + 1),
        };
        match &f.data {
            Ok(data) => {
                let path = out_dir.join(&name);
                std::fs::write(&path, data).map_err(|err| {
                    eprintln!("backstep: cannot write {}: {err}", path.display());
                    ExitCode::from(2)
                })?;
                println!("{}: {} bytes", path.display(), data.len());
            }
            Err(why) => {
                bad += 1;
                println!("{name}: {why}");
            }
        }
    }
    Ok(if bad == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn load_recording(path: &PathBuf) -> Result<backstep_replay::Recording, ExitCode> {
    let bytes = read(path)?;
    backstep_replay::parse(&bytes).map_err(|err| {
        eprintln!("backstep: {}: {err}", path.display());
        ExitCode::from(2)
    })
}

fn inspect(path: &PathBuf) -> Result<ExitCode, ExitCode> {
    let rec = load_recording(path)?;
    let target = backstep_replay::target::by_id(rec.target_id).map_or_else(
        || format!("unknown ({})", rec.target_id),
        |t| t.name.to_string(),
    );
    println!("recording {}: intact (all checksums match)", path.display());
    println!("  target          {target}");
    println!(
        "  firmware        {} bytes at {:#010x}, CRC-32 {:08X}",
        rec.image_len, rec.image_start, rec.image_crc32
    );
    println!(
        "  start           pc {:#010x}, sp {:#010x}",
        rec.snapshot.cpu.pc, rec.snapshot.cpu.sp
    );
    for r in &rec.snapshot.regions {
        println!(
            "  RAM             {} bytes at {:#010x}",
            r.bytes.len(),
            r.address
        );
    }
    let dma_loads = rec
        .events
        .iter()
        .filter(|e| rec.dma.iter().any(|&(b, s)| e.address.wrapping_sub(b) < s))
        .count();
    println!(
        "  peripheral loads {}{}",
        rec.events.len(),
        if dma_loads > 0 {
            format!(" ({dma_loads} from DMA buffers)")
        } else {
            String::new()
        }
    );
    for &(base, size) in &rec.dma {
        println!("  DMA buffer      {size} bytes at {base:#010x}");
    }
    println!("  interrupts      {}", rec.irqs.len());
    if rec.end.open {
        println!("  end             open (a reset ended the recording: no end state)");
    } else {
        println!(
            "  end             lr {:#010x}, sp {:#010x}, RAM CRC-32 {:08X}",
            rec.end.cpu.lr, rec.end.cpu.sp, rec.end.ram_crc32
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn replay(
    elf: &PathBuf,
    recording: &PathBuf,
    trace: Option<&PathBuf>,
    max_instructions: u64,
) -> Result<ExitCode, ExitCode> {
    let rec = load_recording(recording)?;
    let elf_bytes = read(elf)?;
    let elf = backstep_emu::elf::Elf::parse(elf_bytes).map_err(|err| {
        eprintln!("backstep: {}: {err}", elf.display());
        ExitCode::from(2)
    })?;
    let mut trace_file = match trace {
        Some(path) => Some(std::io::BufWriter::new(
            std::fs::File::create(path).map_err(|err| {
                eprintln!("backstep: cannot create {}: {err}", path.display());
                ExitCode::from(2)
            })?,
        )),
        None => None,
    };
    let opts = backstep_replay::Options {
        max_instructions,
        trace: trace_file.as_mut().map(|f| f as &mut dyn std::io::Write),
    };
    match backstep_replay::replay(&elf, &rec, opts) {
        Ok(report) => {
            println!(
                "replay: {} instructions on {}, {} peripheral loads and {} interrupts replayed, {} stores",
                report.instructions,
                report.target.name,
                report.loads,
                report.interrupts,
                report.stores
            );
            if report.retries > 0 {
                println!(
                    "replay: {} interrupt placements retried: their key also matched at other \
                     positions, and the first led to a divergence",
                    report.retries
                );
            }
            match report.open_end {
                None => println!(
                    "replay: end state matches the recording (registers, RAM CRC-32 {:08X})",
                    report.ram_crc32
                ),
                Some(end) => println!(
                    "replay: open end (a reset ended the recording; no end state to check): {}",
                    match end {
                        backstep_replay::OpenEnd::UnrecordedLoad { pc } => format!(
                            "every recorded event replayed, up to the next peripheral load, \
                             at {pc:#010x}, which was not recorded"
                        ),
                        backstep_replay::OpenEnd::Reset { pc } => format!(
                            "every recorded event replayed, up to the system reset the \
                             program requests at {pc:#010x}"
                        ),
                        backstep_replay::OpenEnd::Tail { pc } => format!(
                            "every recorded event replayed, then {} instructions without a \
                             peripheral load, to {pc:#010x}",
                            backstep_replay::OPEN_TAIL
                        ),
                    }
                ),
            }
            println!("replay: PASS");
            Ok(ExitCode::SUCCESS)
        }
        Err(
            err @ (backstep_replay::ReplayError::UnknownTarget(_)
            | backstep_replay::ReplayError::Elf(_)
            | backstep_replay::ReplayError::FirmwareMismatch { .. }),
        ) => {
            eprintln!("replay: {err}");
            Err(ExitCode::from(2))
        }
        Err(err) => {
            eprintln!("replay: {err}");
            println!("replay: FAIL");
            Ok(ExitCode::from(1))
        }
    }
}

fn load_elf(path: &PathBuf) -> Result<backstep_emu::elf::Elf, ExitCode> {
    let bytes = read(path)?;
    backstep_emu::elf::Elf::parse(bytes).map_err(|err| {
        eprintln!("backstep: {}: {err}", path.display());
        ExitCode::from(2)
    })
}

fn gdb(
    elf_path: &PathBuf,
    recording: &PathBuf,
    port: u16,
    stdio: bool,
    max_instructions: u64,
) -> Result<ExitCode, ExitCode> {
    let rec = load_recording(recording)?;
    let elf = load_elf(elf_path)?;
    let mut timeline =
        backstep_replay::Timeline::new(&elf, &rec, max_instructions).map_err(|err| {
            eprintln!("backstep gdb: the recording does not replay: {err}");
            ExitCode::from(1)
        })?;
    eprintln!(
        "backstep gdb: recording checked: {} instructions, {} interrupts",
        timeline.end(),
        rec.irqs.len()
    );
    let rtos = backstep_query::freertos::FreeRtos::find(&backstep_query::DebugInfo::new(&elf));
    if rtos.is_some() {
        eprintln!("backstep gdb: FreeRTOS found: its tasks are GDB's threads (info threads)");
    }
    let result = if stdio {
        backstep_gdb::Server::new(&mut timeline)
            .with_rtos(rtos)
            .serve(&mut backstep_gdb::StdioConnection::new())
    } else {
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).map_err(|err| {
            eprintln!("backstep gdb: cannot listen on 127.0.0.1:{port}: {err}");
            ExitCode::from(2)
        })?;
        eprintln!(
            "backstep gdb: waiting for GDB on 127.0.0.1:{port} (in GDB: target remote localhost:{port})"
        );
        let (stream, _) = listener.accept().map_err(|err| {
            eprintln!("backstep gdb: {err}");
            ExitCode::from(2)
        })?;
        backstep_gdb::Server::new(&mut timeline)
            .with_rtos(rtos)
            .serve(&mut backstep_gdb::TcpConnection::new(stream))
    };
    match result {
        Ok(_) => Ok(ExitCode::SUCCESS),
        Err(err) => {
            eprintln!("backstep gdb: connection: {err}");
            Err(ExitCode::from(2))
        }
    }
}

fn checked_timeline<'r>(
    elf: &backstep_emu::elf::Elf,
    rec: &'r backstep_replay::Recording,
    max_instructions: u64,
) -> Result<backstep_replay::Timeline<'r>, ExitCode> {
    backstep_replay::Timeline::new(elf, rec, max_instructions).map_err(|err| {
        eprintln!("backstep: the recording does not replay: {err}");
        ExitCode::from(1)
    })
}

fn hex_value(v: Option<u64>, size: u32) -> String {
    v.map_or_else(
        || format!("({size} bytes)"),
        |v| format!("{v:#0w$x}", w = 2 + 2 * size.min(8) as usize),
    )
}

fn print_access(a: &backstep_query::Access, size: u32) {
    println!(
        "  position {:>9}  {} by {}",
        a.position,
        if a.write { "write" } else { "read " },
        a.context
    );
    println!("                      {}", a.at);
    if a.write {
        println!(
            "                      {} -> {}",
            hex_value(a.before, size),
            hex_value(a.after, size)
        );
        if a.near_stack_pointer {
            println!(
                "                      through the stack (SP {:#010x}): the stack has grown into it (stack overflow)",
                a.sp
            );
        }
    }
}

fn why(
    elf_path: &PathBuf,
    recording: &PathBuf,
    variable: &str,
    at: Option<u64>,
    json: bool,
    max_instructions: u64,
) -> Result<ExitCode, ExitCode> {
    let rec = load_recording(recording)?;
    let elf = load_elf(elf_path)?;
    let debug = backstep_query::DebugInfo::new(&elf);
    let var = debug.variable(variable).map_err(|err| {
        eprintln!("backstep why: {err}");
        ExitCode::from(2)
    })?;
    let mut timeline = checked_timeline(&elf, &rec, max_instructions)?;
    let answer = backstep_query::why(&mut timeline, &debug, &var, at).map_err(|err| {
        eprintln!("backstep why: {err}");
        ExitCode::from(1)
    })?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&answer).unwrap_or_default()
        );
        return Ok(ExitCode::SUCCESS);
    }
    let size = answer.variable.size;
    println!(
        "{} ({}, {} bytes at {:#010x}) at position {}: {}",
        answer.variable.expression,
        answer.variable.type_name,
        size,
        answer.variable.address,
        answer.position,
        hex_value(answer.value, size)
    );
    match &answer.last_write {
        Some(w) => {
            println!("last written:");
            print_access(w, size);
        }
        None => println!("not written in the recording (the value is from before it started)"),
    }
    let plural = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    println!(
        "{} and {} in the recording up to there",
        plural(answer.writes.len(), "write"),
        plural(answer.reads, "read")
    );
    for l in &answer.lost_updates {
        println!("lost update: a write based on a stale read");
        println!("  read:");
        print_access(&l.read, size);
        println!("  overwritten writes of another context:");
        for w in &l.lost {
            print_access(w, size);
        }
        println!("  the write that overwrote them:");
        print_access(&l.write, size);
    }
    Ok(ExitCode::SUCCESS)
}

fn timeline(
    elf_path: &PathBuf,
    recording: &PathBuf,
    json: bool,
    max_instructions: u64,
) -> Result<ExitCode, ExitCode> {
    let rec = load_recording(recording)?;
    let elf = load_elf(elf_path)?;
    let debug = backstep_query::DebugInfo::new(&elf);
    let mut t = checked_timeline(&elf, &rec, max_instructions)?;
    let events = backstep_query::events(&mut t, &debug).map_err(|err| {
        eprintln!("backstep timeline: {err}");
        ExitCode::from(1)
    })?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&events).unwrap_or_default()
        );
        return Ok(ExitCode::SUCCESS);
    }
    let mut depth = 0usize;
    for e in &events {
        let indent = "  ".repeat(depth);
        let text = match &e.kind {
            backstep_query::EventKind::Start => format!("start               {}", e.at),
            backstep_query::EventKind::End => format!("end                 {}", e.at),
            backstep_query::EventKind::Entry {
                name,
                fault,
                causes,
                tail_chained,
                nested,
                ..
            } => {
                let mut how = Vec::new();
                if *fault {
                    how.push("FAULT".to_string());
                }
                if !causes.is_empty() {
                    how.push(causes.join(","));
                }
                if *tail_chained {
                    how.push("tail-chained".into());
                }
                if *nested {
                    how.push("nested".into());
                }
                let how = if how.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", how.join(", "))
                };
                depth += 1;
                match &e.previous {
                    Some(p) => format!("{indent}-> {name}{how}  at {}, after {p}", e.at),
                    None => format!("{indent}-> {name}{how}  from {}", e.at),
                }
            }
            backstep_query::EventKind::Return { name, .. } => {
                depth = depth.saturating_sub(1);
                format!("{}<- {name}", "  ".repeat(depth))
            }
        };
        println!("{:>10}  {text}", e.position);
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Info => {
            println!("backstep {}", backstep_core::VERSION);
            println!("supported targets:");
            for target in backstep_core::SUPPORTED_TARGETS {
                println!("  {:<16} {}", target.name, target.description);
            }
            ExitCode::SUCCESS
        }
        Command::Crc32 { file } => match std::fs::read(&file) {
            Ok(bytes) => {
                println!(
                    "{:08X}  {}",
                    backstep_core::crc32::crc32(&bytes),
                    file.display()
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("backstep: cannot read {}: {err}", file.display());
                ExitCode::from(2)
            }
        },
        Command::Import { capture, out_dir } => {
            import(&capture, &out_dir).unwrap_or_else(|code| code)
        }
        Command::Inspect { recording } => inspect(&recording).unwrap_or_else(|code| code),
        Command::Replay {
            elf,
            recording,
            trace,
            max_instructions,
        } => replay(&elf, &recording, trace.as_ref(), max_instructions).unwrap_or_else(|code| code),
        Command::Gdb {
            elf,
            recording,
            port,
            stdio,
            max_instructions,
        } => gdb(&elf, &recording, port, stdio, max_instructions).unwrap_or_else(|code| code),
        Command::Why {
            elf,
            recording,
            variable,
            at,
            json,
            max_instructions,
        } => {
            why(&elf, &recording, &variable, at, json, max_instructions).unwrap_or_else(|code| code)
        }
        Command::Timeline {
            elf,
            recording,
            json,
            max_instructions,
        } => timeline(&elf, &recording, json, max_instructions).unwrap_or_else(|code| code),
        Command::Mcp {
            elf,
            recording,
            max_instructions,
        } => {
            if elf.is_some() != recording.is_some() {
                eprintln!("backstep mcp: give both the firmware and the recording, or neither");
                return ExitCode::from(2);
            }
            let mut server = backstep_mcp::Server::new(elf, recording, max_instructions);
            match server.serve(std::io::stdin().lock(), std::io::stdout().lock()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("backstep mcp: {err}");
                    ExitCode::from(2)
                }
            }
        }
        Command::Mkdbg { action } => match action {
            MkdbgAction::Show { bundle, json } => mkdbg::show(&bundle, json),
            MkdbgAction::Attach { bundle, recording } => mkdbg::attach(&bundle, &recording),
            MkdbgAction::Export {
                elf,
                recording,
                out,
                max_instructions,
            } => mkdbg::export(&elf, &recording, &out, max_instructions),
            MkdbgAction::Check {
                bundle,
                elf,
                max_instructions,
            } => mkdbg::check(&bundle, &elf, max_instructions),
        }
        .unwrap_or_else(|code| code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
