//! `garenne shell-setup`:ペインのシェルで使うラッパーと、その環境を用意する。

use anyhow::Result;
use garenne::visible;
use std::path::Path;

pub(crate) fn run(data: &Path, current: bool) -> Result<()> {
    let exe = std::env::current_exe()?;
    // 今のものにできなくても、ペインのラッパーは用意する(画面は、失敗するとシェルに何も足さないので)
    if current && let Err(e) = garenne::session::claim_garenne(data, &exe) {
        eprintln!("garenne: この garenne を今のものにできない: {}", visible(&format!("{e:#}")));
    }
    let env = garenne::wrap::setup(data, &exe)?;
    println!("{}", serde_json::to_string(&env)?);
    Ok(())
}
