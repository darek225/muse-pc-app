#!/usr/bin/env python3
"""freeze_proxy.py - a TCP proxy that can blackhole ONE connection.

Usage: freeze_proxy.py <listen_port> <target_port> <control_file>

Forwards every accepted connection to 127.0.0.1:<target_port>.
When <control_file> comes into existence, the FIRST accepted
connection freezes permanently: both pump threads stop reading and
forwarding, but neither socket is closed. No FIN, no RST, no bytes
in either direction - the exact half-open shape of the 2026-11-21
Muse PC incident, where the device's TCP socket to the relay read
Established locally for ~3 hours while nothing could traverse it.
Later connections are never frozen, so a client that tears down
the dead session and reconnects recovers through the same proxy.
"""
import socket
import sys
import threading
import time

listen_port = int(sys.argv[1])
target_port = int(sys.argv[2])
control_file = sys.argv[3]

lock = threading.Lock()
conn_count = 0
freeze_first = threading.Event()


def watch_control_file():
    while True:
        try:
            with open(control_file, "rb"):
                freeze_first.set()
                return
        except OSError:
            time.sleep(0.1)


def pump(src, dst, frozen):
    try:
        while True:
            if frozen is not None and frozen.is_set():
                # Blackhole: do not read, do not forward, do not
                # close. Bytes stall in kernel buffers; both peers
                # keep an Established socket that carries nothing.
                time.sleep(0.2)
                continue
            src.settimeout(0.5)
            try:
                data = src.recv(65536)
            except socket.timeout:
                continue
            if not data:
                break
            dst.sendall(data)
    except OSError:
        pass
    finally:
        for s in (src, dst):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def handle(client):
    global conn_count
    with lock:
        conn_count += 1
        n = conn_count
    server = socket.create_connection(("127.0.0.1", target_port))
    frozen = freeze_first if n == 1 else None
    t1 = threading.Thread(target=pump, args=(client, server, frozen), daemon=True)
    t2 = threading.Thread(target=pump, args=(server, client, frozen), daemon=True)
    t1.start()
    t2.start()
    t1.join()
    t2.join()
    client.close()
    server.close()


def main():
    threading.Thread(target=watch_control_file, daemon=True).start()
    ls = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    ls.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    ls.bind(("127.0.0.1", listen_port))
    ls.listen(16)
    print(f"freeze_proxy listening {listen_port} -> {target_port}", flush=True)
    while True:
        client, _ = ls.accept()
        threading.Thread(target=handle, args=(client,), daemon=True).start()


if __name__ == "__main__":
    main()
