#!/usr/bin/env node
// echo-mcp.js — trivial MCP echo server (stdio JSON-RPC 2.0) used
// by run_tests_phase3.sh test8. Speaks just enough of the MCP
// handshake for link-core's McpHost: initialize, tools/list (one
// tool named "echo"), tools/call (returns the call arguments back
// as a text content block). No dependencies.
'use strict';
const readline = require('node:readline');

const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  let msg;
  try { msg = JSON.parse(line); } catch { return; }
  if (msg.method === 'initialize') {
    reply(msg.id, {
      protocolVersion: '2024-11-05',
      capabilities: {},
      serverInfo: { name: 'echo', version: '0.1' },
    });
  } else if (msg.method === 'tools/list') {
    reply(msg.id, {
      tools: [{
        name: 'echo',
        description: 'Echo the arguments back',
        inputSchema: { type: 'object' },
      }],
    });
  } else if (msg.method === 'tools/call') {
    const args = (msg.params && msg.params.arguments) || {};
    reply(msg.id, {
      content: [{ type: 'text', text: JSON.stringify(args) }],
    });
  } else if (msg.id !== undefined && msg.id !== null) {
    reply(msg.id, {});
  }
});

function reply(id, result) {
  if (id === undefined || id === null) return;
  process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id, result }) + '\n');
}
