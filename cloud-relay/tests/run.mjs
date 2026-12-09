// Protocol test suite for the Muse PC Cloudflare relay.
// Spawns `wrangler dev` itself, runs C1 protocol tests, restarts
// wrangler against the same persist dir, then runs C2 persistence
// checks and the C3/C4/C5 pairing-code persistence checks across
// two restarts. Prints per-test PASS/FAIL lines and a final summary.
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import WebSocket from "ws";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const PORT = 8791;
const BARE_PORT = 8793;
const BASE = `http://127.0.0.1:${PORT}`;
// The Worker fails closed when RELAY_TOKEN is unset, so the suite
// configures an explicit throwaway token on its wrangler instance
// (passed via --var in startServer) and presents it in every hello.
const TOKEN = "test-relay-token";
// The pre-fix fallback value, assembled so this file does not carry
// the literal: C6 asserts it is rejected when no token is set.
const OLD_FALLBACK = ["dev", "token"].join("-");
const runId =
  Date.now().toString(36) + Math.floor(Math.random() * 1e6).toString(36);
const link = (name) => `${name}-${runId}`;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const results = [];
function record(name, pass, detail = "") {
  results.push({ name, pass });
  console.log(`${pass ? "PASS" : "FAIL"} ${name}${detail ? ` - ${detail}` : ""}`);
}

let currentConns = [];
function track(conn) {
  currentConns.push(conn);
  return conn;
}
function cleanupConns() {
  for (const c of currentConns) c.terminate();
  currentConns = [];
}

async function runTest(name, fn) {
  try {
    await fn();
    record(name, true);
  } catch (e) {
    record(name, false, String(e && e.message ? e.message : e).slice(0, 500));
  } finally {
    cleanupConns();
    await sleep(120);
  }
}

function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

class Conn {
  constructor(linkId, port = PORT) {
    this.frames = [];
    this.closed = false;
    this.closeCode = null;
    const url = `ws://127.0.0.1:${port}/?link=${encodeURIComponent(linkId)}`;
    this.ws = new WebSocket(url);
    this.ws.on("message", (d) => {
      const t = d.toString();
      try {
        this.frames.push(JSON.parse(t));
      } catch {
        this.frames.push({ __raw: t });
      }
    });
    this.ws.on("close", (code) => {
      this.closed = true;
      this.closeCode = code;
    });
    this.ws.on("error", () => {});
    this.opened = new Promise((res, rej) => {
      this.ws.once("open", res);
      this.ws.once("error", rej);
    });
  }
  async hello(obj) {
    await this.opened;
    this.ws.send(JSON.stringify(obj));
  }
  send(obj) {
    this.ws.send(typeof obj === "string" ? obj : JSON.stringify(obj));
  }
  async waitFor(pred, timeout = 6000, desc = "frame") {
    const start = Date.now();
    while (Date.now() - start < timeout) {
      const f = this.frames.find(pred);
      if (f) return f;
      if (this.closed) break;
      await sleep(25);
    }
    const f = this.frames.find(pred);
    if (f) return f;
    throw new Error(
      `timeout waiting for ${desc}; frames=${JSON.stringify(this.frames)} closed=${this.closed} code=${this.closeCode}`
    );
  }
  waitWelcome(timeout) {
    return this.waitFor((f) => f.type === "welcome", timeout, "welcome");
  }
  idx(pred) {
    return this.frames.findIndex(pred);
  }
  async waitClosed(timeout = 5000) {
    const start = Date.now();
    while (Date.now() - start < timeout) {
      if (this.closed) return true;
      await sleep(25);
    }
    return this.closed;
  }
  close() {
    try {
      this.ws.close();
    } catch {}
  }
  terminate() {
    try {
      this.ws.terminate();
    } catch {}
  }
}

function deviceHello(linkId, extra = {}) {
  return { token: TOKEN, role: "device", link_id: linkId, ...extra };
}
function clientHello(linkId, extra = {}) {
  return { token: TOKEN, role: "client", link_id: linkId, ...extra };
}

async function connectHello(linkId, helloObj, port) {
  const c = track(new Conn(linkId, port));
  await c.hello(helloObj);
  return c;
}

