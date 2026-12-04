//! Long-lived tracked processes (Phase 3 proc management). Each
//! proc is spawned through the same shell selection as exec.rs,
//! registered in a table, and streamed to the requesting client.
//! A waiter task owns the child, forwards stdout/stderr, honours
//! kill requests and the (optional) timeout, then marks the entry
//! exited. Entries stay in the table after exit so proc_list can
//! report them until the device restarts.
//!
//! Long-job supervision (SPEC_LONG_JOBS.md): every output line is
//! also retained in a per-proc ring buffer (newest 2000 lines AND
//! at most 512 KB, drop-oldest) so a client that disconnects
//! mid-job can recover the record via proc_tail; entries carry
//! started_at / last_output_at / exit_code for stuck detection;
//! stdin is piped so proc_write can feed interactive procs.
//!
//! EOF-gating invariant: a proc entry is NOT marked exited and
//! ProcDone is NOT sent until BOTH pipe readers have reached EOF
//! and flushed everything they read into the ring buffer. The
//! waiter task awaits the readers' JoinHandles after the child
//! exits / is killed / times out, before finalizing the entry.
//! This guarantees that once a proc reports exited, its retained
//! tail is complete, and no ProcOutput frame arrives after
//! ProcDone.
//!
//! Tree termination (SPEC_PROCKILL.md): killing only the spawned
//! root (`Child::kill`) leaves descendants alive: they keep
//! working and keep the stdout/stderr pipes open, so the EOF gate
//! above cannot close and the proc lingers until the tree happens
//! to finish on its own. Every spawned proc is therefore placed
//! in a killable tree container at spawn time (see TreeControl):
//! a Windows Job Object with JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
//! or its own Unix process group. Kill and timeout both terminate
//! the whole container, and ProcRegistry::kill does not report
//! success until the tree is verified dead (waiter done flag,
//! which the EOF gate makes imply every pipe holder is gone, plus
//! on Unix an empty process group) or KILL_VERIFY_DEADLINE
//! passes, in which case it reports failure.

use crate::protocol::{Msg, ProcEntry};
use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, oneshot, Mutex};

pub const RING_MAX_LINES: usize = 2000;
pub const RING_MAX_BYTES: usize = 512 * 1024;

/// Bounded line retention: newest `max_lines` lines and at most
/// `max_bytes` retained bytes, drop-oldest. Byte count is tracked
/// incrementally (sum of retained line lengths); no unbounded
/// growth. Factored out of ProcSlot so the cap logic is directly
/// unit-testable.
#[derive(Default)]
pub struct RingBuffer {
    lines: VecDeque<String>,
    bytes: usize,
    max_lines: usize,
    max_bytes: usize,
}

