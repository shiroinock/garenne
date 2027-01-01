//! `garenne env`:作業環境の一覧と、設定のファイルの検査。

use anyhow::{Context, Result, bail};
use garenne::proto::Op;
use garenne::{client, visible_line};
use std::path::Path;

pub(crate) fn check_environments(file: Option<&std::path::Path>) -> Result<()> {
    use garenne::environment::{read_file, user_file};
    let p = file.map(Into::into).or_else(user_file).context("設定のフォルダが分からない(HOME が無い)")?;
    let at = visible_line(&p.display().to_string());
    match read_file(&p)? {
        Some(all) => {
            let names: Vec<_> = all.all().iter().map(|e| e.name.as_str()).collect();
            println!("ok\t{at}({})", names.join("・"));
        }
        // 指さなかったものは、無くてもよい
        None if file.is_none() => println!("無い\t{at}"),
        None => bail!("ファイルが無い: {}", p.display()),
    }
    Ok(())
}

pub(crate) async fn list(sock: &Path) -> Result<()> {
    let (res, _) = client::request(sock, Op::Environments).await?;
    for e in res.environments.context("本体が一覧を返さなかった")? {
        println!("{}\t{}\t{}", e.name, e.kind, e.repo.as_deref().unwrap_or("-"));
    }
    Ok(())
}
