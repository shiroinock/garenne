"""tailscaled の振り(scripts/verify.sh phone が立てる)。スマホの口を、この Mac から試すためのもの。

この Mac の tailnet のアドレスは 127.0.0.1 だと答え、つないできた相手が誰かは、<置き場>/peer の中身で決める:
phone(自分のスマホ。無いときも)・mac(この Mac)・other(ほかの人の端末)。
"""

import json
import os
import socketserver
import sys
from http.server import BaseHTTPRequestHandler

place = sys.argv[1]


def node(name, user):
    return {
        "Node": {"StableID": name, "ComputedName": name, "User": user, "Name": name + ".my.ts.net."},
        "UserProfile": {"ID": user},
    }


def peer():
    try:
        with open(os.path.join(place, "peer")) as f:
            who = f.read().strip()
    except FileNotFoundError:
        who = "phone"
    return {"phone": node("iphone", 7), "mac": node("mac", 7), "other": node("someone", 8)}[who]


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if "/status" in self.path:
            got = {"BackendState": "Running", "Self": {"ID": "mac", "TailscaleIPs": ["127.0.0.1"]}}
        elif self.path.endswith("addr=127.0.0.1:1"):
            got = node("mac", 7)
        else:
            got = peer()
        body = json.dumps(got).encode()
        self.send_response(200)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def address_string(self):
        return "unix"


os.umask(0o077)
with socketserver.ThreadingUnixStreamServer(os.path.join(place, "tailscaled.sock"), Handler) as s:
    s.serve_forever()
