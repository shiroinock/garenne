//! skill のまとまりを、コーディングエージェントに渡せる形にする。エージェントごとの形と渡し方は、`skill_pack/<エージェント>.rs` に
//! だけ書く。エージェントの仕様が変わったら、そのファイルを直す。記録・インストール・画面の側([`crate::skills`])は、エージェントを
//! 名前で区別しない。

mod claude;

use crate::session::Agent;
use anyhow::Result;
use std::path::Path;

/// 1つのロールに渡す skill
pub struct Set<'a> {
    pub role: &'a str,
    pub version: &'a str,
    /// 名前と、`SKILL.md` の中身
    pub skills: &'a [(&'a str, &'a [u8])],
}

pub trait Pack: Sync {
    fn agent(&self) -> Agent;
    /// 形の番号。[`Pack::write`] が作るものを変えたら上げる(skill が同じでも、別のバージョンになり、更新として出る)
    fn form(&self) -> u32;
    /// エージェントが読める形で、空のフォルダ `to` に書く
    fn write(&self, set: &Set, to: &Path) -> Result<()>;
    /// [`Pack::write`] が書いたものが、`skills` の名前の分だけ、そろっているか
    fn whole(&self, dir: &Path, skills: &[&str]) -> bool;
    /// セッションを始めるときに、そのフォルダを渡す引数
    fn args(&self, dir: &Path) -> Vec<String>;
}

/// skill を渡せるエージェント
pub const ALL: &[&dyn Pack] = &[&claude::Claude];

/// `agent` への渡し方。まだ無ければ `None`
pub fn of(agent: Agent) -> Option<&'static dyn Pack> {
    ALL.iter().copied().find(|p| p.agent() == agent)
}
