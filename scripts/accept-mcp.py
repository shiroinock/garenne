#!/usr/bin/env python3
"""garenne mcp の合格を判定する。使い方: mcp-accept.py <garenne の実行ファイル>
全部を満たせば 0、1つでも満たさなければ 1。本体は立てない(つながらない socket を渡す)。"""
import json, os, subprocess, sys, tempfile

BIN = sys.argv[1]
ALWAYS = {"ask_human", "ask_permission", "notify_desk"}
LATER = {"read_inbox", "show_task", "plan_pr", "show_ticket", "list_tickets", "add_ticket", "finish_ticket", "finish_step", "show_scope"}
REQUIRED = {"ask_human": {"question", "choices", "background", "blocks"}, "ask_permission": {"target", "question", "problem", "reasons", "if_yes", "if_no", "silence", "change", "harm"}, "notify_desk": {"kind", "body"}}
KINDS = {"info", "report", "question"}
# 人だけの操作・長く動くもの。道具の名前にも、入力の欄の名前にも出さない
FORBIDDEN_TOOLS = ("answer", "routine", "queue", "scope_set", "set_scope", "merge", "permit_grant")
FORBIDDEN_FIELDS = {"human", "anyway"}
LIMIT = 4000
bad = []


def check(ok, what):
    print(("ok   " if ok else "BAD  ") + what)
    if not ok:
        bad.append(what)


def talk(session, messages):
    env = {k: v for k, v in os.environ.items() if not k.startswith("GARENNE_")}
    with tempfile.TemporaryDirectory() as d:
        env.update(HOME=d, XDG_DATA_HOME=d + "/data", XDG_STATE_HOME=d + "/state", XDG_CONFIG_HOME=d + "/config", XDG_RUNTIME_DIR=d)
        if session:
            env["GARENNE_SESSION_ID"] = "claude-accept"
        text = "".join(json.dumps(m) + "\n" for m in messages)
        try:
            p = subprocess.run([BIN, "mcp"], input=text, capture_output=True, text=True, env=env, timeout=20)
        except subprocess.TimeoutExpired:
            check(False, "入力が閉じたら 20 秒以内に終わる")
            return {}
    out = {}
    for line in p.stdout.splitlines():
        try:
            m = json.loads(line)
        except ValueError:
            check(False, f"標準出力は JSON だけ: {line[:80]!r}")
            continue
        if "id" in m:
            out[m["id"]] = m
    return out


START = [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "accept", "version": "1"}}},
    {"jsonrpc": "2.0", "method": "notifications/initialized"},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
]


def call(i, name, args):
    return {"jsonrpc": "2.0", "id": i, "method": "tools/call", "params": {"name": name, "arguments": args}}


r = talk(True, START)
check("tools" in r.get(1, {}).get("result", {}).get("capabilities", {}), "initialize に、tools の能力を返す")
tools = {t["name"]: t for t in r.get(2, {}).get("result", {}).get("tools", [])}
check(ALWAYS | LATER <= set(tools), f"決めた道具が全部ある(無いもの: {sorted((ALWAYS | LATER) - set(tools))})")
always = {n for n, t in tools.items() if (t.get("_meta") or {}).get("anthropic/alwaysLoad") is True}
check(always == ALWAYS, f"いつも読み込むのは {sorted(ALWAYS)} だけ(いま: {sorted(always)})")
size = sum(len(json.dumps({k: tools[n].get(k) for k in ("name", "description", "inputSchema")}, ensure_ascii=False)) for n in always)
check(bool(always) and size <= LIMIT, f"いつも読み込む分が {LIMIT} 字以内(いま {size})")
check(bool(tools) and not [n for n in tools if any(w in n for w in FORBIDDEN_TOOLS)], "人だけの操作と、長く動くものが、道具に無い")
fields = {f for t in tools.values() for f in (t.get("inputSchema", {}).get("properties") or {})}
check(bool(tools) and not fields & FORBIDDEN_FIELDS, f"人の言葉を名乗る欄が無い(あるもの: {sorted(fields & FORBIDDEN_FIELDS)})")
for n, want in REQUIRED.items():
    got = set(tools.get(n, {}).get("inputSchema", {}).get("required") or [])
    check(want <= got, f"{n} の必須の欄: {sorted(want)}(足りないもの: {sorted(want - got)})")
kind = tools.get("notify_desk", {}).get("inputSchema", {}).get("properties", {}).get("kind", {})
check(set(kind.get("enum") or []) == KINDS, f"notify_desk の kind は {sorted(KINDS)} から選ぶ")

full = {"ask_human": {"question": "どちらにするか", "choices": [{"name": "左", "effect": "広い"}, {"name": "右", "effect": "近い"}], "background": "理由", "blocks": "見た目"}, "ask_permission": {"target": "古いフォルダ", "question": "消していいですか?", "problem": "空きが無い", "reasons": ["消すこと"], "if_yes": "消す", "if_no": "残す", "silence": "wait", "change": "空きが増える", "harm": "無い"}, "notify_desk": {"kind": "report", "body": "x"}}
calls, want = [], {}
i = 10
for n, args in full.items():
    for f in sorted(REQUIRED[n]):
        calls.append(call(i, n, {k: v for k, v in args.items() if k != f}))
        want[i] = (n, f)
        i += 1
calls.append(call(90, "ask_human", {**full["ask_human"], "choices": [{"name": "左", "effect": "広い"}]}))
calls.append(call(91, "ask_human", full["ask_human"]))
calls.append(call(93, "ask_human", {**full["ask_human"], "choices": [{"name": "左", "effect": "広い"}, {"name": "右"}]}))
calls.append(call(92, "no_such_tool", {}))
r = talk(True, START + calls)


def refused(m):
    return "error" in m or m.get("result", {}).get("isError") is True


for k, (n, f) in want.items():
    m = r.get(k, {})
    check(refused(m) and f in json.dumps(m, ensure_ascii=False), f"{n}: {f} を欠くと、欄の名前を出して断る")
check(refused(r.get(90, {})), "ask_human: 選べるものが1つだけなら断る")
check(refused(r.get(93, {})) and "effect" in json.dumps(r.get(93, {})), "ask_human: 選ぶと何が起きるかの無い案があれば断る")
check(refused(r.get(91, {})), "本体につながらないときは、送れたことにしない")
check(refused(r.get(92, {})), "無い道具は断る")

r = talk(False, START)
check(2 in r and r[2].get("result", {}).get("tools") == [], "garenne の外(印が無い)では、道具を1つも出さない")
print(f"\n満たさないもの {len(bad)} 件")
sys.exit(1 if bad else 0)
