//! 成果物の置き場。中身の SHA-256 で引く(`blobs/sha256/<頭の2字>/<残り>`。設計の文書の「8. タスクと積み上がる場所」の
//! 「保存」)。一度書いたものは変えない。今の使い手は、段の出力。

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// 段の出力を残す長さ。超えたら、頭と終わりだけを残す(落ちたわけは、たいてい終わりにあるので長めに)
const KEEP_HEAD: u64 = 1 << 20;
const KEEP_TAIL: u64 = 15 << 20;

/// `sha256:<16進>` の形の名前から、置き場所を決める
fn path_of(data: &Path, name: &str) -> Result<PathBuf> {
    let hex = name.strip_prefix("sha256:").unwrap_or_default();
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        bail!("成果物の名前に使えない: {name:?}");
    }
    Ok(data.join("blobs/sha256").join(&hex[..2]).join(&hex[2..]))
}

/// 中身を置いて、名前を返す
pub fn put(data: &Path, bytes: &[u8]) -> Result<String> {
    let hex: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    let name = format!("sha256:{hex}");
    let path = path_of(data, &name)?;
    // もうあれば書かない。中身が壊れていれば(名前と合わなければ)書き直す
    if get(data, &name).is_ok() {
        return Ok(name);
    }
    let dir = path.parent().context("置き場が無い")?;
    garenne_pty::create_private_dir(dir)?;
    let tmp = dir.join(format!(".{}.{}", std::process::id(), crate::session::random_base36(8)?));
    let written = (|| -> Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_data()?;
        crate::discard::swap(&tmp, &path)?;
        std::fs::File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if written.is_err() {
        let _ = crate::discard::file(&tmp);
    }
    written.with_context(|| format!("成果物を書けない: {}", path.display()))?;
    Ok(name)
}

/// ファイルの中身を、省かずに置く(画像や動画など。全部をメモリには読まない)。`limit` バイトを超えたら断る。名前と
/// 大きさを返す
pub fn put_file(data: &Path, file: &mut std::fs::File, limit: u64) -> Result<(String, u64)> {
    // 名前は読み終わるまで決まらないので、同じボリュームの仮の場所に書いてから移す
    let tmp_dir = data.join("blobs/tmp");
    garenne_pty::create_private_dir(&tmp_dir)?;
    let tmp = tmp_dir.join(format!("blob.{}.{}", std::process::id(), crate::session::random_base36(8)?));
    let written = (|| -> Result<(String, u64)> {
        let mut to = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        let (mut hash, mut size, mut buf) = (Sha256::new(), 0u64, vec![0; 64 << 10]);
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > limit {
                bail!("大きすぎる({limit} バイトまで)");
            }
            hash.update(&buf[..n]);
            to.write_all(&buf[..n])?;
        }
        to.sync_data()?;
        let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        let name = format!("sha256:{hex}");
        let path = path_of(data, &name)?;
        let dir = path.parent().context("置き場が無い")?;
        garenne_pty::create_private_dir(dir)?;
        // もうあっても中身は同じ(壊れていれば、これで直る)
        crate::discard::swap(&tmp, &path)?;
        std::fs::File::open(dir)?.sync_all()?;
        Ok((name, size))
    })();
    if written.is_err() {
        let _ = crate::discard::file(&tmp);
    }
    written
}

/// 中身を `to` から見えるようにする。できれば写さない(ハードリンク)ので、書き換えないものにだけ渡す
pub fn link(data: &Path, name: &str, to: &Path) -> Result<()> {
    let from = path_of(data, name)?;
    let at = || format!("成果物を渡せない: {}", to.display());
    match std::fs::hard_link(&from, to) {
        // もうあるものには書かない(同じ成果物へのリンクかもしれず、置き場の中身を壊す)
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e).with_context(at),
        Err(_) => copy_new(&from, to).with_context(at),
        Ok(()) => Ok(()),
    }
}

/// 人が開くときのために、名前の付いた読むだけの写しを置き、場所を返す(置き場の名前には拡張子が無く、種類が分からないので)。
/// リンクにしないのは、開いたアプリが書き換えても、置き場の中身を守るため
pub fn show(data: &Path, name: &str, as_name: &str) -> Result<PathBuf> {
    let from = path_of(data, name)?;
    let dir = data.join("shown").join(&name["sha256:".len()..]);
    let to = dir.join(as_name);
    let len = std::fs::metadata(&from).with_context(|| format!("成果物を読めない: {}", from.display()))?.len();
    if std::fs::metadata(&to).is_ok_and(|m| m.is_file() && m.len() == len) {
        return Ok(to);
    }
    garenne_pty::create_private_dir(&dir)?;
    // 書きかけを開かないように、写し終えてから名前を付ける
    let tmp = dir.join(format!(".{}.{}", std::process::id(), crate::session::random_base36(8)?));
    let put = (|| {
        std::fs::copy(&from, &tmp)?;
        std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o400))?;
        crate::discard::swap(&tmp, &to)
    })();
    if put.is_err() {
        let _ = crate::discard::file(&tmp);
    }
    put.with_context(|| format!("成果物の写しを置けない: {}", to.display()))?;
    Ok(to)
}

