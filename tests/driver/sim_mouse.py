"""Simulated Logitech mice, and a stand-in for the `hid` module to reach them.

The new mouse holds the bytes that were read from a real PRO X SUPERLIGHT 2c.
Time is simulated too (`Clock`), so that waiting for a sleeping mouse costs
nothing.
"""
import struct

SET, ONBOARD, DPI, EXT_DPI, RATE, EXT_RATE, BATTERY, INFO, NAME = (
    0x0001, 0x8100, 0x2201, 0x2202, 0x8060, 0x8061, 0x1004, 0x0003, 0x0005)
CABLE_PID, RECEIVER_PID = 0xC09F, 0xC54D
SIZE = 255


def crc16(data):
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021 if crc & 0x8000 else crc << 1) & 0xFFFF
    return crc


def signed(body):
    """A sector's bytes with their checksum."""
    return bytes(body) + struct.pack(">H", crc16(body))


def blank():
    return b"\xff" * SIZE


def profile7(head="06030200"):
    data = bytearray(blank()[:-2])
    start = bytes.fromhex(
        head + "2003200302" "b004b00402" "4006400602" "6009600902" "800c800c02"
        "00000000ff00ffffffffffffffffff" "3c002c01"
        "8001000180010002800100048001000880010010")
    data[:len(start)] = start
    data[208:253] = bytes.fromhex(
        "0300000000001f40000000" "0300000000001f40000000"
        "0300000000001f40320000" "0300000000001f40320000" "03")
    return data


def profile5():
    data = bytearray(blank()[:-2])
    data[0:3] = bytes([1, 1, 0])
    struct.pack_into("<5H", data, 3, 400, 800, 1600, 0, 0)
    data[13:28] = bytes(range(13, 28))
    data[28:32] = bytes.fromhex("3c002c01")
    data[32:56] = bytes.fromhex("8001000180010002800100048001000880010010" "90050000")
    return data


def directory(count):
    # The first is in use, the others aren't.
    data = bytearray(blank()[:-2])
    for k in range(count):
        data[4 * k:4 * k + 4] = bytes([0, k + 1, k == 0, 0xFF])
    return signed(data)


