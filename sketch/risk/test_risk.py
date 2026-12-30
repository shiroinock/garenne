"""python3 -m unittest discover -s sketch/risk"""

import sys
import tomllib
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import powers  # noqa: E402
import risk  # noqa: E402

VT = "crates/garenne-vt/src/main.rs"
LOAD = "crates/garenne/tests/core/load.rs"
LICENSES = "ios/App/LicensesView.swift"
FRAMES = "app/Sources/Garenne/FrameWatch.swift"

# 軽いファイルに書き足すと、見つからなければならないもの:(ファイル, 書き足す文, 出る名前)
RUST = [
    ('fn x() { std::fs::write("/tmp/a", "b").unwrap(); }', "std::fs::write"),
    ('use std::fs;\nfn x() { fs::remove_dir_all("/tmp/a").unwrap(); }', "std::fs::remove_dir_all"),
    ('use std::fs::remove_file as tidy;\nfn x() { tidy("/tmp/a").unwrap(); }', "std::fs::remove_file"),
    ('use std::{fs::{self as f}};\nfn x() { f::rename("a", "b").unwrap(); }', "std::fs::rename"),
    ("fn x() { use std::fs::*; }", "std::fs::*"),
    ('fn x() { let w = std::fs::write::<&str, &str>; w("a", "b").unwrap(); }', "std::fs::write"),
    ('use std::fs::File;\nfn x() { File::create("a").unwrap(); }', "std::fs::File::create"),
    ('fn x() { std::fs::OpenOptions::new().append(true).open("a").unwrap(); }', "std::fs::OpenOptions::new"),
    ('fn x() { std::process::Command::new("gh"); }', "std::process::Command::new"),
    ('use std::process::Command as C;\nfn x() { C::new("gh"); }', "std::process::Command"),
    ("fn x() { std::process::exit(0) }", "std::process::exit"),
    ('fn x() { std::net::TcpStream::connect("a:1").unwrap(); }', "std::net::TcpStream::connect"),
    ("use std::os::unix::net::UnixStream;", "std::os::unix::net::UnixStream"),
    ("fn x() { unsafe { kill(1, 9) } }", "unsafe"),
    ("fn x() { libc::kill(1, 9); }", "libc::kill"),
    ("use tokio::net::TcpListener;", "tokio::net::TcpListener"),
    ('macro_rules! w { () => { std::fs::write("a", "b") } }', "std::fs::write"),
    ('include!("other.rs");', "include!"),
    ('fn x() { std::env::set_var("A", "b") }', "std::env::set_var"),
]
SWIFT = [
    ("func x() { let p = Process(); try? p.run() }", "Process"),
    ('func x() { URLSession.shared.dataTask(with: u) }', "URLSession"),
    ("func x() { try? FileManager.default.removeItem(at: u) }", "FileManager"),
    ('func x() { try? "a".write(to: u, atomically: true, encoding: .utf8) }', "write(to:)"),
    ('func x() { UserDefaults.standard.set(1, forKey: "a") }', "UserDefaults"),
    ('struct X { @AppStorage("a") var a = 1 }', "UserDefaults"),
    ("func x() { NSWorkspace.shared.open(u) }", "openURL"),
    ("struct X { @Environment(\\.openURL) var go }", "openURL"),
    ('func x() { NSPasteboard.general.setString("a", forType: .string) }', "Pasteboard"),
    ("func x() { SecItemDelete(q) }", "Keychain"),
    ("func x() { UNUserNotificationCenter.current() }", "通知"),
    ("func x() { kill(1, SIGKILL) }", "kill"),
    ('func x() { unlink("a") }', "posix の書き込み"),
    ('func x() { let s = "\\(unlink("a"))" }', "posix の書き込み"),
    ("import Network", "import Network"),
]


