"""軽い段(1・2)のファイルに、段を越える力が直に書かれていないかを見る。

Rust は、言葉ではなく名前の道で見る:`use` と本文の道を、`std::fs::write` や「どのファイルのどの関数か」まで引いてから比べる。
許すものを並べ、ほかは全部当てる(知らない部品は、力があるとみなす)。Swift は、部品の名前と、段3・4 のファイルが宣言した名前で見る。
ほかの言葉のプログラムは読めないので、わけを書いた例外(allow.toml)が無ければ当てる。
"""

import re
from collections import defaultdict
from dataclasses import dataclass
from functools import lru_cache

import names
from names import _PATH, _USE, _blank, RustGraph, expand_use

# 同じ中身を何度も見るので(試験では、1つだけ替えて全部を見直す)、覚えておく
strip_rust = lru_cache(maxsize=None)(names.strip_rust)
strip_swift = lru_cache(maxsize=None)(names.strip_swift)


@dataclass(frozen=True)
class Hit:
    path: str
    line: int
    name: str  # 力の名前。allow.toml には、これを書く
    why: str


# ---------------------------------------------------------------- Rust

# 外に触らない標準の部品。ここに無いものは、力があるとみなす
STD_OK = set(
    "alloc any array ascii borrow boxed cell char clone cmp collections convert default error f32 f64 ffi fmt future hash "
    "hint i128 i16 i32 i64 i8 io isize iter marker mem num ops option panic path pin primitive ptr rc result slice str "
    "string sync task thread time u128 u16 u32 u64 u8 usize vec".split()
)
STD_SOME = {
    "fs": {"read", "read_to_string", "read_dir", "read_link", "metadata", "symlink_metadata", "canonicalize", "exists"}
    | {"Metadata", "FileType", "DirEntry", "ReadDir", "File::open"},
    "env": {"args", "args_os", "var", "var_os", "vars", "vars_os", "current_dir", "current_exe", "temp_dir", "VarError"},
    "process": {"id", "ExitCode", "ExitStatus", "Output"},
    "os": {"unix::ffi", "unix::fs::MetadataExt", "unix::fs::PermissionsExt", "unix::fs::FileTypeExt"},
}
# 外の部品のうち、計算と形だけのもの。シリアライズそのものは力に数えない(README の「見つけられない抜け方」)
CRATES_OK = {"anyhow", "serde", "serde_json", "schemars", "core", "alloc"}
WORDS = {"unsafe": r"\bunsafe\b", "extern": r"\bextern\b(?!\s+crate\b)", "include!": r"\binclude\s*!", "asm!": r"\basm\s*!", "#[path]": r"#\s*\[\s*path\b"}


def _under(rest, allowed):
    """`rest`(道の残り)が、許した道か、その先か。`Metadata::len` のように型の先も含む"""
    return any(rest == a or rest.startswith(a + "::") for a in allowed)


def outside(parts):
    """標準か外の部品の道に、力があれば、その名前"""
    full = "::".join(parts)
    root, rest = parts[0], parts[1:]
    if root == "std":
        if not rest or rest[0] in STD_OK:
            return None
        some = STD_SOME.get(rest[0])
        if some is None:
            return full
        # 部品そのものの名前(`use std::fs;`)だけでは、まだ何もしない
        return None if len(rest) == 1 or _under("::".join(rest[1:]), some) else full
    return None if root in CRATES_OK else full


