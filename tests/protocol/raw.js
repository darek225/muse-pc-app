#!/usr/bin/env node
// raw.js — raw-protocol WebSocket client helper for the Muse PC
// protocol suites. Uses only Node built-ins (global WebSocket,
// node:crypto). No npm dependencies.
//
// It connects to a relay, sends a Hello frame, optionally sends one
// or more request frames (plain, or wrapped in a signed envelope
// when a client key seed is supplied), prints every received frame
// as `RECV <json>`, and exits when a frame matching --match arrives
// (exit 0), when the connection closes first (prints `CLOSED`,
// exit 3), or on --timeout (exit 2).
//
// Usage:
//   node raw.js --url ws://127.0.0.1:PORT --link dev-link \
//     [--token <token>]          relay token (or $MUSE_LINK_TOKEN;
//                                required, no default) \
//     [--code 123456]            pairing code to present in Hello
//     [--keyfile <path>]         client key file (hex secret); its
//                                pubkey rides the Hello and request
//                                frames are sent signed
//     [--keyless]                Hello carries NO client_pubkey and
//                                frames are sent unsigned (default
//                                when --keyfile is absent)
//     [--send '<json>']...       frame(s) to send after Welcome
//     [--send-file <path>]       read one frame (JSON) from a file
//     [--match '<substring>']    exit 0 when a received frame's JSON
//                                contains this substring
//     [--match-type exec_done]   shorthand: match "type":"<t>"
//     [--timeout 15000]          overall timeout in ms
//     [--close-wait 1500]        after a match, keep printing for
//                                this many ms before exiting
//
// Special send values:
//   @SIGNED:<json>   sign the given inner frame with --keyfile's key
//                    and send the {"type":"signed",...} envelope
//   @TAMPER:<json>   sign, then flip one payload byte before sending
//                    (device must refuse: bad signature)
//   @WRONGKEY:<json> sign with a fresh random key (bad signature)
//
// Exit codes: 0 = matched (or all sends done and close-wait elapsed
// with no --match), 2 = timeout, 3 = closed before match.
'use strict';
const fs = require('node:fs');
const crypto = require('node:crypto');

function arg(name, def) {
  const i = process.argv.indexOf('--' + name);
  return i >= 0 && i + 1 < process.argv.length ? process.argv[i + 1] : def;
}
function argsAll(name) {
  const out = [];
  for (let i = 0; i < process.argv.length; i++) {
    if (process.argv[i] === '--' + name && i + 1 < process.argv.length) out.push(process.argv[i + 1]);
  }
  return out;
}
function has(name) { return process.argv.includes('--' + name); }

const url = arg('url');
const link = arg('link', 'dev-link');
const token = arg('token', process.env.MUSE_LINK_TOKEN || null);
const code = arg('code', null);
const keyfile = arg('keyfile', null);
const timeoutMs = parseInt(arg('timeout', '15000'), 10);
const closeWait = parseInt(arg('close-wait', '800'), 10);
let match = arg('match', null);
const matchType = arg('match-type', null);
if (!match && matchType) match = '"type":"' + matchType + '"';

if (!url) { console.error('raw.js: --url is required'); process.exit(64); }
if (!token) {
  console.error('raw.js: relay token not configured: pass --token or set MUSE_LINK_TOKEN');
  process.exit(64);
}

// ---- Ed25519 from a 32-byte seed (node:crypto) ----
function keypairFromSeed(seed) {
  const pkcs8 = Buffer.concat([
    Buffer.from('302e020100300506032b657004220420', 'hex'), seed]);
  const priv = crypto.createPrivateKey({ key: pkcs8, format: 'der', type: 'pkcs8' });
  const pubObj = crypto.createPublicKey(priv);
  const spki = pubObj.export({ format: 'der', type: 'spki' });
  const rawPub = spki.subarray(spki.length - 32);
  return { priv, pubHex: rawPub.toString('hex') };
}
function loadKey(file) {
  const seed = Buffer.from(fs.readFileSync(file, 'utf8').trim(), 'hex');
  if (seed.length !== 32) throw new Error('key file must hold 32 bytes as hex');
  return keypairFromSeed(seed);
}
function signPayload(kp, payloadStr) {
  const sig = crypto.sign(null, Buffer.from(payloadStr, 'utf8'), kp.priv);
  return JSON.stringify({ type: 'signed', payload: payloadStr, sig: sig.toString('hex') });
}

let kp = null;
if (keyfile) kp = loadKey(keyfile);

const sends = argsAll('send');
const sendFile = arg('send-file', null);
if (sendFile) sends.push(fs.readFileSync(sendFile, 'utf8').trim());

function expandSend(s) {
  if (s.startsWith('@SIGNED:')) {
    if (!kp) throw new Error('@SIGNED requires --keyfile');
    return signPayload(kp, s.slice('@SIGNED:'.length));
  }
  if (s.startsWith('@TAMPER:')) {
    if (!kp) throw new Error('@TAMPER requires --keyfile');
    const inner = s.slice('@TAMPER:'.length);
    const env = JSON.parse(signPayload(kp, inner));
    // Flip one byte inside the payload after signing.
    const p = env.payload;
    const mid = Math.floor(p.length / 2);
    env.payload = p.slice(0, mid) + (p[mid] === 'A' ? 'B' : 'A') + p.slice(mid + 1);
    return JSON.stringify(env);
  }
  if (s.startsWith('@WRONGKEY:')) {
    const other = keypairFromSeed(crypto.randomBytes(32));
    return signPayload(other, s.slice('@WRONGKEY:'.length));
  }
  if (kp && !has('plain')) return signPayload(kp, s);
  return s;
}

const hello = { type: 'hello', role: 'client', link_id: link, token };
if (code !== null) hello.pairing_code = code;
if (kp) hello.client_pubkey = kp.pubHex;

const connectUrl = url.includes('link=')
  ? url
  : url + (url.includes('?') ? '&' : '?') + 'link=' + encodeURIComponent(link);

let done = false;
let matched = false;
const timer = setTimeout(() => {
  if (!done) { console.log('TIMEOUT'); finish(match ? 2 : 0); }
}, timeoutMs);

function finish(codeExit) {
  if (done) return;
  done = true;
  clearTimeout(timer);
  try { ws.close(); } catch {}
  process.exit(codeExit);
}

const ws = new WebSocket(connectUrl);
ws.addEventListener('open', () => { ws.send(JSON.stringify(hello)); });
ws.addEventListener('message', (ev) => {
  const text = String(ev.data);
  console.log('RECV ' + text);
  let frame = null;
  try { frame = JSON.parse(text); } catch {}
  if (frame && frame.type === 'welcome') {
    for (const s of sends) {
      try { ws.send(expandSend(s)); } catch (e) { console.error('send error: ' + e.message); }
    }
    if (!match) setTimeout(() => finish(0), closeWait);
  }
  if (match && text.includes(match)) {
    matched = true;
    setTimeout(() => finish(0), closeWait);
  }
});
ws.addEventListener('close', () => {
  console.log('CLOSED');
  finish(matched ? 0 : 3);
});
ws.addEventListener('error', () => {
  // The close event carries the outcome; nothing extra to print.
});
