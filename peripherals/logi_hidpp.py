#!/usr/bin/env python3
"""Logitech gaming mice over HID++ 2.0 - DPI speeds, polling rate, button
assignments and macros, saved in the mouse's own memory (its onboard profile
and macro sectors), so they work with nothing running and on any PC.

Run by RGB Studio as `logi_hidpp.py serve` (one JSON command per line).
Protocol facts are from the public HID++ 2.0 documentation as used by Solaar,
libratbag and lowtech (feature 0x8100 onboard profiles, 0x2201/0x2202 DPI,
0x8060/0x8061 report rate); the code is our own. Profile format 7 was read from
a PRO X SUPERLIGHT 2c, see docs/superpowers/specs/2026-12-23-superlight-2c-design.md.

Safety for every save:
  1. read the whole profile and check its CRC (refuse if it doesn't match -
     an unknown layout),
  2. back the original up to a file,
  3. change only the DPI/polling/button bytes, recompute the CRC, write
     (macros go to their own sectors first; a sector is only used if it's
     blank, ours, or already this profile's macro),
  4. read it back and compare,
  5. tell the mouse to reload the profile.
"""
import hashlib
import json
import os
import struct
import sys
import time

_LOG = os.path.join(os.path.dirname(os.path.abspath(__file__)), "peripherals.log")


def flog(msg):
    try:
        if os.path.exists(_LOG) and os.path.getsize(_LOG) > 512 * 1024:
            os.replace(_LOG, _LOG + ".old")
        with open(_LOG, "a", encoding="utf-8") as f:
            f.write(time.strftime("%m-%d %H:%M:%S ") + msg + "\n")
    except Exception:
        pass


def _load_hid():
    try:
        import hid
        return hid
    except Exception:
        pass
    import subprocess
    import site
    import importlib
    subprocess.run([sys.executable, "-m", "pip", "install", "--user", "--quiet", "hidapi"],
                   capture_output=True, timeout=180)
    try:
        sys.path.append(site.getusersitepackages())
    except Exception:
        pass
    importlib.invalidate_caches()
    import hid
    return hid


LOGI_VID = 0x046D
F_ROOT, F_FEATURESET, F_NAME = 0x0000, 0x0001, 0x0005
F_DPI, F_RATE, F_ONBOARD = 0x2201, 0x8060, 0x8100
F_INFO, F_BATTERY, F_EXT_DPI, F_EXT_RATE = 0x0003, 0x1004, 0x2202, 0x8061
CABLE, WIRELESS = 0, 1            # the two connections of 0x8061
DIRECT = 0xFF                     # the device index of a mouse on its own cable


class HidppError(Exception):
    pass


class NoAnswer(HidppError):
    """The mouse is asleep, or gone. It said nothing about what was asked."""


def crc16(data, crc=0xFFFF):
    """CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF) - the profile checksum."""
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