class Rust:
    def __init__(self, files, crates, tier):
        self.tier = tier
        self.clean = {p: strip_rust(s) for p, s in files.items() if p.endswith(".rs")}
        self.graph = RustGraph(self.clean, crates)
        # 同じリポジトリの crate は、外の部品でなく、どのファイルの関数かまで引いて見る
        self.deps = self._deps(files) - set(self.graph.libs)
        self.methods = self._methods()

    @staticmethod
    def _deps(files):
        """Cargo.toml に書いた外の部品の名前(`use` 無しで `libc::kill` と書いたものも見分けるため)"""
        import tomllib

        out = {"std", "core", "alloc"}
        for p, s in files.items():
            if p.endswith("Cargo.toml"):
                t = tomllib.loads(s)
                for k in ("dependencies", "dev-dependencies", "build-dependencies"):
                    out |= {n.replace("-", "_") for n in t.get(k, {})}
        return out

    def _methods(self):
        """段3・4 のファイルの `fn 名前(…self…)` のうち、本文に外への力を直に書いているもの。名前だけで引く"""
        out = defaultdict(set)
        for p, m in self.graph.modules.items():
            if self.tier(p) < 3:
                continue
            clean = self.clean[p]
            for f in re.finditer(r"\bfn\s+(\w+)\s*(?:<[^(]*>)?\s*\(\s*(?:&\s*(?:'\w+\s+)?)?(?:mut\s+)?self\b", clean):
                a, b = body(clean, f.end())
                if any(self.outer(m, t, clean) for t in _PATH.finditer(clean, a, b)):
                    out[f.group(1)].add(p)
        return out

    def outer(self, m, t, text):
        parts = [x.strip() for x in t.group(0).split("::") if x.strip()]
        full = self.expand(m, parts)
        return outside(full) if full and full[0] in self.deps else None

    def expand(self, m, parts, depth=0):
        """`use` の呼び名を、もとの道に戻す"""
        if depth > 8:
            return parts
        for p, alias, _, _ in m.uses:
            if alias == parts[0] and list(p) != parts[:1]:
                return self.expand(m, list(p) + parts[1:], depth + 1)
        return parts

    def look(self, path):
        clean = self.clean[path]
        m = self.graph.modules.get(path)
        line = lambda i: clean.count("\n", 0, i) + 1
        if m is None:
            # どの crate の mod の木にも入っていない。組み立てに入らないはずだが、読めないものは当てる
            return [Hit(path, 1, "mod の外", "どこからも mod で読まれていないので、名前を引けない")]
        hits = []
        for w, pat in WORDS.items():
            hits += [Hit(path, line(x.start()), w, "型で守れないこと・ほかのファイルの取り込みを書いている") for x in re.finditer(pat, clean)]
        for u in _USE.finditer(clean):
            for p, alias in expand_use(u.group(2)):
                full = self.expand(m, p) if p else p
                if not full or full[0] not in self.deps:
                    continue
                if alias == "*" and (full[0] not in CRATES_OK and not (len(full) > 1 and full[1] in STD_OK)):
                    hits.append(Hit(path, line(u.start()), "::".join(full) + "::*", "まとめて読み込むと、何を使ったか分からない"))
                elif alias != "*" and (bad := outside(full)) and full != ["std"]:
                    # `use std::fs::File;` のような型は、使った所(File::create)で見る
                    if not (full[-1][0].isupper() and full[:2] == ["std", "fs"]):
                        hits.append(Hit(path, line(u.start()), bad, "段を越える部品を読み込んでいる"))
        text = _USE.sub(lambda u: _blank(u.group(0)), clean)
        for t in _PATH.finditer(text):
            parts = [x.strip() for x in t.group(0).split("::") if x.strip()]
            after = text[t.end() :].lstrip()[:1]
            if (bad := self.outer(m, t, text)) is not None:
                hits.append(Hit(path, line(t.start()), bad, "段を越える部品を使っている"))
                continue
            if len(parts) == 1 and (after not in ("(", ",", ")", ";") or not parts[0][0].islower()):
                continue
            if re.search(r"\b(fn|mod|struct|enum|trait|type|let|mut|const|static|for)\s+$", text[max(0, t.start() - 9) : t.start()]):
                continue
            got = self.graph.resolve(m, parts, m.inline(t.start()))
            if not got or got[0] != "item" or got[1] is m or not parts[-1][0].islower():
                continue
            if (n := self.tier(got[1].path)) >= 3:
                name = f"{got[1].path}::{'::'.join(parts[parts.index(got[2]):]) if got[2] in parts else got[2]}"
                hits.append(Hit(path, line(t.start()), name, f"段{n} のファイルの関数を呼んでいる"))
        own = set(re.findall(r"\bfn\s+(\w+)", clean))
        for t in re.finditer(r"\.\s*(\w+)\s*(?:::\s*<[^()]*>\s*)?\(", text):
            if t.group(1) in self.methods and t.group(1) not in own:
                hits.append(Hit(path, line(t.start()), "." + t.group(1), f"段3・4 の部品の、外に触るメソッドと同じ名前({', '.join(sorted(self.methods[t.group(1)])[:2])})"))
        return hits


def body(clean, i):
    """`i` から後ろの、最初の `{` から、対になる `}` まで。先に `;` が来れば空"""
    depth = 0
    start = i
    while i < len(clean):
        c = clean[i]
        if c == "{":
            if depth == 0:
                start = i
            depth += 1
        elif c == "}":
            depth -= 1
            if depth <= 0:
                return start, i + 1
        elif c == ";" and depth == 0:
            return i, i
        i += 1
    return start, i


