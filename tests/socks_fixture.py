#!/usr/bin/env python3
"""Local-only SOCKS5 fixture for sessions.py. Never forwards requests."""
from pathlib import Path
import socket
import threading


def serve(conn):
    with conn:
        conn.settimeout(3)
        f = conn.makefile('rb')
        if f.read(3) != b'\x05\x01\x00':
            return
        conn.sendall(b'\x05\x00')
        if f.read(4) != b'\x05\x01\x00\x03':
            return
        host = f.read(f.read(1)[0]).decode('ascii')
        port = int.from_bytes(f.read(2), 'big')
        if host not in ('127.0.0.1', 'oxyd-test.invalid', 'example.onion'):
            conn.sendall(b'\x05\x02\x00\x01' + bytes(6))
            return
        with (Path.home() / 'seen').open('a') as log:
            print(host, port, file=log)
        conn.sendall(b'\x05\x00\x00\x01' + bytes(6))
        if f.readline().startswith(b'GET '):
            conn.sendall(b'HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n'
                         b'Content-Length: 7\r\nConnection: close\r\n\r\nproxied')


with socket.socket() as listener:
    listener.bind(('127.0.0.1', 0))
    listener.listen()
    listener.settimeout(.1)
    print('Opened Socks listener connection (ready) on 127.0.0.1:'
          + str(listener.getsockname()[1]), flush=True)
    print('Bootstrapped 100% (done)', flush=True)
    while not (Path.home() / 'stop').exists():
        try:
            client, _ = listener.accept()
        except TimeoutError:
            continue
        threading.Thread(target=serve, args=(client,), daemon=True).start()