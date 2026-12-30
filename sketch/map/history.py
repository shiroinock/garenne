"""git の記録から、変わった回数と、一緒に変わった組を数える。"""

import subprocess
from collections import Counter, defaultdict
from itertools import combinations


class Repo:
    def __init__(self, path):
        self.path = path

    def git(self, *args, stdin=None):
        # 使う人の設定で結果が変わらないように、効くものは指しておく
        cmd = ["git", "-C", self.path, "-c", "core.quotepath=off", "-c", "log.showSignature=false"]
        return subprocess.run(cmd + list(args), input=stdin, stdout=subprocess.PIPE, check=True).stdout

    def commit(self, rev):
        return self.git("rev-parse", "--verify", f"{rev}^{{commit}}").decode().strip()

    def is_shallow(self):
        return self.git("rev-parse", "--is-shallow-repository").decode().strip() == "true"

    def info(self, sha):
        date, subject = self.git("show", "-s", "--no-show-signature", "--format=%cI%n%s", sha).decode().split("\n")[:2]
        return {"sha": sha, "date": date, "subject": subject}

    def files(self, sha):
        """{道: 中身}。作業フォルダではなく、コミットの中身を読む"""
        found = []
        for rec in self.git("ls-tree", "-r", "-z", sha).split(b"\0"):
            if rec:
                meta, path = rec.split(b"\t", 1)
                mode, kind, oid = meta.split()
                if kind == b"blob" and mode != b"120000":
                    found.append((path.decode("utf-8", "replace"), oid))
        data = self.git("cat-file", "--batch", stdin=b"".join(o + b"\n" for _, o in found))
        out, i = {}, 0
        for path, _ in found:
            end = data.index(b"\n", i)
            size = int(data[i:end].split()[2])
            out[path] = data[end + 1 : end + 1 + size]
            i = end + 1 + size + 1
        return out

    def log(self, sha, count):
        """新しい順に、マージを除く count 個のコミット。[(sha, [(増, 減, 前の道, 今の道)])]"""
        # 名前の変更を git に見つけさせる
        raw = self.git(
            "log", "--no-merges", f"--max-count={count}", "--date-order", "-M50%", "-l0", "--diff-algorithm=myers",
            "--no-ext-diff", "--no-textconv", "--numstat", "-z", "--format=%x01%H", sha,
        ).decode("utf-8", "replace")  # fmt: skip
        out = []
        for block in raw.split("\x01")[1:]:
            head, _, rest = block.partition("\0")
            fields = rest.lstrip("\n").split("\0")
            changes, i = [], 0
            while i < len(fields):
                parts = fields[i].lstrip("\n").split("\t")
                if len(parts) != 3:
                    i += 1
                    continue
                add, rem = (0 if x == "-" else int(x) for x in parts[:2])
                if parts[2]:
                    changes.append((add, rem, parts[2], parts[2]))
                    i += 1
                else:
                    changes.append((add, rem, fields[i + 1], fields[i + 2]))
                    i += 3
            out.append((head.strip(), changes))
        return out


def churn(log, alive, wide):
    """alive のファイルごとの変わった回数と、一緒に変わった組と、ファイルごとの「何番目のコミットで変わったか」。

    wide より多くのファイルを変えたコミットは、組には数えない(書式の直しなどで、何もかもが組になるため)。
    """
    now = {}  # 昔の道 → 今の道
    times, added, removed = Counter(), Counter(), Counter()
    pair, base = Counter(), Counter()
    where = defaultdict(set)
    skipped = 0
    for i, (_, changes) in enumerate(log):
        touched = set()
        for add, rem, old, new in changes:
            cur = now.get(new, new)
            if old != new:
                now[old] = cur
            if cur in alive:
                touched.add(cur)
                added[cur] += add
                removed[cur] += rem
        times.update(touched)
        for p in touched:
            where[p].add(i)
        if len(changes) > wide:
            skipped += 1
            continue
        base.update(touched)
        pair.update(combinations(sorted(touched), 2))
    files = {p: {"commits": times[p], "added": added[p], "removed": removed[p]} for p in alive}
    pairs = [
        {"a": a, "b": b, "together": n, "either": base[a] + base[b] - n, "strength": round(n / (base[a] + base[b] - n), 3)}
        for (a, b), n in pair.items()
    ]
    pairs.sort(key=lambda p: (-p["strength"], -p["together"], p["a"], p["b"]))
    return files, pairs, skipped, where
