//! 長い文を受ける引数を読む。`-` なら標準入力から読み、長さと中身を確かめる。

use anyhow::{Context, Result, bail};
use std::io::Read;

/// 長い文を受ける引数。`-` なら標準入力から読む(流し込まれていないか、空なら断る)。`what` は、断るときの呼び名、
/// `max` は受け手の上限(バイト)
pub(crate) fn text_of(given: Option<String>, what: &str, max: usize) -> Result<Option<String>> {
    if given.as_deref() != Some("-") {
        return Ok(given);
    }
    if unsafe { libc::isatty(libc::STDIN_FILENO) } == 1 {
        bail!("{what}が無い(標準入力に流し込むか、引数で渡す)");
    }
    let mut raw = Vec::new();
    std::io::stdin().take(max as u64 + 1).read_to_end(&mut raw).with_context(|| format!("{what}を読めない"))?;
    if raw.len() > max {
        bail!("{what}が長すぎる({max} バイトまで)。長いものはファイルに書き、その場所を書く");
    }
    let text = String::from_utf8(raw).with_context(|| format!("{what}が UTF-8 でない"))?;
    if text.trim().is_empty() {
        bail!("{what}が空(標準入力から読んだ)");
    }
    Ok(Some(text))
}

/// チケットとタスクの説明。リードを立てるときの引数の1つになるので、NUL も断る
pub(crate) fn description(given: Option<String>) -> Result<Option<String>> {
    let text = text_of(given, "説明", garenne::ticket::MAX_BODY)?;
    garenne::ticket::check_description(text.as_deref())?;
    Ok(text)
}
