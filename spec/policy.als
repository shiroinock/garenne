-- 方針の重ね方とプロファイルの上書きのモデル。
-- 設計の文書(非公開)の「6. エージェントの持ち込み」の「入れ替えられるようにする」と、
-- 「7. ワークフローと方針」の「方針:リポジトリとファイルで変わるもの」「モデル」を写す。
--
-- check は、決めた決まりで不変条件が破れないことを確かめる(反例が無いこと)。
-- run ... expect 1 は、素朴な決まりだと不変条件が破れることを示す(例が見つかること)。
-- 素朴な決まりを採らない理由を、反例として残しておくため。
module policy

-------------------------------------------------------------------------------
-- 重さの段階

abstract sig Tier {}
one sig Light, Standard, Heavy extends Tier {}

-- 一段上
fun up: Tier -> Tier { Light -> Standard + Standard -> Heavy }

-------------------------------------------------------------------------------
-- 方針の規則

abstract sig TestMode {}
one sig Tdd, Later, NoTest extends TestMode {}

abstract sig Approval {}
one sig UserApproval, NoApproval extends Approval {}

-- models.review の中に書いたキー(値が空の配列でも、書いたことは残る)
abstract sig ModelsKey {}
one sig DefaultKey, AllowKey extends ModelsKey {}

abstract sig Layer {}
-- 既定は $XDG_CONFIG_HOME/garenne、その上にリポジトリの方針を重ねる
one sig DefaultLayer, RepoLayer extends Layer {}

