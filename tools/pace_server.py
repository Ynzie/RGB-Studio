"""Stands in for OpenRGB with one motherboard on it, and notes when each frame
arrives. For tools/smoke-pace.ps1: python pace_server.py <file for the times>"""

import socketserver
import struct
import sys
import time

LEDS = 39


def text(s):
    s = s.encode() + b"\0"
    return struct.pack("<H", len(s)) + s


def board():
    b = struct.pack("<i", 0)
    for s in ("Test board", "Vendor", "Description", "1.0", "pace", ""):
        b += text(s)
    # One mode, Direct, which it is in already.
    b += struct.pack("<Hi", 1, 0) + text("Direct")
    b += struct.pack("<13I", 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0)[:48] + struct.pack("<H", 0)
    b += struct.pack("<H", 1) + text("JRAINBOW2") + struct.pack("<4I", 1, 0, 240, LEDS)
    b += struct.pack("<HH", 0, 0)
    b += struct.pack("<H", LEDS)
    for i in range(LEDS):
        b += text("LED %d" % i) + struct.pack("<I", i)
    b += struct.pack("<H", LEDS) + bytes(4 * LEDS)
    return struct.pack("<I", len(b) + 4) + b


class App(socketserver.BaseRequestHandler):
    def get(self, n):
        out = b""
        while len(out) < n:
            part = self.request.recv(n - len(out))
            if not part:
                raise ConnectionError
            out += part
        return out

    def handle(self):
        try:
            while True:
                device, command, size = struct.unpack("<4x3I", self.get(16))
                self.get(size)
                answer = {
                    0: lambda: struct.pack("<I", 1),
                    1: board,
                    40: lambda: struct.pack("<I", 4),
                }.get(command)
                if answer:
                    body = answer()
                    self.request.sendall(b"ORGB" + struct.pack("<3I", device, command, len(body)) + body)
                elif command == 1050:
                    times.write("%.3f\n" % (time.perf_counter() * 1000))
        except OSError:
            pass


class Server(socketserver.ThreadingTCPServer):
    daemon_threads = True
    allow_reuse_address = True


times = open(sys.argv[1], "w", buffering=1)
with Server(("127.0.0.1", 6742), App) as server:
    server.serve_forever()
