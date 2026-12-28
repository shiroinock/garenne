//! 持ち手がセッションごとに立てる子。標準入力から、PTY の出力と大きさの変化を枠で受け、頼まれたら、今の状態を
//! 書き出して標準出力に返す。持ち手とは別のプロセスにして、解析器が落ちてもセッションが残るようにする。

use anyhow::{Result, bail};
use garenne_pty::proto::{self, VT_DATA, VT_RESIZE, VT_RESTORE};
use garenne_vt::Terminal;
use std::io::{BufReader, ErrorKind, Read, Write};

fn main() -> Result<()> {
    let version = std::env::args().nth(1);
    if version.as_deref() != Some(&proto::VT_VERSION.to_string()) {
        bail!("garenne-vt は garenne-pty が立てる(口の版 {}、渡されたのは {version:?})", proto::VT_VERSION);
    }
    let mut input = BufReader::with_capacity(256 << 10, std::io::stdin().lock());
    let mut out = std::io::stdout().lock();
    let mut t = Terminal::new(80, 24);
    let mut buf = Vec::new();
    loop {
        let mut head = [0u8; 5];
        match input.read_exact(&mut head) {
            // 持ち手が閉じた(セッションが終わったか、持ち手が終わった)
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(()),
            r => r?,
        }
        let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]);
        if len > proto::MAX_FRAME {
            bail!("枠が大きすぎる({len} バイト)");
        }
        buf.resize(len as usize, 0);
        input.read_exact(&mut buf)?;
        match (head[0], buf.as_slice()) {
            (VT_DATA, bytes) => t.write(bytes),
            (VT_RESIZE, &[a, b, c, d]) => t.resize(u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])),
            (VT_RESTORE, []) => {
                // 書き出せないときは、長さを VT_BUSY にする
                let Some(bytes) = t.restore() else {
                    out.write_all(&proto::VT_BUSY.to_be_bytes())?;
                    out.write_all(&0u32.to_be_bytes())?;
                    out.flush()?;
                    continue;
                };
                out.write_all(&(bytes.len() as u32).to_be_bytes())?;
                out.write_all(&(t.rows() as u32).to_be_bytes())?;
                out.write_all(&bytes)?;
                out.flush()?;
            }
            (kind, _) => bail!("知らない枠({kind})"),
        }
    }
}
