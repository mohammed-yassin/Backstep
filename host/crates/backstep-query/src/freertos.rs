//! FreeRTOS's tasks, read from the replayed memory (M8): what GDB shows
//! as threads.
//!
//! The kernel keeps every task's control block (TCB) in one of its lists:
//! the ready lists (one per priority), the two delayed lists, the
//! pending-ready list, the suspended list and the list of tasks waiting
//! to be deleted. `pxCurrentTCB` is the running task. A task that is not
//! running has its registers on its own stack, where the Cortex-M4F
//! port's PendSV handler left them (`portable/GCC/ARM_CM4F/port.c`):
//! r4-r11 and EXC_RETURN at the TCB's `pxTopOfStack`, then S16-S31 if
//! EXC_RETURN says the task had a floating-point context, then the frame
//! the hardware stacked.
//!
//! Layouts come from the program's DWARF (`TCB_t`, `List_t`,
//! `ListItem_t`), so they follow the kernel's configuration.

use crate::debug::DebugInfo;

/// A task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// Address of its TCB (its identity).
    pub tcb: u32,
    /// `uxTCBNumber`, unique per task created (with
    /// `configUSE_TRACE_FACILITY`; else 0): GDB's thread id.
    pub number: u32,
    /// `pcTaskName`.
    pub name: String,
    /// Which list it is in: "running", "ready", "blocked", "suspended" or
    /// "deleted".
    pub state: &'static str,
}

/// Where FreeRTOS's state is in a program.
#[derive(Debug, Clone)]
pub struct FreeRtos {
    current_tcb: u32,
    /// (address of a `List_t`, the state of the tasks in it).
    lists: Vec<(u32, &'static str)>,
    name_offset: u32,
    name_len: u32,
    list_end_offset: u32,
    item_next: u32,
    item_owner: u32,
    /// `TCB_t.xEventListItem.pxContainer`: a task in the suspended list
    /// that waits on a queue or semaphore forever is blocked.
    event_container: Option<u32>,
    number_offset: Option<u32>,
}

/// Registers of a task, in GDB's order: r0-r15, then xPSR.
pub type Registers = [u32; 17];

impl FreeRtos {
    /// FreeRTOS in this program, if it has one (and debug information).
    #[must_use]
    pub fn find(debug: &DebugInfo<'_>) -> Option<Self> {
        let address = |name: &str| debug.variable(name).ok().map(|v| v.address);
        let current_tcb = address("pxCurrentTCB")?;
        let ready = debug.variable("pxReadyTasksLists").ok()?;
        let (_, list_size) = debug.member("List_t", "").ok()?;
        let mut lists: Vec<(u32, &'static str)> = (0..ready.size / list_size)
            .map(|i| (ready.address + i * list_size, "ready"))
            .collect();
        for (name, state) in [
            ("xDelayedTaskList1", "blocked"),
            ("xDelayedTaskList2", "blocked"),
            ("xPendingReadyList", "ready"),
            ("xSuspendedTaskList", "suspended"),
            ("xTasksWaitingTermination", "deleted"),
        ] {
            if let Some(a) = address(name) {
                lists.push((a, state));
            }
        }
        let (name_offset, name_len) = debug.member("TCB_t", ".pcTaskName").ok()?;
        Some(FreeRtos {
            current_tcb,
            lists,
            name_offset,
            name_len,
            list_end_offset: debug.member("List_t", ".xListEnd").ok()?.0,
            item_next: debug.member("ListItem_t", ".pxNext").ok()?.0,
            item_owner: debug.member("ListItem_t", ".pvOwner").ok()?.0,
            event_container: debug
                .member("TCB_t", ".xEventListItem.pxContainer")
                .ok()
                .map(|m| m.0),
            number_offset: debug.member("TCB_t", ".uxTCBNumber").ok().map(|m| m.0),
        })
    }

    /// The running task's TCB (0 before the scheduler starts).
    pub fn current(&self, read: &dyn Fn(u32) -> Option<u32>) -> u32 {
        read(self.current_tcb).unwrap_or(0)
    }

    /// Every task in the kernel's lists, the running one first.
    pub fn tasks(&self, read: &dyn Fn(u32) -> Option<u32>) -> Vec<Task> {
        let current = self.current(read);
        let mut out: Vec<Task> = Vec::new();
        for &(list, state) in &self.lists {
            let end = list + self.list_end_offset;
            let mut item = read(end + self.item_next).unwrap_or(end);
            // A list is circular through its end marker; a damaged one
            // must not hang the debugger.
            for _ in 0..256 {
                if item == end || item == 0 {
                    break;
                }
                let Some(tcb) = read(item + self.item_owner) else {
                    break;
                };
                if tcb != 0 && !out.iter().any(|t| t.tcb == tcb) {
                    let waiting = self
                        .event_container
                        .and_then(|o| read(tcb + o))
                        .is_some_and(|c| c != 0);
                    out.push(Task {
                        tcb,
                        number: self.number(tcb, read),
                        name: self.name(tcb, read),
                        state: match (tcb == current, state) {
                            (true, _) => "running",
                            (false, "suspended") if waiting => "blocked",
                            _ => state,
                        },
                    });
                }
                item = read(item + self.item_next).unwrap_or(end);
            }
        }
        if current != 0 && !out.iter().any(|t| t.tcb == current) {
            out.push(Task {
                tcb: current,
                number: self.number(current, read),
                name: self.name(current, read),
                state: "running",
            });
        }
        out.sort_by_key(|t| t.tcb != current);
        out
    }

    fn number(&self, tcb: u32, read: &dyn Fn(u32) -> Option<u32>) -> u32 {
        self.number_offset.and_then(|o| read(tcb + o)).unwrap_or(0)
    }

    /// The name of the task whose TCB is `tcb`.
    pub fn task_name(&self, tcb: u32, read: &dyn Fn(u32) -> Option<u32>) -> String {
        self.name(tcb, read)
    }

    fn name(&self, tcb: u32, read: &dyn Fn(u32) -> Option<u32>) -> String {
        let mut bytes = Vec::new();
        for i in 0..self.name_len.div_ceil(4) {
            let w = read(tcb + self.name_offset + 4 * i).unwrap_or(0);
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        bytes.truncate(self.name_len as usize);
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    }

    /// The registers of a task that is not running, from its stack.
    pub fn saved_registers(
        &self,
        tcb: u32,
        read: &dyn Fn(u32) -> Option<u32>,
    ) -> Option<Registers> {
        let top = read(tcb)?;
        let mut r = [0u32; 17];
        for i in 0..8 {
            r[4 + i] = read(top + 4 * i as u32)?;
        }
        let exc_return = read(top + 32)?;
        let fp = exc_return & 0x10 == 0;
        let frame = top + 36 + if fp { 64 } else { 0 };
        for (i, reg) in [0usize, 1, 2, 3, 12, 14, 15, 16].into_iter().enumerate() {
            r[reg] = read(frame + 4 * i as u32)?;
        }
        let xpsr = r[16];
        r[13] = frame + if fp { 0x68 } else { 0x20 } + if xpsr & (1 << 9) != 0 { 4 } else { 0 };
        r[16] = xpsr & !(1 << 9);
        Some(r)
    }
}
