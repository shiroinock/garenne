// 段と再起動のモデル。
// 設計の文書(非公開)の「4. 構成」(本体と PTY の持ち手を分ける)と、
// 「7. ワークフローと方針」の「途中からの再開」を写す。
//
// ワークフローは4つの段を順に進める:
//   0 実装(対話のエージェントの段。PTY の持ち手の中で動く)
//   1 checks(スクリプトの段。本体の子として動く)
//   2 レビュー(読むだけの非対話の段。本体の子として動く)
//   3 マージ(スクリプトの段。マージの関門)
// 本体と PTY の持ち手は、どちらも落ちることがある。落ちたら本体が立て直し、
// 始まりだけ残った段を、段の種類ごとに決めたやり方で続ける。
module workflow_restart {
  // Judging:レビューの答えを受け取り、リードが指摘を判定するのを待っている(実行はもう終わっている)
  type StepState = NotStarted | Running | Judging | Done
  type Kind = Interactive | Script | Headless

  pure val STEPS = 0.to(3)
  pure val KIND = Map(0 -> Interactive, 1 -> Script, 2 -> Headless, 3 -> Script)
  pure val REVIEW_STEP = 2
  pure val MERGE_STEP = 3
  // 落ちる回数で、検査の範囲を区切る
  pure val MAX_CRASHES = 3
  // PR の head が進む回数で、検査の範囲を区切る
  pure val MAX_HEADS = 2

  var stage: int -> StepState
  // その段の実行(プロセスや対話のセッション)が生きている
  var alive: int -> bool
  var daemonUp: bool
  var holderUp: bool
  // GitHub で実際にマージが起きた回数と、PR がマージ済みか
  var merges: int
  var prMerged: bool
  // 対話のセッションが、最初の起動と同じ設定(hook・セッションの ID・環境)で動いている。
  // PTY の持ち手が落ちるとセッションごと失われ、立て直すときに記録から組み直す
  var sessionSettingsOk: bool
  // 段の結果。checks が通ったか、レビューに重い指摘が無かったか
  var passed: int -> bool
  // PR の head(push のたびに進む)と、各段が終わったときの head、マージした head
  var prHead: int
  var passedAt: int -> int
  var mergedHead: int
  var crashes: int

  pure def runsInDaemon(k: Kind): bool = match k {
    | Interactive => false
    | _ => true
  }

  // 不変条件:段は順に進む。始めた段より前の段は、全部終わっている
  val inv_order = STEPS.forall(i =>
    stage.get(i) != NotStarted implies STEPS.forall(j => j < i implies stage.get(j) == Done))
  // 不変条件:本体が落ちてマージの段を流し直しても、マージは1回しか起きない
  val inv_mergeOnce = merges <= 1
  // 不変条件:マージは checks とレビューが終わってから(関門を飛ばさない)
  // そのうえ、checks とレビューが通ったのは、マージした head と同じ head
  val inv_mergeAfterGate = prMerged implies and {
    stage.get(1) == Done, passed.get(1), passedAt.get(1) == mergedHead,
    stage.get(2) == Done, passed.get(2), passedAt.get(2) == mergedHead,
  }
  // 不変条件:本体と PTY の持ち手が動いているとき、始めた段の実行は生きている
  // (どの段も、立て直したあとに止まったまま残らない)
  val inv_noStuckStep = (daemonUp and holderUp) implies
    STEPS.forall(i => stage.get(i) == Running implies alive.get(i))
  // 不変条件:resume で立て直したセッションも、最初の起動と同じ設定で動く
  val inv_resumeKeepsSettings =
    (holderUp and stage.get(0) == Running and alive.get(0)) implies sessionSettingsOk

  val inv = and {
    inv_order,
    inv_mergeOnce,
    inv_mergeAfterGate,
    inv_noStuckStep,
    inv_resumeKeepsSettings,
  }

