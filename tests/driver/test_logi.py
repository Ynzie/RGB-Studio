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
from sim_mouse import (BATTERY, CABLE_PID, EXT_DPI, ONBOARD, RECEIVER_PID, Clock, Hid, INFO, blank, cable, directory,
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
        logi._unfinished.clear()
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
        self.assertEqual(m["dpiY"], {**m["dpi"], "max": 43000, "parts": parts[:-1] + [[32000, 43000, 200]]})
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

    def test_asleep_in_the_middle_of_a_scan_it_keeps_its_id(self):
        mouse = new_mouse()
        self.plug(receiver(mouse))
        wanted = self.mouse()["id"]
        def drop(sim, feature, fn, _p):
            if (feature, fn) == (ONBOARD, 0):
                sim.asleep_until = None
        mouse.on_call = drop
        m = self.mouse()
        self.assertEqual((m["id"], m.get("writable")), (wanted, None))

    def test_the_directory_is_not_taken_for_a_profile(self):
        self.plug(cable(new_mouse(current=0)))
        m = self.mouse()
        self.assertEqual(m["why"], "the mouse didn't say which of its profiles is in use")
        self.assertNotIn("profile", m)
        self.assertNotIn("writable", m)

    def test_who_is_in_charge_is_told(self):
        for mode in (1, 2):
            self.plug(cable(new_mouse(mode=mode)))
            self.assertEqual(self.mouse()["onboard"]["mode"], mode)

    def test_blank_profiles_are_no_broken_save(self):
        mouse = new_mouse(current=0x0101)
        mouse.sectors.update({k: blank() for k in range(1, 6)})
        self.plug(cable(mouse))
        self.assertIn("factory", self.mouse()["why"])
        mouse.sectors[1] = signed(profile7())[:-1] + b"\0"
        self.assertIn("broke off", self.mouse()["why"])

    def test_an_error_about_the_unit_id_gives_no_other_id(self):
        mouse = new_mouse()
        self.plug(cable(mouse))
        wanted = self.mouse()["id"]
        mouse.on_call = lambda _sim, feature, _fn, _p: 8 if feature == INFO else None
        m = self.mouse()
        self.assertIn("error 0x8", m["why"])
        self.assertNotIn("writable", m)
        with tempfile.TemporaryDirectory() as folder:
            for cmd in ("save", "restore"):
                for name in (wanted, "c09f-255"):
                    answer, = self.ask({"cmd": cmd, "id": name, "backupDir": folder, "cableHz": 500})
                    self.assertIn("error 0x8", answer["error"])
            self.assertEqual(os.listdir(folder), [])
        self.assertEqual(mouse.writes, [])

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


class Saving(DriverTest):
    """`self.sim` is the simulated mouse."""

    def setUp(self):
        super().setUp()
        self.sim = new_mouse()
        self.plug(cable(self.sim))
        self.id = self.mouse()["id"]

    def save(self, **what):
        answer, = self.ask({"cmd": "save", "id": self.id, "backupDir": self.backups, **what})
        return answer

    def restore(self):
        answer, = self.ask({"cmd": "restore", "id": self.id, "backupDir": self.backups})
        return answer

    def changed(self, before=None):
        """The bytes that differ from what was on it: {position: value}, without
        the checksum, which has to be right."""
        now, before = self.sim.sectors[1], before or signed(profile7())
        self.assertEqual(now, signed(now[:-2]))
        return {k: now[k] for k in range(253) if now[k] != before[k]}

    def speeds(self):
        return [{"x": v, "y": v, "lift": 2} for v in (800, 1200, 1600, 2400, 3200)]

    def buttons(self, **changes):
        out = [{"kind": "mouse", "btn": k + 1} for k in range(5)]
        for k, b in changes.items():
            out[int(k[1:])] = b
        return out

    def test_each_setting_changes_its_own_bytes_only(self):
        def speed(k, **change):
            all_ = self.speeds()
            all_[k].update(change)
            return {"speeds": all_}
        for what, bytes_ in (
                ({"wirelessHz": 4000}, {0: 5}),
                ({"cableHz": 125}, {1: 0}),
                ({"defaultIndex": 4}, {2: 4}),
                ({"shiftIndex": 1}, {3: 1}),
                (speed(0, x=1000, y=1000), {4: 0xE8, 6: 0xE8}),
                (speed(4, x=44000), {24: 0xE0, 25: 0xAB}), (speed(4, y=43000), {26: 0xF8, 27: 0xA7}),
                ({"buttons": self.buttons(b4={"kind": "key", "mod": 1, "key": 6})}, {65: 2, 66: 1, 67: 6}),
                ({"buttons": self.buttons(b3={"kind": "disabled"})}, {60: 255, 61: 255, 62: 255, 63: 255})):
            with self.subTest(what):
                self.sim.sectors[1] = signed(profile7())
                others = {k: v for k, v in self.sim.sectors.items() if k != 1}
                answer = self.save(**what)
                self.assertTrue(answer["ok"], answer)
                self.assertTrue(answer["changed"])
                self.assertEqual(self.changed(), bytes_)
                self.assertEqual({k: v for k, v in self.sim.sectors.items() if k != 1}, others)

    def test_saving_what_is_there_writes_nothing(self):
        answer = self.save(speeds=self.speeds(), defaultIndex=2, wirelessHz=8000, cableHz=1000, buttons=self.buttons())
        self.assertIs(answer["changed"], False)
        self.assertEqual(self.sim.writes, [])

    def test_the_mouse_takes_up_what_was_saved(self):
        self.save(cableHz=500)
        self.assertEqual([p[:2] for f, fn, p in self.sim.log if (f, fn) == (ONBOARD, 3)], [b"\0\1"])

    def test_values_are_rounded_to_what_the_mouse_can_take(self):
        for asked, stored in ((100, 100), (203, 204), (1234, 1230), (5030, 5050), (20070, 20125), (43950, 44000), (44000, 44000)):
            with self.subTest(asked):
                answer = self.save(speeds=[{"x": asked, "y": 800}], defaultIndex=0)
                self.assertEqual(answer["mouse"]["profile"]["dpis"], [stored])

    def test_a_value_that_is_there_stays_even_if_it_is_odd(self):
        data = profile7()
        data[4:8] = bytes.fromhex("d304d304")          # 1235, not a step of 10
        self.sim.sectors[1] = signed(data)
        speeds = self.speeds()
        speeds[0].update(x=1235, y=1235)
        self.assertIs(self.save(speeds=speeds)["changed"], False)

    def test_fewer_speeds(self):
        two = [{"x": 800, "y": 1600, "lift": 2}, {"x": 3200, "y": 3200, "lift": 2}]
        answer = self.save(speeds=two, defaultIndex=1)
        self.assertEqual(answer["mouse"]["profile"]["speeds"], two)
        self.assertEqual(self.sim.sectors[1][14:29].hex(), "0000000002" * 3)
        self.assertTrue(answer["mouse"]["writable"])
        self.assertTrue(self.save(speeds=self.speeds(), defaultIndex=2)["ok"])
        self.assertEqual(self.changed(), {})

    def test_the_shift_speed_moves_off_a_removed_one(self):
        self.save(shiftIndex=4)
        self.save(speeds=self.speeds()[:2], defaultIndex=1)
        self.assertEqual(self.sim.sectors[1][2:4], b"\1\1")

    def test_what_can_not_be_is_refused_before_anything_is_written(self):
        lifted = self.speeds()
        lifted[0]["lift"] = 1
        for what in ({"speeds": []}, {"speeds": self.speeds() * 2}, {"speeds": [{"x": 99, "y": 99}], "defaultIndex": 0},
                     {"speeds": [{"x": 800, "y": 43100}], "defaultIndex": 0}, {"speeds": [{"x": 44100, "y": 800}], "defaultIndex": 0}, {"speeds": lifted}, {"defaultIndex": 5}, {"shiftIndex": 5},
                     {"speeds": self.speeds()[:2]}, {"cableHz": 2000}, {"wirelessHz": 16000},
                     {"buttons": self.buttons(b0={"kind": "disabled"})}):
            with self.subTest(what):
                self.assertFalse(self.save(**what)["ok"])
                self.assertEqual(self.sim.writes, [])

    def test_a_lift_off_value_is_written_once_it_has_a_name(self):
        speeds = self.speeds()
        speeds[1]["lift"] = 1
        with mock.patch.object(logi, "LIFT_NAMES", [[1, "Low"], [2, "Medium"]]):
            self.assertEqual(self.mouse()["liftNames"], [[1, "Low"], [2, "Medium"]])
            self.assertTrue(self.save(speeds=speeds)["ok"])
        self.assertEqual(self.changed(), {13: 1})

    def test_what_is_not_known_is_never_written(self):
        for at in (1, 0):
            self.sim.desc = self.sim.desc[:at] + bytes([6]) + self.sim.desc[at + 1:]
            self.assertFalse(self.save(cableHz=500)["ok"])
        self.sim.desc = new_mouse().desc
        self.sim.current = 0x0101
        self.assertFalse(self.save(cableHz=500)["ok"])
        self.sim.current = 1
        self.sim.sectors[1] = signed(profile7())[:-1] + b"\0"
        self.assertFalse(self.save(cableHz=500)["ok"])
        self.assertEqual(self.sim.writes, [])

    def test_a_binding_keeps_what_we_do_not_know_of(self):
        data = profile7()
        data[64:68] = bytes.fromhex("900d0203")
        self.sim.sectors[1] = before = signed(data)
        self.save(buttons=self.buttons(b3={"kind": "media", "usage": 0xE9}, b4={"kind": "special", "code": 13}))
        self.assertEqual(self.changed(before), {61: 3, 63: 0xE9})

    # ---- macros ----

    STEPS = [{"t": "key", "code": 0xE1, "down": True}, {"t": "key", "code": 4, "down": True}, {"t": "delay", "ms": 300},
             {"t": "key", "code": 4, "down": False}, {"t": "key", "code": 0xE1, "down": False}]
    MACRO = {"kind": "macro", "steps": STEPS}

    def test_a_macro(self):
        answer = self.save(buttons=self.buttons(b3=self.MACRO))
        self.assertEqual(self.changed(), {60: 0, 61: 15, 63: 0})
        self.assertEqual(self.sim.sectors[15][:17].hex(), "430200" "430004" "40012c" "440004" "440200" "ffff")
        b = answer["mouse"]["buttons"][3]
        self.assertEqual((b["kind"], b["steps"]), ("macro", self.STEPS))

    def test_a_macro_never_goes_where_another_one_is(self):
        # Another profile's, one in what may be the second row, one of G HUB.
        foreign = signed(b"\x43\x00\x04\xff" + bytes(249))
        other = profile7("03030000")
        other[64:68] = b"\0\x0f\0\0"
        self.sim.sectors[2] = signed(other)
        mine = profile7()
        mine[172:176] = b"\0\x0e\0\0"
        self.sim.sectors[1] = signed(mine)
        self.sim.sectors[13] = foreign
        self.assertTrue(self.save(buttons=self.buttons(b3=self.MACRO))["ok"])
        self.assertEqual(self.sim.sectors[1][60:64], b"\0\x0c\0\0")
        self.assertEqual(set(self.sim.writes), {12, 1})
        self.assertEqual(self.sim.sectors[13], foreign)

    def test_no_answer_does_not_count_as_free(self):
        self.sim.sectors[15] = signed(b"\x43\x00\x04\xff" + bytes(249))
        def drop(sim, feature, fn, p):
            if (feature, fn) == (ONBOARD, 5) and p[1] == 15 and not sim.asleep_until:
                sim.asleep_until = self.clock.now + 3
        self.sim.on_call = drop
        self.assertFalse(self.save(buttons=self.buttons(b3=self.MACRO))["ok"])
        self.assertEqual(self.sim.writes, [])
        self.sim.on_call, self.sim.asleep_until = None, 0
        for sector in (0, 1, 2, 5, 15):
            for offset in (0, 96, 239):
                with self.subTest(sector=sector, offset=offset):
                    self.sim.read_error = (sector, offset)
                    self.assertFalse(self.save(buttons=self.buttons(b3=self.MACRO))["ok"])
                    self.assertIsNone(self.sim.read_error)
                    self.assertEqual(self.sim.writes, [])

    BUSY = 8

    def once(self, feature, fn, answer, **where):
        """Answers one matching request with an error, or calls `answer`."""
        done = []
        def on_call(sim, f, n, p):
            if (f, n) == (feature, fn) and not done and all(p[1] == v for v in where.values()):
                done.append(1)
                return answer(sim) if callable(answer) else answer
        self.sim.on_call = on_call
        return done

    def test_an_error_does_not_count_as_free_either(self):
        for sector in (0, 2, 9, 15):
            with self.subTest(sector):
                done = self.once(ONBOARD, 5, self.BUSY, sector=sector)
                self.assertFalse(self.save(buttons=self.buttons(b3=self.MACRO))["ok"])
                self.assertTrue(done)
                self.assertEqual(self.sim.writes, [])

    def test_with_a_profile_that_can_not_be_read_only_blank_sectors_are_taken(self):
        ours = logi._macro_sector(b"\x43\x00\x05\xff", 255, ">")
        self.sim.sectors[15] = ours             # profile 2 may be using it
        self.sim.sectors[2] = self.sim.sectors[2][:-1] + b"\0"
        self.assertTrue(self.save(buttons=self.buttons(b3=self.MACRO))["ok"])
        self.assertEqual(self.sim.sectors[15], ours)
        self.assertEqual(self.sim.sectors[1][61], 14)
        self.sim.sectors[0] = blank()
        self.sim.log.clear()
        self.assertFalse(self.save(buttons=self.buttons(b2=self.MACRO))["ok"])
        self.assertEqual(self.sim.writes, [])

    def test_a_changed_macro_goes_beside_the_old_one(self):
        self.save(buttons=self.buttons(b3=self.MACRO))
        first = self.sim.sectors[15]
        other = {"kind": "macro", "steps": self.STEPS[:2]}
        self.sim.on_store = lambda s, data: data if s != 1 else blank()
        self.assertFalse(self.save(buttons=self.buttons(b3=other))["ok"])
        self.assertEqual(self.sim.sectors[15], first)
        self.sim.on_store = None
        self.assertTrue(self.save(buttons=self.buttons(b3=other))["ok"])
        self.assertEqual(self.sim.sectors[1][61], 14)
        self.sim.log.clear()
        self.save(cableHz=500, buttons=self.buttons(b3=other))      # the same macro stays where it is
        self.assertEqual(self.sim.writes, [1])
        self.save(buttons=self.buttons(b3=self.MACRO))
        self.assertEqual(self.sim.sectors[1][61], 15)

    def full_of_foreign_macros(self):
        """Sector 15 is linked from profile 1, the others are nobody's."""
        foreign = {k: signed(bytes([0x43, 0, k, 0xFF]) + bytes(249)) for k in range(6, 16)}
        self.sim.sectors.update(foreign)
        mine = profile7()
        mine[60:64] = b"\0\x0f\0\0"
        self.sim.sectors[1] = signed(mine)
        return foreign

    def test_a_foreign_macro_is_backed_up_and_put_back(self):
        foreign = self.full_of_foreign_macros()
        before = dict(self.sim.sectors)
        self.assertTrue(self.save(buttons=self.buttons(b3=self.MACRO))["ok"])
        self.assertEqual({k for k in foreign if self.sim.sectors[k] != foreign[k]}, {15})
        self.assertTrue(self.restore()["ok"])
        self.assertEqual(self.sim.sectors, before)

    def test_a_foreign_macro_that_came_later_is_kept_as_a_file(self):
        self.save(cableHz=500)
        foreign = self.full_of_foreign_macros()[15]
        self.assertTrue(self.save(buttons=self.buttons(b3=self.MACRO))["ok"])
        kept, = [f for f in os.listdir(self.backups) if f.endswith("-sector1-macro15.bin")]
        with open(os.path.join(self.backups, kept), "rb") as f:
            self.assertEqual(f.read(), foreign)

    def test_a_restore_that_did_not_finish_says_so(self):
        self.full_of_foreign_macros()
        before = dict(self.sim.sectors)
        self.save(buttons=self.buttons(b3=self.MACRO))
        self.once(ONBOARD, 6, lambda sim: setattr(sim, "asleep_until", None), sector=15)
        started = self.clock.now
        self.assertIn("stopped answering", self.restore()["error"])
        self.assertLess(self.clock.now - started, 20)
        self.sim.asleep_until = 0
        self.assertTrue(self.restore()["ok"])
        self.assertEqual(self.sim.sectors, before)

    def test_no_room_is_found_out_before_anything_is_written(self):
        self.full_of_foreign_macros()
        long = [{"t": "delay", "ms": k + 1} for k in range(80)]
        macros = {f"b{k}": {"kind": "macro", "steps": long[k:]} for k in (1, 2)}
        self.assertIn("no free space", self.save(buttons=self.buttons(**macros))["error"])
        self.assertEqual(self.sim.writes, [])

    # ---- late answers ----

    def test_a_late_answer_is_not_taken_for_the_next_one(self):
        m = logi.Mouse(self.hid, b"cable", 0xFF, CABLE_PID)
        i = m.f(ONBOARD)
        for answer in (None, self.BUSY):        # what comes late: the bytes, or an error
            with self.subTest(answer):
                self.sim.late = 1.05
                self.once(ONBOARD, 5, answer, sector=1)
                with self.assertRaises(logi.NoAnswer):
                    m.read_sector(i, 1, 255)
                self.clock.sleep(1)
                self.assertEqual(m.read_sector(i, 15, 255), blank())

    def test_one_of_our_macros_that_is_not_whole_is_not_shown_as_one(self):
        self.save(buttons=self.buttons(b3=self.MACRO))
        self.sim.sectors[15] = b"\xff" + self.sim.sectors[15][1:]
        self.assertEqual(self.mouse()["buttons"][3]["kind"], "raw")

    # ---- other mice, other profiles ----

    def test_a_save_for_another_mouse_never_lands_on_this_one(self):
        old = old_mouse()
        ask = {"cmd": "save", "id": "c54d-1", "backupDir": self.backups, "dpis": [400], "rateHz": 500}
        self.plug(receiver(self.sim), receiver(old, path=b"second"))
        answer, = self.ask(ask)
        self.assertTrue(answer["ok"])
        self.assertEqual((self.sim.writes, old.writes), ([], [1]))
        self.plug(receiver(self.sim))
        self.assertIn("not found", self.ask(ask)[0]["error"])
        self.assertEqual(self.sim.writes, [])

    def test_restore_refuses_what_is_not_known(self):
        with open(os.path.join(self.backups, "logi-c54d-sector1.bin"), "wb") as f:
            f.write(old_mouse().sectors[1])
        self.plug(receiver(self.sim))
        self.sim.desc = self.sim.desc[:1] + bytes([6]) + self.sim.desc[2:]
        for wanted in (self.id, "c54d-1"):
            answer, = self.ask({"cmd": "restore", "id": wanted, "backupDir": self.backups})
            self.assertFalse(answer["ok"])
        self.assertEqual(self.sim.writes, [])

    def test_restore_leaves_the_other_profiles_alone(self):
        self.save(cableHz=500)
        self.sim.current = 2
        self.save(cableHz=250)
        second = self.sim.sectors[2]
        self.sim.current = 1
        self.assertTrue(self.restore()["ok"])
        self.assertEqual(self.changed(), {})
        self.assertEqual(self.sim.sectors[2], second)

    def test_the_directory_is_never_written(self):
        for sim in (self.sim, old_mouse()):
            sim.current = 0
            self.plug(cable(sim))
            for cmd in ("save", "restore"):
                for wanted in (self.id, "c09f-255"):
                    answer, = self.ask({"cmd": cmd, "id": wanted, "backupDir": self.backups, "dpis": [800]})
                    self.assertFalse(answer["ok"])
            self.assertEqual(sim.writes, [])

    def test_x_stays_when_only_y_changes(self):
        data = profile7()
        data[4:8] = bytes.fromhex("d304d304")          # 1235
        self.sim.sectors[1] = signed(data)
        speeds = self.speeds()
        speeds[0].update(x=1235, y=2010)
        answer = self.save(speeds=speeds)
        self.assertEqual(answer["mouse"]["profile"]["speeds"][0], {"x": 1235, "y": 2000, "lift": 2})

    def test_an_unknown_shift_speed_blocks_nothing(self):
        self.sim.sectors[1] = signed(profile7("060302ff"))
        self.assertTrue(self.save(cableHz=500, shiftIndex=255)["ok"])
        self.assertEqual(self.sim.sectors[1][3], 255)

    def test_a_macro_never_goes_where_a_profile_may_be(self):
        self.sim.sectors[0] = directory(1)      # names one of the five
        self.sim.sectors.update({k: self.macro(k) for k in range(6, 16)})
        self.sim.sectors.update({k: blank() for k in range(2, 6)})
        self.assertIn("no free space", self.save(buttons=self.buttons(b3=self.MACRO))["error"])
        self.assertEqual(self.sim.writes, [])

    def test_nor_does_a_restored_one(self):
        self.sim.sectors[0] = directory(1)
        self.sim.sectors.update({1: self.linked("06030200", b3=15), 15: self.macro(5)})
        self.save(cableHz=500)
        self.sim.sectors.update({k: self.macro(9) for k in range(6, 16)})
        self.sim.sectors.update({2: signed(profile7())[:-1] + b"\0", 3: blank(), 4: blank(), 5: blank()})
        self.sim.sectors[0] = directory(2)      # and the second can't be read
        self.sim.log.clear()
        self.assertIn("no free space", self.restore()["error"])
        self.assertEqual(self.sim.writes, [])

    # ---- the backup ----

    def test_the_backup_is_on_the_disk_before_the_mouse_is_written(self):
        done = []
        with mock.patch.object(logi.os, "fsync", lambda _fd: done.append(list(self.sim.writes))):
            self.assertTrue(self.save(cableHz=500)["ok"])
        self.assertEqual(done, [[]])

    def test_a_backup_by_cable_is_restored_by_the_receiver(self):
        first = self.save(cableHz=500)
        self.assertRegex(os.path.basename(first["backup"]), r"^logi-u[0-9a-f]{12}-sector1\.bin$")
        self.plug(receiver(self.sim))
        self.save(wirelessHz=1000, buttons=self.buttons(b3=self.MACRO))
        self.assertEqual(os.listdir(self.backups), [os.path.basename(first["backup"])])
        self.assertTrue(self.restore()["restored"])
        self.assertEqual(self.changed(), {})

    def test_another_mouse_s_backup_is_never_taken(self):
        self.plug(receiver(self.sim))
        for name in ("logi-c54d-sector1.bin", "logi-c09f-sector1.bin"):
            with open(os.path.join(self.backups, name), "wb") as f:
                f.write(old_mouse().sectors[1])
        self.assertEqual(self.restore(), {"ok": False, "error": "no backup for this mouse yet (nothing was changed)"})
        self.assertEqual(self.sim.writes, [])

    # ---- when it goes wrong ----

    def test_a_failed_write_is_tried_again(self):
        failures = [1]
        self.sim.on_store = lambda _s, data: data[:40] + b"\0" + data[41:] if failures and failures.pop() else data
        self.assertTrue(self.save(cableHz=500)["ok"])
        self.assertEqual(self.changed(), {1: 2})
        self.assertEqual(self.sim.writes, [1, 1])

    def test_a_write_that_keeps_failing_is_told_and_can_be_made_up_for(self):
        self.sim.on_store = lambda _s, data: data[:40] + b"\0" + data[41:]
        answer = self.save(cableHz=500)
        self.assertIn("didn't store it correctly", answer["error"])
        self.assertTrue(self.mouse()["restorable"])
        self.sim.on_store = None
        self.assertTrue(self.save(cableHz=500)["ok"])
        self.assertEqual(self.changed(), {1: 2})

    def test_asleep_for_a_moment_in_the_middle_of_a_save(self):
        for plugged in (cable, receiver):
            with self.subTest(plugged.__name__):
                self.sim = new_mouse()
                self.plug(plugged(self.sim))
                def drop(sim, feature, fn, _p):
                    if (feature, fn) == (ONBOARD, 7) and sim.asleep_until == 0 and len(sim.writing[1]) >= 64:
                        sim.asleep_until = self.clock.now + 3
                self.sim.on_call = drop
                self.assertTrue(self.save(cableHz=500)["ok"])
                self.assertEqual(self.changed(), {1: 2})

    def fall_asleep(self):
        def drop(sim, feature, fn, _p):
            if (feature, fn) == (ONBOARD, 7) and len(sim.writing[1]) >= 64:
                sim.asleep_until = None
        self.sim.on_call = drop
        answer = self.save(cableHz=500)
        self.assertEqual(answer["error"], "the mouse stopped answering while saving - move it and try again")
        self.sim.on_call, self.sim.asleep_until = None, 0
        self.assertEqual(self.sim.sectors[1], blank())

    def test_asleep_for_long_then_saved_again(self):
        self.fall_asleep()
        self.plug(receiver(self.sim))
        self.assertTrue(self.save(cableHz=250)["ok"])
        self.assertEqual(self.changed(), {1: 1})

    def test_asleep_for_long_then_restored_after_a_restart(self):
        self.fall_asleep()
        logi._unfinished.clear()
        self.assertTrue(self.mouse()["restorable"])
        self.assertFalse(self.save(cableHz=250)["ok"])
        self.assertTrue(self.restore()["ok"])
        self.assertEqual(self.changed(), {})

    def test_asleep_right_after_all_was_written(self):
        # Before it could be read back: the next save has nothing to write, but
        # the mouse still has to take it up.
        self.once(ONBOARD, 8, lambda sim: None)
        store = self.sim.f8100
        def f8100(fn, p):
            got = store(fn, p)
            if fn == 8:
                self.sim.asleep_until = None
            return got
        self.sim.f8100 = f8100
        self.assertFalse(self.save(cableHz=500)["ok"])
        self.sim.f8100, self.sim.asleep_until = store, 0
        self.sim.log.clear()
        self.assertTrue(self.save(cableHz=500)["changed"])
        self.assertEqual(self.sim.writes, [])
        self.assertIn((ONBOARD, 3), {(f, fn) for f, fn, _ in self.sim.log})
        self.assertIs(self.save(cableHz=500)["changed"], False)

    def test_the_mouse_went_on_to_another_profile_after_a_broken_save(self):
        for current in (0x0101, 2):
            with self.subTest("saved again", current=current):
                self.sim.sectors[1], self.sim.current = signed(profile7()), 1
                self.fall_asleep()
                self.sim.current = current
                self.assertTrue(self.save(cableHz=250)["ok"])
                self.assertEqual((self.changed(), self.sim.current), ({1: 1}, 1))
            with self.subTest("restored after a restart", current=current):
                self.sim.sectors[1] = signed(profile7())
                self.fall_asleep()
                logi._unfinished.clear()
                self.sim.current = current
                self.assertEqual(self.mouse().get("restorable", False), current == 0x0101)
                self.assertTrue(self.restore()["ok"])
                self.assertEqual((self.changed(), self.sim.current), ({}, 1))
        self.assertEqual(self.sim.sectors[2], new_mouse().sectors[2])

    def test_restore_after_a_broken_save_leaves_the_profile_in_use_alone(self):
        self.sim.current = 2
        self.save(cableHz=250)
        second = self.sim.sectors[2]
        self.sim.current = 1
        self.fall_asleep()
        self.sim.current = 2
        self.assertTrue(self.restore()["ok"])
        self.assertEqual((self.changed(), self.sim.sectors[2], self.sim.current), ({}, second, 1))

    def test_restore_leaves_a_macro_alone_that_another_profile_has_by_now(self):
        theirs, original = (signed(bytes([0x43, 0, k, 0xFF]) + bytes(249)) for k in (4, 5))
        for rest in (blank(), theirs):          # with and without room for ours
            with self.subTest(room=rest == blank()):
                mine, other = profile7(), profile7("03030000")
                mine[60:64] = other[64:68] = b"\0\x0f\0\0"
                self.sim.sectors.update({k: blank() for k in range(6, 15)})
                self.sim.sectors.update({1: signed(mine), 2: new_mouse().sectors[2], 15: original})
                self.assertTrue(self.save(cableHz=500)["ok"])
                self.sim.sectors.update({2: signed(other), 15: theirs})
                self.sim.sectors.update({k: rest for k in range(6, 15)})
                self.sim.log.clear()
                answer = self.restore()
                self.assertEqual(self.sim.sectors[15], theirs)
                self.assertEqual(self.sim.sectors[2], signed(other))
                if rest == blank():
                    self.assertTrue(answer["ok"])
                    self.assertEqual(self.sim.sectors[14], original)
                    self.assertEqual(self.changed(signed(mine)), {61: 14})
                else:
                    self.assertIn("no free space", answer["error"])
                    self.assertEqual(self.sim.writes, [])

    def macro(self, k):
        return signed(bytes([0x43, 0, k, 0xFF]) + bytes(249))

    def linked(self, head, **links):
        """A profile whose buttons link to macro sectors: b3=15."""
        data = profile7(head)
        for b, s in links.items():
            at = 48 + 4 * int(b[1:])
            data[at:at + 4] = bytes([0, s, 0, 0])
        return signed(data)

    def test_a_macro_s_backup_belongs_to_its_profile(self):
        self.sim.sectors.update({1: self.linked("06030200", b3=15), 15: self.macro(4)})
        self.save(cableHz=500)
        self.sim.sectors.update({1: signed(profile7()), 2: self.linked("03030000", b3=15), 15: self.macro(5)})
        self.sim.current = 2
        self.save(cableHz=250)
        self.assertTrue(self.restore()["ok"])
        self.assertEqual(self.sim.sectors[15], self.macro(5))
        self.assertEqual(self.sim.sectors[2], self.linked("03030000", b3=15))

    def test_restore_finds_out_that_there_is_no_room_before_it_writes(self):
        self.sim.sectors.update({1: self.linked("06030200", b3=14, b4=15), 14: self.macro(4), 15: self.macro(5)})
        self.save(cableHz=500)
        self.sim.sectors.update({k: self.macro(9) for k in range(6, 16)})
        self.sim.sectors[2] = self.linked("03030000", b3=15)
        self.sim.log.clear()
        self.assertIn("no free space", self.restore()["error"])
        self.assertEqual(self.sim.writes, [])

    def test_a_fault_anywhere_in_a_restore(self):
        # One macro goes back in place, one beside another profile's. Then the
        # mouse goes on to profile 2, and Restore is pressed again.
        first = self.linked("06030200", b3=14, b4=15)
        self.sim.sectors.update({1: first, 14: self.macro(4), 15: self.macro(5)})
        self.save(cableHz=500)
        self.sim.current = 2
        self.save(cableHz=250)
        self.sim.current = 1
        self.sim.sectors.update({2: self.linked("03000000", b3=15), 14: self.macro(8), 15: self.macro(9)})
        start = dict(self.sim.sectors)
        step = broke = 0
        while True:
            self.sim.sectors, self.sim.current, self.sim.asleep_until = dict(start), 1, 0
            self.sim.log.clear()
            logi._unfinished.clear()
            left = [step]
            def on_call(sim, feature, fn, p):
                if feature == ONBOARD:
                    left[0] -= 1
                    if left[0] < 0:
                        sim.asleep_until = None
            self.sim.on_call = on_call
            answer = self.restore()
            self.sim.on_call, self.sim.asleep_until = None, 0
            if not answer["ok"] and self.sim.writes:
                broke += 1
                self.sim.current = 2
                self.assertTrue(self.restore()["ok"], step)
            if answer["ok"] or self.sim.writes:
                self.assertEqual(self.sim.sectors[2], start[2], step)
                self.assertEqual(self.sim.sectors[15], self.macro(9), step)
                self.assertEqual((self.sim.sectors[14], self.sim.sectors[13]), (self.macro(4), self.macro(5)), step)
                self.assertEqual(self.changed(first), {65: 13}, step)
                self.assertEqual(self.sim.current, 1)
            else:
                self.assertEqual(self.sim.sectors, start)
            if left[0] >= 0:
                break
            step += 1
        self.assertGreater(broke, 50)

    def test_a_restore_that_broke_off_goes_on_where_it_was(self):
        for then in ("restore", "save"):
            with self.subTest(then):
                self.sim.sectors[1] = signed(profile7())
                self.sim.current = 2
                self.save(cableHz=250)
                second = self.sim.sectors[2]
                self.sim.current = 1
                self.save(cableHz=500)
                self.once(ONBOARD, 8, lambda sim: setattr(sim, "asleep_until", None))
                self.assertFalse(self.restore()["ok"])
                self.sim.asleep_until, self.sim.current = 0, 2
                self.assertTrue((self.restore() if then == "restore" else self.save(cableHz=1000))["ok"])
                self.assertEqual((self.changed(), self.sim.sectors[2], self.sim.current), ({}, second, 1))

    def test_a_save_that_broke_off_in_a_macro_is_restored_on_its_profile(self):
        self.full_of_foreign_macros()
        before = dict(self.sim.sectors)
        self.sim.current = 2
        self.save(cableHz=250)
        second = self.sim.sectors[2]
        self.sim.current = 1
        self.once(ONBOARD, 6, lambda sim: setattr(sim, "asleep_until", None), sector=15)
        self.assertFalse(self.save(buttons=self.buttons(b3=self.MACRO))["ok"])
        self.sim.asleep_until, self.sim.current = 0, 2
        self.assertTrue(self.restore()["ok"])
        self.assertEqual(self.sim.sectors, {**before, 2: second})
        self.assertEqual(self.sim.current, 1)

    def test_macros_can_be_changed_for_ever_beside_blank_profiles(self):
        self.sim.sectors.update({k: blank() for k in range(2, 6)})
        for ms in range(1, 30):
            macro = {"kind": "macro", "steps": [{"t": "delay", "ms": ms}]}
            self.assertTrue(self.save(buttons=self.buttons(b3=macro))["ok"])
        self.assertLessEqual({s for s in self.sim.sectors if self.sim.sectors[s] != blank()}, {0, 1, 0x0101, 14, 15})

    def test_a_macro_of_ours_that_was_there_first_is_put_back(self):
        self.save(buttons=self.buttons(b3=self.MACRO))
        for f in os.listdir(self.backups):          # as on another PC
            os.remove(os.path.join(self.backups, f))
        for ms in (1, 2, 3):
            self.assertTrue(self.save(buttons=self.buttons(b3={"kind": "macro", "steps": [{"t": "delay", "ms": ms}]}))["ok"])
        self.assertTrue(self.restore()["ok"])
        self.assertEqual(self.mouse()["buttons"][3]["steps"], self.STEPS)

    def test_pulling_the_cable_in_the_middle_is_told(self):
        def pull(_sim, feature, fn, _p):
            if (feature, fn) == (ONBOARD, 7):
                self.hid.plugged.clear()
        self.sim.on_call = pull
        self.assertIn("stopped answering", self.save(cableHz=500)["error"])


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

    def test_one_without_onboard_memory_still_has_its_live_dpi(self):
        mouse = old_mouse()
        del mouse.index[ONBOARD]
        self.plug(receiver(mouse, 2))
        m = self.mouse()
        self.assertEqual((m["id"], m["why"]), ("c54d-2", "this mouse has no onboard memory"))
        self.assertEqual(m["dpi"], {"min": 100, "max": 25600, "step": 50})

    def test_one_with_a_wrong_checksum(self):
        mouse = old_mouse()
        mouse.sectors[1] = blank()
        self.plug(receiver(mouse, 2))
        m = self.mouse()
        self.assertIn("checksum didn't match", m["why"])
        self.assertNotIn("restorable", m)
        self.assertIn("crc None", "".join(self.logged))

    def test_one_by_receiver_and_by_cable_is_one(self):
        mouse = old_mouse()
        self.plug(receiver(mouse, 2), cable(mouse, 0xC08B))
        self.assertEqual(self.mouse()["id"], "c08b-255")
        answer, = self.ask({"cmd": "liveDpi", "id": "c54d-2", "dpi": 900})
        self.assertTrue(answer["ok"])

    def test_its_live_dpi_is_set_by_the_id_it_had(self):
        mouse = old_mouse()
        self.plug(cable(mouse, 0xC08B))
        self.assertEqual(self.mouse()["id"], "c08b-255")
        for wanted in ("c08b-255", "c08b-1"):   # it was listed under each index
            answer, = self.ask({"cmd": "liveDpi", "id": wanted, "dpi": 900})
            self.assertEqual(answer, {"ok": True, "dpi": 900})
        answer, = self.ask({"cmd": "liveDpi", "id": "c08c-255", "dpi": 900})
        self.assertEqual(answer, {"ok": False, "error": "mouse not found - move it to wake it up"})

    def test_a_save_and_its_backup_are_as_before(self):
        mouse = old_mouse()
        original = mouse.sectors[1]
        self.plug(receiver(mouse, 2))
        buttons = [{"kind": "mouse", "btn": k + 1} for k in range(5)] + [{"kind": "macro", "steps": [
            {"t": "key", "code": 4, "down": True}, {"t": "key", "code": 4, "down": False}]}]
        answer, = self.ask({"cmd": "save", "id": "c54d-2", "backupDir": self.backups, "dpis": [500, 26000 // 2],
                            "defaultIndex": 1, "shiftIndex": 0, "rateHz": 500, "buttons": buttons})
        self.assertTrue(answer["ok"], answer)
        want = bytearray(original[:-2])
        want[:13] = bytes.fromhex("020100" "f401" "c832" "000000000000")
        want[52:56] = b"\0\x0f\0\0"
        self.assertEqual(mouse.sectors[1].hex(), signed(want).hex())
        self.assertEqual(os.listdir(self.backups), ["logi-c54d-sector1.bin"])
        answer, = self.ask({"cmd": "restore", "id": "c54d-2", "backupDir": self.backups})
        self.assertTrue(answer["ok"])
        self.assertEqual(mouse.sectors[1], original)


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
