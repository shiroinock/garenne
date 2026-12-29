// タスクの片付けのモデル。
// 設計の文書(非公開)の「3. 全体の形」の「束ね役を本体にした理由」にある、
// 「出す予定の PR」の状態と片付けの条件を写す。
//
// 1つのタスクが届ける仕事(WORKS)ごとに、計画のときに出す予定の PR を1つずつ置く。
// PR は、作られ、マージされるか、マージされずに閉じる。閉じた PR は、本体がリードに
// 置き換えか取りやめかを聞き、答えが出るまで終わりの状態にしない。
module task_cleanup {
  type PrState = NotCreated | Open | Merged | Closed | Superseded | Cancelled

  pure val WORKS = Set(1, 2)
  // 置き換えで PR が増えすぎないよう、検査の範囲を区切る
  pure val MAX_PRS = 4

  // このタスクが届ける仕事。PR を出すタスクは WORKS、出さないタスクは空。
  // どちらのタスクも検査するため、最初の状態で選ぶ(定数でなく変数にしている)
  var worksPlanned: Set[int]
  // 出す予定の PR の状態
  var prState: int -> PrState
  // その PR がどの仕事のためのものか
  var prWork: int -> int
  var nextPr: int
  // マージされずに閉じ、置き換えか取りやめかを聞いている PR
  var awaitingAnswer: Set[int]
  // マージされずに閉じ、その変更が worktree(と手元のブランチ)に取り残されている PR。
  // 置き換えると、変更は置き換え先の PR に引き継がれる。取りやめると、取り残されたまま
  var stranded: Set[int]
  // worktree に、まだ push していない変更がある(開いている PR に push すれば、その PR が運ぶ)
  var unpushed: bool
  // 残った変更を捨ててよいと、人が答えた(聞かれた様子のものだけ。変わったら聞き直す)
  var leftoversResolved: bool
  var cleaned: bool
  // PR を出さないタスク(調べものなど)で、リードか人が完了を決めた
  var declaredDone: bool

  pure def isTerminal(s: PrState): bool = match s {
    | Merged => true
    | Superseded => true
    | Cancelled => true
    | _ => false
  }

  // その仕事が届いた(マージされた)か、取りやめと決まった
  def workSettled(w: int): bool =
    prState.keys().exists(p =>
      prWork.get(p) == w and (prState.get(p) == Merged or prState.get(p) == Cancelled))

  // 仕事が片付いている:出す予定の PR がどれも終わりの状態か、PR を出さないタスクで完了と決まっている
  val settled =
    if (worksPlanned.size() == 0) declaredDone
    else and {
      prState.keys().size() >= 1,
      prState.keys().forall(p => isTerminal(prState.get(p))),
    }

  // 設計の文書の片付けの条件:出す予定の PR が1つ以上あり、全部が「マージ済み」
  // 「置き換えた」「取りやめ」のどれかで、残った変更の扱いにも答えが出ている
  val canClean = and {
    settled,
    (stranded.size() == 0 and not(unpushed)) or leftoversResolved,
  }

  // 不変条件:片付けたタスクは、どの仕事も届いたか、取りやめと決まっている
  // (「未作成」の PR や、置き換え先の PR を落として片付けない)
  val inv_cleanedOnlyWhenAllWorkSettled = cleaned implies worksPlanned.forall(w => workSettled(w))
  // 不変条件:PR を出さないタスクは、完了と決まってから片付ける
  val inv_noPrTaskCleanedOnlyWhenDone = (cleaned and worksPlanned.size() == 0) implies declaredDone
  // 不変条件:マージされていない変更を、答えの無いまま片付けで捨てない
  val inv_noLostChanges = cleaned implies ((stranded.size() == 0 and not(unpushed)) or leftoversResolved)
  // 不変条件:閉じたまま答えを待っている PR があるうちは片付けない
  val inv_noCleanWhileAwaiting = cleaned implies awaitingAnswer.size() == 0

  val inv = and {
    inv_cleanedOnlyWhenAllWorkSettled,
    inv_noLostChanges,
    inv_noCleanWhileAwaiting,
    inv_noPrTaskCleanedOnlyWhenDone,
  }

  action initWith(withPrs: bool): bool = all {
    worksPlanned' = if (withPrs) WORKS else Set(),
    prState' = if (withPrs) Map(1 -> NotCreated, 2 -> NotCreated) else Map(),
    prWork' = if (withPrs) Map(1 -> 1, 2 -> 2) else Map(),
    nextPr' = 3,
    awaitingAnswer' = Set(),
    stranded' = Set(),
    unpushed' = false,
    leftoversResolved' = false,
    cleaned' = false,
    declaredDone' = false,
  }

  action init = {
    nondet withPrs = Set(true, false).oneOf()
    initWith(withPrs)
  }