# ---------------------------------------------------------------- Swift

IMPORT_OK = {"SwiftUI", "AppKit", "UIKit", "Foundation", "Charts", "Testing", "Synchronization", "QuartzCore", "CoreGraphics", "PDFKit"} | {
    "UniformTypeIdentifiers", "Combine", "Observation", "os", "CryptoKit", "SwiftTerm", "GarenneKit"}
SWIFT = {
    # 名前: 形
    "Process": r"\bProcess\s*\(|\bNSTask\b|\bposix_spawnp?\b|\bNSUserUnixTask\b",
    "NSAppleScript": r"\bNSAppleScript\b|\bNSUserAppleScriptTask\b",
    "kill": r"(?<![\w.])(?:kill|killpg|fork|exec[lv]\w*|system|popen|dlopen|dlsym|exit|_exit|abort)\s*\(",
    "terminate": r"\bNSApp(?:lication\.shared)?\s*\.\s*terminate\b|\.forceTerminate\s*\(",
    "URLSession": r"\bURLSession\b|\bURLRequest\b|\bNSURLConnection\b|\bWKWebView\b|\bWebView\b|\bAsyncImage\b",
    "Socket": r"\bNW(?:Connection|Listener|Browser)\b|(?<![\w.])(?:socket|connect|bind|listen)\s*\(|\bCFSocket\w*|\bOutputStream\b|\bCFStream\w*|\bNetService\b",
    "openURL": r"\bopenURL\b|\bNSWorkspace\b|\bUIApplication\s*\.\s*shared\s*\.\s*open\b|\bLink\s*\(",
    "FileManager": r"\.(?:removeItem|trashItem|moveItem|copyItem|createFile|createDirectory|createSymbolicLink|linkItem|replaceItem\w*|setAttributes|setResourceValues?)\b",
    "write(to:)": r"\.write\s*\(\s*(?:to|toFile|contentsOf)\b|\.write\s*\(\s*\w+\s*,\s*to",
    "FileHandle": r"\bFileHandle\b|\bFileWrapper\b|\bNSFileCoordinator\b|\bNSKeyedArchiver\b",
    "posix の書き込み": r"(?<![\w.])(?:open|creat|write|pwrite|unlink|rename|rmdir|mkdir|truncate|ftruncate|symlink|link|chmod|chown|fopen|remove)\s*\(",
    "UserDefaults": r"\bUserDefaults\b|\bNSUbiquitousKeyValueStore\b|@AppStorage\b|@SceneStorage\b|\bCFPreferences\w*",
    "Pasteboard": r"\b(?:NS|UI)Pasteboard\b",
    "Keychain": r"\bSec(?:Item|Key|Access)\w*|\bSecureEnclave\b|\bLAContext\b",
    "通知": r"\bUN(?:User|Notification|Mutable)\w*|\bregisterForRemoteNotifications\b|\bNSUserNotification\w*",
    "ほかのアプリ": r"\bCGEvent\w*|\bAX(?:UIElement|IsProcess)\w*|\bCGWindowList\w*|\bNSRunningApplication\b|\bDistributedNotificationCenter\b",
    "C の口": r"@_silgen_name|@_cdecl|\bUnsafe\w*Pointer\b|\bghostty_\w+",
    "CLI": r"\bGARENNE_BIN\b|\bCLI\s*[.(]",
}
SWIFT = {k: re.compile(v) for k, v in SWIFT.items()}
_FUNC = re.compile(r"\bfunc\s+(\w+)")
_TYPE = re.compile(r"(?<![\w.])(?:struct|class|enum|actor)\s+([A-Z]\w*)")
_LET = re.compile(r"\bstatic\s+(?:let|var)\s+(\w+)")
# 段3・4 のファイルにもあるが、標準の部品の名前と同じで、見分けの付かないもの
COMMON = set("append remove insert start stop update send next close open run set get show body reset cancel resume add".split())


def swift_powers(clean):
    for name, pat in SWIFT.items():
        for m in pat.finditer(clean):
            yield name, m.start()