impl RingBuffer {
    pub fn new(max_lines: usize, max_bytes: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            max_lines,
            max_bytes,
        }
    }

    pub fn push(&mut self, line: String) {
        self.bytes += line.len();
        self.lines.push_back(line);
        while self.lines.len() > self.max_lines || self.bytes > self.max_bytes {
            match self.lines.pop_front() {
                Some(old) => self.bytes -= old.len(),
                None => break,
            }
        }
    }

    /// The newest `max` retained lines, oldest first.
    pub fn tail(&self, max: usize) -> Vec<String> {
        let skip = self.lines.len().saturating_sub(max);
        self.lines.iter().skip(skip).cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

/// Snapshot of one proc's retained tail (procs::tail result).
pub struct TailInfo {
    pub status: String, // "running" | "exited"
    pub exit_code: Option<i32>,
    pub started_at: u64,
    pub last_output_at: Option<u64>,
    pub timed_out: bool,
    pub lines: Vec<String>,
}

/// How long ProcRegistry::kill waits for the tree to be verified
/// dead before reporting failure instead of success
/// (SPEC_PROCKILL requirement 2: success only on verified death,
/// or a short bounded deadline, after which the kill reports a
/// distinct failure via ok=false).
pub const KILL_VERIFY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Platform handle to the spawned proc's whole tree, created at
/// spawn time so a later kill can terminate every descendant,
/// not just the root. Immutable after spawn: the waiter (kill and
/// timeout branches) and the kill verifier read it through the
/// shared ProcSlot.
#[cfg(windows)]
struct TreeControl {
    /// Job Object handle (raw value so the slot stays Send/Sync
    /// without holding the windows HANDLE wrapper across tasks).
    /// The job is created with JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    /// and the child is assigned immediately after spawn; the
    /// handle is kept for the slot's lifetime and never closed
    /// early, because closing the last handle would kill the job.
    job: Option<isize>,
}

#[cfg(unix)]
struct TreeControl {
    /// Process group id of the spawned child. The child is
    /// spawned with process_group(0), so pgid == child pid and
    /// every descendant that does not setsid itself into a new
    /// group stays in it.
    pgid: Option<i32>,
}

#[cfg(not(any(windows, unix)))]
struct TreeControl;

impl TreeControl {
    /// Terminate the whole tree, promptly. Best-effort: callers
    /// still `Child::kill` the root afterwards as a fallback for
    /// the case where container setup failed at spawn.
    fn terminate(&self) {
        #[cfg(windows)]
        {
            if let Some(job) = self.job {
                unsafe {
                    use windows::Win32::Foundation::HANDLE;
                    use windows::Win32::System::JobObjects::TerminateJobObject;
                    let _ = TerminateJobObject(HANDLE(job as *mut std::ffi::c_void), 1);
                }
            }
        }
        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid {
                // Negative-pid kill semantics via killpg: SIGKILL
                // to every process in the group, root included.
                unsafe {
                    libc::killpg(pgid, libc::SIGKILL);
                }
            }
        }
    }

    /// Unix only: true when no process remains in the group
    /// (killpg(pgid, 0) fails with ESRCH). A zombie still counts
    /// as present until reaped; orphaned descendants are
    /// reparented to init, which reaps them, so a killed tree
    /// reaches ESRCH promptly.
    #[cfg(unix)]
    fn group_gone(&self) -> bool {
        match self.pgid {
            None => true,
            Some(pgid) => {
                let rc = unsafe { libc::killpg(pgid, 0) };
                if rc == 0 {
                    false
                } else {
                    std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                }
            }
        }
    }
}

/// Create the Windows Job Object for a freshly spawned child and
/// assign the child to it. Returns the raw job handle value, or
/// None if any step fails (the proc then degrades to the old
/// root-only kill behaviour rather than failing to start).
#[cfg(windows)]
fn create_job_for_child(child: &tokio::process::Child) -> Option<isize> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, SetInformationJobObject,
        JobObjectExtendedLimitInformation, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    unsafe {
        let job = CreateJobObjectW(None, None).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
        .is_err()
        {
            return None;
        }
        let proc_handle = HANDLE(child.raw_handle()?);
        if AssignProcessToJobObject(job, proc_handle).is_err() {
            return None;
        }
        Some(job.0 as isize)
    }
}

struct ProcSlot {
    cmd: String,
    started_at: u64,
    done: Mutex<(bool, Option<i32>, bool)>, // (exited, exit_code, timed_out)
    kill_tx: Mutex<Option<oneshot::Sender<()>>>,
    stdin: Mutex<Option<ChildStdin>>,
    ring: Mutex<RingBuffer>,
    last_output_at: Mutex<Option<u64>>,
    reader_handles: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    tree: TreeControl,
}

#[derive(Default)]
pub struct ProcRegistry {
    slots: Mutex<HashMap<String, Arc<ProcSlot>>>,
}

fn now_ms_u64() -> u64 {
    crate::now_ms() as u64
}

fn send(out: &mpsc::UnboundedSender<String>, msg: &Msg) {
    if let Ok(text) = serde_json::to_string(msg) {
        let _ = out.send(text);
    }
}