class Mouse:
    _tag = 7                              # the last request's number, of all mice

    def __init__(self, hidmod, path, idx, pid):
        self.h = hidmod.device()
        self.h.open_path(path)
        self.idx = idx
        self.pid = pid
        self.feat = {}
        self._unit = None

    def close(self):
        try:
            self.h.close()
        except Exception:
            pass

    def call(self, index, fn, params=b"", timeout=1.0):
        # Each request has another number than the ones before (8 to 15), or a
        # late answer to one that was given up would count for the next.
        Mouse._tag = Mouse._tag + 1 if Mouse._tag < 15 else 8
        what = (fn << 4) | Mouse._tag
        msg = bytes([0x11, self.idx, index, what]) + bytes(params)
        try:
            self.h.write(msg + bytes(20 - len(msg)))
            return self._reply(index, fn, what, timeout)
        except OSError:                                     # unplugged
            raise NoAnswer("the connection to the mouse was lost")

    def _reply(self, index, fn, what, timeout):
        end = time.time() + timeout
        while time.time() < end:
            r = self.h.read(64, 100)
            if not r:
                continue
            r = bytes(r)
            if r[0] not in (0x10, 0x11) or r[1] != self.idx:
                continue
            if r[2] == 0xFF and r[3] == index and r[4] == what:
                raise HidppError(f"error {r[5]:#x} (feature {index} fn {fn})")
            if r[2] == 0x8F:
                raise NoAnswer(f"device unreachable ({r[4]:#x})")
            if r[2] == index and r[3] == what:
                return r[4:]
        raise NoAnswer("no reply (mouse asleep?)")

    def ping(self, timeout=0.4):
        self.call(0, 1, b"\x00\x00\xAA", timeout=timeout)

    def awake(self, limit=8.0):
        """Waits for the mouse to answer again. False if it doesn't."""
        end = time.time() + limit
        while time.time() < end:
            try:
                while time.time() < end and self.h.read(64, 1):  # late answers
                    pass
                self.ping()
                return True
            except (HidppError, OSError):
                time.sleep(0.2)
        return False

    def f(self, fid):
        if fid not in self.feat:
            r = self.call(0, 0, bytes([fid >> 8, fid & 255]))
            self.feat[fid] = r[0] or None
        return self.feat[fid]

    def need(self, fid):
        i = self.f(fid)
        if not i:
            raise HidppError(f"the mouse lacks feature {fid:#06x}")
        return i

    # ---- reads ----------------------------------------------------------
    def unit(self):
        """What this mouse is known by on any connection: a hash of its unit id
        (which is nobody's business). None if it has none. An error is no
        "none": the mouse would go by another id, and have another backup."""
        if self._unit is None:
            i = self.f(F_INFO)
            u = self.call(i, 0)[1:5] if i else b""
            real = u and u not in (bytes(4), b"\xff" * 4)
            self._unit = "u" + hashlib.sha256(b"rgb-studio" + u).hexdigest()[:12] if real else ""
        return self._unit or None

    def battery(self):
        """{percent, charging, full}, or None."""
        i = self.f(F_BATTERY)
        if not i:
            return None
        r = self.call(i, 1)
        return {"percent": min(r[0], 100), "charging": r[2] in (1, 2, 4), "full": r[2] == 3}
    def name(self):
        i = self.f(F_NAME)
        if not i:
            return "Logitech mouse"
        n = self.call(i, 0)[0]
        out = b""
        while len(out) < n:
            out += self.call(i, 1, bytes([len(out)]))
        return out[:n].decode(errors="replace").strip()

    def dpi_range(self):
        i = self.f(F_DPI)
        if not i:
            return None
        raw = self.call(i, 1, b"\x00")[1:]
        vals = [(raw[k] << 8) | raw[k + 1] for k in range(0, len(raw) - 1, 2)]
        vals = vals[: vals.index(0)] if 0 in vals else vals
        lo, hi, step, plain = None, None, 1, []
        for k, v in enumerate(vals):
            if v >> 13 == 0x7:                      # 0xE0xx = "step" between neighbours
                step = v & 0x1FFF
                lo = vals[k - 1] if k else lo
                hi = vals[k + 1] if k + 1 < len(vals) else hi
            else:
                plain.append(v)
        if lo is None:
            lo, hi = (min(plain), max(plain)) if plain else (100, 25600)
        return {"min": lo, "max": hi, "step": step}

    def ext_dpi_range(self, direction):
        """The DPI values of feature 0x2202, for X (0) or Y (1): `parts` lists
        [from, to, step]."""
        i = self.need(F_EXT_DPI)
        raw = b""
        for page in range(16):              # a value may begin in one and end in the next
            raw += self.call(i, 2, bytes([0, direction, page]))[3:16]
            words = [(raw[k] << 8) | raw[k + 1] for k in range(0, len(raw) - 1, 2)]
            if 0 in words:
                words = words[:words.index(0)]
                break
        else:
            raise HidppError("the mouse's list of DPI values has no end")
        parts = []
        for k, v in enumerate(words):
            if v >> 13 == 0x7:              # 0xE000 + step, between two values
                if not 0 < k < len(words) - 1 or not v & 0x1FFF or not words[k - 1] < words[k + 1] < 0xE000:
                    raise HidppError("the mouse's list of DPI values is not understood")
                parts.append([words[k - 1], words[k + 1], v & 0x1FFF])
            elif not (k and words[k - 1] >> 13 == 0x7) and not (k + 1 < len(words) and words[k + 1] >> 13 == 0x7):
                parts.append([v, v, 1])     # a value on its own
        if not parts:
            raise HidppError("the mouse has no list of DPI values")
        return {"min": parts[0][0], "max": parts[-1][1], "step": min(p[2] for p in parts), "parts": parts}

    def ext_rates(self, kind):
        r = self.call(self.need(F_EXT_RATE), 0, bytes([kind]))
        mask = (r[0] << 8) | r[1]
        return [hz for b, hz in enumerate(RATES) if mask & (1 << b)]

    def rates(self):
        i = self.f(F_RATE)
        if not i:
            return [1000]
        mask = self.call(i, 0)[0]
        return [1000 // (b + 1) for b in range(8) if mask & (1 << b)]

    def set_live_dpi(self, dpi, sensor=0):
        """Set the sensor DPI immediately via feature 0x2201 (setSensorDpi). This
        does NOT touch the onboard profile, so it works even when the mouse is in
        host mode or on its read-only factory profile - the case where the onboard
        save path fails with 'can't be edited safely' / feature-8 errors."""
        i = self.f(F_DPI)
        if not i:
            raise HidppError("this mouse has no adjustable-DPI feature")
        dpi = int(dpi)
        self.call(i, 3, bytes([sensor, (dpi >> 8) & 255, dpi & 255]))
        r = self.call(i, 2, bytes([sensor]))        # read back what stuck
        return (r[1] << 8) | r[2]

    def onboard(self):
        i = self.f(F_ONBOARD)
        if not i:
            raise HidppError("this mouse has no onboard memory")
        d = self.call(i, 0)
        desc = {"memory": d[0], "format": d[1], "macro": d[2], "profiles": d[3], "buttons": d[5],
                "sectors": d[6], "size": (d[7] << 8) | d[8]}
        mode = self.call(i, 2)[0]
        cur = self.call(i, 4)
        desc["mode"] = mode
        desc["current"] = (cur[0] << 8) | cur[1]
        return i, desc

    def read_sector(self, i, sector, size):
        data = bytearray(size)
        o = 0
        while o < size:
            off = min(o, size - 16)
            chunk = self.call(i, 5, bytes([sector >> 8, sector & 255, off >> 8, off & 255]))
            data[off:off + 16] = chunk[:16]
            o = off + 16
        return bytes(data)

    def write_sector(self, i, sector, data):
        if not 0 < sector < 0x0100:         # the directory, and what is built in
            raise HidppError("this part of the mouse's memory is never written")
        n = len(data)
        self.call(i, 6, bytes([sector >> 8, sector & 255, 0, 0, n >> 8, n & 255]))
        for o in range(0, n, 16):
            self.call(i, 7, data[o:o + 16])
        self.call(i, 8)


def find_mice(hidmod):
    """Every Logitech HID++ device that answers, one after the other as (path,
    idx, pid). One on its own cable may answer on every index, so that is tried
    first and is enough."""
    seen = set()
    for c in hidmod.enumerate(LOGI_VID, 0):
        if c.get("usage_page") != 0xFF00 or c.get("usage") != 0x0002 or c["path"] in seen:
            continue
        seen.add(c["path"])
        for idx in (DIRECT, 1, 2, 3, 4, 5, 6):
            m, there = None, False
            try:
                m = Mouse(hidmod, c["path"], idx, c["product_id"])
                m.ping()
                there = bool(m.f(F_ONBOARD) or m.f(F_DPI))
            except Exception:
                pass
            finally:
                if m:
                    m.close()
            if there:
                yield c["path"], idx, c["product_id"]
                if idx == DIRECT:
                    break


def mouse_id(m, fmt):
    """The page's name for a mouse. With format 7 it is the same by cable and by
    receiver. The others keep the one their saved live DPI is stored under."""
    return (m.unit() if fmt == 7 else None) or f"{m.pid:04x}-{m.idx}"


def scan(hidmod):
    """Every mouse once. If it answers by receiver and by cable, the cable counts."""
    found = list(find_mice(hidmod))
    best, units = {}, {}
    for n, target in enumerate(found):
        m = Mouse(hidmod, *target)
        try:
            key = m.unit() or n
        except HidppError:
            key = n
        finally:
            m.close()
        units[target] = m._unit
        if key not in best or target[1] == DIRECT:
            best[key] = target
    mice = []
    for target in found:
        if target in best.values():
            m = Mouse(hidmod, *target)
            m._unit = units[target]
            try:
                mice.append(describe(m))
            finally:
                m.close()
    return mice


def open_mouse(hidmod, wanted):
    """The mouse with this id, by whichever connection it answers."""
    trouble = None
    for path, idx, pid in find_mice(hidmod):
        # By cable the index means nothing: it used to be any of seven.
        named = wanted == f"{pid:04x}-{idx}" or (idx == DIRECT and str(wanted).rpartition("-")[0] == f"{pid:04x}")
        m = Mouse(hidmod, path, idx, pid)
        try:
            if named and m.f(F_EXT_DPI) and m.onboard()[1]["format"] == 7 and m.unit():
                named = False                    # it goes by its own id: this isn't the one that is meant
            if named or m.unit() == wanted:
                return m
        except HidppError as e:
            if m.feat.get(F_EXT_DPI) or str(wanted).startswith("u"):
                trouble = None if isinstance(e, NoAnswer) else e
        m.close()
    if trouble:                                  # it may be this one, so it isn't "not found"
        raise trouble
    raise HidppError("mouse not found - move it to wake it up")


def crc_order(sec):
    """Which byte order the stored CRC uses, or None if it doesn't match."""
    c = crc16(sec[:-2])
    if sec[-2:] == struct.pack(">H", c):
        return ">"
    if sec[-2:] == struct.pack("<H", c):
        return "<"
    return None


BTN_OFF = 32          # 16 button bindings, 4 bytes each
ALT_OFF = 96          # 16 G-shift bindings (kept as they are)
BTN7_OFF = 48         # the same in format 7
END7_OFF = 208        # where what may be bindings ends there
RATES = (125, 250, 500, 1000, 2000, 4000, 8000)   # by their number in format 7
# The names of the lift-off values, [value, name]. The sources disagree: 0 to 2,
# or 1 to 3. As long as this is empty, the page shows no choice and no value is
# written that isn't on the mouse already.
LIFT_NAMES = []
MARK = b"RGBS"        # tag in the unused tail of macro sectors we wrote

# Profiles that couldn't be written to the end, by (mouse, sector): what they
# were before, so that the next save can start from it.
_unfinished = {}

SPECIALS = {0x01: "Scroll left", 0x02: "Scroll right", 0x03: "DPI up", 0x04: "DPI down",
            0x05: "DPI cycle", 0x06: "Default DPI", 0x07: "DPI shift (sniper)",
            0x08: "Next profile", 0x09: "Previous profile", 0x0A: "Cycle profiles",
            0x0B: "G-Shift", 0x0C: "Battery indicator"}
MOUSE_NAMES = {1: "Left click", 2: "Right click", 3: "Middle click", 4: "Back", 5: "Forward"}
PHYSICAL = {("mouse", 1): "Left button", ("mouse", 2): "Right button", ("mouse", 3): "Wheel click",
            ("mouse", 4): "Side button (back)", ("mouse", 5): "Side button (forward)",
            ("special", 0x05): "DPI button", ("special", 0x03): "DPI up button",
            ("special", 0x04): "DPI down button", ("special", 0x07): "Sniper button",
            ("special", 0x01): "Wheel tilt left", ("special", 0x02): "Wheel tilt right"}


def parse_profile(sec):
    # Onboard profile layout, formats 1-5: report rate (ms), default DPI index,
    # DPI-shift index, 5 DPI speeds (u16 little-endian, 0 = unused).
    dpis = [struct.unpack("<H", sec[3 + k * 2:5 + k * 2])[0] for k in range(5)]
    return {
        "rateHz": 1000 // sec[0] if 0 < sec[0] <= 8 else None,
        "defaultIndex": sec[1],
        "shiftIndex": sec[2],
        "dpis": [v for v in dpis if 0 < v < 0xFFFF],
    }


def btn_off(fmt):
    return BTN7_OFF if fmt == 7 else BTN_OFF


def supported(desc):
    return desc["memory"] == 1 and (desc["format"] <= 5 or desc["format"] == 7)


def parse_profile7(sec):
    """Format 7, or None if what is there makes no sense."""
    slots = [struct.unpack("<HHB", sec[4 + 5 * k:9 + 5 * k]) for k in range(5)]
    used = [0 < x < 0xFFFF and 0 < y < 0xFFFF for x, y, _ in slots]
    n = used.index(False) if False in used else 5
    if not n or any(used[n:]) or max(sec[0], sec[1]) >= len(RATES) or sec[2] >= 5:
        return None
    speeds = [{"x": x, "y": y, "lift": lift} for x, y, lift in slots[:n]]
    return {"wirelessHz": RATES[sec[0]], "cableHz": RATES[sec[1]], "defaultIndex": sec[2], "shiftIndex": sec[3],
            "speeds": speeds, "dpis": [s["x"] for s in speeds]}


def decode_binding(b):
    """4 profile bytes -> a plain dict the UI understands."""
    raw = bytes(b).hex()
    t = b[0]
    if t == 0x80:
        if b[1] == 0x01:
            mask = (b[2] << 8) | b[3]
            if mask and mask & (mask - 1) == 0:
                return {"kind": "mouse", "btn": mask.bit_length(), "raw": raw}
        elif b[1] == 0x02:
            return {"kind": "key", "mod": b[2], "key": b[3], "raw": raw}
        elif b[1] == 0x03:
            return {"kind": "media", "usage": (b[2] << 8) | b[3], "raw": raw}
        elif b[1] == 0x00:
            return {"kind": "disabled", "raw": raw}
    elif t == 0x90:
        return {"kind": "special", "code": b[1], "raw": raw}
    elif t == 0x00:
        return {"kind": "macro", "page": b[1], "offset": b[3], "raw": raw}
    elif t == 0xFF:
        return {"kind": "disabled", "raw": raw}
    return {"kind": "raw", "raw": raw}


def encode_binding(spec, old):
    k = spec.get("kind")
    if k == "mouse":
        mask = 1 << (int(spec["btn"]) - 1)
        return bytes([0x80, 0x01, mask >> 8, mask & 255])
    if k == "key":
        return bytes([0x80, 0x02, int(spec.get("mod", 0)) & 255, int(spec.get("key", 0)) & 255])
    if k == "media":
        u = int(spec["usage"])
        return bytes([0x80, 0x03, (u >> 8) & 255, u & 255])
    if k == "special":
        return bytes([0x90, int(spec["code"]) & 255, 0x00, 0x00])
    if k == "disabled":
        return b"\xff\xff\xff\xff"
    if k == "raw":
        return bytes.fromhex(spec.get("raw") or old.hex())
    raise HidppError(f"unknown button action {k}")


# ---- macros (macro format 1: list of commands, ends with 0xFF) ------------
# 0x00 no-op (1) | 0x01-0x1F control (1) | 0x20-0x3F (2) | 0x40 delay ms BE (3)
# 0x41/0x42 mouse button down/up BE mask (3) | 0x43/0x44 key down/up mod,key (3)
# 0x45/0x46 consumer down/up (3) | 0x60-0x7F (5) | 0xFF end
def _cmd_len(op):
    if op < 0x20:
        return 1
    if op < 0x40:
        return 2
    if op < 0x60:
        return 3
    if op < 0x80:
        return 5
    return None


def decode_macro(sec, offset):
    """Macro bytes at `offset` -> UI steps, or None if it uses things we don't
    model (jumps, repeats, analog moves) - then it is left untouched."""
    steps = []
    o = offset
    while o < len(sec):
        op = sec[o]
        if op == 0xFF:
            return steps
        n = _cmd_len(op)
        if n is None or o + n > len(sec):
            return None
        a = sec[o + 1:o + n]
        if op == 0x00:
            pass
        elif op == 0x40:
            steps.append({"t": "delay", "ms": (a[0] << 8) | a[1]})
        elif op in (0x43, 0x44):
            down = op == 0x43
            mods = [0xE0 + k for k in range(8) if a[0] & (1 << k)]
            codes = (mods + ([a[1]] if a[1] else [])) if down else (([a[1]] if a[1] else []) + mods[::-1])
            steps += [{"t": "key", "code": c, "down": down} for c in codes]
        elif op in (0x41, 0x42):
            mask = (a[0] << 8) | a[1]
            if not mask or mask & (mask - 1):
                return None
            steps.append({"t": "mouse", "btn": mask.bit_length(), "down": op == 0x41})
        else:
            return None
        o += n
    return None


def encode_macro(steps):
    out = bytearray()
    for st in steps:
        t = st.get("t")
        if t == "delay":
            ms = max(1, min(65535, int(st.get("ms", 0))))
            out += bytes([0x40, ms >> 8, ms & 255])
        elif t == "key":
            c = int(st["code"]) & 255
            op = 0x43 if st.get("down") else 0x44
            if 0xE0 <= c <= 0xE7:
                out += bytes([op, 1 << (c - 0xE0), 0])     # modifiers go in the modifier byte
            else:
                out += bytes([op, 0, c])
        elif t == "mouse":
            mask = 1 << (int(st["btn"]) - 1)
            out += bytes([0x41 if st.get("down") else 0x42, mask >> 8, mask & 255])
        else:
            raise HidppError(f"unknown macro step {t}")
    out.append(0xFF)
    return bytes(out)


def _try_read(m, i, sector, size):
    """The sector, or None if the mouse has none or doesn't answer."""
    try:
        return m.read_sector(i, sector, size)
    except HidppError:
        return None


def _read_for_save(m, i, desc, sector):
    """Like _try_read. But when a decision to write depends on it, a mouse that
    doesn't answer is no "nothing there". Older ones may answer with an error
    where there is nothing."""
    try:
        return m.read_sector(i, sector, desc["size"])
    except HidppError as e:
        if desc["format"] == 7 or isinstance(e, NoAnswer):
            raise
        return None


def _blank(sec):
    return sec is None or sec == b"\xff" * len(sec) or sec == b"\x00" * len(sec)


def _ours(sec, size):
    return sec is not None and sec[size - 6:size - 2] == MARK and crc_order(sec)


def directory(m, i, desc):
    """User profile sectors listed in the profile directory (sector 0)."""
    d = _read_for_save(m, i, desc, 0x0000)
    out = []
    if d and crc_order(d):
        for k in range(desc["profiles"]):
            addr = (d[4 * k] << 8) | d[4 * k + 1]
            if addr == 0xFFFF:
                break
            out.append(addr)
    if desc["format"] == 7 and not out:
        raise HidppError("the mouse's list of profiles is damaged - not touching it")
    return out or [desc["current"]]


def rom_labels(m, i, desc):
    """Name each physical button by what it does in the factory profile."""
    sec = _try_read(m, i, 0x0101, desc["size"])
    n = min(desc["buttons"], 16)
    off = btn_off(desc["format"])
    labels, present, factory = [], [], []
    for k in range(n):
        label, here, b = f"Button {k + 1}", True, None
        if sec:
            raw = sec[off + 4 * k:off + 4 * k + 4]
            b = decode_binding(raw)
            key = (b["kind"], b.get("btn", b.get("code")))
            label = PHYSICAL.get(key, label)
            here = raw != b"\xff\xff\xff\xff"
            if b["kind"] in ("macro", "raw"):
                b = None
        labels.append(label)
        present.append(here)
        factory.append(b)
    return labels, present, factory


def _describe7(m, out):
    """What only a mouse with format 7 has."""
    can = m.call(m.need(F_EXT_DPI), 1, b"\x00")[2]
    out.update(dpi=m.ext_dpi_range(0), rates=m.ext_rates(CABLE), wirelessRates=m.ext_rates(WIRELESS),
               liftNames=LIFT_NAMES if can & 2 else [], live=False)
    if can & 1:
        out["dpiY"] = m.ext_dpi_range(1)
    try:
        out["battery"] = m.battery()
    except HidppError:
        pass


def describe(m):
    out = {"id": f"{m.pid:04x}-{m.idx}", "name": m.name(), "dpi": m.dpi_range(), "rates": m.rates()}
    try:
        if m.f(F_EXT_DPI):                 # no older one has it, so it's known before it can fall asleep
            try:
                out["id"] = m.unit() or out["id"]
            except NoAnswer:
                raise
            except HidppError:
                pass                       # told below, if it matters
        i, desc = m.onboard()
        fmt = desc["format"]
        out["id"] = mouse_id(m, fmt)
        if fmt == 7:
            _describe7(m, out)
        out["onboard"] = desc
        if not supported(desc):
            out["why"] = f"unsupported profile format {fmt}"
        elif not 0 < desc["current"] < 0x0100:
            out["why"] = ("the mouse is still on its factory (read-only) profile" if desc["current"]
                          else "the mouse didn't say which of its profiles is in use")
            broken = _broken_profiles(m, i, desc)
            if broken:
                # A blank one may never have been used. Restore knows, as it has the backups.
                out["restorable"] = True
                if any((out["id"], s) in _unfinished or not _blank(_try_read(m, i, s, desc["size"])) for s in broken):
                    out["why"] = "a save to this mouse broke off - press Restore original"
        else:
            _describe_profile(m, i, desc, out)
    except HidppError as e:
        out["why"] = str(e)
    return out


def _describe_profile(m, i, desc, out):
    sec = m.read_sector(i, desc["current"], desc["size"])
    order = crc_order(sec)
    base = btn_off(desc["format"])
    flog(f"read {out['name']} sector {desc['current']:#06x} fmt {desc['format']} crc {order} desc {desc}: "
         f"{sec[:29].hex()} btns {sec[base:base + 4 * min(desc['buttons'], 16)].hex()}")
    if not order:
        out["why"] = "the profile's checksum didn't match (unknown layout) - not touching it"
        if desc["format"] == 7:
            out["restorable"] = True
        return
    profile = parse_profile7(sec) if desc["format"] == 7 else parse_profile(sec)
    if not profile:
        out["why"] = "the profile holds something unknown - not touching it"
        return
    labels, present, factory = rom_labels(m, i, desc)
    buttons, cache = [], {}
    for k in range(len(labels)):
        b = decode_binding(sec[base + 4 * k:base + 4 * k + 4])
        if b["kind"] == "macro":
            pg = b["page"]
            if pg not in cache:
                cache[pg] = _try_read(m, i, pg, desc["size"])
                if desc["format"] == 7 and cache[pg] and cache[pg][-6:-2] == MARK and not crc_order(cache[pg]):
                    cache[pg] = None              # one of ours, but not all of it
            st = decode_macro(cache[pg], b["offset"]) if cache[pg] else None
            if st is None:
                b = {"kind": "raw", "raw": b["raw"], "note": "macro made by another app"}
            else:
                b["steps"] = st
        b["label"] = labels[k]
        b["present"] = present[k] or b["kind"] not in ("disabled",)
        b["factory"] = factory[k]
        buttons.append(b)
    for w, s in list(_unfinished):                # the page shows this profile now, so it's what it means
        if desc["format"] == 7 and w == out["id"] and s != desc["current"]:
            del _unfinished[w, s]
    out.update(profile=profile, writable=True, buttons=buttons, canMacro=desc["macro"] == 1,
               macroRoom=desc["size"] - 7)       # minus END, marker and CRC


def _backup_prefix(m, fmt):
    """The start of the names of a mouse's backups. A format 7 mouse never takes
    one that is named after the receiver: another mouse may have made it."""
    if fmt == 7:
        return f"logi-{m.unit() or f'{m.pid:04x}-f7'}-sector"
    return f"logi-{m.pid:04x}-sector"


def _backup(backup_dir, prefix, sector, data):
    os.makedirs(backup_dir, exist_ok=True)
    bk = os.path.join(backup_dir, f"{prefix}{sector}.bin")
    if data is not None and not os.path.exists(bk):    # keep the very first original
        with open(bk + ".tmp", "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())                       # not only in Windows' memory
        os.replace(bk + ".tmp", bk)                    # all of it, or none
    return bk


def _profile_sectors(desc):
    """Format 7: where profiles belong, also if the list doesn't name them."""
    return set(range(desc["profiles"] + 1))


def _macro_of(profile, sector):
    """Format 7: a macro's backup is the profile's. Another one may have had
    another macro in the same sector."""
    return f"{profile}-macro{sector}"


def _write_verified(m, i, sector, data):
    for again in (True, False):
        try:
            m.write_sector(i, sector, data)
            if m.read_sector(i, sector, len(data)) == data:
                return
            why = "the mouse didn't store it correctly - try again, or press Restore original"
        except NoAnswer:
            why = "the mouse stopped answering while saving - move it and try again"
        except HidppError as e:
            why = str(e)
        flog(f"writing sector {sector:#06x}: {why}")
        if not again or not m.awake():
            raise HidppError(why)


def _place_macros(m, i, desc, old, cur, buttons, backup_dir, prefix, order):
    """Write every macro the buttons need; returns {index: (page, offset)}."""
    size = desc["size"]
    room = size - 6                       # bytes before the marker + CRC
    want = {}                             # encoded bytes -> [button indexes]
    for k, spec in enumerate(buttons):
        if spec and spec.get("kind") == "macro":
            code = encode_macro(spec.get("steps") or [])
            if len(code) > room:
                raise HidppError(f"the macro on button {k + 1} is too long ({len(code)} of {room} bytes)")
            want.setdefault(code, []).append(k)
    if not want:
        return {}
    if desc["macro"] != 1:
        raise HidppError("this mouse can't store macros")
    # Sectors we must not touch: other profiles' macros and G-shift macros.
    profiles = set(directory(m, i, desc)) | {cur}
    base = btn_off(desc["format"])
    n = min(desc["buttons"], 16)
    reserved = set(profiles) | {0}
    unsure = False                        # whose macros are whose
    for p in profiles:
        sec = old if p == cur else _read_for_save(m, i, desc, p)
        if not sec or not crc_order(sec):
            # A blank one that we never wrote to was never in use. One of ours
            # may be blank because a save broke off.
            if not _blank(sec) or os.path.exists(os.path.join(backup_dir, f"{prefix}{p}.bin")):
                unsure = True
            continue
        if desc["format"] == 7:           # all that may be a binding, but our own buttons
            links = range(base + 4 * n if p == cur else base, END7_OFF, 4)
        else:
            links = range(ALT_OFF if p == cur else BTN_OFF, ALT_OFF + 64, 4)
        for o in links:
            if sec[o] == 0x00:
                reserved.add(sec[o + 1])
    # Macros on this profile's main buttons we can't read stay where they are.
    mine = []
    for k in range(n):
        b = old[base + 4 * k:base + 4 * k + 4]
        if b[0] == 0x00:
            keep = buttons[k] and buttons[k].get("kind") == "raw"
            (reserved.add if keep else mine.append)(b[1])
    # Pack the macros into as few sectors as possible.
    chunks, cur_chunk = [], bytearray()
    where = {}
    for code, idxs in want.items():
        if len(cur_chunk) + len(code) > room:
            chunks.append(cur_chunk)
            cur_chunk = bytearray()
        for k in idxs:
            where[k] = (len(chunks), len(cur_chunk))
        cur_chunk += code
    chunks.append(cur_chunk)
    if desc["format"] == 7:
        reserved |= _profile_sectors(desc)
        return _write_macros7(m, i, desc, old, cur, chunks, where, mine, reserved, unsure, backup_dir, prefix)
    # Pick sectors: this profile's old macro sectors / ours first, then blank ones from the top.
    last = max(desc["sectors"], 2) - 1
    picks = []
    for s in mine + list(range(last, max(profiles) , -1)):
        if len(picks) == len(chunks):
            break
        if s in reserved or s in picks or not (0 < s <= last) or s in profiles:
            continue
        sec = _read_for_save(m, i, desc, s)
        if s in mine or _ours(sec, size) or _blank(sec):
            picks.append(s)
            if sec and crc_order(sec) and not _ours(sec, size):   # someone else's data
                _backup(backup_dir, prefix, s, sec)
    if len(picks) < len(chunks):
        raise HidppError("no free space in the mouse's memory for macros")
    for c, chunk in enumerate(chunks):
        data = _macro_sector(chunk, size, order)
        if _read_for_save(m, i, desc, picks[c]) != data:
            _write_verified(m, i, picks[c], data)
        flog(f"macro sector {picks[c]:#06x}: {chunk.hex()}")
    return {k: (picks[c], off) for k, (c, off) in where.items()}


def _macro_sector(chunk, size, order):
    data = bytearray(b"\xff" * size)
    data[:len(chunk)] = chunk
    data[size - 6:size - 2] = MARK
    data[-2:] = struct.pack(order + "H", crc16(bytes(data[:-2])))
    return bytes(data)


def _write_macros7(m, i, desc, old, cur, chunks, where, mine, reserved, unsure, backup_dir, prefix):
    """Format 7: into sectors that nothing uses, so that the profile and its
    macros stay whole until the new profile is written. The ones it uses now are
    taken only when there are no others."""
    size, last = desc["size"], desc["sectors"] - 1
    held = {s: _read_for_save(m, i, desc, s) for s in range(last, 0, -1) if s not in reserved}
    mine = [s for s in mine if s in held]
    # With a profile that can't be read, even our own could be in use.
    free = [s for s, sec in held.items() if s not in mine and (_blank(sec) or (_ours(sec, size) and not unsure))]
    spare = [] if unsure else list(dict.fromkeys(mine))
    picks = []
    for chunk in chunks:
        data = _macro_sector(chunk, size, ">")
        s = next((s for s, sec in held.items() if sec == data and (s in mine or s in free) and s not in picks), None)
        if s is None:
            s = next((s for s in free + spare if s not in picks), None)
        if s is None:
            raise HidppError("no free space in the mouse's memory for macros")
        picks.append(s)
    # All have their place, so from here on it is written.
    _unfinished[mouse_id(m, 7), cur] = old
    for s, chunk in zip(picks, chunks):
        data = _macro_sector(chunk, size, ">")
        if held[s] != data:
            if not _blank(held[s]) and not _ours(held[s], size):
                _backup(backup_dir, prefix, _macro_of(cur, s), held[s])
            _write_verified(m, i, s, data)
        flog(f"macro sector {s:#06x}: {chunk.hex()}")
    return {k: (picks[c], off) for k, (c, off) in where.items()}


def _snap(value, rng):
    """The nearest DPI the mouse can take."""
    if not (rng["min"] <= value <= rng["max"]):
        raise HidppError(f"{value} DPI is outside {rng['min']}-{rng['max']}")
    near = [min(hi, lo + round((min(max(value, lo), hi) - lo) / step) * step) for lo, hi, step in rng["parts"]]
    return min(near, key=lambda v: abs(v - value))


def _rate_index(hz, can, now):
    """A rate's number. The one that is there may stay, whatever it is."""
    if hz is None or int(hz) == RATES[now]:
        return now
    if int(hz) not in can:
        raise HidppError(f"the mouse can't do {hz} Hz that way")
    return RATES.index(int(hz))


def _fill7(m, new, req):
    """Puts what was asked for into a format 7 profile. What wasn't stays."""
    now = parse_profile7(new)
    if not now:
        raise HidppError("the profile holds something unknown - not touching it")
    new[0] = _rate_index(req.get("wirelessHz"), m.ext_rates(WIRELESS), new[0])
    new[1] = _rate_index(req.get("cableHz"), m.ext_rates(CABLE), new[1])
    count = len(now["speeds"])
    speeds = req.get("speeds")
    if speeds is not None:
        if not 1 <= len(speeds) <= 5:
            raise HidppError("the mouse takes one to five DPI speeds")
        can = m.call(m.need(F_EXT_DPI), 1, b"\x00")[2]
        rx = m.ext_dpi_range(0)
        ry = m.ext_dpi_range(1) if can & 1 else rx
        xs, ys = ({s[axis] for s in now["speeds"]} for axis in "xy")
        lifts = {s["lift"] for s in now["speeds"]} | {v for v, _ in LIFT_NAMES if can & 2}
        out = []
        for k, s in enumerate(speeds):
            x = int(s["x"])
            y = int(s.get("y") or x)
            x = x if x in xs else _snap(x, rx)
            y = y if y in ys else _snap(y, ry)
            lift = s.get("lift")
            if lift is None:
                lift = now["speeds"][min(k, count - 1)]["lift"]
            if lift not in lifts:
                raise HidppError(f"lift-off value {lift} is not known")
            out.append((x, y, lift))
        for k in range(5):
            if k < len(out):
                struct.pack_into("<HHB", new, 4 + 5 * k, *out[k])
            elif k < count:
                struct.pack_into("<HH", new, 4 + 5 * k, 0, 0)
        count = len(out)
    if req.get("defaultIndex") is not None:
        new[2] = int(req["defaultIndex"])
    if not 0 <= new[2] < count:
        raise HidppError("the mouse can't start with a speed that isn't there")
    if req.get("shiftIndex") not in (None, new[3]):
        if not 0 <= int(req["shiftIndex"]) < count:
            raise HidppError("the DPI shift needs a speed that is there")
        new[3] = int(req["shiftIndex"])
    elif new[3] >= count and count < len(now["speeds"]):  # its speed was removed
        new[3] = new[2]


def _fill_older(m, new, req):
    """The same for formats 1 to 5, where all of it is asked for."""
    dpis = [int(v) for v in (req.get("dpis") or [])][:5]
    if not dpis:
        raise HidppError("need at least one DPI speed")
    rng = m.dpi_range() or {"min": 100, "max": 25600, "step": 50}
    for v in dpis:
        if not (rng["min"] <= v <= rng["max"]):
            raise HidppError(f"{v} DPI is outside {rng['min']}-{rng['max']}")
    rate_hz = req.get("rateHz")
    if rate_hz:
        new[0] = max(1, min(8, round(1000 / int(rate_hz))))
    new[1] = max(0, min(len(dpis) - 1, int(req.get("defaultIndex", 0))))
    if req.get("shiftIndex") is not None:
        new[2] = int(req["shiftIndex"])
    if new[2] >= len(dpis):                            # DPI-shift speed must exist
        new[2] = new[1]
    for k in range(5):
        struct.pack_into("<H", new, 3 + k * 2, dpis[k] if k < len(dpis) else 0)


def _broken_profiles(m, i, desc):
    """Format 7: the profiles with a wrong checksum, as a save that broke off
    leaves them. The mouse may have gone on to another one."""
    if desc["format"] != 7:
        return []
    return [p for p in directory(m, i, desc) if 0 < p < 0x0100 and not crc_order(_read_for_save(m, i, desc, p))]


def _reload(m, i, desc, sector):
    """Has the mouse take up the profile."""
    for again in (True, False):
        try:
            m.call(i, 3, bytes([sector >> 8, sector & 255]))
            return
        except HidppError as e:
            flog(f"loading profile {sector:#06x}: {e}")
            if desc["format"] != 7 or not isinstance(e, NoAnswer):
                return
            if not again or not m.awake():
                raise HidppError("it is saved, but the mouse fell asleep before using it - move it and try again")


def save(m, req, backup_dir):
    i, desc = m.onboard()
    size, sector, fmt = desc["size"], desc["current"], desc["format"]
    who = mouse_id(m, fmt)
    if fmt == 7:                                       # finish what broke off, whatever is in use now
        sector = next((s for w, s in _unfinished if w == who), sector)
    if not supported(desc) or not 0 < sector < 0x0100:
        raise HidppError("this mouse's profile can't be edited safely")
    base = btn_off(fmt)
    here = (who, sector)
    old = there = m.read_sector(i, sector, size)
    if not crc_order(old):
        old = _unfinished.get(here, old)               # our own save broke off
    order = crc_order(old)
    if not order:
        raise HidppError("profile checksum mismatch - not touching it")
    new = bytearray(old)
    (_fill7 if fmt == 7 else _fill_older)(m, new, req)
    prefix = _backup_prefix(m, fmt)
    if fmt == 7 and not os.path.exists(os.path.join(backup_dir, f"{prefix}{sector}.bin")):
        # Its macros first: they may be ours from another PC, and be written over.
        for s in _linked7(old) - set(directory(m, i, desc)) - _profile_sectors(desc):
            if 0 < s < desc["sectors"]:
                data = _read_for_save(m, i, desc, s)
                if not _blank(data):
                    _backup(backup_dir, prefix, _macro_of(sector, s), data)
    bk = _backup(backup_dir, prefix, sector, old)
    buttons = req.get("buttons")
    if buttons is not None:
        n = min(desc["buttons"], 16)
        buttons = (list(buttons) + [None] * n)[:n]
        if not any(b and b.get("kind") == "mouse" and int(b.get("btn", 0)) == 1 for b in buttons):
            raise HidppError("keep Left click on at least one button")
        spots = _place_macros(m, i, desc, old, sector, buttons, backup_dir, prefix, order)
        for k, spec in enumerate(buttons):
            o = base + 4 * k
            if not spec:
                continue
            if spec.get("kind") == "macro":
                pg, off = spots[k]
                new[o:o + 4] = bytes([0x00, pg, 0x00, off])
            elif fmt != 7 or not _is_already(spec, old[o:o + 4]):
                new[o:o + 4] = encode_binding(spec, bytes(old[o:o + 4]))
    new[-2:] = struct.pack(order + "H", crc16(bytes(new[:-2])))
    if bytes(new) == there and here not in _unfinished:
        return {"changed": False}
    if bytes(new) != there:
        _unfinished[here] = old
        _write_verified(m, i, sector, bytes(new))
    _reload(m, i, desc, sector)
    _unfinished.pop(here, None)
    flog(f"saved sector {sector:#06x}: {bytes(new[:29]).hex()} "
         f"btns {bytes(new[base:base + 4 * min(desc['buttons'], 16)]).hex()}")
    return {"changed": True, "backup": bk}


def _is_already(spec, raw):
    """Whether the bytes do this now. They may hold more than we know of."""
    now = decode_binding(raw)
    return now["kind"] != "raw" and all(spec.get(k) == v for k, v in now.items() if k != "raw")


def restore(m, backup_dir):
    i, desc = m.onboard()
    sector, fmt = desc["current"], desc["format"]
    if not supported(desc):
        raise HidppError("this mouse's profile can't be edited safely")
    prefix = _backup_prefix(m, fmt)

    def file(s):
        return os.path.join(backup_dir, f"{prefix}{s}.bin")

    if fmt == 7:                                       # first what broke off, whatever is in use now
        who = mouse_id(m, fmt)
        sector = next((s for w, s in _unfinished if w == who and os.path.exists(file(s))), sector)
    if not os.path.exists(file(sector)):
        sector = next((s for s in _broken_profiles(m, i, desc) if os.path.exists(file(s))), None)
    if sector is None:
        raise HidppError("no backup for this mouse yet (nothing was changed)")
    with open(file(sector), "rb") as f:
        data = f.read()
    if len(data) != desc["size"] or not crc_order(data) or (fmt == 7 and not parse_profile7(data)):
        raise HidppError("the backup file is damaged")
    if fmt == 7:
        data, macros = _plan_restore7(m, i, desc, sector, data, file)
        _unfinished[who, sector] = data                # if this breaks off, the next try goes on here
        for s, macro in macros.items():
            _write_verified(m, i, s, macro)
    _write_verified(m, i, sector, data)                # older ones: first, as it drops our macro links
    _reload(m, i, desc, sector)
    _unfinished.pop((mouse_id(m, fmt), sector), None)
    if fmt != 7:
        _restore_macros(m, i, desc, sector, backup_dir, prefix)
    return {"restored": True}


def _linked7(profile):
    """The macro sectors that a format 7 profile may link to."""
    return {profile[o + 1] for o in range(BTN7_OFF, END7_OFF, 4) if profile[o] == 0x00}


def _plan_restore7(m, i, desc, sector, profile, file):
    """What to write to restore a profile: (the profile, {sector: macro}). Where
    another profile has its own macro by now, the original goes to a blank
    sector and is linked there. Nothing is written before all of it is known."""
    size, profiles = desc["size"], set(directory(m, i, desc))
    never = profiles | _profile_sectors(desc)
    taken, unsure = never | {sector}, False
    for p in profiles - {sector}:
        sec = _read_for_save(m, i, desc, p)
        if crc_order(sec):
            taken |= _linked7(sec)
        elif not _blank(sec) or os.path.exists(file(p)):
            unsure = True
    profile, links = bytearray(profile), _linked7(profile)
    macros = {}
    for s in sorted(links - never):
        kept = file(_macro_of(sector, s))
        if s >= desc["sectors"] or not os.path.exists(kept):
            continue
        with open(kept, "rb") as f:
            data = f.read()
        if len(data) != size:
            raise HidppError("the backup file of a macro is damaged")
        now = _read_for_save(m, i, desc, s)
        if now == data:
            continue
        to = s
        if s in taken or (unsure and not _blank(now)):
            to = next((t for t in range(desc["sectors"] - 1, 0, -1) if t not in taken | links | set(macros)
                       and _read_for_save(m, i, desc, t) in (data, b"\xff" * size)), None)
            if to is None:
                raise HidppError("no free space in the mouse's memory for the original macros")
            for o in range(BTN7_OFF, END7_OFF, 4):
                if profile[o] == 0x00 and profile[o + 1] == s:
                    profile[o + 1] = to
        macros[to] = data
    profile[-2:] = struct.pack(">H", crc16(bytes(profile[:-2])))
    return bytes(profile), macros


def _restore_macros(m, i, desc, sector, backup_dir, prefix):
    """Puts back macro sectors that held something before (blank ones can stay)."""
    for f in os.listdir(backup_dir):
        if not f.startswith(prefix) or not f.endswith(".bin"):
            continue
        try:
            s = int(f[len(prefix):-4])
        except ValueError:
            continue
        if s == sector:
            continue
        with open(os.path.join(backup_dir, f), "rb") as part:
            d = part.read()
        if len(d) == desc["size"] and crc_order(d):
            try:
                _write_verified(m, i, s, d)
            except HidppError as e:
                flog(f"restore sector {s}: {e}")


def serve():
    hidmod = _load_hid()
    print(json.dumps({"ok": True, "event": "ready"}), flush=True)
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        req = {}
        try:
            req = json.loads(line)
            cmd = req.get("cmd")
            if cmd == "quit":
                break
            if cmd == "scan":
                print(json.dumps({"ok": True, "mice": scan(hidmod)}), flush=True)
                continue
            if cmd in ("save", "restore"):
                m = open_mouse(hidmod, req.get("id"))
                try:
                    if cmd == "save":
                        res = save(m, req, req["backupDir"])
                    else:
                        res = restore(m, req["backupDir"])
                    try:
                        res["mouse"] = describe(m)
                    except HidppError:            # it is stored all the same
                        pass
                finally:
                    m.close()
                print(json.dumps({"ok": True, **res}), flush=True)
                continue
            if cmd == "battery":              # only reads; asked now and then
                m = open_mouse(hidmod, req.get("id"))
                try:
                    got = m.battery()
                finally:
                    m.close()
                print(json.dumps({"ok": True, "battery": got}), flush=True)
                continue
            if cmd == "liveDpi":
                m = open_mouse(hidmod, req.get("id"))
                try:
                    got = m.set_live_dpi(int(req["dpi"]), int(req.get("sensor", 0)))
                finally:
                    m.close()
                print(json.dumps({"ok": True, "dpi": got}), flush=True)
                continue
            print(json.dumps({"ok": False, "error": f"unknown cmd {cmd}"}), flush=True)
        except Exception as e:
            flog(f"{req.get('cmd')}: {e}")
            print(json.dumps({"ok": False, "error": str(e)}), flush=True)
    return 0


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "serve":
        sys.exit(serve())
    # Quick test:  logi_hidpp.py dpi 1600   (set the first Logitech mouse live)
    if len(sys.argv) > 2 and sys.argv[1] == "dpi":
        hid = _load_hid()
        mice = list(find_mice(hid))
        if not mice:
            print("no Logitech mouse found (move it to wake it up, and close RGB Studio first)")
            sys.exit(1)
        path, idx, pid = mice[0]
        m = Mouse(hid, path, idx, pid)
        try:
            got = m.set_live_dpi(int(sys.argv[2]))
            print(f"OK: DPI set live to {got}")
        finally:
            m.close()
        sys.exit(0)
    print(__doc__)
