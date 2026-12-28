//! 端末の解析器(libghostty-vt)。画面(Ghostty)と同じ版を使うので、文字の幅や折り返しが画面とずれない。

use std::ffi::{c_int, c_void};

unsafe extern "C" {
    fn gvt_new(cols: u16, rows: u16, history_bytes: usize) -> *mut c_void;
    fn gvt_free(t: *mut c_void);
    fn gvt_write(t: *mut c_void, p: *const u8, n: usize);
    fn gvt_resize(t: *mut c_void, cols: u16, rows: u16);
    fn gvt_bytes_free(p: *mut u8, n: usize);
    fn gvt_format(t: *mut c_void, out: *mut *mut u8, len: *mut usize);
    fn gvt_copy(t: *mut c_void) -> *mut c_void;
    fn gvt_alt(t: *mut c_void) -> bool;
    fn gvt_kitty_flags(t: *mut c_void) -> u8;
    fn gvt_rows(t: *mut c_void) -> usize;
    fn gvt_title(t: *mut c_void, buf: *mut u8, cap: usize) -> usize;
    fn gvt_cursor_style(t: *mut c_void) -> c_int;
    fn gvt_color(t: *mut c_void, which: c_int, rgb: *mut [u8; 3]) -> bool;
    fn gvt_palette(t: *mut c_void, rgb: *mut [[u8; 3]; 256], changed: *mut [bool; 256]);
    fn gvt_pending(t: *mut c_void, out: *mut *mut u8, len: *mut usize);
}

/// 履歴の上限。画面(Ghostty の scrollback-limit-bytes の既定)と同じにして、開き直しても短くならないようにする。
/// 使った分だけ確保される(200 桁の1万行で 17 MB ほど)
const HISTORY_BYTES: usize = 50_000_000;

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

    /// 今の画面と、キーボードの旗
    fn screen(&self) -> Vec<u8> {
        let mut out = take(|p, n| unsafe { gvt_format(self.0, p, n) });
        let flags = unsafe { gvt_kitty_flags(self.0) };
        if flags != 0 {
            // 置き換えるのではなく積む。開き直したあとにプログラムが終わって1つ戻したとき、旗が残らないように
            // (残ると、シェルに戻ったあとの Ctrl+C などが化ける)
            out.extend(format!("\x1b[>{flags}u").bytes());
        }
        out
    }

    /// まっさらな端末に流すと、今の状態(履歴・裏の画面・モード・カーソル・色・題)になるバイト列。
    /// 続けて、このあとの出力をそのまま流せる
    pub fn restore(&self) -> Vec<u8> {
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
        if unsafe { gvt_alt(self.0) } {
            // 別画面(vim など)のあいだは、裏の画面と履歴を先に戻してから、別画面に入る
            let mut under = Self(unsafe { gvt_copy(self.0) });
            under.write(b"\x1b[?1049l");
            out.extend(under.screen());
            out.extend(b"\x1b[?1049h\x1b[H");
        }
        out.extend(self.screen());
        let style = unsafe { gvt_cursor_style(self.0) };
        if style != 0 {
            out.extend(format!("\x1b[{style} q").bytes());
        }
        let mut title = vec![0u8; 4096];
        let n = unsafe { gvt_title(self.0, title.as_mut_ptr(), title.len()) };
        if n > 0 {
            out.extend(b"\x1b]2;");
            out.extend(&title[..n]);
            out.extend(b"\x1b\\");
        }
        // 文字や制御の列の途中なら、そこまでの分。必ず最後に足す
        out.extend(take(|p, n| unsafe { gvt_pending(self.0, p, n) }));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 流したものと、書き出しを流した端末とが、同じ状態になる。続きを流しても同じ
    fn same_after(input: &[u8], rest: &[u8]) {
        let mut a = Terminal::new(80, 24);
        a.write(input);
        let mut b = Terminal::new(80, 24);
        b.write(&a.restore());
        assert_eq!(show(&a), show(&b), "開き直したところで違う");
        assert_eq!(a.rows(), b.rows());
        a.write(rest);
        b.write(rest);
        assert_eq!(show(&a), show(&b), "続きを流したあとで違う");
    }

    fn show(t: &Terminal) -> String {
        String::from_utf8_lossy(&t.restore()).escape_debug().to_string()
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
        let out = show(&t);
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
        let t = Terminal::new(80, 24);
        let out = show(&t);
        assert!(!out.contains(" q") && !out.contains("rgb:"), "{out}");
        let mut t = Terminal::new(80, 24);
        t.write(b"\x1b[5 q\x1b]11;rgb:10/20/30\x07\x1b]4;1;rgb:aa/bb/cc\x07");
        let out = show(&t);
        for s in ["[5 q", "]11;rgb:10/20/30", "]4;1;rgb:aa/bb/cc"] {
            assert!(out.contains(s), "{s} が無い: {out}");
        }
        assert_eq!(out.matches("rgb:").count(), 2, "変えていない色を送っている: {out}");
        same_after(b"\x1b[5 q\x1b]11;rgb:10/20/30\x07", b"\x1b[0 q\x1b]111\x07");
    }
}