class Swift:
    """`app/` と `ios/` を分けて見る(同じ名前の型が、両方にある)"""

    def __init__(self, files, tier):
        self.clean = {p: strip_swift(s) for p, s in files.items() if p.endswith(".swift")}
        self.types, self.methods = defaultdict(set), defaultdict(set)
        light = defaultdict(set)
        for p, c in self.clean.items():
            app = p.split("/")[0]
            if tier(p) < 3:
                light[app] |= set(_TYPE.findall(c))
                continue
            # 値だけの型(View でも class でもない struct・enum)は、組み立てても何も起きないので、関数を呼ぶ所だけを見る
            self.types[app] |= set(_TYPE.findall(c))
            for f in _FUNC.finditer(c):
                a, b = body(c, f.end())
                if any(True for _ in swift_powers(c[a:b])):
                    self.methods[app, f.group(1)].add(p)
        for app in self.types:
            self.types[app] -= light[app]

    def look(self, path):
        clean, app = self.clean[path], path.split("/")[0]
        line = lambda i: clean.count("\n", 0, i) + 1
        hits = [Hit(path, line(i), n, "段を越える部品を使っている") for n, i in swift_powers(clean)]
        for m in re.finditer(r"^\s*(?:@\w+\s+)*import\s+(?:(?:struct|class|enum|func)\s+)?(\w+)", clean, re.M):
            if m.group(1) not in IMPORT_OK:
                hits.append(Hit(path, line(m.start(1)), f"import {m.group(1)}", "力が無いと分かっていない部品を読み込んでいる"))
        # 段3・4 の型の、関数・共有の1つ(`Workspace.shared`・`Keep.save(…)`)
        for m in re.finditer(r"(?<![\w.])([A-Z]\w*)\s*\.\s*([a-z]\w*)\s*(\(?)", clean):
            if m.group(1) in self.types[app] and (m.group(2) in ("shared", "main", "current") or m.group(3)):
                hits.append(Hit(path, line(m.start()), f"{m.group(1)}.{m.group(2)}", "段3・4 のファイルの部品を呼んでいる"))
        # 組み立てること(段3・4 の画面を中に置く、モデルを作る)
        for m in re.finditer(r"(?<![\w.])([A-Z]\w*)\s*\(", clean):
            if m.group(1) in self.types[app]:
                hits.append(Hit(path, line(m.start()), m.group(1), "段3・4 のファイルの部品を組み立てている"))
        for m in re.finditer(r"\.\s*(\w+)\s*[({]", clean):
            at = self.methods.get((app, m.group(1)))
            if at and m.group(1) not in COMMON:
                hits.append(Hit(path, line(m.start()), "." + m.group(1), f"段3・4 の部品の、外に触る関数と同じ名前({sorted(at)[0]})"))
        return hits


# ---------------------------------------------------------------- まとめ

# 動かないと分かっている種類。ここに無いものは、読めないプログラムとみなす
STILL = (".md", ".png", ".toml", ".txt", ".json", ".xcconfig", "/LICENSE", ".qnt", ".als")


def crates(files):
    import posixpath
    import tomllib

    out = {}
    for p, s in files.items():
        if p.endswith("Cargo.toml") and "package" in (t := tomllib.loads(s)):
            out[posixpath.dirname(p)] = t["package"]["name"]
    return out


def readers(files, tier):
    text = {p: s for p, s in files.items() if s is not None}
    return text, Rust(text, crates(text), tier), Swift(text, tier)


def silent(files, tier):
    """段3・4 の Rust と Swift のうち、もし軽い段と書いてあっても、何も当たらないもの(この道具の目の届かないところ)"""
    text, rust, swift = readers(files, tier)
    heavy = [p for p in sorted(text) if tier(p) >= 3 and p.endswith((".rs", ".swift"))]
    return [p for p in heavy if not (rust if p.endswith(".rs") else swift).look(p)], len(heavy)


def scan(files, tier, modes=None):
    """files: {道: 中身(字でないものは None)}  tier: 道 → 段"""
    light = [p for p in sorted(files) if tier(p) <= 2]
    text, rust, swift = readers(files, tier)
    hits = []
    for p in light:
        mode = (modes or {}).get(p, "100644")
        if mode != "100644":
            hits.append(Hit(p, 1, f"mode {mode}", "実行の印・リンク・サブモジュールが付いている"))
        if p.endswith(".rs"):
            hits += rust.look(p) if p in text else [Hit(p, 1, "読めない", "字として読めない")]
        elif p.endswith(".swift"):
            hits += swift.look(p) if p in text else [Hit(p, 1, "読めない", "字として読めない")]
        elif not p.endswith(STILL):
            hits.append(Hit(p, 1, "読めない言葉", "この道具が読めない種類のプログラム"))
    return hits
