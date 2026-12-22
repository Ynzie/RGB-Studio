"""Stands in for the Python drivers: answers one JSON line with one JSON line,
and misbehaves on command.

  echo_driver.py [options]
    --log FILE         write down every command, with the time it was read
    --no-start TEXT    report an error instead of "ready" and exit
    --lights RING FANS what "lightinfo" answers
    --leds-take S      seconds a "leds" command takes
    --fail-leds N      the first N "leds" commands fail
    --name NAME        name in the "ready" line
    --silent           never answer (as the keyboard does with colors)
    --stay             ignore "quit" and the end of the input
    --status FILE      "status" answers the JSON in FILE, null without one
    --takes CMD S      "CMD" commands take S seconds
    --refuse CMD N     the first N "CMD" commands fail

In a command:
  delay S      answer after S seconds, and read nothing until then
  later S      answer after S seconds, but go on reading
  silent       no answer
  text T       print T as a line of its own first
  junk N       print a line of N characters that make no sense
  stderr N     write N characters to stderr first
  fail T       answer with the error T
  event E      print E as a line of its own
  close_input  stop reading, but stay alive
  exit         exit without an answer
"""
import json
import os
import sys
import threading
import time

args = sys.argv[1:]


def option(name, count=1):
    if name not in args:
        return None
    at = args.index(name) + 1
    return args[at:at + count]


log = option("--log")
no_start = option("--no-start")
lights = option("--lights", 2) or ["24", "0"]
leds_take = float((option("--leds-take") or ["0"])[0])
fail_leds = int((option("--fail-leds") or ["0"])[0])
name = option("--name")
status_file = option("--status")
takes = option("--takes", 2)
refuse = option("--refuse", 2)
refusals = int(refuse[1]) if refuse else 0
lock = threading.Lock()


def say(text):
    with lock:
        sys.stdout.write(text + "\n")
        sys.stdout.flush()


def note(what):
    if log:
        with open(log[0], "a") as f:
            f.write(json.dumps([time.time(), what]) + "\n")


if no_start:
    say(json.dumps({"ok": False, "event": "error", "error": no_start[0]}))
    sys.exit(3)

note("start")
ready = {"ok": True, "event": "ready"}
if name:
    ready["name"] = name[0]
say(json.dumps(ready))

while True:
    line = sys.stdin.readline()
    if not line:
        break
    req = json.loads(line)
    note(req)
    cmd = req.get("cmd")
    if cmd == "quit" and "--stay" not in args:
        break
    if "stderr" in req:
        sys.stderr.write("x" * req["stderr"])
        sys.stderr.flush()
    if "text" in req:
        say(req["text"])
    if "junk" in req:
        say("#" * req["junk"])
    if "event" in req:
        say(json.dumps(req["event"]))
    if req.get("exit"):
        sys.stdout.flush()
        os._exit(1)
    if "delay" in req:
        time.sleep(req["delay"])
    answer = {"ok": True, "echo": req}
    if "fail" in req:
        answer = {"ok": False, "error": req["fail"]}
    if cmd == "lightinfo":
        answer = {"ok": True, "info": {"ring": int(lights[0]), "fans": int(lights[1])}}
    if status_file and cmd == "status":
        try:
            with open(status_file[0]) as f:
                answer = {"ok": True, "status": json.load(f)}
        except OSError:
            answer = {"ok": True, "status": None}
    if cmd == "lcdinfo":
        answer = {"ok": True, "info": {"brightness": 60, "orientation": 90}}
    if takes and cmd == takes[0]:
        time.sleep(float(takes[1]))
    if refusals and cmd == refuse[0]:
        refusals -= 1
        answer = {"ok": False, "error": "busy"}
    if cmd == "leds":
        time.sleep(leds_take)
        if fail_leds > 0:
            fail_leds -= 1
            answer = {"ok": False, "error": "no cooler"}
    if "rid" in req:
        answer["rid"] = req["rid"]
    if req.get("close_input"):
        os.close(0)
        say(json.dumps(answer))
        time.sleep(30)
    if req.get("silent") or ("--silent" in args and "rid" not in req):
        continue
    if "later" in req:
        threading.Timer(req["later"], say, [json.dumps(answer)]).start()
    else:
        say(json.dumps(answer))

if "--stay" in args:
    time.sleep(30)
note("end")