sig File {}
-- 方針ファイル自体(.garenne/**)と、.github/workflows/**。フォルダそのもの(リンクへの置き換え)も含む
sig PolicyFile, WorkflowFile in File {}

sig Perspective {}
sig Check {}
-- 動かして確かめる手順のファイルと、レビューの前提として渡す文書
sig Steps {}
sig Doc {}
-- verify = "none"
one sig NoVerify {}

sig Rule {
  layer: one Layer,
  -- 層の中で書いた順(後ほど大きい)
  pos: one Int,
  paths: set File,
  test: lone TestMode,
  review: set Perspective,
  checks: set Check,
  verify: lone (Steps + NoVerify),
  context: set Doc,
  approval: lone Approval,
  -- models.review = { default = …, allow = […] }
  modelsKeys: set ModelsKey,
  modelsDefault: lone Tier,
  modelsAllow: set Tier,
}

-- 既定の中の、リポジトリから外せない規則
sig Locked in Rule {}

-- 方針ファイルとして受け付ける形(外れたものは、本体が読み込みのときに断る)
pred wellFormed[r: Rule] {
  -- models.review は default と allow を組で書き(片方だけは断る)、allow は空にせず、default は allow の中
  DefaultKey in r.modelsKeys iff AllowKey in r.modelsKeys
  DefaultKey in r.modelsKeys iff one r.modelsDefault
  AllowKey in r.modelsKeys implies some r.modelsAllow
  no r.modelsKeys implies no r.modelsAllow
  r.modelsDefault in r.modelsAllow
}

fact rulesAreWellFormed {
  all r: Rule | wellFormed[r]
  -- 同じ層の中で、書いた順は重ならない
  all disj a, b: Rule | a.layer = b.layer implies a.pos != b.pos
  -- 外せない規則は既定の中にあり、人の承認を求める
  all r: Locked | r.layer = DefaultLayer and r.approval = UserApproval
}

-- 最初から持つ外せない規則:.github/workflows/** と .garenne/** は人の承認の段を入れる
fact builtinLockedRules {
  all f: WorkflowFile + PolicyFile | some r: Locked | f in r.paths
}

-------------------------------------------------------------------------------
-- どの規則が勝つか(設計の文書の「7.」の「方針:リポジトリとファイルで変わるもの」の、項目ごとの効き方)
--
-- リポジトリの規則が既定に勝つ。同じ層の中では、後に書いたものが勝つ。
-- 「狭いパスのものが勝つ」は、どちらがどちらを含むとも言えない2つのパスに順番が付かないので採らない
-- (下の narrowerOnlyIsAmbiguous)。

pred beats[a, b: Rule] {
  (a.layer = RepoLayer and b.layer = DefaultLayer)
  or (a.layer = b.layer and a.pos > b.pos)
}

-- rs のうち、f に当たり、ほかの当たる規則に負けない規則
fun winner[f: File, rs: set Rule]: set Rule {
  { r: rs | f in r.paths and no r2: rs | f in r2.paths and beats[r2, r] }
}

-- 項目ごとの効き方:
--   test           項目を書いた規則のうち、勝つものの値
--   review・checks・context 当たる規則のものを全部合わせる
--   ci             GitHub で見る検査の名前。checks と同じく全部合わせる(ここでは、checks と一緒に Check で表す)
--   verify         当たる規則の手順を全部合わせる。"none" は何も足さないだけで、ほかの規則の手順を消さない
--   approval       外せない規則が当たれば人の承認。そのほかは、項目を書いた規則のうち勝つものの値
--   models.review  default と allow を組のまま、項目を書いた規則のうち勝つものから取る
fun testOf[f: File]: set TestMode { winner[f, { r: Rule | some r.test }].test }
fun reviewOf[f: File]: set Perspective { { r: Rule | f in r.paths }.review }
fun checksOf[f: File]: set Check { { r: Rule | f in r.paths }.checks }
fun contextOf[f: File]: set Doc { { r: Rule | f in r.paths }.context }
fun verifyOf[f: File]: set Steps { { r: Rule | f in r.paths }.verify & Steps }
-- 手順が無いとき、"none" と書いてあるのか、どの規則も書いていないのかを分ける
-- (書いていないときだけ、人に「動かして確かめていない」と出すため)
pred verifyIsNone[f: File] { no verifyOf[f] and NoVerify in { r: Rule | f in r.paths }.verify }
pred verifyIsUnset[f: File] { no { r: Rule | f in r.paths }.verify }
pred needsUser[f: File] {
  (some r: Locked | f in r.paths)
  or winner[f, { r: Rule | some r.approval }].approval = UserApproval
}
fun modelsRule[f: File]: set Rule { winner[f, { r: Rule | some r.modelsKeys }] }
fun reviewDefault[f: File]: set Tier { modelsRule[f].modelsDefault }
fun reviewAllow[f: File]: set Tier { modelsRule[f].modelsAllow }

-- 不変条件:どの項目でも、勝つ規則は多くて1つ(当たり方で決まりが割れない)
assert winnerIsUnique {
  all f: File | lone winner[f, { r: Rule | some r.test }]
                and lone winner[f, { r: Rule | some r.approval }]
                and lone modelsRule[f]
}
check winnerIsUnique for 5 but 4 int

-- 不変条件:勝つ規則は、当たるほかの規則より、リポジトリの層にあるか、同じ層で後に書いたもの
assert winnerIsRepoThenLatest {
  all f: File, w: winner[f, { r: Rule | some r.test }], r: Rule - w |
    (f in r.paths and some r.test) implies
      ((w.layer = RepoLayer and r.layer = DefaultLayer) or (w.layer = r.layer and w.pos > r.pos))
}
check winnerIsRepoThenLatest for 5 but 4 int

-- 不変条件:項目は項目ごとに受け継ぐ。test を書いた規則が当たるなら、ほかの項目だけを書いた規則が
-- 勝っていても、効く test はちょうど1つで、当たる規則のどれかの値
assert testIsInheritedPerField {
  all f: File | (some r: Rule | f in r.paths and some r.test) implies
    (one testOf[f] and testOf[f] in { r: Rule | f in r.paths }.test)
}
check testIsInheritedPerField for 5 but 4 int

-- 不変条件:models.review を書いた規則が当たるファイルには、効く既定がちょうど1つある
-- (allow = [] だけの規則などは読み込みで断るので、書いたのに効かない、ということがない)
assert modelsAlwaysResolve {
  all f: File | (some r: Rule | f in r.paths and some r.modelsKeys) implies one reviewDefault[f]
}
check modelsAlwaysResolve for 5 but 4 int

-- 不変条件:効いた既定の段階は、効いた許す範囲の中にある
assert reviewDefaultIsAllowed {
  all f: File | reviewDefault[f] in reviewAllow[f]
}
check reviewDefaultIsAllowed for 5 but 4 int

-- 不変条件:PR に求める検査は、触ったファイルに当たるどの規則の検査も含む
-- (リポジトリの規則が当たっても、既定の規則の検査は落ちない)
fun prChecks[p: PR]: set Check { { c: Check | some f: p.touches | c in checksOf[f] } }
assert checksAreNeverDropped {
  all p: PR, f: p.touches, r: Rule | f in r.paths implies r.checks in prChecks[p]
}
check checksAreNeverDropped for 5 but 4 int

-- 不変条件:レビューに渡す前提は、当たるどの規則の文書も含む
assert contextIsNeverDropped {
  all f: File, r: Rule | f in r.paths implies r.context in contextOf[f]
}
check contextIsNeverDropped for 5 but 4 int

-- 不変条件:動かして確かめる手順は、当たるどの規則の手順も含む(ほかの規則が "none" と書いていても)
assert verifyStepsAreNeverDropped {
  all f: File, r: Rule | (f in r.paths and r.verify in Steps) implies r.verify in verifyOf[f]
}
check verifyStepsAreNeverDropped for 5 but 4 int

-- 不変条件:「手順がある」「none と書いてある」「書いていない」の、ちょうど1つになる
assert verifyStateIsExact {
  all f: File {
    some verifyOf[f] or verifyIsNone[f] or verifyIsUnset[f]
    not (some verifyOf[f] and verifyIsNone[f])
    not (some verifyOf[f] and verifyIsUnset[f])
    not (verifyIsNone[f] and verifyIsUnset[f])
  }
}
check verifyStateIsExact for 5 but 4 int

-- 不変条件:外せない規則が当たるファイルは、リポジトリが何を書いても人の承認の段が入る
assert lockedApprovalCannotBeRemoved {
  all f: File | (some r: Locked | f in r.paths) implies needsUser[f]
}
check lockedApprovalCannotBeRemoved for 5 but 4 int

-- 不変条件:方針ファイル自体と .github/workflows/** を変える PR には、人の承認の段が入る。
-- PR が方針ファイルを書き換えても、効くのは既定ブランチの先端の方針(この Rule)なので、
-- PR の中身で関門は緩まない
sig PR { touches: some File }
pred prNeedsUser[p: PR] { some f: p.touches | needsUser[f] }
assert policyAndWorkflowChangesNeedUser {
  all p: PR | some (p.touches & (PolicyFile + WorkflowFile)) implies prNeedsUser[p]
}
check policyAndWorkflowChangesNeedUser for 5 but 4 int

-------------------------------------------------------------------------------
-- 素朴な決まりだと破れることの例(expect 1:例が見つかること)

-- 「狭いパスのものが勝つ」だけでは、当たる規則を全部見ても、いちばん狭いものが1つに決まらず、
-- 値の違う規則が残ることがある
pred narrowerBeats[a, b: Rule] { a.paths in b.paths and a.paths != b.paths }
fun narrowestWinner[f: File, rs: set Rule]: set Rule {
  { r: rs | f in r.paths and no r2: rs | f in r2.paths and narrowerBeats[r2, r] }
}
pred narrowerOnlyIsAmbiguous {
  some f: File, disj a, b: narrowestWinner[f, { r: Rule | some r.test }] {
    a.test != b.test
    -- どちらがどちらを含むとも言えない(crates/core/** と **/*.rs のように、片方にだけ当たるファイルがある)
    some a.paths - b.paths
    some b.paths - a.paths
  }
}
run narrowerOnlyIsAmbiguous for 4 but 4 int expect 1

