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
  | { kind: "file_op"; action: string; detail: string };

interface LinkState {
  connected: boolean;
  paused: boolean;
  device_name: string;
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
  const [record, setRecord] = useState<RecordEntry[]>([]);
  const [uptimeBase, setUptimeBase] = useState<number | null>(null);
  const [, setTick] = useState(0);
  const jobRef = useRef<Job | null>(null);
  jobRef.current = job;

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
        if (st.connected) setUptimeBase(Date.now());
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
          }
        });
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

  const togglePause = async () => {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("set_paused", { paused: !paused });
    } catch {
      setPaused((p) => !p); // preview mode only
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
          <div className="etch">CH 01 · WSS/443 · SIGNED{inTauri ? "" : " · PREVIEW"}</div>
        </div>
        <span className="screw" />
      </div>
      <div className="body">
        <div className="nav">
          <div className="etch">Panel A — Function</div>
          <div className="navkey active"><span className="no">01</span> CHAT</div>
          <div className="navkey"><span className="no">02</span> DEVICES</div>
          <div className="navkey"><span className="no">03</span> LOG</div>
          <div className="navkey"><span className="no">04</span> TIERS</div>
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
              <span className="who">MUSE</span>
              <span className="etch">Chat embed lands in Phase 2 · the console is live now</span>
            </div>
            <div className="screen">
              <div className="turn">
                <div className="tag">System</div>
                <p>
                  This display carries the Muse conversation. Until the Phase 2 embed
                  lands, everything Muse does on this PC shows on Panel B: the job
                  ticket, the record, and the kill switch. Nothing runs invisibly.
                </p>
              </div>
            </div>
            <div className="lcdin">
              <span className="prompt">&gt;</span>
              <span className="ph">Message Muse (Phase 2)</span>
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
