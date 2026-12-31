"""`scripts/terms.py` を、作ったばかりのリポジトリで確かめる。`nix flake check` から流す。

使わない言葉は、表から取るか、文字の番号で書く(このファイルも検査を通るように)。
"""

import os
import pathlib
import subprocess
import sys
import tempfile
import tomllib
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
TERMS = tomllib.loads((ROOT / "docs/terms.toml").read_text(encoding="utf-8"))["term"]
BRANCH = "\u679d"  # 木の、えだ
LEAD = "\u30ea\u30fc\u30c9"


class Terms(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = pathlib.Path(tmp.name)
        self.repo = self.dir / "repo"
        self.repo.mkdir()
        # 人の git の設定に左右されないように
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        self.env |= {"HOME": tmp.name, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
        self.git("init", "-q", "-b", "main")
        self.write("a.md", f"前からある{BRANCH}\nふつうの行\n")
        self.commit()
        self.git("checkout", "-q", "-b", "work")

    def git(self, *args):
        who = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"]
        subprocess.run(["git", *who, *args], cwd=self.repo, env=self.env, check=True)

    def write(self, name, text):
        (self.repo / name).parent.mkdir(parents=True, exist_ok=True)
        (self.repo / name).write_text(text, encoding="utf-8")

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "x")

    def terms(self, *args, text=""):
        cmd = [sys.executable, "-I", str(ROOT / "scripts/terms.py"), *args]
        r = subprocess.run(cmd, cwd=self.repo, env=self.env, input=text.encode(), capture_output=True)
        return r.returncode, r.stdout.decode(), r.stderr.decode()

    def test_a_new_line_with_a_coined_term_fails_the_check(self):
        self.write("a.md", f"前からある{BRANCH}\nふつうの行\n{BRANCH}を切る\n")
        self.write("日本 語.rs", f"fn main() {{}} // {BRANCH}\n")
        want = f"a.md:3: 「{BRANCH}」は使わない。代わりの言葉: ブランチ"
        # コミットする前も、したあとも。コメントも見る
        for commit in (False, True):
            if commit:
                self.commit()
            code, out, err = self.terms("--base", "main")
            self.assertEqual((code, out.count("使わない")), (1, 2), out + err)
            self.assertIn(want, out)
            self.assertIn("日本 語.rs:1:", out)
        # 頭の行に似た中身でも、見落とさない
        self.write("b.md", f"++ b/x\n++ {BRANCH}\n")
        self.commit()
        self.assertIn("b.md:2:", self.terms("--base", "main")[1])

    def test_every_term_in_the_table_is_found(self):
        for t in TERMS:
            code, out, _ = self.terms("--text", "-", text=f"これは、{t['avoid']}の話\n")
            self.assertEqual(code, 1, t)
            self.assertIn(t["instead"], out)

    def test_an_old_line_is_left_alone(self):
        # ほかの行を足しても、消しても、ファイルの名前を替えても
        self.write("a.md", f"足した行\n前からある{BRANCH}\n")
        self.assertEqual(self.terms("--base", "main"), (0, "", ""))
        self.git("mv", "a.md", "c.md")
        self.commit()
        self.assertEqual(self.terms("--base", "main"), (0, "", ""))
        # 分かれたあとに main で足された行も
        self.git("checkout", "-q", "main")
        self.write("d.md", f"main の{BRANCH}\n")
        self.commit()
        self.git("checkout", "-q", "work")
        self.assertEqual(self.terms("--base", "main"), (0, "", ""))

    def test_a_term_already_on_a_changed_line_is_left_alone(self):
        # 同じ行のほかの所を直しただけなら、前からある言葉は数えない
        self.write("a.md", f"前からある{BRANCH}を、少し直した\nふつうの行\n")
        self.assertEqual(self.terms("--base", "main"), (0, "", ""))
        # 増えたら数える
        self.write("a.md", f"前からある{BRANCH}と、新しい{BRANCH}\nふつうの行\n")
        code, out, _ = self.terms("--base", "main")
        self.assertEqual(code, 1)
        self.assertIn("a.md:1:", out)
        self.assertIn("1 から 2 に増えた", out)
        # 離れた所で消しても、足した所では数える
        self.write("a.md", f"前からあった行\nふつうの行\n{BRANCH}を足す\n")
        self.assertEqual(self.terms("--base", "main")[0], 1)

    def test_the_git_settings_of_the_user_do_not_hide_a_change(self):
        # 近い変更をまとめる設定でも、間の変えていない行で読み違えない
        lines = [f"行 {n}" for n in range(9)]
        self.write("b.md", "\n".join(lines) + "\n")
        self.commit()
        self.git("branch", "-f", "main")
        self.git("config", "diff.interHunkContext", "8")
        self.git("config", "diff.context", "5")
        lines[1], lines[5] = "変えた行", f"{BRANCH}を足す"
        self.write("b.md", "\n".join(lines) + "\n")
        code, out, _ = self.terms("--base", "main")
        self.assertEqual(code, 1)
        self.assertIn("b.md:6:", out)

    def test_the_table_itself_is_not_checked(self):
        self.write("docs/terms.toml", (ROOT / "docs/terms.toml").read_text(encoding="utf-8"))
        at = str(self.repo / "docs/terms.toml")
        self.assertEqual(self.terms("--base", "main", "--table", at), (0, "", ""))
        self.assertEqual(self.terms("--base", "main")[0], 1)

    def test_an_ordinary_use_of_the_same_character_passes(self):
        fine = [f"{BRANCH}分かれと小{BRANCH}", f"タスク{LEAD}とス{LEAD}とス{LEAD}ー", *(o for t in TERMS for o in t["ok"])]
        for text in fine:
            self.assertEqual(self.terms("--text", "-", text=text), (0, "", ""), text)
        # 同じ行に、ふつうの使い方と、そうでないものがあれば、見つける
        self.assertEqual(self.terms("--text", "-", text=f"{BRANCH}分かれした{BRANCH}")[0], 1)
        table = self.dir / "t.toml"
        table.write_text('[[term]]\navoid = "\u53e3"\ninstead = "API"\nok = ["入口", "人口"]\n', encoding="utf-8")
        at = ["--text", "-", "--table", str(table)]
        self.assertEqual(self.terms(*at, text="入口の人口")[0], 0)
        self.assertEqual(self.terms(*at, text="入口と、サーバーの\u53e3")[0], 1)

    def test_a_narrowed_term_is_found_only_where_it_stands_as_a_word(self):
        version, fix = "\u7248", "\u76f4\u3057"
        for text in (f"前の{version}に戻す", f"新しい{version}", f"{fix}を頼む", f"どの{version}?", f"古い{version} ", f"この{version}から", f"前の{version}まで戻す", f"この{version}しか無い", f"古い{version}\r"):
            self.assertEqual(self.terms("--text", "-", text=text)[0], 1, text)
        for text in (f"出{version}の話", f"{version}権の話", f"{fix}て送る", f"やり{fix}を頼む", f"{fix}ながら", f"{fix}やすい"):
            self.assertEqual(self.terms("--text", "-", text=text), (0, "", ""), text)

    def test_a_missing_base_fails_instead_of_passing(self):
        for base in ("no-such-ref", "", "--stat"):
            code, _, err = self.terms(f"--base={base}")
            self.assertEqual(code, 2, base)
            self.assertIn("確かめられない", err)
        # 分かれた所が無い
        self.git("checkout", "-q", "--orphan", "alone")
        self.write("alone.md", "x\n")
        self.commit()
        self.assertEqual(self.terms("--base", "main")[0], 2)

    def test_a_broken_table_fails_instead_of_passing(self):
        good = 'avoid = "a"\ninstead = "b"\nok = []\n'
        broken = [
            "",
            "[[term]",
            "term = []",
            "[[term]]\n" + good + "[other]\nx = 1\n",
            '[[term]]\navoid = "a"\ninstead = "b"\n',
            "[[term]]\n" + good + "more = 1\n",
            "[[term]]\n" + good + 'kind = "any"\n',
            '[[term]]\navoid = ""\ninstead = "b"\nok = []\n',
            '[[term]]\navoid = "a"\ninstead = " "\nok = []\n',
            '[[term]]\navoid = "a"\ninstead = "b"\nok = ["c"]\n',
            '[[term]]\navoid = "a"\ninstead = "b"\nok = "a"\n',
            ("[[term]]\n" + good) * 2,
        ]
        table = self.dir / "t.toml"
        for body in broken:
            table.write_text(body, encoding="utf-8")
            for how in (["--text", "-"], ["--base", "main"]):
                code, _, err = self.terms(*how, "--table", str(table), text="ふつうの文")
                self.assertEqual(code, 2, body)
                self.assertIn("確かめられない", err)
        self.assertEqual(self.terms("--text", "-", "--table", str(self.dir / "none"))[0], 2)

    def test_text_that_cannot_be_read_fails_instead_of_passing(self):
        (self.repo / "e.txt").write_bytes(b"\xff\xfe x\n")
        self.assertEqual(self.terms("--base", "main")[0], 2)
        self.commit()
        self.assertEqual(self.terms("--base", "main")[0], 2)


if __name__ == "__main__":
    unittest.main()
