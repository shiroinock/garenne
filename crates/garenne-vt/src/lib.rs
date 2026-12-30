//! 端末の解析器(libghostty-vt)。画面(Ghostty)と同じ版を使うので、文字の幅や折り返しが画面とずれない。

use std::ffi::{c_int, c_void};

unsafe extern "C" {
    fn gvt_new(cols: u16, rows: u16, history_bytes: usize) -> *mut c_void;
    fn gvt_free(t: *mut c_void);
    fn gvt_write(t: *mut c_void, p: *const u8, n: usize);
    fn gvt_resize(t: *mut c_void, cols: u16, rows: u16);
    fn gvt_size(t: *mut c_void, rows: bool) -> u16;
    fn gvt_bytes_free(p: *mut u8, n: usize);
    fn gvt_mode(t: *mut c_void, n: u16) -> bool;
    fn gvt_set_mode(t: *mut c_void, n: u16, on: bool);
    fn gvt_format(t: *mut c_void, unwrap: bool, state: bool, out: *mut *mut u8, len: *mut usize);
    fn gvt_copy(t: *mut c_void) -> *mut c_void;
    fn gvt_alt(t: *mut c_void) -> bool;
    fn gvt_kitty_flags(t: *mut c_void) -> u8;
    fn gvt_rows(t: *mut c_void) -> usize;
    fn gvt_title(t: *mut c_void, buf: *mut u8, cap: usize) -> usize;
    fn gvt_cursor_style(t: *mut c_void) -> c_int;
    fn gvt_color(t: *mut c_void, which: c_int, rgb: *mut [u8; 3]) -> bool;
    fn gvt_palette(t: *mut c_void, rgb: *mut [[u8; 3]; 256], changed: *mut [bool; 256]);
    fn gvt_pending(t: *mut c_void, out: *mut *mut u8, len: *mut usize) -> bool;
    fn gvt_mouse(t: *mut c_void, event: *mut u16, format: *mut u16);
}

/// 履歴の上限。画面(Ghostty の scrollback-limit-bytes の既定)と同じにして、開き直しても短くならないようにする。
/// 使った分だけ確保される(200 桁の1万行で 17 MB ほど)
const HISTORY_BYTES: usize = 50_000_000;

/// 別画面に入るモード。どれで入ったかで、出るときのカーソルや消し方が違う
const ALTERNATE: [u16; 3] = [1049, 1047, 47];
/// 積めるキーボードの旗の数(Ghostty の上限)
const KEYBOARD_STACK: usize = 8;

pub struct Terminal(*mut c_void);

impl Drop for Terminal {
    fn drop(&mut self) {
        unsafe { gvt_free(self.0) }
    }
}

/// C の側が確保したバイト列を写し取って返す
fn take(f: impl FnOnce(*mut *mut u8, *mut usize)) -> Vec<u8> {
    let (mut p, mut n) = (std::ptr::null_mut(), 0);
    f(&mut p, &mut n);
    if p.is_null() {
        return Vec::new();
    }
    unsafe {
        let v = std::slice::from_raw_parts(p, n).to_vec();
        gvt_bytes_free(p, n);
        v
    }
}

