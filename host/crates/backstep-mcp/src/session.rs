//! A recording opened for queries: the firmware, the recording, and the
//! [`Timeline`] that replays it (checked once when opened). The timeline
//! borrows the recording and the debug information borrows the firmware,
//! so the two are kept together in one self-referential cell.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use backstep_emu::elf::Elf;
use backstep_query::freertos::FreeRtos;
use backstep_query::{DebugInfo, Event};
use backstep_replay::{Recording, Timeline};

/// Which files a session is for, and their state when opened: a file
/// changed on disk is opened again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// The firmware, canonical.
    pub elf: PathBuf,
    /// The recording, canonical.
    pub recording: PathBuf,
    stamp: [(u64, Option<SystemTime>); 2],
}

fn stamp(path: &Path) -> Result<(u64, Option<SystemTime>), String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok((meta.len(), meta.modified().ok()))
}

impl Key {
    /// The key for these files as they are now.
    ///
    /// # Errors
    /// A file that cannot be read.
    pub fn of(elf: &Path, recording: &Path) -> Result<Key, String> {
        let canonical = |p: &Path| {
            p.canonicalize()
                .map_err(|e| format!("cannot read {}: {e}", p.display()))
        };
        let (elf, recording) = (canonical(elf)?, canonical(recording)?);
        let stamp = [stamp(&elf)?, stamp(&recording)?];
        Ok(Key {
            elf,
            recording,
            stamp,
        })
    }
}

/// The files, loaded.
pub struct Files {
    /// What they are.
    pub key: Key,
    /// The firmware.
    pub elf: Elf,
    /// The recording.
    pub rec: Recording,
}

impl Files {
    /// Read and parse both files.
    ///
    /// # Errors
    /// A file that cannot be read or parsed, as a message for the agent.
    pub fn load(key: Key) -> Result<Files, String> {
        let read =
            |p: &Path| std::fs::read(p).map_err(|e| format!("cannot read {}: {e}", p.display()));
        let elf = Elf::parse(read(&key.elf)?).map_err(|e| format!("{}: {e}", key.elf.display()))?;
        let rec = backstep_replay::parse(&read(&key.recording)?)
            .map_err(|e| format!("{}: {e}", key.recording.display()))?;
        Ok(Files { key, elf, rec })
    }
}

/// What the queries work on.
pub struct Session<'a> {
    /// The recording.
    pub rec: &'a Recording,
    /// The recording, replayed and checked.
    pub timeline: Timeline<'a>,
    /// The firmware's debug information.
    pub debug: DebugInfo<'a>,
    /// `FreeRTOS`, if the firmware has it.
    pub rtos: Option<FreeRtos>,
    /// The interrupt and fault timeline, once asked for.
    pub events: Option<Vec<Event>>,
}

self_cell::self_cell!(
    /// A session with the files it borrows.
    pub struct Loaded {
        owner: Files,
        #[not_covariant]
        dependent: Session,
    }
);

impl Loaded {
    /// Replay and check the recording.
    ///
    /// # Errors
    /// If it does not replay exactly, as a message for the agent.
    pub fn open(files: Files, max_instructions: u64) -> Result<Loaded, String> {
        Loaded::try_new(files, |f| {
            let timeline = Timeline::new(&f.elf, &f.rec, max_instructions)
                .map_err(|e| format!("the recording does not replay on this firmware: {e}"))?;
            let debug = DebugInfo::new(&f.elf);
            let rtos = FreeRtos::find(&debug);
            Ok(Session {
                rec: &f.rec,
                timeline,
                debug,
                rtos,
                events: None,
            })
        })
    }

    /// The files' key.
    #[must_use]
    pub fn key(&self) -> &Key {
        &self.borrow_owner().key
    }
}
