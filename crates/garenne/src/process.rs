//! プロセスを調べる。

/// プロセスが立った時刻の、そのままの値(macOS は UNIX のマイクロ秒、Linux は起動からの刻み)。同じ PID の同じ
/// プロセスかを、届け出のときの値と比べて確かめる(壁の時計に直さないので、スリープでずれない)。分からなければ None
#[cfg(target_os = "macos")]
pub(crate) fn process_start(pid: u32) -> Option<u64> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    (n == size).then(|| info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

/// プロセスが立った時刻の、そのままの値(`/proc/<PID>/stat` の 22 番目の欄。起動からの刻み)
#[cfg(not(target_os = "macos"))]
pub(crate) fn process_start(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // 名前(括弧の中)に空白が入りうるので、最後の ')' のあとから数える
    let rest = &stat[stat.rfind(')')? + 2..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// 記録したプロセス(PID と立った時刻)が、もう動いていないか
pub(crate) fn proc_gone(pid: u32, start: u64) -> bool {
    if process_start(pid) != Some(start) {
        return true;
    }
    // 回収されていないだけなら、もう動いていない(コンテナなどで、親のいない子を回収するものがいないとき)
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit(')').next().is_some_and(|r| r.trim_start().starts_with('Z')))
}

/// プロセスグループ `pgid` に、動いているものが残っているか(回収を待つだけのものは数えない)
#[cfg(target_os = "macos")]
pub(crate) fn group_alive(pgid: u32) -> bool {
    // macOS は、回収を待つだけのものしかいなければ失敗を返す
    pgid > 1 && unsafe { libc::kill(-(pgid as i32), 0) } == 0
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn group_alive(pgid: u32) -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.filter_map(|e| std::fs::read_to_string(e.ok()?.path().join("stat")).ok()).any(|s| {
        // 名前(括弧の中)のあとは、様子・親の PID・プロセスグループの順
        let mut rest = s.rsplit(')').next().unwrap_or("").split_whitespace();
        !matches!(rest.next(), Some("Z") | Some("X") | None) && rest.nth(1).and_then(|g| g.parse().ok()) == Some(pgid)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn process_start_is_stable_for_the_same_process() {
        let me = super::process_start(std::process::id()).expect("自分の立った時刻が分からない");
        assert_eq!(super::process_start(std::process::id()), Some(me));
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let other = super::process_start(child.id());
        let _ = child.kill();
        let _ = child.wait();
        assert!(other.is_some_and(|o| o >= me), "{other:?} {me}");
    }
}
