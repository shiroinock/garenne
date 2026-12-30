#!/usr/bin/env python3
"""試しの入力欄(GARENNE_SELFTEST=quote)。bracketed paste とマウスを受け、受けたバイトを書き残し、入力欄らしく描く。
マウスが放されたら、選んだ文のつもりの1行を OSC 52 で写す。置き場の偽の claude を claude.old にして、代わりに置く(docs/verify/app.md)"""
import base64
import os
import re
import sys
import tty

args = ' '.join(sys.argv[1:])
here = os.path.dirname(os.path.abspath(__file__))
if any(x in args for x in ("auth status", "login status", "schema", "/usage", "app-server")):
    os.execv(here + "/claude.old", sys.argv)

log = open(f"{here}/../got-{os.getpid()}.bin", "wb", buffering=0)
tty.setraw(0)
got = b""


def write(s):
    sys.stdout.write(s)
    sys.stdout.flush()


def draw():
    text = re.sub(rb"\x1b\[<[\d;]*[Mm]|\x1b\[20[01]~", b"", got).decode("utf8", "replace").replace("\r", "\n")
    line = "─" * 16
    write(f"\x1b[2J\x1b[H試しのエージェント\r\n{line}\r\n❯ " + text.replace("\n", "\r\n  ") + f"\x1b7\r\n{line}\x1b8")


write("\x1b[?2004h\x1b[?1002h\x1b[?1006h")
draw()
while data := os.read(0, 65536):
    log.write(data)
    got += data
    if b"NOBRACKET" in data:
        write("\x1b[?2004l")
    if re.search(rb"\x1b\[<0;\d+;\d+m", data):
        write("\x1b]52;c;" + base64.b64encode("TUI の中で選んだ文".encode()).decode() + "\x07")
    draw()