  action create(p: int): bool = all {
    not(cleaned),
    prState.get(p) == NotCreated,
    prState' = prState.set(p, Open),
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer,
    stranded' = stranded,
    unpushed' = unpushed,
    leftoversResolved' = leftoversResolved,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  action merge(p: int): bool = all {
    not(cleaned),
    prState.get(p) == Open,
    prState' = prState.set(p, Merged),
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer,
    stranded' = stranded,
    unpushed' = unpushed,
    leftoversResolved' = leftoversResolved,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  // マージされずに閉じる。その PR の変更(push した変更も含む)は、取り残される
  action close(p: int): bool = all {
    not(cleaned),
    prState.get(p) == Open,
    prState' = prState.set(p, Closed),
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer.union(Set(p)),
    stranded' = stranded.union(Set(p)),
    unpushed' = unpushed,
    leftoversResolved' = false,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  // 答え:置き換える。置き換え先の PR を、同じ仕事の出す予定に足す。閉じた PR の変更は置き換え先が運ぶ
  action answerSupersede(p: int): bool = all {
    not(cleaned),
    awaitingAnswer.contains(p),
    nextPr <= MAX_PRS,
    prState' = prState.set(p, Superseded).put(nextPr, NotCreated),
    prWork' = prWork.put(nextPr, prWork.get(p)),
    nextPr' = nextPr + 1,
    awaitingAnswer' = awaitingAnswer.exclude(Set(p)),
    stranded' = stranded.exclude(Set(p)),
    unpushed' = unpushed,
    leftoversResolved' = leftoversResolved,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  // 答え:取りやめる
  action answerCancel(p: int): bool = all {
    not(cleaned),
    awaitingAnswer.contains(p),
    prState' = prState.set(p, Cancelled),
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer.exclude(Set(p)),
    stranded' = stranded,
    unpushed' = unpushed,
    leftoversResolved' = leftoversResolved,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  // まだ作っていない PR の予定を取りやめる(計画が変わった)
  action dropPlan(p: int): bool = all {
    not(cleaned),
    prState.get(p) == NotCreated,
    prState' = prState.set(p, Cancelled),
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer,
    stranded' = stranded,
    unpushed' = unpushed,
    leftoversResolved' = leftoversResolved,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  // 閉じた PR が、答えの前に GitHub で開き直された。変更は、また開いた PR が運ぶ
  action reopen(p: int): bool = all {
    not(cleaned),
    prState.get(p) == Closed,
    prState' = prState.set(p, Open),
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer.exclude(Set(p)),
    stranded' = stranded.exclude(Set(p)),
    unpushed' = unpushed,
    leftoversResolved' = leftoversResolved,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  // 残った変更を捨ててよいと、人が答える(リードか窓口が中身を見て、見立てを添えて上げる)。
  // 本体が聞くのは仕事が片付いてからで、聞く前には決められない
  action resolveLeftovers: bool = all {
    not(cleaned),
    settled,
    stranded.size() > 0 or unpushed,
    not(leftoversResolved),
    prState' = prState,
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer,
    stranded' = stranded,
    unpushed' = unpushed,
    leftoversResolved' = true,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  // PR とは別に、worktree に push していない変更ができる
  action editWorktree: bool = all {
    not(cleaned),
    prState' = prState,
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer,
    stranded' = stranded,
    unpushed' = true,
    leftoversResolved' = false,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  // worktree の変更をコミットして、開いている PR p に push する。p がマージされれば届き、閉じれば取り残される
  action pushEdits(p: int): bool = all {
    not(cleaned),
    unpushed,
    prState.get(p) == Open,
    prState' = prState,
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer,
    stranded' = stranded,
    unpushed' = false,
    leftoversResolved' = leftoversResolved,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  // PR を出さないタスクで、リードか人が完了を決める
  action declareDone: bool = all {
    not(cleaned),
    worksPlanned.size() == 0,
    prState' = prState,
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer,
    stranded' = stranded,
    unpushed' = unpushed,
    leftoversResolved' = leftoversResolved,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = true,
  }

  action clean: bool = all {
    not(cleaned),
    canClean,
    prState' = prState,
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer,
    stranded' = stranded,
    unpushed' = unpushed,
    leftoversResolved' = leftoversResolved,
    cleaned' = true,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  // 何も変えずに、その時点の状態を確かめるための動き
  action keep: bool = all {
    prState' = prState,
    prWork' = prWork,
    nextPr' = nextPr,
    awaitingAnswer' = awaitingAnswer,
    stranded' = stranded,
    unpushed' = unpushed,
    leftoversResolved' = leftoversResolved,
    cleaned' = cleaned,
    worksPlanned' = worksPlanned,
    declaredDone' = declaredDone,
  }

  action step = {
    nondet p = prState.keys().union(Set(1)).oneOf()
    any {
      all { prState.keys().contains(p), create(p) },
      all { prState.keys().contains(p), merge(p) },
      all { prState.keys().contains(p), close(p) },
      all { prState.keys().contains(p), answerSupersede(p) },
      all { prState.keys().contains(p), answerCancel(p) },
      all { prState.keys().contains(p), dropPlan(p) },
      all { prState.keys().contains(p), reopen(p) },
      resolveLeftovers,
      editWorktree,
      all { prState.keys().contains(p), pushEdits(p) },
      declareDone,
      clean,
      keep,
    }
  }

  // 筋書き:1つ目の PR だけマージされても、2つ目が「未作成」なら片付けない
  run unmergedSecondPrBlocksCleanTest =
    initWith(true)
      .then(create(1))
      .then(merge(1))
      .then(all { assert(not(canClean)), keep })

  // 筋書き:置き換えたら、置き換え先がマージされるまで片付けない
  run supersedeNeedsReplacementMergedTest =
    initWith(true)
      .then(create(1))
      .then(close(1))
      .then(answerSupersede(1))
      .then(create(2))
      .then(merge(2))
      .then(all { assert(not(canClean)), keep })
      .then(create(3))
      .then(merge(3))
      .then(clean)
      .then(all { assert(inv), keep })

  // 筋書き:PR が全部マージされても、worktree に push していない変更が残っていれば、答えが出るまで片付けない
  run unpushedEditsNeedAnswerTest =
    initWith(true)
      .then(create(1)).then(merge(1))
      .then(create(2)).then(editWorktree).then(merge(2))
      .then(all { assert(not(canClean)), keep })
      .then(resolveLeftovers)
      .then(clean)

  // 筋書き:worktree の変更を PR に push してマージされれば、聞かずに片付けられる
  run pushedEditsNeedNoAnswerTest =
    initWith(true)
      .then(create(1)).then(merge(1))
      .then(editWorktree).then(create(2)).then(pushEdits(2)).then(merge(2))
      .then(clean)
      .then(all { assert(inv), keep })

  // 筋書き:閉じた PR の作業の変更が残っていれば、別の PR に push しても、答えが出るまで片付けない
  run pushDoesNotClearClosedLeftoversTest =
    initWith(true)
      .then(create(1)).then(close(1)).then(answerCancel(1))
      .then(create(2)).then(editWorktree).then(pushEdits(2)).then(merge(2))
      .then(all { assert(not(canClean)), keep })

  // 筋書き:閉じた PR の変更を置き換え先がマージすれば、聞かずに片付けられる
  run supersededChangesMergedNeedNoAnswerTest =
    initWith(true)
      .then(create(1)).then(close(1)).then(answerSupersede(1))
      .then(create(2)).then(merge(2))
      .then(create(3)).then(merge(3))
      .then(clean)
      .then(all { assert(inv), keep })

  // 筋書き:push した PR がマージされずに閉じたら、その変更は取り残され、答えが出るまで片付けない
  run pushedThenClosedNeedsAnswerTest =
    initWith(true)
      .then(create(1)).then(editWorktree).then(pushEdits(1)).then(close(1)).then(answerCancel(1))
      .then(create(2)).then(merge(2))
      .then(all { assert(not(canClean)), keep })

  // 筋書き:PR を出さないタスクは、完了と決まってから片付ける
  run noPrTaskNeedsDeclareTest =
    initWith(false)
      .then(all { assert(not(canClean)), keep })
      .then(declareDone)
      .then(clean)
      .then(all { assert(inv), keep })

  // 筋書き:取りやめた作業の変更が残っていれば、捨ててよいと答えが出るまで片付けない
  run leftoversNeedAnswerTest =
    initWith(true)
      .then(create(1))
      .then(merge(1))
      .then(create(2))
      .then(close(2))
      .then(answerCancel(2))
      .then(all { assert(not(canClean)), keep })
      .then(resolveLeftovers)
      .then(clean)
      .then(all { assert(inv), keep })

  // 筋書き:まだ作っていない予定を取りやめれば、残りがマージされたら片付けられる
  run dropPlanAllowsCleanTest =
    initWith(true)
      .then(create(1)).then(merge(1))
      .then(dropPlan(2))
      .then(clean)
      .then(all { assert(inv), keep })

  // 筋書き:閉じた PR が開き直されたら、答えは要らず、マージされれば片付けられる
  run reopenedPrNeedsNoAnswerTest =
    initWith(true)
      .then(create(1)).then(close(1)).then(reopen(1)).then(merge(1))
      .then(create(2)).then(merge(2))
      .then(clean)
      .then(all { assert(inv), keep })
}