// Socket closes without a welcome frame.
async function expectClose(linkId, helloObj, desc, port) {
  const c = track(new Conn(linkId, port));
  await c.hello(helloObj);
  const closed = await c.waitClosed(5000);
  assert(closed, `${desc}: socket did not close`);
  assert(
    !c.frames.some((f) => f.type === "welcome"),
    `${desc}: received a welcome before close: ${JSON.stringify(c.frames)}`
  );
  return c;
}

// ---------- wrangler lifecycle ----------

const persistDir = fs.mkdtempSync(path.join(os.tmpdir(), "muse-relay-test-"));
console.log(`persist dir: ${persistDir}`);
console.log(`run id: ${runId}`);

async function startServer({ port = PORT, withToken = true, persist = persistDir } = {}) {
  const args = ["wrangler", "dev", "--port", String(port), "--persist-to", persist];
  if (withToken) args.push("--var", `RELAY_TOKEN:${TOKEN}`);
  const child = spawn("npx", args, {
    cwd: rootDir,
    detached: true,
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, CI: "true", WRANGLER_SEND_METRICS: "false" },
  });
  let log = "";
  child.stdout.on("data", (d) => (log += d.toString()));
  child.stderr.on("data", (d) => (log += d.toString()));
  const base = `http://127.0.0.1:${port}`;
  const start = Date.now();
  while (Date.now() - start < 90000) {
    if (child.exitCode !== null) {
      throw new Error(
        `wrangler exited early (code ${child.exitCode}): ${log.slice(-2500)}`
      );
    }
    try {
      const r = await fetch(`${base}/`);
      if (r) {
        try {
          await r.text();
        } catch {}
        return child;
      }
    } catch {}
    await sleep(500);
  }
  throw new Error(`wrangler dev not ready in 90s: ${log.slice(-2500)}`);
}

async function stopServer(child, port = PORT) {
  if (!child || child.exitCode !== null) return;
  try {
    process.kill(-child.pid, "SIGTERM");
  } catch {
    try {
      child.kill("SIGTERM");
    } catch {}
  }
  const start = Date.now();
  while (Date.now() - start < 12000 && child.exitCode === null) {
    await sleep(200);
  }
  if (child.exitCode === null) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch {
      try {
        child.kill("SIGKILL");
      } catch {}
    }
    await sleep(1000);
  }
  // Wait for the port to free up.
  const t0 = Date.now();
  while (Date.now() - t0 < 15000) {
    try {
      await fetch(`http://127.0.0.1:${port}/`);
      await sleep(300);
    } catch {
      return;
    }
  }
}

// ---------- C2 shared state ----------
const c2Link = link("c2room");
const C2_DEVICE_PUBKEY = `c2-device-pubkey-${runId}`;
const C2_CLIENT_PUBKEY = `c2-client-pubkey-${runId}`;

// ---------- C3/C4 shared state (pairing-code persistence) ----------
// Regression coverage for the DO-eviction defect: the expected
// pairing code must live in DO storage, not isolate memory. A code
// announced before a wrangler restart (fresh isolate, same persist
// dir) must still pair after it, and a code burned by a successful
// pairing must stay burned across a further restart.
const c3Link = link("c3room");
const C3_DEVICE_PUBKEY = `c3-device-pubkey-${runId}`;
const C3_CLIENT_PUBKEY = `c3-client-pubkey-${runId}`;
const c4Link = link("c4room");
const C4_DEVICE_PUBKEY = `c4-device-pubkey-${runId}`;
const C4_CLIENT_PUBKEY = `c4-client-pubkey-${runId}`;

// ---------- C5 shared state (rotated code persistence) ----------
// The remaining uncovered edge in the eviction family: C1.6 covers
// code rotation within one session, C3/C4 cover a FIRST announced
// code surviving a restart, and C3.2 covers a burned code staying
// burned. None covers a code produced by ROTATION after a
// successful pairing: pair (burns code A), rotate to code B, then
// restart. Code B is written by the pairing_code rotation path
// after the burn cleared the expected code; if that write were
// memory-only (the original defect class), B would be lost on
// restart and the legitimate next client could never pair.
const c5Link = link("c5room");
const C5_DEVICE_PUBKEY = `c5-device-pubkey-${runId}`;
const C5_CLIENT1_PUBKEY = `c5-client1-pubkey-${runId}`;
const C5_CLIENT2_PUBKEY = `c5-client2-pubkey-${runId}`;