-- models.review の default と allow を別々に書けて、別々に重ねると、既定が許す範囲の外に出る。
-- そのため方針ファイルでは default と allow を組で書かせ(wellFormed)、組のまま重ねる。
-- 組で書くことを求めない規則を、別の種類として置いて確かめる
sig LooseRule {
  lpos: one Int,
  lpaths: set File,
  ldefault: lone Tier,
  lallow: set Tier,
}
fun looseWinner[f: File, rs: set LooseRule]: set LooseRule {
  { r: rs | f in r.lpaths and no r2: rs | f in r2.lpaths and r2.lpos > r.lpos }
}
pred splitDefaultAndAllowBreaks {
  all r: LooseRule | (some r.ldefault and some r.lallow) implies r.ldefault in r.lallow
  all disj a, b: LooseRule | a.lpos != b.lpos
  some f: File {
    let d = looseWinner[f, { r: LooseRule | some r.ldefault }].ldefault,
        a = looseWinner[f, { r: LooseRule | some r.lallow }].lallow |
      some d and some a and d not in a
  }
}
run splitDefaultAndAllowBreaks for 4 but 4 int expect 1

-- 承認も勝つ規則の値だけで決めると、リポジトリの approval = "none" が外せない規則を消してしまう
pred naiveNeedsUser[f: File] { winner[f, { r: Rule | some r.approval }].approval = UserApproval }
pred naiveApprovalRemovesLocked {
  some f: File {
    some r: Locked | f in r.paths
    not naiveNeedsUser[f]
    -- 消しているのはリポジトリの規則
    winner[f, { r: Rule | some r.approval }].layer = RepoLayer
  }
}
run naiveApprovalRemovesLocked for 4 but 4 int expect 1

-- checks も勝つ規則の値だけで決めると、リポジトリの規則が当たったとき、既定の規則の検査が落ちる
pred naiveChecksDropDefault {
  some f: File, d: Rule {
    d.layer = DefaultLayer and f in d.paths and some d.checks
    not d.checks in winner[f, { r: Rule | some r.checks }].checks
    winner[f, { r: Rule | some r.checks }].layer = RepoLayer
  }
}
run naiveChecksDropDefault for 4 but 4 int expect 1

