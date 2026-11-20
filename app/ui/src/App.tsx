import { useEffect, useRef, useState } from "react";
import markUrl from "./assets/mark.webp";

// Device events, mirrored from link-core's DeviceEvent
// (serde tag "kind", snake_case).
type DeviceEvent =
  | { kind: "connected" }
  | { kind: "disconnected" }
  | { kind: "exec_started"; id: string; cmd: string }
  | { kind: "exec_output"; id: string; stream: string; data: string }
  | { kind: "exec_done"; id: string; exit_code: number | null; timed_out: boolean }
  | { kind: "refused"; id: string | null; reason: string }
  | { kind: "paused_changed"; paused: boolean }
  | { kind: "file_op"; action: string; detail: string }
  | {
      kind: "approval_requested";
      approval_id: string;
      request_id: string;
      capability: string;
      detail: string;
    }
  | { kind: "approval_resolved"; approval_id: string; decision: string }
  | { kind: "pairing_code"; code: string };

interface PendingApproval {
  approval_id: string;
  request_id: string;
  capability: string;
  detail: string;
}

type TierValue = "allow" | "ask" | "never";

type TiersState = Record<string, TierValue>;

interface ExpiredApproval {
  approval_id: string;
  capability: string;
  detail: string;
  time: string;
}

const CANONICAL_TIERS: [string, string][] = [
  ["exec", "EXEC"],
  ["file_read", "FILE READ"],
  ["file_write", "FILE WRITE"],
  ["gui", "GUI"],
];

function tierLabel(capability: string): string {
  const known = CANONICAL_TIERS.find(([cap]) => cap === capability);
  if (known) return known[1];
  return capability.toUpperCase().replace(/_/g, " ");
}

function orderedTierCaps(tiers: TiersState): string[] {
  const canonical = CANONICAL_TIERS.map(([cap]) => cap).filter((cap) => cap in tiers);
  const extras = Object.keys(tiers).filter(
    (cap) => !CANONICAL_TIERS.some(([known]) => known === cap)
  );
  return [...canonical, ...extras];
}

function TierSeg({
  capability,
  tiers,
  inTauri,
  onUpdate,
  className,
}: {
  capability: string;
  tiers: TiersState;
  inTauri: boolean;
  onUpdate: (capability: string, tier: TierValue) => void;
  className?: string;
}) {
  const label = tierLabel(capability);
  const value = tiers[capability] ?? "ask";
  return (
    <span
      className={className ? `seg ${className}` : "seg"}
      role="group"
      aria-label={`${label} tier`}
    >
      {(["allow", "ask", "never"] as TierValue[]).map((t) => (
        <button
          key={t}
          className={value === t ? "active" : ""}
          disabled={!inTauri}
          onClick={() => onUpdate(capability, t)}
        >
          {t.toUpperCase()}
        </button>
      ))}
    </span>
  );
}

function TierRows({
  tiers,
  inTauri,
  onUpdate,
  variant,
}: {
  tiers: TiersState;
  inTauri: boolean;
  onUpdate: (capability: string, tier: TierValue) => void;
  variant: "lcd" | "panel";
}) {
  const caps = orderedTierCaps(tiers);
  if (variant === "lcd") {
    return (
      <>
        {caps.map((cap) => (
          <div className="vrow" key={cap}>
            <span>
              {tierLabel(cap)} — {(tiers[cap] ?? "ask").toUpperCase()}
            </span>
            <TierSeg
              capability={cap}
              tiers={tiers}
              inTauri={inTauri}
              onUpdate={onUpdate}
              className="lcd-seg"
            />
          </div>
        ))}
      </>
    );
  }
  return (
    <>
      {caps.map((cap) => (
        <div className="tier-row" key={cap}>
          <div className="tier-head">
            <span className="k">{tierLabel(cap)}</span>
            <span className="v">{(tiers[cap] ?? "ask").toUpperCase()}</span>
          </div>
          <TierSeg capability={cap} tiers={tiers} inTauri={inTauri} onUpdate={onUpdate} />
        </div>
      ))}
    </>
  );
}

interface LinkState {
  connected: boolean;
  paused: boolean;
  device_name: string;
  link_id: string;
}

