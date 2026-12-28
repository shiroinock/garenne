// libghostty-vt の口のうち、使うものだけを薄く包む。大きさつきの構造体や enum の値を、ヘッダーから正しく取るため。
// うまくいかなければ止まる(このプロセスが落ちても、持ち手は最近の出力の流し直しに戻る)
#include <ghostty/vt.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CK(x)                                                                   \
  do {                                                                          \
    GhosttyResult r_ = (x);                                                     \
    if (r_ != GHOSTTY_SUCCESS) {                                                \
      fprintf(stderr, "garenne-vt: %s:%d: %d\n", __FILE__, __LINE__, (int)r_);  \
      abort();                                                                  \
    }                                                                           \
  } while (0)

void *gvt_new(uint16_t cols, uint16_t rows, size_t history_bytes) {
  GhosttyTerminal t;
  CK(ghostty_terminal_new(NULL, &t, cols, rows));
  CK(ghostty_terminal_set(t, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES, NULL));
  CK(ghostty_terminal_set(t, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES, &history_bytes));
  // 文字や制御の列の途中で切れた分を覚える(写しを取るのにも要る)
  size_t cont = 1 << 20;
  CK(ghostty_terminal_set(t, GHOSTTY_TERMINAL_OPT_CONTINUATION_MAX_BYTES, &cont));
  // 画像は書き出せないので、溜めない
  uint64_t images = 0;
  CK(ghostty_terminal_set(t, GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT, &images));
  // 既定のカーソルを、制御の列では選べない形にする。ほかの形になっていれば、プログラムが選んだと分かる
  GhosttyTerminalCursorStyle hollow = GHOSTTY_TERMINAL_CURSOR_STYLE_BLOCK_HOLLOW;
  CK(ghostty_terminal_set(t, GHOSTTY_TERMINAL_OPT_DEFAULT_CURSOR_STYLE, &hollow));
  ghostty_terminal_vt_write(t, (const uint8_t *)"\x1b[0 q", 5);
  return t;
}

void gvt_free(void *t) { ghostty_terminal_free(t); }
void gvt_write(void *t, const uint8_t *p, size_t n) { ghostty_terminal_vt_write(t, p, n); }
void gvt_resize(void *t, uint16_t cols, uint16_t rows) { CK(ghostty_terminal_resize(t, cols, rows, 0, 0)); }
void gvt_bytes_free(uint8_t *p, size_t n) { ghostty_free(NULL, p, n); }

// 今の画面と履歴を、制御の列つきで書き出す
void gvt_format(void *t, uint8_t **out, size_t *len) {
  GhosttyFormatterTerminalOptions o = GHOSTTY_INIT_SIZED(GhosttyFormatterTerminalOptions);
  o.emit = GHOSTTY_FORMATTER_FORMAT_VT;
  o.trim = false;
  o.unwrap = true;
  o.extra.size = sizeof o.extra;
  o.extra.screen.size = sizeof o.extra.screen;
  o.extra.modes = o.extra.scrolling_region = o.extra.tabstops = o.extra.pwd = o.extra.keyboard = true;
  o.extra.screen.cursor = o.extra.screen.style = o.extra.screen.hyperlink = true;
  o.extra.screen.protection = o.extra.screen.charsets = true;
  // o.extra.screen.kitty_keyboard は使わない(旗を置き換えるだけで、積まない。gvt_kitty_flags を使う)
  GhosttyFormatter f;
  CK(ghostty_formatter_terminal_new(NULL, &f, t, o));
  CK(ghostty_formatter_format_alloc(f, NULL, out, len));
  ghostty_formatter_free(f);
}

// 写し(別画面の裏の画面を、今の画面を変えずに書き出すため)
void *gvt_copy(void *t) {
  uint8_t *p;
  size_t n;
  CK(ghostty_snapshot_encode_alloc(t, NULL, &p, &n));
  GhosttySnapshotDecoder d;
  GhosttyTerminal c;
  CK(ghostty_snapshot_decoder_new_buf(NULL, &d, p, n));
  CK(ghostty_snapshot_decoder_decode(d, &c));
  ghostty_snapshot_decoder_free(d);
  ghostty_free(NULL, p, n);
  return c;
}

