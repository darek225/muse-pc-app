#!/usr/bin/env node
// api_client.js — test client for the local agent-API endpoint
// (SPEC_API.md) used by run_tests_api.sh. Node built-ins only
// (global WebSocket). It connects to ws://127.0.0.1:<port>,
// authenticates with the install token, runs one scenario, and
// prints every received frame as `RECV <rel_ms> <json>`, then a
// final verdict line:
//   RESULT <scenario> ok
//   RESULT <scenario> fail: <reason>
// Exit code 0 on ok, 1 on fail.
//
// Scenarios:
//   auth-bad        wrong token -> error code unauthorized, no ready
//   auth-ok         correct token -> ready (optionally checks
//                   ready.agent_subscribed via --expect-subscribed)
//   batch-ok        3 wait steps -> 3 step frames in order + done
//   batch-reject    [wait, key] -> one batch_rejected error naming
//                   step_index 1 / kind key, zero step/done frames
//   prompt-nosub    prompt -> error code no_agent_subscribed
//   prompt          prompt answered by a subscriber (the suite
//                   drives muse-link api-listen over a FIFO):
//                   asserts chunk reassembly == --expect, the
//                   done frame's escalated flag == --escalated,
//                   and (with >= 2 chunks) first-chunk arrival
//                   strictly before the last chunk (streaming).
//
// Options: --port N --token-file PATH | --token VALUE
//          --id ID --prompt TEXT --lane fast|full|auto
//          --expect TEXT --escalated true|false
//          --expect-subscribed true|false --timeout MS
'use strict';

function arg(name, def) {
  const i = process.argv.indexOf('--' + name);
  return i >= 0 && i + 1 < process.argv.length ? process.argv[i + 1] : def;
}

const PORT = arg('port', '58742');
const SCENARIO = arg('scenario', '');
const ID = arg('id', 't1');
const TIMEOUT = parseInt(arg('timeout', '20000'), 10);
let TOKEN = arg('token', null);
const tokenFile = arg('token-file', null);
if (!TOKEN && tokenFile) {
  TOKEN = require('node:fs').readFileSync(tokenFile, 'utf8').trim();
}
if (!TOKEN) {
  console.log(`RESULT ${SCENARIO} fail: no token supplied`);
  process.exit(1);
}