interface Job {
  id: string;
  cmd: string;
  lines: string[];
  startedAt: number;
  done: boolean;
  exitCode: number | null;
  timedOut: boolean;
}

interface RecordEntry {
  time: string;
  text: string;
  tone: "plain" | "error" | "accent";
}

function clock(): string {
  return new Date().toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
}

export default function App() {
  const [inTauri, setInTauri] = useState(false);
  const [connected, setConnected] = useState(false);
  const [paused, setPaused] = useState(false);
  const [deviceName, setDeviceName] = useState("THIS PC");
  const [job, setJob] = useState<Job | null>(null);
  const [approvals, setApprovals] = useState<PendingApproval[]>([]);
  const [expired, setExpired] = useState<ExpiredApproval[]>([]);
  const [tiers, setTiers] = useState<TiersState>({
    exec: "ask",
    file_read: "allow",
    file_write: "ask",
    gui: "ask",
  });
  const [pairingCode, setPairingCode] = useState<string | null>(null);
  const [linkId, setLinkId] = useState<string>("");
  const [record, setRecord] = useState<RecordEntry[]>([]);
  const [uptimeBase, setUptimeBase] = useState<number | null>(null);
  const [view, setView] = useState<"chat" | "devices" | "log" | "tiers">("chat");
  const [, setTick] = useState(0);
  const jobRef = useRef<Job | null>(null);
  jobRef.current = job;
  const approvalsRef = useRef<PendingApproval[]>([]);
  approvalsRef.current = approvals;
  const expiredRef = useRef<ExpiredApproval[]>([]);
  expiredRef.current = expired;
  const decidedLocallyRef = useRef<Set<string>>(new Set());
  const chatHostRef = useRef<HTMLDivElement | null>(null);

  const pushExpired = (entry: ExpiredApproval) =>
    setExpired((prev) =>
      prev.some((e) => e.approval_id === entry.approval_id)
        ? prev
        : [entry, ...prev].slice(0, 3)
    );

  // Keep the native chat pane glued to the center panel's rect.
  useEffect(() => {
    if (!inTauri || !chatHostRef.current) return;
    const host = chatHostRef.current;
    let raf = 0;
    let retries = 0;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    const report = async () => {
      if (view !== "chat") return; // pane hidden while another view shows
      const r = host.getBoundingClientRect();
      try {
        const { invoke } = await import("@tauri-apps/api/core");
        await invoke("chat_set_bounds", {
          x: r.x,
          y: r.y,
          width: r.width,
          height: r.height,
        });
        retries = 0;
      } catch {
        // First creation can race window realization; retry for a
        // full minute, then leave the panel note visible.
        if (retries < 60) {
          retries += 1;
          retryTimer = setTimeout(report, 1000);
        }
      }
    };
    const queue = () => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(report);
    };
    queue();
    const ro = new ResizeObserver(queue);
    ro.observe(host);
    window.addEventListener("resize", queue);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", queue);
      cancelAnimationFrame(raf);
      if (retryTimer) clearTimeout(retryTimer);
    };
  }, [inTauri, view]);

  // Hide the native chat pane while a non-chat view is on Display 01.
  useEffect(() => {
    if (!inTauri || view === "chat") return;
    (async () => {
      try {
        const { invoke } = await import("@tauri-apps/api/core");
        await invoke("chat_set_bounds", { x: 0, y: 0, width: 0, height: 0 });
      } catch {
        /* desktop only */
      }
    })();
  }, [inTauri, view]);

  const pushRecord = (text: string, tone: RecordEntry["tone"] = "plain") =>
    setRecord((r) => [{ time: clock(), text, tone }, ...r].slice(0, 6));

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    (async () => {
      try {
        const { listen } = await import("@tauri-apps/api/event");
        const { invoke } = await import("@tauri-apps/api/core");
        const st = await invoke<LinkState>("link_state");
        setInTauri(true);
        setConnected(st.connected);
        setPaused(st.paused);
        setDeviceName(st.device_name);
        setLinkId(st.link_id ?? "");
        if (st.connected) setUptimeBase(Date.now());
        try {
          const pending = await invoke<PendingApproval[]>("pending_approvals");
          setApprovals(pending);
        } catch {
          // older core without approvals: leave the stack empty
        }
        try {
          const t = await invoke<{ map: Record<string, TierValue> }>("get_tiers");
          if (t && t.map) {
            setTiers((prev) => ({ ...prev, ...t.map }));
          }
        } catch {
          // keep product defaults
        }
        // Events are best-effort on top of the loaded state: a listen
        // failure (e.g. a missing capability permission) must never
        // flip the console back into preview mode.
        try {
          unlisten = await listen<DeviceEvent>("device-event", (e) => {
          const ev = e.payload;
          switch (ev.kind) {
            case "connected":
              setConnected(true);
              setUptimeBase(Date.now());
              pushRecord("Link established");
              break;
            case "disconnected":
              setConnected(false);
              setUptimeBase(null);
              pushRecord("Link down, reconnecting", "error");
              break;
            case "paused_changed":
              setPaused(ev.paused);
              pushRecord(ev.paused ? "Link paused (kill switch)" : "Link resumed", "accent");
              break;
            case "exec_started":
              setJob({
                id: ev.id,
                cmd: ev.cmd,
                lines: [],
                startedAt: Date.now(),
                done: false,
                exitCode: null,
                timedOut: false,
              });
              pushRecord(`Job started: ${ev.cmd.slice(0, 42)}`);
              break;
            case "exec_output":
              setJob((j) =>
                j && j.id === ev.id
                  ? { ...j, lines: [...j.lines, ev.data.replace(/\n$/, "")].slice(-6) }
                  : j
              );
              break;
            case "exec_done":
              setJob((j) =>
                j && j.id === ev.id
                  ? { ...j, done: true, exitCode: ev.exit_code, timedOut: ev.timed_out }
                  : j
              );
              pushRecord(
                ev.timed_out ? "Job timed out" : `Job done, exit ${ev.exit_code ?? "?"}`,
                ev.timed_out ? "error" : "plain"
              );
              break;
            case "refused":
              pushRecord(`Refused: ${ev.reason}`, "error");
              break;
            case "file_op":
              pushRecord(`${ev.action}: ${ev.detail.slice(0, 48)}`);
              break;
            case "approval_requested":
              setApprovals((prev) =>
                prev.some((a) => a.approval_id === ev.approval_id)
                  ? prev
                  : [
                      ...prev,
                      {
                        approval_id: ev.approval_id,
                        request_id: ev.request_id,
                        capability: ev.capability,
                        detail: ev.detail,
                      },
                    ]
              );
              pushRecord(`Approval requested: ${ev.capability}`, "accent");
              break;
            case "approval_resolved": {
              const resolved = approvalsRef.current.find(
                (a) => a.approval_id === ev.approval_id
              );
              if (ev.decision === "timeout" && resolved) {
                pushExpired({
                  approval_id: resolved.approval_id,
                  capability: resolved.capability,
                  detail: resolved.detail,
                  time: clock(),
                });
              }
              setApprovals((prev) =>
                prev.filter((a) => a.approval_id !== ev.approval_id)
              );
              pushRecord(`Approval resolved: ${ev.decision}`, "accent");
              break;
            }
            case "pairing_code":
              setPairingCode(ev.code);
              pushRecord(`Pairing code: ${ev.code}`, "accent");
              break;
          }
          });
        } catch {
          // live events unavailable; loaded state and commands still work
        }
      } catch {
        setInTauri(false); // browser preview: shell renders, no live link
      }
    })();
    const t = setInterval(() => setTick((x) => x + 1), 1000);
    return () => {
      unlisten?.();
      clearInterval(t);
    };
  }, []);

  // Resync pending approvals from the core: a missed live event
  // self-heals here, and a slip that vanishes without a resolved
  // event (and without a local decision) is kept as an expired trace.
  useEffect(() => {
    if (!inTauri) return;
    let cancelled = false;
    const poll = async () => {
      try {
        const { invoke } = await import("@tauri-apps/api/core");
        const pending = await invoke<PendingApproval[]>("pending_approvals");
        if (cancelled) return;
        const coreIds = new Set(pending.map((a) => a.approval_id));
        const disappeared = approvalsRef.current.filter(
          (a) =>
            !coreIds.has(a.approval_id) && !decidedLocallyRef.current.has(a.approval_id)
        );
        for (const gone of disappeared) {
          if (!expiredRef.current.some((e) => e.approval_id === gone.approval_id)) {
            pushExpired({
              approval_id: gone.approval_id,
              capability: gone.capability,
              detail: gone.detail,
              time: clock(),
            });
          }
        }
        setApprovals(pending);
      } catch {
        // core unreachable this tick; keep current slips
      }
    };
    const id = setInterval(poll, 3000);
    return () => {
      cancelled = true;
      clearInterval(id);
    };
  }, [inTauri]);

  const togglePause = async () => {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("set_paused", { paused: !paused });
    } catch {
      setPaused((p) => !p); // preview mode only
    }
  };

  const decideApproval = async (approvalId: string, decision: string) => {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      const ok = await invoke<boolean>("decide_approval", {
        approvalId,
        decision,
      });
      if (ok) {
        decidedLocallyRef.current.add(approvalId);
        setApprovals((prev) => prev.filter((a) => a.approval_id !== approvalId));
      }
    } catch {
      // decision did not reach the device core; keep the slip pinned
    }
  };

  const updateTier = async (capability: string, tier: TierValue) => {
    if (!inTauri) return;
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("set_tier", { capability, tier });
      setTiers((prev) => ({ ...prev, [capability]: tier }));
    } catch {
      // tier change did not reach the device core; keep prior state
    }
  };

  const linkWord = paused ? "PAUSED" : connected ? "LIVE" : "OFFLINE";
  const uptime = uptimeBase
    ? new Date(Date.now() - uptimeBase).toISOString().slice(11, 19)
    : "00:00:00";
  const elapsed = job ? Math.floor((Date.now() - job.startedAt) / 1000) : 0;
  const meterFilled = paused ? 0 : connected ? 6 : 1;

  return (
    <div className="unit">
      <div className="plate">
        <span className="screw" />
        <img className="mark" src={markUrl} alt="Muse PC mark" />
        <div className="brand">
          MUSE PC
          <small>LINK UNIT · MODEL MPC-1 · REV A</small>
        </div>
        <span className="spacer" />
        <div className="plate-read">
          <div className="big">LINK: {linkWord}</div>
          <div className="etch">
            CH 01 · WSS/443 · SIGNED{inTauri ? "" : " · PREVIEW"}
            {approvals.length > 0
              ? ` · ${approvals.length} APPROVAL${approvals.length === 1 ? "" : "S"} PENDING`
              : ""}
          </div>
        </div>
        <span className="screw" />
      </div>
      {inTauri && (approvals.length > 0 || expired.length > 0) && (
        <div className="approval-strip">
          {approvals.map((a) => (
            <div className="slip" key={a.approval_id}>
              <h4>
                AUTHORIZATION — {a.capability.toUpperCase()}
                <span className="tm">{a.approval_id.slice(0, 12)}</span>
              </h4>
              <div className="slip-detail" title={a.detail}>
                {a.detail.length > 140 ? `${a.detail.slice(0, 140)}…` : a.detail}
              </div>
              <div className="slip-actions">
                <button
                  className="key-btn primary"
                  onClick={() => decideApproval(a.approval_id, "approve_once")}
                >
                  APPROVE ONCE
                </button>
                <button
                  className="key-btn"
                  onClick={() => decideApproval(a.approval_id, "approve_always")}
                >
                  ALWAYS
                </button>
                <button
                  className="key-btn deny"
                  onClick={() => decideApproval(a.approval_id, "deny")}
                >
                  DENY
                </button>
              </div>
            </div>
          ))}
          {expired.map((a) => (
            <div className="slip expired" key={a.approval_id}>
              <h4>
                EXPIRED — {a.capability.toUpperCase()}
                <span className="tm">{a.time}</span>
              </h4>
              <div className="slip-detail" title={a.detail}>
                {a.detail.length > 140 ? `${a.detail.slice(0, 140)}…` : a.detail}
              </div>
              <div className="slip-actions">
                <button
                  className="key-btn"
                  onClick={() =>
                    setExpired((prev) =>
                      prev.filter((e) => e.approval_id !== a.approval_id)
                    )
                  }
                >
                  DISMISS
                </button>
              </div>
            </div>
          ))}
        </div>
      )}
      <div className="body">
        <div className="nav">
          <div className="etch">Panel A — Function</div>
          <button className={`navkey${view === "chat" ? " active" : ""}`} onClick={() => setView("chat")}><span className="no">01</span> CHAT</button>
          <button className={`navkey${view === "devices" ? " active" : ""}`} onClick={() => setView("devices")}><span className="no">02</span> DEVICES</button>
          <button className={`navkey${view === "log" ? " active" : ""}`} onClick={() => setView("log")}><span className="no">03</span> LOG</button>
          <button className={`navkey${view === "tiers" ? " active" : ""}`} onClick={() => setView("tiers")}><span className="no">04</span> TIERS</button>
          <div className="spacer" />
          <div className="togglebox">
            <div className="etch">Master — Link Power</div>
            <div className="toggle">
              <span className="state">{paused ? "OFF" : "ON"}</span>
              <button
                className={`switch${paused ? " off" : ""}`}
                onClick={togglePause}
                aria-label="Pause or resume the link"
              />
            </div>
          </div>
          <div className="operator">
            <div className="etch">Operator</div>
            <div className="nm">Signed in with Muse</div>
          </div>
        </div>
        <div className="center">
          <div className="lcd">
            <div className="lcdhead">
              <span className="etch">Display 01</span>
              <span className="who">{view.toUpperCase()}</span>
              <span className="etch">
                {view === "chat"
                  ? "Real Muse chat (muse.ai embed)"
                  : view === "devices"
                    ? "This device and its link"
                    : view === "log"
                      ? "Record — latest entries"
                      : "Capability tiers"}
              </span>
            </div>
            <div className={`screen${view === "chat" ? " chat-screen" : ""}`} ref={chatHostRef}>
              {view === "chat" ? (
                inTauri ? (
                  <div className="chat-fallback">
                    Muse chat runs in a native pane over this panel — your real
                    Muse session, main chat and side chats. If this note stays
                    visible, the pane failed to attach; the link console on
                    Panel B is fully live either way.
                  </div>
                ) : (
                  <>
                    <iframe
                      className="chat-frame"
                      src="https://muse.ai"
                      title="Muse chat"
                    />
                    <div className="chat-fallback">
                      Browser preview only: in the app this panel is a native
                      pane loading muse.ai directly (an iframe is refused by
                      muse.ai's framing headers).
                    </div>
                  </>
                )
              ) : view === "devices" ? (
                <div className="viewpad">
                  <div className="vrow"><span>DEVICE</span><span>{deviceName}</span></div>
                  <div className="vrow"><span>LINK</span><span>{linkWord}</span></div>
                  <div className="vrow"><span>RELAY</span><span>{connected ? "CONNECTED" : "NO CONNECTION"}</span></div>
                  <div className="vrow"><span>UPTIME</span><span>{uptime}</span></div>
                  {inTauri && pairingCode && (
                    <div className="vrow"><span>PAIRING CODE</span><span>{pairingCode}</span></div>
                  )}
                  {inTauri && linkId && (
                    <div className="vrow"><span>LINK ID</span><span>{linkId}</span></div>
                  )}
                  <div className="vnote">
                    Jobs and authorization slips for this device print on
                    Panel B as they happen.
                  </div>
                </div>
              ) : view === "log" ? (
                <div className="viewpad">
                  {record.length === 0 ? (
                    <div className="vnote">No entries yet. Link events, jobs, and approvals print here.</div>
                  ) : (
                    record.map((e, i) => (
                      <div className="vrow" key={i}><span>{e.time}</span><span>{e.text}</span></div>
                    ))
                  )}
                </div>
              ) : (
                <div className="viewpad">
                  <TierRows tiers={tiers} inTauri={inTauri} onUpdate={updateTier} variant="lcd" />
                  <div className="vnote">
                    ASK holds each request for your approval. Changes save
                    on this device immediately.
                  </div>
                </div>
              )}
            </div>
            <div className="lcdin">
              <span className="prompt">&gt;</span>
              <span className="ph">
                {view === "chat"
                  ? "Messaging happens in the embedded chat above"
                  : "Panel A selects what Display 01 shows"}
              </span>
              <span className="sendkey">SEND ⏎</span>
            </div>
          </div>
        </div>
        <div className="rail">
          <div className="railhead">
            <div>
              <div className="etch">Panel B — Link</div>
              <div className="devname">{deviceName}</div>
              <div className="etch" style={{ marginTop: 3 }}>
                {connected ? "Connected to relay" : "No relay connection"}
              </div>
            </div>
            <div>
              <div className="meter">
                {[0, 1, 2, 3, 4, 5, 6].map((i) => (
                  <i key={i} className={i < meterFilled ? "on" : "off"} />
                ))}
              </div>
              <div className="etch" style={{ textAlign: "right", marginTop: 4 }}>
                Signal {meterFilled}/7
              </div>
            </div>
          </div>
          <div className="readouts">
            <div><div className="etch">State</div><div className="v">{linkWord}</div></div>
            <div><div className="etch">Uptime</div><div className="v">{uptime}</div></div>
            <div><div className="etch">Queue</div><div className="v">{job && !job.done ? "1 JOB" : "—"}</div></div>
          </div>
          <div className="panel">
            <div className="etch" style={{ marginBottom: 5 }}>Panel 02 — Devices</div>
            <div className="device-row">
              <div>
                <div className="devrow-name">{deviceName}</div>
                <div className="etch" style={{ marginTop: 3 }}>
                  {connected ? "Connected to relay" : "No relay connection"}
                </div>
              </div>
              <div className="v mono">{linkWord}</div>
            </div>
            {inTauri && pairingCode && (
              <div className="etch" style={{ marginTop: 6 }}>
                Pairing code: {pairingCode}{linkId ? ` · Link: ${linkId}` : ""}
              </div>
            )}
          </div>
          {job ? (
            <div className="ticket">
              <h4>
                JOB — {job.done ? "DONE" : "RUNNING"}
                <span className="tm">{elapsed}s</span>
              </h4>
              <div className="field">
                <span className="k">CMD</span>
                <span className="dots" />
                <span className="v">{job.cmd.slice(0, 30)}</span>
              </div>
              <div className="field">
                <span className="k">EXIT</span>
                <span className="dots" />
                <span className="v">{job.done ? (job.timedOut ? "TIMEOUT" : String(job.exitCode ?? "?")) : "···"}</span>
              </div>
              <div className="loglines">
                {job.lines.map((l, i) => (
                  <div key={i}>{l}</div>
                ))}
              </div>
            </div>
          ) : (
            <div className="ticket idle">
              <h4>NO JOB RUNNING</h4>
              <div className="loglines">The next job Muse runs on this PC prints its ticket here.</div>
            </div>
          )}
          <div className="panel">
            <div className="etch">Panel 04 — Tiers</div>
            <TierRows tiers={tiers} inTauri={inTauri} onUpdate={updateTier} variant="panel" />
            {!inTauri && (
              <div className="etch" style={{ marginTop: 8 }}>
                Preview
              </div>
            )}
          </div>
          <div className="record">
            <div className="etch" style={{ marginBottom: 5 }}>Record — Last Entries</div>
            {record.length === 0 && <div className="ev"><span>No entries yet</span></div>}
            {record.map((e, i) => (
              <div className="ev" key={i}>
                <span className="tm">{e.time}</span>
                <span className={e.tone === "error" ? "err" : e.tone === "accent" ? "acc" : ""}>
                  {e.text}
                </span>
              </div>
            ))}
          </div>
          <div className="spec">
            <span className="screw" />
            <div className="mono">
              MUSE PC LINK UNIT · <b>MPC-1</b>
              <br />
              IN: WSS 443 · IDLE DRAW: 0.0% CPU · MADE FOR MUSE
            </div>
            <span className="screw" />
          </div>
        </div>
      </div>
    </div>
  );
}