-- verify も勝つ規則の値だけで決めると、リポジトリの verify = "none" が既定の規則の手順を消してしまう
pred naiveVerifyNoneRemovesSteps {
  some f: File, d: Rule {
    d.layer = DefaultLayer and f in d.paths and d.verify in Steps
    some d.verify
    winner[f, { r: Rule | some r.verify }].verify = NoVerify
    winner[f, { r: Rule | some r.verify }].layer = RepoLayer
  }
}
run naiveVerifyNoneRemovesSteps for 4 but 4 int expect 1

-------------------------------------------------------------------------------
-- 段階を上げる決まり(「7.」の「モデル」)
--
-- 例:light のレビューで重い指摘が出たら、一段上の段階でもう一度見る。行き先が許す範囲の外
-- (または一段上が無い)なら、段階を上げずに人に回す(本体は範囲の外を断るため)

-- 上げる条件に当たったときの行き先:一段上の段階か、人に回すか
one sig ToHuman {}
fun raiseOutcome[t: Tier, allow: set Tier]: Tier + ToHuman {
  (some t.up and t.up in allow) => t.up else ToHuman
}

-- 不変条件:行き先はいつもちょうど1つで、段階なら許す範囲の中。一段上が許されるなら、人に回さずに上げる
assert raiseStaysAllowed {
  all f: File, t: reviewAllow[f] | let o = raiseOutcome[t, reviewAllow[f]] {
    one o
    o in reviewAllow[f] + ToHuman
    (some t.up and t.up in reviewAllow[f]) implies o = t.up
    -- 一段上が無いか許されないなら、ほかの許された段階へ飛ばずに人に回す
    not (some t.up and t.up in reviewAllow[f]) implies o = ToHuman
  }
}
check raiseStaysAllowed for 5 but 4 int

-- 一段上が許す範囲の外で、人に回す場合は実際にある(人に回す道が要る)
run raiseCanBeBlocked {
  some f: File, t: reviewAllow[f] | some t.up and raiseOutcome[t, reviewAllow[f]] = ToHuman
} for 4 but 4 int expect 1

-------------------------------------------------------------------------------
-- プロファイル(「6.」の「入れ替えられるようにする」)
--
-- 段階ごとの割り当てを、役ごとの上書きが段階ごとに置き換える。上書きの無い段階は基本の割り当て

abstract sig Agent {}
one sig Claude, Codex extends Agent {}

sig Assignment { agent: one Agent }
sig Role {}

sig Profile {
  base: Tier -> lone Assignment,
  override: Role -> Tier -> lone Assignment,
}

fun resolve[p: Profile, r: Role, t: Tier]: set Assignment {
  some p.override[r][t] => p.override[r][t] else p.base[t]
}

-- プロファイルとして受け付ける形:基本の割り当ては3つの段階を全部書く
pred profileWellFormed[p: Profile] { all t: Tier | one p.base[t] }

-- 不変条件:受け付けたプロファイルでは、どの役・どの段階でも割り当てがちょうど1つ決まる
assert profileResolvesExactlyOne {
  all p: Profile | profileWellFormed[p] implies (all r: Role, t: Tier | one resolve[p, r, t])
}
check profileResolvesExactlyOne for 4

-- 不変条件:役と段階に上書きがあればそれ、無ければ同じ段階の基本の割り当てに当たる(別の段階のものを返さない)
assert profileResolvesSameTier {
  all p: Profile, r: Role, t: Tier | profileWellFormed[p] implies
    resolve[p, r, t] = (some p.override[r][t] => p.override[r][t] else p.base[t])
}
check profileResolvesSameTier for 4

-- 基本の割り当てに段階の抜けを許すと、割り当てが決まらない役と段階がある
run missingBaseTierLeavesUnresolved {
  some p: Profile, r: Role, t: Tier | no resolve[p, r, t]
} for 3 expect 1

-- 同じ段階でも、役ごとの上書きで別のエージェントに当たることがある(設計の文書の例:implement の
-- standard だけを Codex に上書きすると、上書きの無い review の standard は Claude)。段階で比べると
-- 「同じ」なのに、実際には別のエージェントになる。そのため「別の目で見る」は、当たったエージェントで比べる
run sameTierCanBeDifferentAgent {
  some p: Profile, disj r1, r2: Role, t: Tier {
    profileWellFormed[p]
    no p.override[r2]
    resolve[p, r1, t].agent != resolve[p, r2, t].agent
  }
} for 3 expect 1