let server = null;
try {
  server = await startServer();
  console.log("wrangler dev ready (phase 1)");

  // (1) token rejection
  await runTest("C1.1 token rejection", async () => {
    const id = link("t1");
    await expectClose(
      id,
      { token: "wrong-token", role: "device", link_id: id },
      "token rejection"
    );
  });

  // (2) device TOFU pin + mismatch rejection
  await runTest("C1.2 device TOFU pin + mismatch rejection", async () => {
    const id = link("t2");
    const pub = `pubkey-P-${runId}`;
    const d1 = await connectHello(id, deviceHello(id, { pubkey: pub }));
    const w = await d1.waitWelcome();
    assert(w.device_online === true, "first device welcome device_online != true");
    d1.terminate();
    await sleep(650);
    await expectClose(
      id,
      deviceHello(id, { pubkey: `pubkey-OTHER-${runId}` }),
      "pubkey mismatch"
    );
  });

  // (3) pairing happy path
  await runTest("C1.3 pairing happy path", async () => {
    const id = link("t3");
    const clientPub = `client-C-${runId}`;
    const d = await connectHello(
      id,
      deviceHello(id, { pubkey: `dev-${runId}`, pairing_code: "111111" })
    );
    await d.waitWelcome();
    const c = await connectHello(
      id,
      clientHello(id, { pairing_code: "111111", client_pubkey: clientPub })
    );
    const w = await c.waitWelcome();
    assert(w.device_online === true, "client welcome device_online != true");
    await d.waitFor((f) => f.type === "pairing_completed", 5000, "pairing_completed to device");
    await d.waitFor((f) => f.type === "client_key", 5000, "client_key to device");
    const iCompleted = d.idx((f) => f.type === "pairing_completed");
    const iKey = d.idx((f) => f.type === "client_key");
    assert(iCompleted >= 0 && iKey >= 0, "device missing pairing frames");
    assert(
      iCompleted < iKey,
      `order wrong: pairing_completed(${iCompleted}) must precede client_key(${iKey})`
    );
    assert(
      d.frames[iKey].pubkey === clientPub,
      `client_key pubkey mismatch: ${JSON.stringify(d.frames[iKey])}`
    );
  });

  // (4) wrong-code rejection
  await runTest("C1.4 wrong-code rejection", async () => {
    const id = link("t4");
    const d = await connectHello(
      id,
      deviceHello(id, { pubkey: `dev-${runId}`, pairing_code: "111111" })
    );
    await d.waitWelcome();
    await expectClose(
      id,
      clientHello(id, { pairing_code: "999999", client_pubkey: `x-${runId}` }),
      "wrong code"
    );
  });

  // (5) unpaired-no-code rejection
  await runTest("C1.5 unpaired-no-code rejection", async () => {
    const id = link("t5");
    await expectClose(
      id,
      clientHello(id, { client_pubkey: `x-${runId}` }),
      "unpaired no code"
    );
  });

  // (6) code burn + re-pair pin replacement
  await runTest("C1.6 code burn + re-pair pin replacement", async () => {
    const id = link("t6");
    const d = await connectHello(
      id,
      deviceHello(id, { pubkey: `dev-${runId}`, pairing_code: "111111" })
    );
    await d.waitWelcome();
    const c1 = await connectHello(
      id,
      clientHello(id, { pairing_code: "111111", client_pubkey: `C1-${runId}` })
    );
    await c1.waitWelcome();
    await d.waitFor((f) => f.type === "client_key", 5000, "initial client_key");
    await sleep(200);
    // Device rotates its code.
    d.send({ type: "pairing_code", code: "222222" });
    await sleep(650);
    const mark = d.frames.length;
    // Old code: normal connect on a paired room, no new pairing_completed.
    const cOld = await connectHello(
      id,
      clientHello(id, { pairing_code: "111111", client_pubkey: `CX-${runId}` })
    );
    const wOld = await cOld.waitWelcome();
    assert(wOld.device_online === true, "old-code client welcome device_online != true");
    await sleep(700);
    const afterOld = d.frames.slice(mark);
    assert(
      !afterOld.some((f) => f.type === "pairing_completed"),
      `old code produced a pairing_completed: ${JSON.stringify(afterOld)}`
    );
    assert(
      !afterOld.some((f) => f.type === "client_key"),
      `old code produced a client_key: ${JSON.stringify(afterOld)}`
    );
    // New code: re-pair replaces the pin.
    const mark2 = d.frames.length;
    const c2 = await connectHello(
      id,
      clientHello(id, { pairing_code: "222222", client_pubkey: `C2-${runId}` })
    );
    await c2.waitWelcome();
    await d.waitFor(
      (f) => f.type === "client_key" && f.pubkey === `C2-${runId}`,
      5000,
      "re-pair client_key C2"
    );
    const slice = d.frames.slice(mark2);
    const iCompleted = slice.findIndex((f) => f.type === "pairing_completed");
    const iKey = slice.findIndex(
      (f) => f.type === "client_key" && f.pubkey === `C2-${runId}`
    );
    assert(iCompleted >= 0, "re-pair produced no pairing_completed");
    assert(iCompleted < iKey, "re-pair order: pairing_completed must precede client_key");
  });

  // (7) pairing_completed_pending
  await runTest("C1.7 pairing_completed_pending", async () => {
    const id = link("t7");
    const clientPub = `client-C-${runId}`;
    const d = await connectHello(
      id,
      deviceHello(id, { pubkey: `dev-${runId}`, pairing_code: "111111" })
    );
    await d.waitWelcome();
    d.terminate();
    await sleep(700);
    const c = await connectHello(
      id,
      clientHello(id, { pairing_code: "111111", client_pubkey: clientPub })
    );
    const w = await c.waitWelcome();
    assert(w.device_online === false, "client welcome device_online != false while device offline");
    c.terminate();
    await sleep(300);
    const d2 = await connectHello(id, deviceHello(id, { pubkey: `dev-${runId}` }));
    const w2 = await d2.waitWelcome();
    assert(w2.device_online === true, "device reconnect welcome device_online != true");
    await d2.waitFor((f) => f.type === "client_key", 5000, "client_key on reconnect");
    await d2.waitFor((f) => f.type === "pairing_completed", 5000, "pairing_completed on reconnect");
    const iKey = d2.idx((f) => f.type === "client_key");
    const iCompleted = d2.idx((f) => f.type === "pairing_completed");
    assert(
      iKey >= 0 && iKey < iCompleted,
      `order wrong: client_key(${iKey}) must precede pairing_completed(${iCompleted})`
    );
    assert(
      d2.frames[iKey].pubkey === clientPub,
      `client_key pubkey mismatch: ${JSON.stringify(d2.frames[iKey])}`
    );
  });

  // (8) queue + flush order
  await runTest("C1.8 queue + flush order", async () => {
    const id = link("t8");
    const clientPub = `client-C-${runId}`;
    const d = await connectHello(
      id,
      deviceHello(id, { pubkey: `dev-${runId}`, pairing_code: "111111" })
    );
    await d.waitWelcome();
    d.terminate();
    await sleep(700);
    const c = await connectHello(
      id,
      clientHello(id, { pairing_code: "111111", client_pubkey: clientPub })
    );
    const w = await c.waitWelcome();
    assert(w.device_online === false, "client welcome device_online != false");
    // Queue a signed request while the device is offline.
    c.send({ type: "signed", req_id: "signed-1", payload: "hello" });
    await sleep(400);
    const d2 = await connectHello(id, deviceHello(id, { pubkey: `dev-${runId}` }));
    await d2.waitWelcome();
    await d2.waitFor((f) => f.type === "signed", 5000, "queued signed frame");
    const iWelcome = d2.idx((f) => f.type === "welcome");
    const iKey = d2.idx((f) => f.type === "client_key");
    const iCompleted = d2.idx((f) => f.type === "pairing_completed");
    const iSigned = d2.idx((f) => f.type === "signed");
    assert(iKey > iWelcome, "client_key must come after welcome");
    assert(iCompleted > iKey, "pairing_completed must come after client_key");
    assert(iSigned > iCompleted, "signed frame must come after pairing_completed");
    assert(d2.frames[iSigned].req_id === "signed-1", "signed frame content mismatch");
  });

  // (9) queue cap 100 drop-oldest
  await runTest("C1.9 queue cap 100 drop-oldest", async () => {
    const id = link("t9");
    const d = await connectHello(
      id,
      deviceHello(id, { pubkey: `dev-${runId}`, pairing_code: "111111" })
    );
    await d.waitWelcome();
    d.terminate();
    await sleep(700);
    const c = await connectHello(
      id,
      clientHello(id, { pairing_code: "111111", client_pubkey: `client-C-${runId}` })
    );
    await c.waitWelcome();
    for (let i = 0; i < 105; i++) {
      c.send({ type: "exec", id: `q${i}` });
    }
    await sleep(700);
    const d2 = await connectHello(id, deviceHello(id, { pubkey: `dev-${runId}` }));
    await d2.waitWelcome();
    // Wait until 100 exec frames have arrived.
    const start = Date.now();
    while (Date.now() - start < 8000) {
      const n = d2.frames.filter((f) => f.type === "exec").length;
      if (n >= 100) break;
      await sleep(50);
    }
    await sleep(600); // settle: ensure no 101st exec frame arrives
    const execs = d2.frames.filter((f) => f.type === "exec");
    assert(execs.length === 100, `expected exactly 100 exec frames, got ${execs.length}`);
    assert(execs[0].id === "q5", `first exec must be q5, got ${execs[0] && execs[0].id}`);
    assert(
      execs[execs.length - 1].id === "q104",
      `last exec must be q104, got ${execs[execs.length - 1] && execs[execs.length - 1].id}`
    );
  });

  // (10) spoofed relay-only frames dropped
  await runTest("C1.10 spoofed relay-only frames dropped", async () => {
    const id = link("t10");
    const d = await connectHello(
      id,
      deviceHello(id, { pubkey: `dev-${runId}`, pairing_code: "111111" })
    );
    await d.waitWelcome();
    const c = await connectHello(
      id,
      clientHello(id, { pairing_code: "111111", client_pubkey: `client-C-${runId}` })
    );
    await c.waitWelcome();
    await d.waitFor((f) => f.type === "client_key", 5000, "initial client_key");
    await sleep(200);
    const mark = d.frames.length;
    c.send({ type: "client_key", pubkey: "evil" });
    c.send({ type: "pairing_completed" });
    c.send({ type: "pairing_code", code: "999999" });
    await sleep(800);
    const after = d.frames.slice(mark);
    assert(
      after.length === 0,
      `device received spoofed frames: ${JSON.stringify(after)}`
    );
  });

  // (11) device broadcast to 2 clients
  await runTest("C1.11 device broadcast to 2 clients", async () => {
    const id = link("t11");
    const d = await connectHello(
      id,
      deviceHello(id, { pubkey: `dev-${runId}`, pairing_code: "111111" })
    );
    await d.waitWelcome();
    const c1 = await connectHello(
      id,
      clientHello(id, { pairing_code: "111111", client_pubkey: `client-C-${runId}` })
    );
    await c1.waitWelcome();
    const c2 = await connectHello(id, clientHello(id, {}));
    const w2 = await c2.waitWelcome();
    assert(w2.device_online === true, "second client welcome device_online != true");
    await sleep(150);
    d.send({ type: "exec_output", id: "b1", data: "hello" });
    const f1 = await c1.waitFor((f) => f.type === "exec_output", 5000, "broadcast to client 1");
    const f2 = await c2.waitFor((f) => f.type === "exec_output", 5000, "broadcast to client 2");
    assert(f1.id === "b1" && f2.id === "b1", "broadcast payload mismatch");
  });

  // (12) pairing limiter: 5 consecutive wrong codes burn the code,
  // the correct code is then rejected too, and a fresh code
  // announced by the device pairs again (the recovery path).
  await runTest("C7.1 pairing limiter burns code, fresh code recovers", async () => {
    const id = link("lim1");
    const d = await connectHello(
      id,
      deviceHello(id, { pubkey: `dev-${runId}`, pairing_code: "111111" })
    );
    await d.waitWelcome();
    for (let i = 0; i < 5; i++) {
      await expectClose(
        id,
        clientHello(id, { pairing_code: "000000", client_pubkey: `g-${runId}` }),
        `wrong code attempt ${i + 1}`
      );
    }
    // The 5th failure burned the code: even the correct code is
    // now rejected (room unpaired, nothing to pair against).
    await expectClose(
      id,
      clientHello(id, { pairing_code: "111111", client_pubkey: `g-${runId}` }),
      "burned code rejects the correct code"
    );
    // Device announces a fresh code: pairing works again.
    d.send({ type: "pairing_code", code: "222222" });
    await sleep(650);
    const c = await connectHello(
      id,
      clientHello(id, { pairing_code: "222222", client_pubkey: `limC-${runId}` })
    );
    const w = await c.waitWelcome();
    assert(w.device_online === true, "fresh-code client welcome device_online != true");
    await d.waitFor((f) => f.type === "pairing_completed", 5000, "pairing_completed after fresh code");
  });

  // C2 setup (last phase-1 step): pair with device offline, queue 2.
  await runTest("C2.0 setup: offline pairing + queue 2 before restart", async () => {
    const d = await connectHello(
      c2Link,
      deviceHello(c2Link, { pubkey: C2_DEVICE_PUBKEY, pairing_code: "111111" })
    );
    await d.waitWelcome();
    d.terminate();
    await sleep(700);
    const c = await connectHello(
      c2Link,
      clientHello(c2Link, { pairing_code: "111111", client_pubkey: C2_CLIENT_PUBKEY })
    );
    const w = await c.waitWelcome();
    assert(w.device_online === false, "C2 setup client welcome device_online != false");
    c.send({ type: "exec", id: "c2-0" });
    c.send({ type: "exec", id: "c2-1" });
    await sleep(500);
    c.terminate();
    await sleep(300);
  });

  // C3 setup: device announces its code in the hello, then leaves
  // WITHOUT any client pairing. The code must survive the restart.
  await runTest("C3.0 setup: hello-announced code, unpaired, before restart", async () => {
    const d = await connectHello(
      c3Link,
      deviceHello(c3Link, { pubkey: C3_DEVICE_PUBKEY, pairing_code: "333333" })
    );
    await d.waitWelcome();
    d.terminate();
    await sleep(300);
  });

  // C4 setup: device announces its code via a pairing_code rotation
  // frame mid-session, then leaves unpaired. Must also survive.
  await runTest("C4.0 setup: frame-announced code, unpaired, before restart", async () => {
    const d = await connectHello(
      c4Link,
      deviceHello(c4Link, { pubkey: C4_DEVICE_PUBKEY })
    );
    await d.waitWelcome();
    d.send({ type: "pairing_code", code: "444444" });
    await sleep(650);
    d.terminate();
    await sleep(300);
  });

  // C5 setup: pair with code A (burns it), then the device ROTATES
  // to code B via a pairing_code frame, then leaves. Code B must
  // survive the restarts and pair a new client in phase 3 (C5.1).
  await runTest("C5.0 setup: pair burns code A, device rotates to code B, before restart", async () => {
    const d = await connectHello(
      c5Link,
      deviceHello(c5Link, { pubkey: C5_DEVICE_PUBKEY, pairing_code: "555555" })
    );
    await d.waitWelcome();
    const c1 = await connectHello(
      c5Link,
      clientHello(c5Link, { pairing_code: "555555", client_pubkey: C5_CLIENT1_PUBKEY })
    );
    await c1.waitWelcome();
    await d.waitFor(
      (f) => f.type === "client_key" && f.pubkey === C5_CLIENT1_PUBKEY,
      5000,
      "C5 initial client_key"
    );
    d.send({ type: "pairing_code", code: "666666" });
    await sleep(650);
    d.terminate();
    await sleep(300);
  });

  // ---------- restart for C2 ----------
  await stopServer(server);
  server = null;
  console.log("wrangler dev stopped; restarting with same persist dir");
  server = await startServer();
  console.log("wrangler dev ready (phase 2)");

  await runTest("C2.1 device reconnect after restart: pins + pending + queue flush", async () => {
    const d = await connectHello(c2Link, deviceHello(c2Link, { pubkey: C2_DEVICE_PUBKEY }));
    const w = await d.waitWelcome();
    assert(w.device_online === true, "welcome device_online != true after restart");
    await d.waitFor((f) => f.type === "exec" && f.id === "c2-1", 6000, "second queued exec");
    const iKey = d.idx((f) => f.type === "client_key");
    const iCompleted = d.idx((f) => f.type === "pairing_completed");
    const i0 = d.idx((f) => f.type === "exec" && f.id === "c2-0");
    const i1 = d.idx((f) => f.type === "exec" && f.id === "c2-1");
    assert(iKey >= 0, "no client_key after restart");
    assert(
      d.frames[iKey].pubkey === C2_CLIENT_PUBKEY,
      `client_key pubkey mismatch after restart: ${JSON.stringify(d.frames[iKey])}`
    );
    assert(iCompleted >= 0, "pairing_completed (pending) not delivered after restart");
    assert(i0 >= 0 && i1 >= 0, "queued exec frames missing after restart");
    assert(
      iKey < iCompleted && iCompleted < i0 && i0 < i1,
      `flush order wrong: key=${iKey} completed=${iCompleted} c2-0=${i0} c2-1=${i1}`
    );
    // Keep this device socket for the next check via a global.
    globalThis.__c2Device = d;
    currentConns = currentConns.filter((c) => c !== d);
  });

  await runTest("C2.2 client reconnect after restart: paired flag intact", async () => {
    const d = globalThis.__c2Device;
    const c = await connectHello(c2Link, clientHello(c2Link, {}));
    const w = await c.waitWelcome();
    assert(w.device_online === true, "client welcome device_online != true (device should be online)");
    if (d) d.terminate();
  });

  // The defect regression: before the fix, the code announced in
  // C3.0/C4.0 lived only in the previous isolate's memory, so these
  // pairing attempts were closed with 1008.
  await runTest("C3.1 hello-announced pairing code survives restart", async () => {
    const c = await connectHello(
      c3Link,
      clientHello(c3Link, { pairing_code: "333333", client_pubkey: C3_CLIENT_PUBKEY })
    );
    const w = await c.waitWelcome();
    assert(w.device_online === false, "client welcome device_online != false (device offline)");
  });

  await runTest("C4.1 frame-announced pairing code survives restart", async () => {
    const c = await connectHello(
      c4Link,
      clientHello(c4Link, { pairing_code: "444444", client_pubkey: C4_CLIENT_PUBKEY })
    );
    const w = await c.waitWelcome();
    assert(w.device_online === false, "client welcome device_online != false (device offline)");
  });

  // ---------- second restart: burn persistence ----------
  await stopServer(server);
  server = null;
  console.log("wrangler dev stopped; restarting again with same persist dir");
  server = await startServer();
  console.log("wrangler dev ready (phase 3)");

  // C3.1 burned code 333333. If the burn were not persisted, the
  // restored code would match a re-presented 333333 and trigger a
  // fresh pairing (pin replacement + pairing_completed). It must not.
  await runTest("C3.2 burned code stays burned after another restart", async () => {
    const d = await connectHello(c3Link, deviceHello(c3Link, { pubkey: C3_DEVICE_PUBKEY }));
    await d.waitWelcome();
    // Pending pairing from C3.1 (device was offline) is delivered.
    await d.waitFor(
      (f) => f.type === "client_key" && f.pubkey === C3_CLIENT_PUBKEY,
      5000,
      "client_key from pending C3.1 pairing"
    );
    await d.waitFor((f) => f.type === "pairing_completed", 5000, "pending pairing_completed");
    await sleep(300);
    const mark = d.frames.length;
    const cOld = await connectHello(
      c3Link,
      clientHello(c3Link, { pairing_code: "333333", client_pubkey: `CX-${runId}` })
    );
    const wOld = await cOld.waitWelcome();
    assert(wOld.device_online === true, "old-code client welcome device_online != true");
    await sleep(700);
    const after = d.frames.slice(mark);
    assert(
      !after.some((f) => f.type === "pairing_completed"),
      `burned code produced a pairing_completed: ${JSON.stringify(after)}`
    );
    assert(
      !after.some((f) => f.type === "client_key"),
      `burned code produced a client_key: ${JSON.stringify(after)}`
    );
  });

  // C5.1: two restarts have passed since C5.0. The rotated code B
  // (666666) must still be the expected code: presenting it pairs a
  // new client (pin replacement), while the burned code A (555555)
  // must not pair.
  await runTest("C5.1 rotated pairing code survives restart", async () => {
    const d = await connectHello(c5Link, deviceHello(c5Link, { pubkey: C5_DEVICE_PUBKEY }));
    await d.waitWelcome();
    await sleep(300);
    // Burned code A: normal connect on the paired room, no pairing.
    const mark = d.frames.length;
    const cOld = await connectHello(
      c5Link,
      clientHello(c5Link, { pairing_code: "555555", client_pubkey: `CX5-${runId}` })
    );
    const wOld = await cOld.waitWelcome();
    assert(wOld.device_online === true, "old-code client welcome device_online != true");
    await sleep(700);
    const afterOld = d.frames.slice(mark);
    assert(
      !afterOld.some((f) => f.type === "pairing_completed"),
      `burned code A produced a pairing_completed: ${JSON.stringify(afterOld)}`
    );
    assert(
      !afterOld.some((f) => f.type === "client_key"),
      `burned code A produced a client_key: ${JSON.stringify(afterOld)}`
    );
    // Rotated code B: re-pair replaces the pin.
    const mark2 = d.frames.length;
    const c2 = await connectHello(
      c5Link,
      clientHello(c5Link, { pairing_code: "666666", client_pubkey: C5_CLIENT2_PUBKEY })
    );
    await c2.waitWelcome();
    await d.waitFor(
      (f) => f.type === "client_key" && f.pubkey === C5_CLIENT2_PUBKEY,
      5000,
      "re-pair client_key from rotated code"
    );
    const slice = d.frames.slice(mark2);
    const iCompleted = slice.findIndex((f) => f.type === "pairing_completed");
    const iKey = slice.findIndex(
      (f) => f.type === "client_key" && f.pubkey === C5_CLIENT2_PUBKEY
    );
    assert(iCompleted >= 0, "rotated code produced no pairing_completed");
    assert(iCompleted < iKey, "rotated re-pair order: pairing_completed must precede client_key");
  });

  // ---------- C6: no RELAY_TOKEN configured -> fail closed ----------
  // A second wrangler instance WITHOUT the --var token: the Worker
  // must reject every hello, including one presenting the pre-fix
  // fallback string and one presenting this suite's real token.
  const barePersist = fs.mkdtempSync(path.join(os.tmpdir(), "muse-relay-bare-"));
  let bare = null;
  try {
    bare = await startServer({ port: BARE_PORT, withToken: false, persist: barePersist });
    console.log("wrangler dev ready (bare, no token configured)");
    await runTest("C6.1 unset relay token rejects the old fallback value", async () => {
      const id = link("bare1");
      await expectClose(
        id,
        { token: OLD_FALLBACK, role: "device", link_id: id },
        "unset token must reject the old fallback",
        BARE_PORT
      );
    });
    await runTest("C6.2 unset relay token rejects any presented token", async () => {
      const id = link("bare2");
      await expectClose(
        id,
        { token: TOKEN, role: "device", link_id: id },
        "unset token must reject a device hello",
        BARE_PORT
      );
      await expectClose(
        id,
        { token: TOKEN, role: "client", link_id: id },
        "unset token must reject a client hello",
        BARE_PORT
      );
    });
  } finally {
    if (bare) await stopServer(bare, BARE_PORT);
  }
} catch (e) {
  record("harness", false, String(e && e.message ? e.message : e).slice(0, 800));
} finally {
  cleanupConns();
  if (server) await stopServer(server);
}

const pass = results.filter((r) => r.pass).length;
const fail = results.length - pass;
console.log(`PASS=${pass} FAIL=${fail}`);
process.exit(fail > 0 ? 1 : 0);