/// 新しいファイルにだけ写す(ハードリンクを作れないボリュームで使う)
fn copy_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut from = std::fs::File::open(from)?;
    let mut to = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(to)?;
    std::io::copy(&mut from, &mut to).map(drop)
}

/// 名前の中身を読む(名前と合わなければ断る)
pub fn get(data: &Path, name: &str) -> Result<Vec<u8>> {
    let path = path_of(data, name)?;
    let bytes = std::fs::read(&path).with_context(|| format!("成果物を読めない: {}", path.display()))?;
    let hex: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if name != format!("sha256:{hex}") {
        bail!("成果物の中身が名前と合わない: {}", path.display());
    }
    Ok(bytes)
}

/// ファイルの中身を置く。長すぎれば、頭と終わりだけにする
pub fn put_output(data: &Path, file: &Path) -> Result<String> {
    let mut f = std::fs::File::open(file)?;
    let len = f.metadata()?.len();
    let mut buf = Vec::new();
    if len <= KEEP_HEAD + KEEP_TAIL {
        f.read_to_end(&mut buf)?;
    } else {
        (&mut f).take(KEEP_HEAD).read_to_end(&mut buf)?;
        let cut = len - KEEP_HEAD - KEEP_TAIL;
        buf.extend(format!("\n--- garenne: 長いので、あいだの {cut} バイトを省いた ---\n").into_bytes());
        f.seek(SeekFrom::Start(len - KEEP_TAIL))?;
        f.take(KEEP_TAIL).read_to_end(&mut buf)?;
    }
    put(data, &buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contents_are_found_by_their_hash() {
        let d = std::env::temp_dir().join(format!("garenne-blob-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let a = put(&d, b"abc").unwrap();
        assert_eq!(a, "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(put(&d, b"abc").unwrap(), a);
        assert_eq!(get(&d, &a).unwrap(), b"abc");
        // 壊れていれば読まず、置き直せば直る
        std::fs::write(path_of(&d, &a).unwrap(), "xyz").unwrap();
        assert!(get(&d, &a).is_err());
        put(&d, b"abc").unwrap();
        assert_eq!(get(&d, &a).unwrap(), b"abc");
        for bad in ["", "sha256:", "sha256:../../x", "abc"] {
            assert!(get(&d, bad).is_err(), "{bad}");
        }
        // ファイルは省かずに置く。大きすぎれば断り、仮のファイルを残さない
        let big = d.join("big");
        std::fs::write(&big, vec![b'z'; 200_000]).unwrap();
        let open = || std::fs::File::open(&big).unwrap();
        let (name, size) = put_file(&d, &mut open(), 200_000).unwrap();
        assert_eq!((size, get(&d, &name).unwrap().len()), (200_000, 200_000));
        assert!(put_file(&d, &mut open(), 199_999).is_err());
        assert_eq!(std::fs::read_dir(d.join("blobs/tmp")).unwrap().count(), 0);
        // 見せる先にもうあれば断り、置き場の中身を変えない
        let to = d.join("shown");
        link(&d, &name, &to).unwrap();
        assert!(link(&d, &name, &to).is_err() && link(&d, &a, &to).is_err());
        assert!(copy_new(&path_of(&d, &a).unwrap(), &to).is_err());
        assert_eq!(get(&d, &name).unwrap().len(), 200_000);
        copy_new(&path_of(&d, &a).unwrap(), &d.join("copied")).unwrap();
        assert_eq!(std::fs::read(d.join("copied")).unwrap(), b"abc");
        // 長い出力は、頭と終わりを残す
        let f = d.join("long");
        let mut long = vec![b'a'; (KEEP_HEAD + KEEP_TAIL) as usize];
        long.extend(b"end");
        std::fs::write(&f, &long).unwrap();
        let got = get(&d, &put_output(&d, &f).unwrap()).unwrap();
        assert!(got.ends_with(b"end") && String::from_utf8_lossy(&got).contains("あいだの 3 バイトを省いた"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