class Clock:
    """Stands in for the `time` module."""

    def __init__(self):
        self.now = 1000.0

    def time(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds

    def strftime(self, _format):
        return ""


class SimMouse:
    def __init__(self, features, sectors, desc, name, unit=b"\x12\x34\x56\x78"):
        self.index = {f: k + 1 for k, f in enumerate(features)}
        self.features = {k: f for f, k in self.index.items()}
        self.sectors = dict(sectors)
        self.desc = desc            # the answer of 0x8100 fn0
        self.name = name.encode()
        self.unit = unit
        self.current = 1
        self.mode = 1               # 2: a program on the PC is in charge
        self.percent, self.charge = 84, 0
        self.live = 1600
        self.asleep_until = 0       # by the clock; None: for good
        self.log = []               # (feature, function, parameters)
        self.on_call = None         # called before each answer; a number is an error to answer
        self.late = 0               # the next answer comes this many seconds late
        self.on_store = None        # changes what is stored
        self.writing = None
        self.read_error = None      # (sector, offset) that fails once

    @property
    def writes(self):
        """The sectors that were written."""
        return [(p[0] << 8) | p[1] for f, fn, p in self.log if (f, fn) == (ONBOARD, 6)]

    def answer(self, index, fn, p):
        """16 bytes, or an error's number."""
        if index == 0:
            if fn == 0:
                return bytes([self.index.get((p[0] << 8) | p[1], 0)])
            return bytes([4, 2, p[2]])
        feature = self.features.get(index)
        self.log.append((feature, fn, bytes(p)))
        handler = getattr(self, f"f{feature:04x}", None) if feature else None
        return handler(fn, p) if handler else 6

    def f0001(self, fn, p):
        return bytes([len(self.index)]) if fn == 0 else struct.pack(">H", self.features[p[0]])

    def f0003(self, fn, _p):
        return bytes([3]) + self.unit + bytes.fromhex("000c40b0c09f0000") if fn == 0 else 7

    def f0005(self, fn, p):
        return bytes([len(self.name)]) if fn == 0 else self.name[p[0]:p[0] + 16]

    def f1004(self, fn, _p):
        return bytes([self.percent, 8, self.charge, 1]) if fn == 1 else 7

    def f2201(self, fn, p):
        if fn == 1:
            return bytes.fromhex("000064e0326400")
        if fn == 3:
            self.live = (p[1] << 8) | p[2]
        return bytes([0]) + struct.pack(">HH", self.live, 1600)

    def f2202(self, fn, p):
        if fn == 1:
            return bytes.fromhex("00050f")
        if fn == 2:
            ends = [100, 200, 500, 1000, 2000, 5000, 10000, 20000, 32000, 44000]
            steps = [1, 2, 5, 10, 20, 50, 100, 125, 200]
            words = [ends[0]]
            for end, step in zip(ends[1:], steps):
                words += [0xE000 | step, end]
            if p[1] == 1:           # so that the two directions can be told apart
                words[-1] = 43000
            data = struct.pack(f">{len(words)}H", *words) + bytes(16)
            return bytes(p[:3]) + data[13 * p[2]:13 * p[2] + 13]
        if fn == 5:
            return bytes.fromhex("00064006400640064002")
        return 7

    def f8060(self, fn, _p):
        return bytes([0x8B]) if fn == 0 else bytes([1])

    def f8061(self, fn, p):
        return bytes([0, [0x0F, 0x7F][p[0]]]) if fn == 0 else 7

    def f8100(self, fn, p):
        sector = (p[0] << 8) | p[1]
        if fn == 0:
            return self.desc
        if fn == 2:
            return bytes([self.mode])
        if fn == 3:
            self.current = sector
            return b""
        if fn == 4:
            return struct.pack(">H", self.current)
        if fn == 5:
            offset = (p[2] << 8) | p[3]
            if self.read_error == (sector, offset):
                self.read_error = None
                raise OSError("read error")
            data = self.sectors.get(sector)
            return 2 if data is None or offset > SIZE - 16 else data[offset:offset + 16]
        if fn == 6:
            assert 0 < sector < 0x100, f"sector {sector:#x} must not be written"
            assert p[2:6] == bytes([0, 0, 0, SIZE])
            self.sectors[sector] = blank()      # the worst a real one could do
            self.writing = [sector, b""]
            return b""
        if fn == 7:
            self.writing[1] += bytes(p)
            return b""
        if fn == 8:
            sector, data = self.writing
            data = data[:SIZE]
            self.sectors[sector] = self.on_store(sector, data) if self.on_store else data
            return b""
        return 7


def new_mouse(**changes):
    """The PRO X SUPERLIGHT 2c, as it was read."""
    sectors = {0: directory(5), 1: signed(profile7()), 0x0101: bytes(profile7("03030000")) + b"\xff\xff"}
    sectors.update({k: signed(profile7("03030000")) for k in range(2, 6)})
    sectors.update({k: blank() for k in range(6, 16)})
    m = SimMouse([SET, INFO, NAME, BATTERY, EXT_DPI, EXT_RATE, ONBOARD], sectors,
                 bytes.fromhex("0107010501051000ff0a04"), "PRO X SUPERLIGHT 2c")
    for k, v in changes.items():
        setattr(m, k, v)
    return m


def old_mouse(**changes):
    sectors = {0: directory(3), 0x0101: signed(profile5())}
    sectors.update({k: signed(profile5()) for k in range(1, 4)})
    sectors.update({k: blank() for k in range(4, 16)})
    m = SimMouse([SET, INFO, NAME, BATTERY, DPI, RATE, ONBOARD], sectors,
                 bytes.fromhex("0105010301061000ff0a04"), "Older Mouse", b"\x87\x65\x43\x21")
    for k, v in changes.items():
        setattr(m, k, v)
    return m


class Hid:
    """`hid`, with `plugged` as what is connected: (path, pid, device index or
    None for a cable, mouse)."""

    def __init__(self, clock, *plugged):
        self.clock = clock
        self.plugged = list(plugged)
        self.asked = []             # device indexes that something was sent to

    def enumerate(self, vid=0, pid=0):
        out = []
        for path in dict.fromkeys(p[0] for p in self.plugged):
            of = next(p for p in self.plugged if p[0] == path)
            for page, usage in ((1, 2), (0xFF00, 1), (0xFF00, 2)):
                out.append({"path": path if (page, usage) == (0xFF00, 2) else path + b"-other",
                            "vendor_id": 0x046D, "product_id": of[1], "usage_page": page, "usage": usage,
                            "product_string": "Mouse"})
        return out

    def device(self):
        return Handle(self)


class Handle:
    def __init__(self, hid):
        self.hid = hid
        self.queue = []

    def open_path(self, path):
        if not any(p[0] == path for p in self.hid.plugged):
            raise OSError("open failed")
        self.path = path

    def close(self):
        pass

    def write(self, data):
        data = bytes(data)
        assert len(data) == 20 and data[0] == 0x11
        ports = [p for p in self.hid.plugged if p[0] == self.path]
        if not ports:
            return -1
        idx, index, fn = data[1], data[2], data[3] >> 4
        self.hid.asked.append(idx)
        for _path, _pid, at, mouse in ports:
            if at is not None and at != idx:
                continue
            error = mouse.on_call and mouse.on_call(mouse, mouse.features.get(index), fn, data[4:])
            if mouse.asleep_until is None or self.hid.clock.now < mouse.asleep_until:
                if at is None:
                    return 20
                break               # the receiver answers for it
            try:
                got = error or mouse.answer(index, fn, data[4:])
            except OSError as e:
                self.queue.append((0, e))
                return 20
            if isinstance(got, int):
                reply = bytes([0x11, idx, 0xFF, index, data[3], got])
            else:
                reply = bytes([0x11, idx, index, data[3]]) + got[:16]
            self.queue.append((self.hid.clock.now + mouse.late, list(reply + bytes(20 - len(reply)))))
            mouse.late = 0
            return 20
        self.queue.append((0, [0x10, idx, 0x8F, index, data[3], 0x09, 0]))
        return 20

    def read(self, _size, timeout_ms=0):
        if not any(p[0] == self.path for p in self.hid.plugged):
            raise OSError("read error")
        now = next((q for q in self.queue if q[0] <= self.hid.clock.now), None)
        if now:
            self.queue.remove(now)
            got = now[1]
            if isinstance(got, OSError):
                raise got
            return got
        self.hid.clock.now += timeout_ms / 1000
        return []


def cable(mouse, pid=CABLE_PID, path=b"cable"):
    return (path, pid, None, mouse)


def receiver(mouse, idx=1, pid=RECEIVER_PID, path=b"receiver"):
    return (path, pid, idx, mouse)