fn spawn_pipe_reader<R>(
    pipe: R,
    stream_name: &'static str,
    out: mpsc::UnboundedSender<String>,
    id: String,
    proc_id: String,
    slot: Arc<ProcSlot>,
) -> tokio::task::JoinHandle<()>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(pipe).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            // Retain for proc_tail replay + stuck detection, in
            // addition to the live ProcOutput forward below.
            slot.ring.lock().await.push(line.clone());
            *slot.last_output_at.lock().await = Some(now_ms_u64());
            send(
                &out,
                &Msg::ProcOutput {
                    id: id.clone(),
                    proc_id: proc_id.clone(),
                    stream: stream_name.to_string(),
                    data: line + "\n",
                },
            );
        }
    })
}

impl ProcRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Spawn `cmd`, register it, stream output to `out` tagged with
    /// request `id`. Returns the new proc_id (or an error string).
    pub async fn start(
        self: &Arc<Self>,
        id: String,
        cmd: String,
        cwd: Option<String>,
        timeout_s: u64,
        out: mpsc::UnboundedSender<String>,
    ) -> Result<String, String> {
        let proc_id = crate::new_id("proc");
        let mut builder = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.arg("/C").arg(&cmd);
            c
        } else {
            let mut c = Command::new("sh");
            c.arg("-c").arg(&cmd);
            c
        };
        builder
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false);
        crate::spawn::no_window(&mut builder);
        // Unix: the child leads its own process group so the
        // whole tree can be SIGKILLed by pgid (TreeControl).
        #[cfg(unix)]
        builder.process_group(0);
        if let Some(dir) = &cwd {
            builder.current_dir(dir);
        }
        let mut child = builder
            .spawn()
            .map_err(|e| format!("spawn failed: {e}"))?;
        // Tree container, set up immediately after spawn, before
        // the child can fork descendants that would escape it.
        #[cfg(windows)]
        let tree = TreeControl {
            job: create_job_for_child(&child),
        };
        #[cfg(unix)]
        let tree = TreeControl {
            // process_group(0) above makes the child's pid its pgid.
            pgid: child.id().map(|pid| pid as i32),
        };
        #[cfg(not(any(windows, unix)))]
        let tree = TreeControl;
        let (kill_tx, kill_rx) = oneshot::channel::<()>();
        let slot = Arc::new(ProcSlot {
            cmd: cmd.clone(),
            started_at: now_ms_u64(),
            done: Mutex::new((false, None, false)),
            kill_tx: Mutex::new(Some(kill_tx)),
            stdin: Mutex::new(child.stdin.take()),
            ring: Mutex::new(RingBuffer::new(RING_MAX_LINES, RING_MAX_BYTES)),
            last_output_at: Mutex::new(None),
            reader_handles: Mutex::new(Vec::new()),
            tree,
        });
        self.slots
            .lock()
            .await
            .insert(proc_id.clone(), slot.clone());
        // Reader tasks forward output lines as ProcOutput frames
        // and retain them in the ring buffer. Their handles are
        // stored in the slot BEFORE the waiter is spawned so the
        // waiter can await EOF drain before finalizing (see the
        // EOF-gating invariant in the module docs).
        let mut reader_handles = Vec::new();
        if let Some(pipe) = child.stdout.take() {
            reader_handles.push(spawn_pipe_reader(pipe, "stdout", out.clone(), id.clone(), proc_id.clone(), slot.clone()));
        }
        if let Some(pipe) = child.stderr.take() {
            reader_handles.push(spawn_pipe_reader(pipe, "stderr", out.clone(), id.clone(), proc_id.clone(), slot.clone()));
        }
        *slot.reader_handles.lock().await = reader_handles;
        // Waiter: owns the child; exit, kill, or timeout ends it.
        // Handlers run after the select futures are dropped, so
        // they may borrow the child again to kill/wait it.
        let slot_w = slot.clone();
        let pid_w = proc_id.clone();
        tokio::spawn(async move {
            let mut kill_rx = kill_rx;
            let (exit_code, timed_out) = tokio::select! {
                r = child.wait() => (r.ok().and_then(|s| s.code()), false),
                _ = &mut kill_rx => {
                    // Tree termination, not just the root: kill
                    // the Job Object / process group first, then
                    // the root as a fallback (SPEC_PROCKILL).
                    slot_w.tree.terminate();
                    let _ = child.kill().await;
                    (child.wait().await.ok().and_then(|s| s.code()), false)
                }
                _ = tokio::time::sleep(std::time::Duration::from_secs(timeout_s)), if timeout_s > 0 => {
                    // Same tree-termination path as kill: a timed
                    // out proc must not leave its tree behind.
                    slot_w.tree.terminate();
                    let _ = child.kill().await;
                    (child.wait().await.ok().and_then(|s| s.code()), true)
                }
            };
            // EOF gate: the child has exited / been killed, so its
            // pipes are closed; await both pipe readers reaching
            // EOF and flushing into the ring buffer before marking
            // exited or sending ProcDone. A panicked reader must
            // not hang the waiter, so join errors are ignored.
            let handles = std::mem::take(&mut *slot_w.reader_handles.lock().await);
            for handle in handles {
                let _ = handle.await;
            }
            *slot_w.done.lock().await = (true, exit_code, timed_out);
            *slot_w.kill_tx.lock().await = None;
            // Close stdin so nothing can write to a dead proc and
            // any child blocked on stdin EOF semantics is released.
            *slot_w.stdin.lock().await = None;
            send(
                &out,
                &Msg::ProcDone {
                    id,
                    proc_id: pid_w,
                    exit_code,
                    timed_out,
                },
            );
        });
        Ok(proc_id)
    }

    pub async fn list(&self) -> Vec<ProcEntry> {
        let slots = self.slots.lock().await;
        let mut out = Vec::new();
        for (pid, slot) in slots.iter() {
            let (done, code, timed_out) = *slot.done.lock().await;
            out.push(ProcEntry {
                proc_id: pid.clone(),
                cmd: slot.cmd.clone(),
                status: if done { "exited".into() } else { "running".into() },
                exit_code: if done { code } else { None },
                started_at: slot.started_at,
                last_output_at: *slot.last_output_at.lock().await,
                timed_out,
            });
        }
        out.sort_by(|a, b| a.proc_id.cmp(&b.proc_id));
        out
    }

    /// Retained tail for `proc_id`: status, exit code, timestamps
    /// and the newest `max_lines` retained lines. None if the
    /// device has no entry for proc_id.
    pub async fn tail(&self, proc_id: &str, max_lines: u32) -> Option<TailInfo> {
        let slot = {
            let slots = self.slots.lock().await;
            slots.get(proc_id).cloned()
        }?;
        let (done, code, timed_out) = *slot.done.lock().await;
        let last_output_at = *slot.last_output_at.lock().await;
        let lines = slot.ring.lock().await.tail(max_lines as usize);
        Some(TailInfo {
            status: if done { "exited".into() } else { "running".into() },
            exit_code: if done { code } else { None },
            started_at: slot.started_at,
            last_output_at,
            timed_out,
            lines,
        })
    }

    /// Write `data` to the proc's stdin and flush. Returns the
    /// byte count written; errors if the proc is unknown or has
    /// already exited / its stdin is closed.
    pub async fn write(&self, proc_id: &str, data: &str) -> Result<usize, String> {
        let slot = {
            let slots = self.slots.lock().await;
            slots.get(proc_id).cloned()
        }
        .ok_or_else(|| format!("unknown proc: {proc_id}"))?;
        if slot.done.lock().await.0 {
            return Err(format!("proc already exited: {proc_id}"));
        }
        let mut stdin_guard = slot.stdin.lock().await;
        let stdin = stdin_guard
            .as_mut()
            .ok_or_else(|| format!("proc stdin closed: {proc_id}"))?;
        stdin
            .write_all(data.as_bytes())
            .await
            .map_err(|e| format!("stdin write failed: {e}"))?;
        stdin
            .flush()
            .await
            .map_err(|e| format!("stdin flush failed: {e}"))?;
        Ok(data.len())
    }

    /// Kill the proc's whole tree and report success only once
    /// the tree is verified dead (SPEC_PROCKILL requirement 2).
    ///
    /// Verification: the waiter's done flag is set only after the
    /// EOF gate drains, which requires every descendant holding
    /// the stdout/stderr pipes to be dead; on Unix the process
    /// group must additionally be gone (killpg(pgid, 0) -> ESRCH),
    /// which also covers descendants that closed the pipes but
    /// kept running. If verification does not complete within
    /// KILL_VERIFY_DEADLINE (5s), returns false: the caller must
    /// not tell the user the kill succeeded. A proc that already
    /// exited on its own returns false and keeps its real exit
    /// code (requirement 4).
    pub async fn kill(&self, proc_id: &str) -> bool {
        let slot = {
            let slots = self.slots.lock().await;
            slots.get(proc_id).cloned()
        };
        let Some(slot) = slot else { return false };
        if slot.done.lock().await.0 {
            return false;
        }
        let tx = slot.kill_tx.lock().await.take();
        match tx {
            Some(tx) => {
                let _ = tx.send(());
            }
            None => return false,
        }
        let deadline = std::time::Instant::now() + KILL_VERIFY_DEADLINE;
        loop {
            if slot.done.lock().await.0 {
                #[cfg(unix)]
                if slot.tree.group_gone() {
                    return true;
                }
                #[cfg(not(unix))]
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ProcRegistry, RingBuffer, RING_MAX_BYTES, RING_MAX_LINES};

    #[test]
    fn ring_line_cap_drop_oldest_boundary() {
        let mut ring = RingBuffer::new(RING_MAX_LINES, RING_MAX_BYTES);
        for n in 1..=2500 {
            ring.push(n.to_string());
        }
        assert_eq!(ring.len(), 2000);
        let all = ring.tail(usize::MAX);
        assert_eq!(all.len(), 2000);
        assert_eq!(all.first().map(|s| s.as_str()), Some("501"));
        assert_eq!(all.last().map(|s| s.as_str()), Some("2500"));
        // tail(n) returns the newest n, oldest first.
        let last3 = ring.tail(3);
        assert_eq!(last3, vec!["2498".to_string(), "2499".into(), "2500".into()]);
    }

    #[test]
    fn ring_byte_cap_bounds_retention() {
        let mut ring = RingBuffer::new(RING_MAX_LINES, RING_MAX_BYTES);
        let line = "x".repeat(1024);
        for _ in 0..600 {
            ring.push(line.clone());
        }
        assert!(ring.bytes() <= RING_MAX_BYTES, "bytes={}", ring.bytes());
        // 600 KiB pushed through a 512 KiB cap of 1 KiB lines:
        // exactly 512 lines survive.
        assert_eq!(ring.len(), 512);
        assert_eq!(ring.bytes(), RING_MAX_BYTES);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn exited_tail_is_complete_after_fast_high_volume_proc() {
        // Invariant: once a proc reports exited, its retained tail
        // is complete. Before the EOF-gating fix this was racy:
        // the waiter marked exited as soon as child.wait()
        // resolved, while the pipe readers were still draining.
        let registry = ProcRegistry::new();
        let (tx, mut _rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        for _ in 0..5 {
            let proc_id = registry
                .start(
                    "test-req".to_string(),
                    "seq 1 2500".to_string(),
                    None,
                    0,
                    tx.clone(),
                )
                .await
                .expect("proc start");
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_secs(15);
            let tail = loop {
                let t = registry
                    .tail(&proc_id, 5000)
                    .await
                    .expect("tail for known proc");
                if t.status == "exited" {
                    break t;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "proc {proc_id} did not exit within 15s"
                );
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            };
            assert_eq!(tail.lines.len(), 2000);
            assert_eq!(tail.lines.first().map(|s| s.as_str()), Some("501"));
            assert_eq!(tail.lines.last().map(|s| s.as_str()), Some("2500"));
        }
    }

    #[tokio::test]
    async fn kill_after_natural_exit_returns_false_and_keeps_exit_code() {
        // SPEC_PROCKILL requirement 4: a proc that finished on
        // its own before the kill lands is not a kill: kill()
        // returns false and the real exit code is preserved.
        let registry = ProcRegistry::new();
        let (tx, mut _rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let proc_id = registry
            .start(
                "test-req".to_string(),
                "echo natural-done; exit 7".to_string(),
                None,
                0,
                tx.clone(),
            )
            .await
            .expect("proc start");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let tail = loop {
            let t = registry.tail(&proc_id, 50).await.expect("tail");
            if t.status == "exited" {
                break t;
            }
            assert!(std::time::Instant::now() < deadline, "proc did not exit");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        assert_eq!(tail.exit_code, Some(7));
        assert!(!registry.kill(&proc_id).await, "kill of exited proc must be false");
        let tail2 = registry.tail(&proc_id, 50).await.expect("tail");
        assert_eq!(tail2.exit_code, Some(7), "real exit code must survive the kill call");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn kill_terminates_whole_process_group() {
        // SPEC_PROCKILL criteria 1-2 at unit level: root sh spawns
        // a background grandchild sh that ticks forever; both are
        // in the root's process group. kill() must report success
        // only with the group actually gone and output frozen.
        let registry = ProcRegistry::new();
        let (tx, mut _rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let cmd = "sh -c 'while true; do echo nested-tick; sleep 0.5; done' & wait".to_string();
        let proc_id = registry
            .start("test-req".to_string(), cmd, None, 0, tx.clone())
            .await
            .expect("proc start");
        // Wait for at least two grandchild ticks.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let t = registry.tail(&proc_id, 50).await.expect("tail");
            if t.lines.iter().filter(|l| *l == "nested-tick").count() >= 2 {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no ticks from grandchild");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let pgid = {
            let slots = registry.slots.lock().await;
            slots.get(&proc_id).expect("slot").tree.pgid
        };
        assert!(pgid.is_some(), "unix spawn must record a pgid");
        let started = std::time::Instant::now();
        assert!(registry.kill(&proc_id).await, "kill must verify death and return true");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "verified kill took {:?}",
            started.elapsed()
        );
        let tail = registry.tail(&proc_id, 50).await.expect("tail");
        assert_eq!(tail.status, "exited");
        // Group is gone (ESRCH), not just the root.
        let slot_check = {
            let slots = registry.slots.lock().await;
            slots.get(&proc_id).expect("slot").tree.group_gone()
        };
        assert!(slot_check, "process group must be gone after verified kill");
        // Output frozen: no new ticks after the kill.
        let ticks_at_kill = tail.lines.iter().filter(|l| *l == "nested-tick").count();
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        let tail2 = registry.tail(&proc_id, 50).await.expect("tail");
        assert_eq!(
            tail2.lines.iter().filter(|l| *l == "nested-tick").count(),
            ticks_at_kill,
            "grandchild produced output after the kill"
        );
        assert_eq!(tail2.last_output_at, tail.last_output_at);
    }

    #[test]
    fn ring_byte_cap_drop_oldest_order() {
        let mut ring = RingBuffer::new(2000, 10);
        ring.push("aaaa".to_string()); // 4 bytes
        ring.push("bbbb".to_string()); // 8 total
        ring.push("cccc".to_string()); // 12 > 10 -> drop "aaaa"
        assert_eq!(ring.tail(usize::MAX), vec!["bbbb".to_string(), "cccc".into()]);
        assert_eq!(ring.bytes(), 8);
    }
}