  action init = all {
    stage' = STEPS.mapBy(_ => NotStarted),
    alive' = STEPS.mapBy(_ => false),
    daemonUp' = true,
    holderUp' = true,
    merges' = 0,
    prMerged' = false,
    sessionSettingsOk' = true,
    crashes' = 0,
    passed' = STEPS.mapBy(_ => false),
    prHead' = 0,
    passedAt' = STEPS.mapBy(_ => -1),
    mergedHead' = -1,
  }

  // 通った結果が、今の head のものか
  def gateOk: bool = and {
    passed.get(1), passedAt.get(1) == prHead,
    passed.get(2), passedAt.get(2) == prHead,
  }

  action start(i: int): bool = all {
    daemonUp,
    stage.get(i) == NotStarted,
    STEPS.forall(j => j < i implies stage.get(j) == Done),
    KIND.get(i) == Interactive implies holderUp,
    i == MERGE_STEP implies gateOk,
    stage' = stage.set(i, Running),
    alive' = alive.set(i, true),
    daemonUp' = daemonUp,
    holderUp' = holderUp,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = sessionSettingsOk,
    crashes' = crashes,
    passed' = passed,
    prHead' = prHead,
    // 段は、始めたときの head を取り出して動く
    passedAt' = passedAt.set(i, prHead),
    mergedHead' = mergedHead,
  }

  // マージの段の中で、GitHub のマージが起きる(終わりを記録する前に本体が落ちうる)。
  // 設計の文書のとおり、マージの前に「もうマージされていないか」を確かめる
  action mergeEffect: bool = all {
    daemonUp,
    stage.get(MERGE_STEP) == Running,
    alive.get(MERGE_STEP),
    not(prMerged),
    // マージの直前に、通った結果が今の head のものかを確かめ直す(head を指定してマージする)
    gateOk,
    stage' = stage,
    alive' = alive,
    daemonUp' = daemonUp,
    holderUp' = holderUp,
    merges' = merges + 1,
    prMerged' = true,
    sessionSettingsOk' = sessionSettingsOk,
    crashes' = crashes,
    passed' = passed,
    prHead' = prHead,
    passedAt' = passedAt,
    mergedHead' = prHead,
  }

  // 段を終える。checks とレビューは、通ったか(ok)も記録する。どの head で通ったかは、始めたときの head
  action finish(i: int, ok: bool): bool = all {
    daemonUp,
    stage.get(i) == Running,
    alive.get(i),
    i == MERGE_STEP implies prMerged,
    stage' = stage.set(i, Done),
    alive' = alive.set(i, false),
    daemonUp' = daemonUp,
    holderUp' = holderUp,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = sessionSettingsOk,
    crashes' = crashes,
    passed' = passed.set(i, ok or i == 0 or i == MERGE_STEP),
    prHead' = prHead,
    passedAt' = passedAt,
    mergedHead' = mergedHead,
  }

  // レビューの答えに重い指摘があり、リードの判定を待つ。答えは記録してあるので、実行は要らない
  action answered: bool = all {
    daemonUp,
    stage.get(REVIEW_STEP) == Running,
    alive.get(REVIEW_STEP),
    stage' = stage.set(REVIEW_STEP, Judging),
    alive' = alive.set(REVIEW_STEP, false),
    daemonUp' = daemonUp,
    holderUp' = holderUp,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = sessionSettingsOk,
    crashes' = crashes,
    passed' = passed,
    prHead' = prHead,
    passedAt' = passedAt,
    mergedHead' = mergedHead,
  }

  // リードが判定する。採用した重い指摘が無ければ通る(ok)。どの head で通ったかは、レビューを始めたときの head
  action judge(ok: bool): bool = all {
    daemonUp,
    stage.get(REVIEW_STEP) == Judging,
    stage' = stage.set(REVIEW_STEP, Done),
    alive' = alive,
    daemonUp' = daemonUp,
    holderUp' = holderUp,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = sessionSettingsOk,
    crashes' = crashes,
    passed' = passed.set(REVIEW_STEP, ok),
    prHead' = prHead,
    passedAt' = passedAt,
    mergedHead' = mergedHead,
  }