const t0 = Date.now();
const frames = []; // {rel, v}
let waiters = [];
function note(v) {
  const rel = Date.now() - t0;
  frames.push({ rel, v });
  console.log(`RECV ${rel} ${JSON.stringify(v)}`);
  const w = waiters;
  waiters = [];
  for (const fn of w) fn();
}
function waitFor(pred, timeoutMs, desc) {
  return new Promise((resolve, reject) => {
    const deadline = Date.now() + timeoutMs;
    const check = () => {
      const hit = frames.find((f) => pred(f.v));
      if (hit) return resolve(hit);
      if (Date.now() > deadline)
        return reject(new Error(`timeout waiting for ${desc}`));
      waiters.push(check);
      // Also re-check on a timer in case no more frames arrive.
      setTimeout(check, 100).unref();
    };
    check();
  });
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let done = false;
function verdict(ok, reason) {
  if (done) return;
  done = true;
  console.log(
    ok ? `RESULT ${SCENARIO} ok` : `RESULT ${SCENARIO} fail: ${reason}`
  );
  process.exit(ok ? 0 : 1);
}
setTimeout(() => verdict(false, `overall timeout ${TIMEOUT}ms`), TIMEOUT);

const ws = new WebSocket(`ws://127.0.0.1:${PORT}`);
ws.addEventListener('message', (ev) => {
  try {
    note(JSON.parse(ev.data));
  } catch {
    /* non-JSON frame: ignore */
  }
});
ws.addEventListener('error', () => verdict(false, 'websocket error'));
ws.addEventListener('open', async () => {
  const send = (v) => ws.send(JSON.stringify(v));
  try {
    if (SCENARIO === 'auth-bad') {
      send({ type: 'auth', token: 'wrong-token-for-suite' });
      const f = await waitFor(
        (v) => v.type === 'error',
        5000,
        'unauthorized error frame'
      );
      if (f.v.code !== 'unauthorized')
        return verdict(false, `error code is ${f.v.code}, want unauthorized`);
      if (frames.some((x) => x.v.type === 'ready'))
        return verdict(false, 'a ready frame arrived despite bad token');
      return verdict(true);
    }

    send({ type: 'auth', token: TOKEN });
    const ready = await waitFor((v) => v.type === 'ready', 5000, 'ready frame');
    const expSub = arg('expect-subscribed', null);
    if (expSub !== null) {
      const want = expSub === 'true';
      if (ready.v.agent_subscribed !== want)
        return verdict(
          false,
          `ready.agent_subscribed is ${ready.v.agent_subscribed}, want ${want}`
        );
    }
    if (SCENARIO === 'auth-ok') return verdict(true);

    if (SCENARIO === 'batch-ok' || SCENARIO === 'batch-reject') {
      const steps =
        SCENARIO === 'batch-ok'
          ? [
              { kind: 'wait', ms: 60 },
              { kind: 'wait', ms: 60 },
              { kind: 'wait', ms: 60 },
            ]
          : [
              { kind: 'wait', ms: 60 },
              { kind: 'key', keys: 'enter' },
            ];
      send({ type: 'submit', id: ID, kind: 'batch', steps });
      if (SCENARIO === 'batch-reject') {
        const f = await waitFor(
          (v) => v.type === 'error' && v.id === ID,
          8000,
          'batch_rejected error'
        );
        if (f.v.code !== 'batch_rejected')
          return verdict(false, `error code is ${f.v.code}, want batch_rejected`);
        if (f.v.step_index !== 1 || f.v.kind !== 'key')
          return verdict(
            false,
            `rejection names step_index=${f.v.step_index} kind=${f.v.kind}, want 1/key`
          );
        await sleep(900); // catch any stray execution frames
        if (frames.some((x) => x.v.type === 'step' && x.v.id === ID))
          return verdict(false, 'a step frame arrived for a rejected batch');
        if (frames.some((x) => x.v.type === 'done' && x.v.id === ID))
          return verdict(false, 'a done frame arrived for a rejected batch');
        return verdict(true);
      }
      const doneF = await waitFor(
        (v) => v.type === 'done' && v.id === ID,
        10000,
        'batch done frame'
      );
      const stepsGot = frames.filter((x) => x.v.type === 'step' && x.v.id === ID);
      if (stepsGot.length !== 3)
        return verdict(false, `got ${stepsGot.length} step frames, want 3`);
      for (let i = 0; i < 3; i++) {
        if (stepsGot[i].v.index !== i || stepsGot[i].v.ok !== true)
          return verdict(
            false,
            `step frame ${i} is index=${stepsGot[i].v.index} ok=${stepsGot[i].v.ok}`
          );
      }
      if (doneF.v.kind !== 'batch' || doneF.v.steps_executed !== 3)
        return verdict(
          false,
          `done kind=${doneF.v.kind} steps_executed=${doneF.v.steps_executed}`
        );
      return verdict(true);
    }

    if (SCENARIO === 'prompt-nosub' || SCENARIO === 'prompt') {
      const submit = {
        type: 'submit',
        id: ID,
        kind: 'prompt',
        prompt: arg('prompt', 'say hello'),
      };
      const lane = arg('lane', null);
      if (lane) submit.lane = lane;
      send(submit);
      if (SCENARIO === 'prompt-nosub') {
        const f = await waitFor(
          (v) => v.type === 'error' && v.id === ID,
          TIMEOUT - 1000,
          'no_agent_subscribed error'
        );
        if (f.v.code !== 'no_agent_subscribed')
          return verdict(
            false,
            `error code is ${f.v.code}, want no_agent_subscribed`
          );
        return verdict(true);
      }
      const doneF = await waitFor(
        (v) => v.type === 'done' && v.id === ID,
        TIMEOUT - 1000,
        'prompt done frame'
      );
      const chunks = frames.filter((x) => x.v.type === 'chunk' && x.v.id === ID);
      const text = chunks.map((c) => c.v.text).join('');
      const expect = arg('expect', null);
      if (expect !== null && text !== expect)
        return verdict(false, `reassembled ${JSON.stringify(text)}, want ${JSON.stringify(expect)}`);
      const expEsc = arg('escalated', null);
      if (expEsc !== null) {
        const want = expEsc === 'true';
        const sawFrame = frames.some((x) => x.v.type === 'escalated' && x.v.id === ID);
        if (sawFrame !== want)
          return verdict(false, `escalated frame seen=${sawFrame}, want ${want}`);
        if (doneF.v.escalated !== want)
          return verdict(false, `done.escalated=${doneF.v.escalated}, want ${want}`);
      }
      if (chunks.length >= 2) {
        const first = chunks[0].rel;
        const last = chunks[chunks.length - 1].rel;
        console.log(`FIRST_CHUNK_MS ${first} LAST_CHUNK_MS ${last}`);
        if (!(first < last))
          return verdict(false, `chunks not streamed: first=${first} last=${last}`);
      }
      return verdict(true);
    }

    verdict(false, `unknown scenario ${SCENARIO}`);
  } catch (e) {
    verdict(false, e.message);
  }
});