impl Terminal {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self(unsafe { gvt_new(cols.max(1), rows.max(1), HISTORY_BYTES) })
    }

    pub fn write(&mut self, bytes: &[u8]) {
        unsafe { gvt_write(self.0, bytes.as_ptr(), bytes.len()) }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        if cols > 0 && rows > 0 {
            unsafe { gvt_resize(self.0, cols, rows) }
        }
    }

    /// 履歴を含めた行数
    pub fn rows(&self) -> usize {
        unsafe { gvt_rows(self.0) }
    }

    fn mode(&self, n: u16) -> bool {
        unsafe { gvt_mode(self.0, n) }
    }

    /// 今の画面と履歴。折り返した行はつなげて書く(開き直したあとに幅を変えても、行がつながるように)
    fn format(&self, state: bool) -> Vec<u8> {
        let format = |t: &Self, unwrap, state| take(|p, n| unsafe { gvt_format(t.0, unwrap, state, p, n) });
        let out = format(self, true, state);
        // 折り返したあとで続きの行だけを消したり書き換えたりした画面は、つなげると位置がずれる。読み戻して見た目が
        // 違えば、見えているとおりに1行ずつ区切って書く
        let (cols, rows) = unsafe { (gvt_size(self.0, false), gvt_size(self.0, true)) };
        let mut back = Self::new(cols, rows);
        back.write(&out);
        if format(&back, false, false) == format(self, false, false) { out } else { format(self, false, state) }
    }

    /// プログラムが選んだカーソルの形。選んでいなければ 0
    fn cursor_style(&self) -> i32 {
        unsafe { gvt_cursor_style(self.0) }
    }

    fn copy(&self) -> Self {
        Self(unsafe { gvt_copy(self.0) })
    }

    /// 今の画面のキーボードの旗を、積んだ順に積み直す列。端末からは取り除く。
    /// いちばん上の値だけにすると、開き直したあとにプログラムが終わって1つ戻したとき、下にあった旗と違ってしまう
    /// (シェルに戻ったあとの Ctrl+C などが化ける)
    fn take_keyboard(&mut self) -> Vec<u8> {
        let mut flags = Vec::new();
        for _ in 0..KEYBOARD_STACK {
            flags.push(unsafe { gvt_kitty_flags(self.0) });
            self.write(b"\x1b[<u");
        }
        while flags.last() == Some(&0) {
            flags.pop();
        }
        flags.iter().rev().flat_map(|f| format!("\x1b[>{f}u").into_bytes()).collect()
    }

    /// まっさらな端末に流すと、今の状態(履歴・裏の画面・モード・カーソル・色・題)になるバイト列。
    /// 続けて、このあとの出力をそのまま流せる。長すぎる制御の列の途中で、続きをつなげられないときは None
    pub fn restore(&mut self) -> Option<Vec<u8>> {
        // 文字や制御の列の途中なら、そこまでの分。必ず最後に足す
        let mut ok = false;
        let pending = take(|p, n| ok = unsafe { gvt_pending(self.0, p, n) });
        if !ok {
            return None;
        }
        let mut out = Vec::new();
        for which in [10, 11, 12] {
            let mut c = [0; 3];
            if unsafe { gvt_color(self.0, which, &mut c) } {
                out.extend(format!("\x1b]{which};rgb:{:02x}/{:02x}/{:02x}\x1b\\", c[0], c[1], c[2]).bytes());
            }
        }
        let (mut colors, mut changed) = ([[0u8; 3]; 256], [false; 256]);
        unsafe { gvt_palette(self.0, &mut colors, &mut changed) };
        for (i, c) in colors.iter().enumerate().filter(|(i, _)| changed[*i]) {
            out.extend(format!("\x1b]4;{i};rgb:{:02x}/{:02x}/{:02x}\x1b\\", c[0], c[1], c[2]).bytes());
        }
        let mut under_style = 0;
        if unsafe { gvt_alt(self.0) } {
            // 別画面(vim など)のあいだは、裏の画面と履歴を先に戻してから、別画面に入る。モードやスクロールの範囲は
            // 2つの画面で共通なので、ここでは出さない(出すと、別画面の中身がその範囲の中に書かれて崩れる)
            let how = ALTERNATE.into_iter().find(|&m| self.mode(m)).unwrap_or(1049);
            let mut under = self.copy();
            under.write(format!("\x1b[?{how}l").as_bytes());
            out.extend(under.format(false));
            under_style = under.cursor_style();
            if under_style != 0 {
                out.extend(format!("\x1b[{under_style} q").bytes());
            }
            out.extend(under.take_keyboard());
            // 入ったら、受け継いだ書式(色・リンク・保護)を外してから消す
            out.extend(format!("\x1b[?{how}h\x1b[0m\x1b]8;;\x1b\\\x1b[0\"q\x1b[2J\x1b[H").bytes());
        }
        // 中身を書くあいだに効くと崩れるモードは、書き出しのあいだだけ外し、あとから足す。
        // 折り返し(7)が切れていると、折り返した長い行が1行に潰れる。別画面へは、もう入っている。1048 はカーソルを覚えさせる
        let hold = [(7, true), (47, false), (1047, false), (1049, false), (1048, false)].map(|(m, v)| {
            let was = self.mode(m);
            unsafe { gvt_set_mode(self.0, m, v) };
            (m, was)
        });
        out.extend(self.format(true));
        for (m, was) in hold {
            unsafe { gvt_set_mode(self.0, m, was) };
        }
        if !self.mode(7) {
            out.extend(b"\x1b[?7l");
        }
        // マウスは、最後に選んだものだけが効く。書き出しは番号の順なので、効いているものを最後にもう一度選ぶ
        let (mut event, mut format) = (0, 0);
        unsafe { gvt_mouse(self.0, &mut event, &mut format) };
        for m in [event, format].into_iter().filter(|&m| m != 0) {
            out.extend(format!("\x1b[?{m}h").bytes());
        }
        if unsafe { gvt_kitty_flags(self.0) } != 0 {
            out.extend(self.copy().take_keyboard());
        }
        let style = self.cursor_style();
        if style != under_style {
            out.extend(format!("\x1b[{style} q").bytes());
        }
        let mut title = vec![0u8; 4096];
        let n = unsafe { gvt_title(self.0, title.as_mut_ptr(), title.len()) };
        if n > 0 {
            out.extend(b"\x1b]2;");
            out.extend(&title[..n]);
            out.extend(b"\x1b\\");
        }
        out.extend(pending);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 文字の幅の表(`tests/widths.txt`)が、この解析器と合う。iPhone のアプリの部品(SwiftTerm)も、同じ表と比べる
    /// (`ios/Terminal/Tests`)。`GARENNE_WRITE_SCHEMA=1` で流すと書き出す
    #[test]
    fn the_width_table_follows_the_parser() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/widths.txt");
        let have = std::fs::read_to_string(path).unwrap();
        // 書いたあとのカーソルの位置を、書き出しの最後の「カーソルを動かす」から読む
        let width = |s: &str| {
            let mut t = Terminal::new(60, 3);
            t.write(s.as_bytes());
            let out = String::from_utf8(t.restore().unwrap()).unwrap();
            let at = out.split("\x1b[").filter_map(|p| p.split_once('H')?.0.split_once(';')?.1.parse::<usize>().ok());
            at.last().expect("カーソルの位置が無い") - 1
        };
        assert_eq!((width("abc"), width("")), (3, 0));
        let want: String = have
            .lines()
            .map(|l| match l.split_once('\t') {
                Some((_, s)) if !l.starts_with('#') => format!("{}\t{s}\n", width(s)),
                _ => format!("{l}\n"),
            })
            .collect();
        if std::env::var_os("GARENNE_WRITE_SCHEMA").is_some() {
            std::fs::write(path, &want).unwrap();
        } else {
            assert_eq!(have, want);
        }
    }

    /// 流したものと、書き出しを流した端末とが、同じ状態になる。続きを流しても同じ
    fn same_after(input: &[u8], rest: &[u8]) {
        same_after_at(20, 8, input, rest);
        same_after_at(80, 24, input, rest);
    }

    fn same_after_at(cols: u16, rows: u16, input: &[u8], rest: &[u8]) {
        let mut a = Terminal::new(cols, rows);
        a.write(input);
        let mut b = Terminal::new(cols, rows);
        b.write(&a.restore().unwrap());
        same(&mut a, &mut b, "開き直したところで違う");
        assert_eq!(a.rows(), b.rows());
        a.write(rest);
        b.write(rest);
        same(&mut a, &mut b, "続きを流したあとで違う");
    }

    /// 違うところの前後だけを出す(書き出しは長いので)
    #[track_caller]
    fn same(a: &mut Terminal, b: &mut Terminal, what: &str) {
        let (a, b) = (show(a), show(b));
        if let Some(i) =
            a.bytes().zip(b.bytes()).position(|(x, y)| x != y).or((a.len() != b.len()).then_some(a.len().min(b.len())))
        {
            let near = |s: &str| {
                String::from_utf8_lossy(&s.as_bytes()[i.saturating_sub(150)..(i + 80).min(s.len())]).into_owned()
            };
            panic!("{what}\n元: {}\n後: {}", near(&a), near(&b));
        }
    }

    fn show(t: &mut Terminal) -> String {
        String::from_utf8_lossy(&t.restore().unwrap()).escape_debug().to_string()
    }

    #[test]
    fn history_and_modes_come_back() {
        let mut s = String::new();
        for i in 0..3000 {
            s += &format!("\x1b[3{}m行 {i} 👨‍👩‍👧‍👦 ⚠️ {}\x1b[0m\r\n", i % 8, "長い".repeat(i % 60));
        }
        s += "\x1b[?2004h\x1b[?1004h\x1b[?1000h\x1b[?1006h\x1b[?25l\x1b]2;題です\x07\x1b[5;10H\x1b[1;4m";
        let mut t = Terminal::new(80, 24);
        t.write(s.as_bytes());
        let out = show(&mut t);
        for mode in ["?2004h", "?1004h", "?1000h", "?1006h", "?25l", "題です", "行 0 "] {
            assert!(out.contains(mode), "{mode} が無い");
        }
        same_after(s.as_bytes(), "続き\r\n\x1b[2Jもう一度".as_bytes());
    }

    #[test]
    fn main_screen_comes_back_from_under_the_alternate() {
        let mut s = String::new();
        for i in 0..100 {
            s += &format!("前の {i}\r\n");
        }
        s += "$ vim\x1b[?1049h\x1b[2J\x1b[H別画面\x1b[10;5H";
        same_after(s.as_bytes(), "\x1b[?1049l戻った\r\n".as_bytes());
    }

    #[test]
    fn cut_in_the_middle_of_a_sequence() {
        let whole = "あ\x1b[31m赤\x1b[0m\x1b]2;新しい題\x07終わり".as_bytes();
        for i in 0..whole.len() {
            same_after(&whole[..i], &whole[i..]);
        }
    }

    /// 旗を積んだプログラムが、開き直したあとに終わっても、旗が残らない
    #[test]
    fn keyboard_flags_are_popped() {
        same_after(b"\x1b[>1u", b"\x1b[<u");
        same_after(b"\x1b[>1u\x1b[?1049h\x1b[>5u", b"\x1b[<u\x1b[?1049l\x1b[<u");
    }

    #[test]
    fn cursor_shape_and_colors_only_when_chosen() {
        let mut t = Terminal::new(80, 24);
        let out = show(&mut t);
        assert!(!out.contains(" q") && !out.contains("rgb:"), "{out}");
        let mut t = Terminal::new(80, 24);
        t.write(b"\x1b[5 q\x1b]11;rgb:10/20/30\x07\x1b]4;1;rgb:aa/bb/cc\x07");
        let out = show(&mut t);
        for s in ["[5 q", "]11;rgb:10/20/30", "]4;1;rgb:aa/bb/cc"] {
            assert!(out.contains(s), "{s} が無い: {out}");
        }
        assert_eq!(out.matches("rgb:").count(), 2, "変えていない色を送っている: {out}");
        same_after(b"\x1b[5 q\x1b]11;rgb:10/20/30\x07", b"\x1b[0 q\x1b]111\x07");
    }

    #[test]
    fn scroll_region_and_origin_mode_on_the_alternate() {
        let rows: String = (1..=8).map(|i| format!("\x1b[{i};1H{i}")).collect();
        for tail in ["\x1b[2;5r\x1b[3;1H", "\x1b[2;5r\x1b[?6h\x1b[2;3H", "\x1b[?69h\x1b[3;9s\x1b[2;4H"] {
            let s = format!("前\r\n$ \x1b[?1049h{rows}{tail}");
            same_after(s.as_bytes(), b"x\n\n\ny\x1b[r\x1b[?6l\x1b[?69l\x1b[?1049l");
        }
    }

    #[test]
    fn wrapped_lines_survive_autowrap_off() {
        let long = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJ";
        same_after(format!("{long}\x1b[?7l").as_bytes(), b"\r\nxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx");
        same_after(format!("{long}\r\n\x1b[?1049h\x1b[?7l{long}").as_bytes(), b"\x1b[?1049l");
    }

    #[test]
    fn every_way_into_the_alternate() {
        for m in [47, 1047, 1049] {
            let s = format!("a\r\nb\r\n\x1b[41m$ x\x1b[?{m}h\x1b[0m\x1b[2J\x1b[Hhi");
            same_after(s.as_bytes(), format!("more\x1b[?{m}lback").as_bytes());
        }
    }

    /// 画面(Ghostty)と同じく、つながる絵文字を1つの幅で数える
    #[test]
    fn joined_emoji_have_the_width_of_the_screen() {
        let mut t = Terminal::new(80, 24);
        t.write("👨‍👩‍👧‍👦⚠️|".as_bytes());
        let mut on = Terminal::new(80, 24);
        on.write("\x1b[?2027h👨‍👩‍👧‍👦⚠️|".as_bytes());
        assert_eq!(show(&mut t), show(&mut on));
        assert!(show(&mut t).contains("[1;6H"), "{}", show(&mut t));
    }

    /// マウスは最後に選んだ報告と形が効く(crossterm は 1015 のあとに 1006 を選ぶ)
    #[test]
    fn the_last_mouse_mode_wins() {
        let effective = |t: &Terminal| {
            let (mut e, mut f) = (0, 0);
            unsafe { gvt_mouse(t.0, &mut e, &mut f) };
            (e, f)
        };
        for (s, want) in [
            ("\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1015h\x1b[?1006h", (1003, 1006)),
            ("\x1b[?1003h\x1b[?1000h\x1b[?1006h\x1b[?1005h", (1000, 1005)),
            ("\x1b[?9h", (9, 0)),
            ("", (0, 0)),
        ] {
            let mut a = Terminal::new(80, 24);
            a.write(s.as_bytes());
            assert_eq!(effective(&a), want);
            let mut b = Terminal::new(80, 24);
            b.write(&a.restore().unwrap());
            assert_eq!(effective(&b), want);
        }
    }

    /// 長い制御の列の途中でも、続きがつながる。覚えきれない長さなら、書き出さない
    #[test]
    fn long_unfinished_sequence() {
        let mut s = b"\x1b[?1049hhi\x1b]1337;File=:".to_vec();
        s.resize(3 << 20, b'A');
        same_after(&s, b"AAA\x07after");
        s.resize(65 << 20, b'A');
        let mut t = Terminal::new(80, 24);
        t.write(&s);
        assert!(t.restore().is_none());
        t.write(b"\x07after");
        assert!(t.restore().is_some());
    }

    /// いろいろな列を混ぜても、開き直す前と後で同じになる
    #[test]
    fn mixed_sequences() {
        const PARTS: &[&str] = &[
            "ls -la\r\n",
            "日本語の長い長い長い行です",
            "👨‍👩‍👧‍👦⚠️✅",
            "\x1b[31;44m色",
            "\x1b[0m",
            "\x1b[2J",
            "\x1b[H",
            "\x1b[K",
            "\x1b[3;7H",
            "\x1b[2;6r",
            "\x1b[r",
            "\x1b[?7l",
            "\x1b[?7h",
            "\x1b[?6h",
            "\x1b[?6l",
            "\x1b[?25l",
            "\x1b[?25h",
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1b[?2004h",
            "\x1b[?1000h\x1b[?1006h",
            "\x1b[?1000l",
            "\x1b[>1u",
            "\x1b[>5u",
            "\x1b[<u",
            "\x1b[4h",
            "\x1b[4l",
            "\x1b(0qqq\x1b(B",
            "\x1b[3L",
            "\x1b[2M",
            "\x1b[4P",
            "\x1b[3@",
            "\x1bM",
            "\n\n",
            "\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\",
            "\x1b]2;題\x07",
            "\x1b[5 q",
            "\ta\tb",
            "\x1b[7mrev",
            "0123456789012345678901234567890123456789\r\n",
        ];
        let mut seed = 1u32;
        let mut pick = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            PARTS[(seed >> 16) as usize % PARTS.len()]
        };
        // 見えているもの(1行ずつ)・カーソル・モード・旗・形。行が折り返しでつながっているかの印は比べない
        let look = |t: &Terminal| {
            let out = take(|p, n| unsafe { gvt_format(t.0, false, true, p, n) });
            (out, unsafe { gvt_kitty_flags(t.0) }, t.cursor_style())
        };
        let differs = |input: &[&str], rest: &[&str]| {
            let (mut a, mut b) = (Terminal::new(20, 8), Terminal::new(20, 8));
            a.write(input.concat().as_bytes());
            b.write(&a.restore().unwrap());
            if look(&a) != look(&b) {
                return true;
            }
            a.write(rest.concat().as_bytes());
            b.write(rest.concat().as_bytes());
            look(&a) != look(&b)
        };
        let mut bad = Vec::new();
        for i in 0..600 {
            // 半分は、別画面に入ったところで開き直し、出たあとも比べる。覚えさせたカーソル(DECSC)に当たるもの
            // (入っていないのに出る、範囲の中で数えるモードのまま入る)は、戻らないものなので混ぜない
            let alternate = i % 2 == 0;
            let mut some = |n: usize, origin: bool| -> Vec<&str> {
                let all =
                    std::iter::repeat_with(&mut pick).filter(|p| !p.contains("1049") && (origin || *p != "\x1b[?6h"));
                all.take(n).collect()
            };
            let (mut input, mut rest) = (some(30, !alternate), some(10, false));
            if alternate {
                input.push("\x1b[?1049h");
                input.extend(some(20, true));
                rest.push("\x1b[?1049l");
            }
            if !differs(&input, &rest) {
                continue;
            }
            // 違いが残るうちは、1つずつ抜いて短くする
            for i in (0..rest.len()).rev() {
                let cut = rest.remove(i);
                if !differs(&input, &rest) {
                    rest.insert(i, cut);
                }
            }
            for i in (0..input.len()).rev() {
                let cut = input.remove(i);
                if !differs(&input, &rest) {
                    input.insert(i, cut);
                }
            }
            bad.push(format!("{input:?} のあと {rest:?}"));
        }
        bad.sort();
        bad.dedup();
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