  // 通らなかった段や、前の head で通った段があれば、実装の段からやり直す
  action rework: bool = all {
    daemonUp,
    not(prMerged),
    Set(1, 2).exists(i => stage.get(i) == Done and (not(passed.get(i)) or passedAt.get(i) != prHead)),
    stage' = STEPS.mapBy(_ => NotStarted),
    alive' = STEPS.mapBy(_ => false),
    daemonUp' = daemonUp,
    holderUp' = holderUp,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = sessionSettingsOk,
    crashes' = crashes,
    passed' = STEPS.mapBy(_ => false),
    prHead' = prHead,
    passedAt' = STEPS.mapBy(_ => -1),
    mergedHead' = mergedHead,
  }

  // PR に新しいコミットが push され、head が進む(リードや人が、段の外で push することもある)
  action pushHead: bool = all {
    not(prMerged),
    prHead < MAX_HEADS,
    stage' = stage,
    alive' = alive,
    daemonUp' = daemonUp,
    holderUp' = holderUp,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = sessionSettingsOk,
    crashes' = crashes,
    passed' = passed,
    prHead' = prHead + 1,
    passedAt' = passedAt,
    mergedHead' = mergedHead,
  }

  // 本体が落ちる。本体の子として動いていた段(スクリプト・非対話)の実行も止まる。
  // PTY の持ち手の中の対話のセッションは生き残る
  action daemonCrash: bool = all {
    daemonUp,
    crashes < MAX_CRASHES,
    stage' = stage,
    alive' = STEPS.mapBy(i =>
      if (stage.get(i) == Running and runsInDaemon(KIND.get(i))) false else alive.get(i)),
    daemonUp' = false,
    holderUp' = holderUp,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = sessionSettingsOk,
    crashes' = crashes + 1,
    passed' = passed,
    prHead' = prHead,
    passedAt' = passedAt,
    mergedHead' = mergedHead,
  }

  // PTY の持ち手が落ちる。対話のセッションが止まる
  action holderCrash: bool = all {
    holderUp,
    crashes < MAX_CRASHES,
    stage' = stage,
    alive' = STEPS.mapBy(i =>
      if (stage.get(i) == Running and KIND.get(i) == Interactive) false else alive.get(i)),
    daemonUp' = daemonUp,
    holderUp' = false,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = false,
    crashes' = crashes + 1,
    passed' = passed,
    prHead' = prHead,
    passedAt' = passedAt,
    mergedHead' = mergedHead,
  }

  // 本体が立ち上がり直す。始まりだけ残った段を、種類ごとに続ける:
  //   スクリプト・非対話の段は流し直す(スクリプトは流し直しても同じ結果になるように作る)
  //   対話の段は、PTY の持ち手が生きていればつなぎ直す。落ちていれば、持ち手を立て直し、
  //   最初の起動と同じ設定を記録から組み直して resume する
  action daemonRestart: bool = all {
    not(daemonUp),
    stage' = stage,
    alive' = STEPS.mapBy(i => if (stage.get(i) == Running) true else alive.get(i)),
    daemonUp' = true,
    holderUp' = true,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = if (holderUp) sessionSettingsOk else true,
    crashes' = crashes,
    passed' = passed,
    prHead' = prHead,
    passedAt' = passedAt,
    mergedHead' = mergedHead,
  }

  // 本体は動いたまま、PTY の持ち手だけを立て直して resume する
  action holderRestart: bool = all {
    daemonUp,
    not(holderUp),
    stage' = stage,
    alive' = STEPS.mapBy(i =>
      if (stage.get(i) == Running and KIND.get(i) == Interactive) true else alive.get(i)),
    daemonUp' = daemonUp,
    holderUp' = true,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = true,
    crashes' = crashes,
    passed' = passed,
    prHead' = prHead,
    passedAt' = passedAt,
    mergedHead' = mergedHead,
  }

  action keep: bool = all {
    stage' = stage,
    alive' = alive,
    daemonUp' = daemonUp,
    holderUp' = holderUp,
    merges' = merges,
    prMerged' = prMerged,
    sessionSettingsOk' = sessionSettingsOk,
    crashes' = crashes,
    passed' = passed,
    prHead' = prHead,
    passedAt' = passedAt,
    mergedHead' = mergedHead,
  }

  action step = {
    nondet i = STEPS.oneOf()
    nondet ok = Set(true, false).oneOf()
    any {
      start(i),
      finish(i, ok),
      answered,
      judge(ok),
      rework,
      pushHead,
      mergeEffect,
      daemonCrash,
      holderCrash,
      daemonRestart,
      holderRestart,
      keep,
    }
  }

  // 筋書き:マージが起きた直後、終わりを記録する前に本体が落ちる。
  // 立て直してマージの段を流し直しても、マージは1回だけ
  run mergeThenCrashTest =
    init
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2)).then(finish(2, true))
      .then(start(3))
      .then(mergeEffect)
      .then(daemonCrash)
      .then(daemonRestart)
      .then(all { assert(prMerged and alive.get(3)), keep })
      .then(finish(3, true))
      .then(all { assert(merges == 1 and inv), keep })

  // 筋書き:レビューの途中で本体が落ちても、立て直したあとレビューは流し直されて終わる
  run reviewSurvivesDaemonRestartTest =
    init
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2))
      .then(daemonCrash)
      .then(all { assert(not(alive.get(2))), keep })
      .then(daemonRestart)
      .then(all { assert(alive.get(2) and inv), keep })
      .then(finish(2, true))

  // 筋書き:レビューの答えが返ったあと、判定を待つあいだに本体が落ちても、流し直さずに判定を待ち続ける。
  // 判定で通ったのは、レビューを始めたときの head
  run judgingSurvivesDaemonRestartTest =
    init
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2)).then(answered)
      .then(daemonCrash)
      .then(daemonRestart)
      .then(all { assert(stage.get(2) == Judging and not(alive.get(2)) and inv), keep })
      .then(pushHead)
      .then(judge(true))
      .then(all { assert(passedAt.get(2) == 0 and not(gateOk)), keep })

  // 筋書き:checks とレビューが通ったあとに head が進んだら、マージせず、やり直す
  run newHeadBlocksMergeTest =
    init
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2)).then(finish(2, true))
      .then(pushHead)
      .then(all { assert(not(gateOk)), keep })
      .then(rework)
      .then(all { assert(stage.get(0) == NotStarted and inv), keep })

  // 筋書き:checks の途中で head が進んだら、終わっても前の head の結果として扱い、マージしない
  run pushDuringChecksTest =
    init
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(pushHead).then(finish(1, true))
      .then(start(2)).then(finish(2, true))
      .then(all { assert(passedAt.get(1) == 0 and prHead == 1 and not(gateOk)), keep })

  // 筋書き:checks が通らなければ、マージの段は始められず、実装の段からやり直す
  run failedChecksBlockMergeTest =
    init
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, false))
      .then(start(2)).then(finish(2, true))
      .then(all { assert(not(passed.get(1)) and stage.get(2) == Done), keep })
      .then(rework)
      .then(all { assert(stage.get(0) == NotStarted), keep })

  // 筋書き:実装の途中で PTY の持ち手が落ちても、立て直すと最初の起動と同じ設定で続く
  run holderCrashResumesWithSettingsTest =
    init
      .then(start(0))
      .then(holderCrash)
      .then(all { assert(not(sessionSettingsOk)), keep })
      .then(holderRestart)
      .then(all { assert(sessionSettingsOk and alive.get(0) and inv), keep })

  // 筋書き:実装の途中で本体が落ちても、対話のセッションは PTY の持ち手の中で生き残る
  run interactiveSurvivesDaemonCrashTest =
    init
      .then(start(0))
      .then(daemonCrash)
      .then(all { assert(alive.get(0)), keep })
      .then(daemonRestart)
      .then(finish(0, true))
}