bool gvt_alt(void *t) {
  GhosttyTerminalScreen s;
  CK(ghostty_terminal_get(t, GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN, &s));
  return s == GHOSTTY_TERMINAL_SCREEN_ALTERNATE;
}

uint8_t gvt_kitty_flags(void *t) {
  uint8_t k = 0;
  CK(ghostty_terminal_get(t, GHOSTTY_TERMINAL_DATA_KITTY_KEYBOARD_FLAGS, &k));
  return k;
}

size_t gvt_rows(void *t) {
  size_t n = 0;
  CK(ghostty_terminal_get(t, GHOSTTY_TERMINAL_DATA_TOTAL_ROWS, &n));
  return n;
}

// 題を buf に写し、長さを返す
size_t gvt_title(void *t, uint8_t *buf, size_t cap) {
  GhosttyString s = {0};
  if (ghostty_terminal_get(t, GHOSTTY_TERMINAL_DATA_TITLE, &s) != GHOSTTY_SUCCESS || s.len > cap) return 0;
  if (s.len) memcpy(buf, s.ptr, s.len);
  return s.len;
}

// プログラムが選んだカーソルの形を DECSCUSR の番号で返す。選んでいなければ 0
int gvt_cursor_style(void *t) {
  GhosttyRenderState rs;
  CK(ghostty_render_state_new(NULL, &rs));
  CK(ghostty_render_state_update(rs, t));
  GhosttyRenderStateCursorVisualStyle style;
  bool blink = false;
  CK(ghostty_render_state_get(rs, GHOSTTY_RENDER_STATE_DATA_CURSOR_VISUAL_STYLE, &style));
  CK(ghostty_render_state_get(rs, GHOSTTY_RENDER_STATE_DATA_CURSOR_BLINKING, &blink));
  ghostty_render_state_free(rs);
  int n;
  switch (style) {
  case GHOSTTY_RENDER_STATE_CURSOR_VISUAL_STYLE_BLOCK: n = 2; break;
  case GHOSTTY_RENDER_STATE_CURSOR_VISUAL_STYLE_UNDERLINE: n = 4; break;
  case GHOSTTY_RENDER_STATE_CURSOR_VISUAL_STYLE_BAR: n = 6; break;
  default: return 0;
  }
  return blink ? n - 1 : n;
}

// プログラムが変えた色。which は 10(文字)・11(背景)・12(カーソル)。変えていなければ false
bool gvt_color(void *t, int which, uint8_t rgb[3]) {
  GhosttyTerminalData d = which == 10   ? GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND
                          : which == 11 ? GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND
                                        : GHOSTTY_TERMINAL_DATA_COLOR_CURSOR;
  GhosttyColorRgb c;
  // 既定の色は渡していないので、値があるのはプログラムが変えたときだけ
  if (ghostty_terminal_get(t, d, &c) != GHOSTTY_SUCCESS) return false;
  rgb[0] = c.r, rgb[1] = c.g, rgb[2] = c.b;
  return true;
}

// 256 色のうち、プログラムが変えたもの。changed[i] を立てる(変えていない色を送ると、画面の配色を上書きしてしまう)
void gvt_palette(void *t, uint8_t rgb[256][3], bool changed[256]) {
  GhosttyColorRgb now[256], def[256];
  CK(ghostty_terminal_get(t, GHOSTTY_TERMINAL_DATA_COLOR_PALETTE, now));
  CK(ghostty_terminal_get(t, GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT, def));
  for (int i = 0; i < 256; i++) {
    changed[i] = memcmp(&now[i], &def[i], sizeof now[i]) != 0;
    rgb[i][0] = now[i].r, rgb[i][1] = now[i].g, rgb[i][2] = now[i].b;
  }
}

// 文字や制御の列の途中で切れた分。分からなければ空
void gvt_pending(void *t, uint8_t **out, size_t *len) {
  if (ghostty_terminal_continuation_alloc(t, NULL, out, len) != GHOSTTY_SUCCESS) *out = NULL, *len = 0;
}