class Real(unittest.TestCase):
    """いまのリポジトリで"""

    @classmethod
    def setUpClass(cls):
        cls.files, cls.modes = risk.tree()
        cls.table = risk.table()
        cls.allow = risk.load("allow.toml")

    def bad(self, path, text, modes=None):
        return risk.crossings(self.table, {**self.files, path: text}, modes or self.modes, self.allow)

    def added(self, path, text):
        return self.bad(path, self.files[path] + "\n" + text + "\n")

    def test_every_file_has_a_tier(self):
        self.assertEqual(self.table.problems(list(self.files)), [])

    def test_no_light_file_crosses(self):
        self.assertEqual(risk.crossings(self.table, self.files, self.modes, self.allow), [])

    def planted(self, folder, ext, cases):
        """力を1つずつ書いた軽いファイルを足し、まとめて1度に見る。{ファイル: 見つかった文}"""
        files = {f"{folder}/planted_{i}{ext}": text for i, (text, _) in enumerate(cases)}
        rows = {**self.table.rows, **{p: {"tier": 2, "why": "x"} for p in files}}
        bad = risk.crossings(risk.Table(rows), {**self.files, **files}, self.modes, self.allow)
        return [(text, name, [b for b in bad if f"{folder}/planted_{i}{ext}:" in b]) for i, (text, name) in enumerate(cases)]

    def test_planted_powers_are_found(self):
        for folder, ext, cases in (("crates/garenne-vt/tests", ".rs", RUST), ("ios/App", ".swift", SWIFT), ("app/Sources/Garenne", ".swift", SWIFT)):
            for text, name, bad in self.planted(folder, ext, cases):
                with self.subTest(folder=folder, text=text):
                    self.assertTrue([b for b in bad if f": {name}(" in b], bad)

    def test_planted_in_a_real_light_file(self):
        for path, (text, name) in ((VT, RUST[2]), (LOAD, RUST[7]), (LICENSES, SWIFT[1]), (FRAMES, SWIFT[4])):
            with self.subTest(path=path):
                self.assertTrue([b for b in self.added(path, text) if f"{path}:" in b and f": {name}(" in b])

    def test_calling_a_heavy_part_is_found(self):
        for path, text, name in [
            (VT, 'fn x() { garenne_pty::socket_path(); }', "crates/garenne-pty/src/lib.rs::socket_path"),
            (VT, "use garenne_pty::client as c;\nfn x() { c::terminal_size(); }", "crates/garenne-pty/src/client.rs::terminal_size"),
            (LOAD, "fn x() { crate::harness::alive(1); }", "crates/garenne/tests/core/harness.rs::alive"),
            (LOAD, "use crate::harness as h;\nfn x() { h::git_in(d, &[]); }", "crates/garenne/tests/core/harness.rs::git_in"),
            (LICENSES, "func x() { RunView() }", "RunView"),
            (FRAMES, "func x() { SessionsModel.shared.refresh() }", "SessionsModel.shared"),
        ]:
            with self.subTest(text=text):
                self.assertTrue([b for b in self.added(path, text) if f": {name}(" in b], self.added(path, text))

    def test_words_in_comments_and_strings_are_not_powers(self):
        self.assertEqual(self.added(VT, '// std::fs::write\nconst A: &str = "std::process::Command";\n/* unsafe */'), [])
        self.assertEqual(self.added(LICENSES, '// Process()\nlet a = "URLSession.shared"'), [])

    def test_reading_is_not_a_power(self):
        self.assertEqual(self.added(VT, 'fn x() { std::fs::read_to_string("a").ok(); std::env::var("A").ok(); }'), [])

    def test_one_more_than_the_exception_is_found(self):
        p = "crates/garenne-vt/src/lib.rs"
        self.assertTrue([b for b in self.added(p, "fn x() { unsafe { gvt_free(q) } }") if "unsafe" in b and "例外は" in b])
        self.assertTrue(self.bad(p, self.files[p].replace("std::fs::write(", "drop((", 1)))

    def test_other_kinds_are_not_trusted(self):
        rows = {**self.table.rows, "a.sh": {"tier": 1, "why": "x"}}
        files = {**self.files, "a.sh": "rm -rf /\n"}
        self.assertTrue([b for b in risk.crossings(risk.Table(rows), files, self.modes, self.allow) if "a.sh" in b])

    def test_a_link_or_an_executable_is_found(self):
        for mode in ("120000", "100755", "160000"):
            self.assertTrue(self.bad("docs/swiftui.md", "x", {**self.modes, "docs/swiftui.md": mode}))

    def test_the_spans_of_the_light_side_exist(self):
        """混ざった建物の、軽い側の名前が、いまの版で見つかるか"""
        for path, x in risk.load("mixed.toml").items():
            for n in x["names"]:
                with self.subTest(path=path, name=n):
                    self.assertTrue(risk.spans(path, self.files[path], [n]))


class Rules(unittest.TestCase):
    T = risk.Table(
        {
            "a.rs": {"tier": 2, "why": "x"},
            "d/": {"tier": 3, "why": "x"},
            "d/b.rs": {"tier": 4, "why": "x"},
        }
    )

    def test_unknown_is_the_heaviest(self):
        self.assertEqual(self.T.worst(["a.rs", "new.rs"]), (4, ["new.rs"]))

    def test_the_file_wins_over_the_folder(self):
        self.assertEqual([self.T.tier(p) for p in ("d/x.rs", "d/b.rs", "da.rs")], [3, 4, 4])

    def test_the_heaviest_decides(self):
        self.assertEqual(self.T.worst(["a.rs", "d/x.rs"]), (3, ["d/x.rs"]))
        self.assertEqual(self.T.worst(["a.rs"]), (2, ["a.rs"]))

    def test_a_table_with_holes_is_refused(self):
        t = risk.Table({"a": {"tier": 2, "why": ""}, "gone": {"tier": 1, "why": "x"}, "d/": {"tier": 2, "why": "x"}, "e/": {"tier": 3, "why": "x"}})
        text = "\n".join(t.problems(["a", "b", "d/c"]))
        for s in ("わけが無い: a", "表に無い(段4 とみなす): b", "もう無いファイル: gone", "軽い段は1つずつ書く): d/", "もう無いフォルダ: e/"):
            self.assertIn(s, text)

    def test_spans(self):
        rs = "use a;\n\n/// 説明\nfn a() {\n    1;\n}\nfn b() { a() }\nimpl X for Y {\n    fn c() {}\n}\n"
        self.assertEqual(risk.spans("x.rs", rs, ["a"]), {3, 4, 5, 6})
        self.assertEqual(risk.spans("x.rs", rs, ["impl X for Y"]), {8, 9, 10})
        sw = "struct A {\n    var b: Int { 1 }\n    let c = 2\n    func d() {\n    }\n}\nstruct B { func d() {} }\n"
        self.assertEqual(risk.spans("x.swift", sw, ["A.d"]), {4, 5})
        self.assertEqual(risk.spans("x.swift", sw, ["A.c"]), {3})
        md = "# a\n## b\n```\n## c\n```\n### d\n## e\n"
        self.assertEqual(risk.spans("x.md", md, ["## b"]), {2, 3, 4, 5, 6})

    def test_the_tables_are_readable(self):
        for n in ("tiers.toml", "allow.toml", "mixed.toml"):
            self.assertTrue(tomllib.loads((risk.HERE / n).read_text()))


if __name__ == "__main__":
    unittest.main()
