"""The Logitech driver against simulated mice.
    python3 -m unittest discover -s tests/driver
"""
import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(HERE, "../../peripherals"), os.path.join(HERE, "../../tools")]
import logi_hidpp as logi
from sim_mouse import (BATTERY, CABLE_PID, EXT_DPI, ONBOARD, RECEIVER_PID, Clock, Hid, blank, cable, directory,
                       new_mouse, old_mouse, profile7, receiver, signed)

LEFT = {"kind": "mouse", "btn": 1}


class DriverTest(unittest.TestCase):
    def setUp(self):
        self.clock = Clock()
        self.logged = []
        for name, value in (("time", self.clock), ("flog", self.logged.append)):
            patch = mock.patch.object(logi, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.backups = folder.name

    def plug(self, *plugged):
        self.hid = Hid(self.clock, *plugged)

    def ask(self, *requests):
        """The driver's answers, asked as the app does it."""
        lines = "".join(json.dumps(r) + "\n" for r in requests)
        out = io.StringIO()
        with mock.patch.object(logi, "_load_hid", lambda: self.hid), \
                mock.patch.object(sys, "stdin", io.StringIO(lines)), redirect_stdout(out):
            logi.serve()
        ready, *answers = [json.loads(line) for line in out.getvalue().splitlines()]
        self.assertEqual(ready, {"ok": True, "event": "ready"})
        self.assertEqual(len(answers), len(requests))
        return answers

    def mice(self):
        answer, = self.ask({"cmd": "scan"})
        self.assertTrue(answer["ok"], answer)
        return answer["mice"]

    def mouse(self):
        mouse, = self.mice()
        return mouse


class Reading(DriverTest):
    def test_the_simulated_mouse_has_the_checksums_of_the_real_one(self):
        self.assertEqual(signed(profile7())[-2:].hex(), "b039")
        self.assertEqual(signed(profile7("03030000"))[-2:].hex(), "84db")
        self.assertEqual(directory(5)[-2:].hex(), "4037")

    def test_what_is_on_the_new_mouse(self):
        self.plug(cable(new_mouse()))
        m = self.mouse()
        self.assertEqual(m["name"], "PRO X SUPERLIGHT 2c")
        self.assertTrue(m["writable"])
        self.assertEqual(m["profile"], {
            "wirelessHz": 8000, "cableHz": 1000, "defaultIndex": 2, "shiftIndex": 0,
            "speeds": [{"x": v, "y": v, "lift": 2} for v in (800, 1200, 1600, 2400, 3200)],
            "dpis": [800, 1200, 1600, 2400, 3200]})
        self.assertEqual(m["rates"], [125, 250, 500, 1000])
        self.assertEqual(m["wirelessRates"], [125, 250, 500, 1000, 2000, 4000, 8000])
        parts = [[100, 200, 1], [200, 500, 2], [500, 1000, 5], [1000, 2000, 10], [2000, 5000, 20],
                 [5000, 10000, 50], [10000, 20000, 100], [20000, 32000, 125], [32000, 44000, 200]]
        self.assertEqual(m["dpi"], {"min": 100, "max": 44000, "step": 1, "parts": parts})
        self.assertEqual(m["dpiY"], m["dpi"])
        self.assertEqual(m["battery"], {"percent": 84, "charging": False, "full": False})
        self.assertIs(m["live"], False)
        self.assertTrue(m["canMacro"])
        self.assertEqual([(b["label"], b["kind"], b["btn"], b["present"]) for b in m["buttons"]], [
            ("Left button", "mouse", 1, True), ("Right button", "mouse", 2, True), ("Wheel click", "mouse", 3, True),
            ("Side button (back)", "mouse", 4, True), ("Side button (forward)", "mouse", 5, True)])

    def test_reading_writes_nothing(self):
        mouse = new_mouse()
        before = dict(mouse.sectors)
        self.plug(cable(mouse))
        self.mouse()
        self.assertEqual(mouse.sectors, before)
        self.assertLessEqual({fn for f, fn, _ in mouse.log if f == ONBOARD}, {0, 2, 4, 5})
        self.assertLessEqual({fn for f, fn, _ in mouse.log if f == EXT_DPI}, {1, 2})

    def test_one_mouse_is_listed_once_and_has_one_id(self):
        mouse = new_mouse()
        ids = set()
        for plugged in ([cable(mouse)], [receiver(mouse)], [receiver(mouse, 3)],
                        [cable(mouse), receiver(mouse)], [receiver(mouse), cable(mouse)]):
            self.plug(*plugged)
            ids.add(self.mouse()["id"])
        self.assertEqual(len(ids), 1)
        self.assertRegex(ids.pop(), r"^u[0-9a-f]{12}$")

    def test_by_cable_only_one_index_is_asked(self):
        self.plug(cable(new_mouse()))
        self.mouse()
        self.assertEqual(set(self.hid.asked), {0xFF})

    def test_the_unit_id_shows_up_nowhere(self):
        self.plug(cable(new_mouse()))
        said = json.dumps(self.mice()) + "".join(self.logged)
        self.assertNotIn("12345678", said)

    def test_two_mice_are_two(self):
        a, b = new_mouse(), new_mouse(unit=b"\x01\x02\x03\x04")
        self.plug(receiver(a, 1), receiver(b, 2))
        first, second = self.mice()
        self.assertNotEqual(first["id"], second["id"])

    def test_without_a_unit_id_it_is_known_by_its_connection(self):
        self.plug(cable(new_mouse(unit=bytes(4))))
        self.assertEqual(self.mouse()["id"], "c09f-255")

    def test_what_is_not_known_is_refused(self):
        def changed(at, value):
            data = profile7()
            data[at:at + len(value)] = value
            return signed(data)
        wrong = bytearray(signed(profile7()))
        wrong[20] ^= 1
        for name, sector in (("checksum", bytes(wrong)), ("rate", changed(0, b"\x07")), ("start", changed(2, b"\x05")),
                             ("no speed", changed(4, bytes(5))), ("a gap", changed(9, bytes(5)))):
            with self.subTest(name):
                mouse = new_mouse()
                mouse.sectors[1] = sector
                self.plug(cable(mouse))
                m = self.mouse()
                self.assertNotIn("writable", m)
                self.assertIn("not touching it", m["why"])
                self.assertEqual(m.get("restorable", False), name == "checksum")
        for fmt in (6, 8, 10):
            with self.subTest(format=fmt):
                mouse = new_mouse()
                mouse.desc = mouse.desc[:1] + bytes([fmt]) + mouse.desc[2:]
                self.plug(cable(mouse))
                m = self.mouse()
                self.assertNotIn("writable", m)
                self.assertEqual(m["why"], f"unsupported profile format {fmt}")

    def test_the_battery_is_only_read(self):
        mouse = new_mouse(percent=57, charge=1)
        self.plug(cable(mouse))
        wanted = self.mouse()["id"]
        mouse.log.clear()
        self.plug(receiver(mouse))          # the cable was pulled meanwhile
        answer, = self.ask({"cmd": "battery", "id": wanted})
        self.assertEqual(answer, {"ok": True, "battery": {"percent": 57, "charging": True, "full": False}})
        self.assertNotIn(ONBOARD, {f for f, _, _ in mouse.log})
        self.assertIn((BATTERY, 1), {(f, fn) for f, fn, _ in mouse.log})
        mouse.asleep_until = None
        answer, = self.ask({"cmd": "battery", "id": wanted})
        self.assertFalse(answer["ok"])


class OlderMice(DriverTest):
    def test_an_older_mouse_reads_as_before(self):
        self.plug(receiver(old_mouse(), 2))
        m = self.mouse()
        self.assertEqual(m["id"], "c54d-2")
        self.assertEqual(m["dpi"], {"min": 100, "max": 25600, "step": 50})
        self.assertEqual(m["rates"], [1000, 500, 250, 125])
        self.assertEqual(m["profile"], {"rateHz": 1000, "defaultIndex": 1, "shiftIndex": 0, "dpis": [400, 800, 1600]})
        self.assertEqual([b["label"] for b in m["buttons"]][-1], "DPI button")
        for new in ("battery", "live", "wirelessRates", "dpiY", "liftNames"):
            self.assertNotIn(new, m)

    def test_its_live_dpi_is_set_by_the_id_it_had(self):
        mouse = old_mouse()
        self.plug(cable(mouse, 0xC08B))
        self.assertEqual(self.mouse()["id"], "c08b-255")
        for wanted in ("c08b-255", "c08b-1"):   # it was listed under each index
            answer, = self.ask({"cmd": "liveDpi", "id": wanted, "dpi": 900})
            self.assertEqual(answer, {"ok": True, "dpi": 900})
        answer, = self.ask({"cmd": "liveDpi", "id": "c08c-255", "dpi": 900})
        self.assertEqual(answer, {"ok": False, "error": "mouse not found - move it to wake it up"})


class Probe(DriverTest):
    def test_the_check_reads_only_and_keeps_the_unit_id_to_itself(self):
        mouse = new_mouse()
        before = dict(mouse.sectors)
        self.plug(cable(mouse))
        with mock.patch.dict(sys.modules, hid=self.hid), mock.patch("os.makedirs"):
            import mouse_probe
        out = io.StringIO()
        with mock.patch.object(mouse_probe, "time", self.clock), redirect_stdout(out):
            mouse_probe.main()
        out = out.getvalue()
        self.assertIn("profile format 7, macro format 1, profiles 5, buttons 5, sectors 16, sector size 255", out)
        self.assertIn("lift-off value of each speed: [2, 2, 2, 2, 2]", out)
        self.assertIn(signed(profile7()).hex(), out)
        self.assertIn("Battery: 84 percent", out)
        self.assertNotIn("12345678", out)
        self.assertEqual(mouse.sectors, before)


if __name__ == "__main__":
    unittest.main()
