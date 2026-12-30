// 段と再起動のモデル。
// 設計の文書(非公開)の「4. 構成」(本体と PTY の持ち手を分ける)と、
// 「7. ワークフローと方針」の「途中からの再開」「レビューの上限」を写す。
//
// ワークフローは5つの段を順に進める:
//   0 実装(対話のエージェントの段。PTY の持ち手の中で動く)
//   1 checks(スクリプトの段。本体の子として動く)
//   2 レビュー(読むだけの非対話の段。本体の子として動く)
//   3 関門(見張りの段。1・2 と CI が、今の head で通っているのを待つ)
//   4 マージ(スクリプトの段。人に聞いてから、GitHub に頼む)
// 本体と PTY の持ち手は、どちらも落ちることがある。落ちたら本体が立て直し、
// 始まりだけ残った段を、段の種類ごとに決めたやり方で続ける。
// リードや人は、段の外で push することも、手でマージすることも、途中でやめることもある。
module workflow_restart {
  // Judging:レビューの答えを受け取り、リードが指摘を判定するのを待っている(実行はもう終わっている)
  // Asking:人の答えを待っている(同じく、実行は無い)
  type StepState = NotStarted | Running | Judging | Asking | Done
  type Kind = Interactive | Script | Headless | Watch
  type Ci = Pending | Green | Red
  // マージの頼みについて、本体が記録していること。Unknown:返事を聞く前に本体が落ちて、届いたか分からない
  type Reply = NoRequest | Waiting | Unknown

  pure val STEPS = 0.to(4)
  pure val KIND = Map(0 -> Interactive, 1 -> Script, 2 -> Headless, 3 -> Watch, 4 -> Script)
  pure val REVIEW_STEP = 2
  pure val GATE_STEP = 3
  pure val MERGE_STEP = 4
  // 落ちる回数で、検査の範囲を区切る
  pure val MAX_CRASHES = 3
  // PR の head が進む回数で、検査の範囲を区切る
  pure val MAX_HEADS = 2
  pure val HEADS = 0.to(MAX_HEADS)

  type State = {
    stage: int -> StepState,
    // その段の実行(プロセスや対話のセッション)が生きている
    alive: int -> bool,
    daemonUp: bool,
    holderUp: bool,
    // 対話のセッションが、最初の起動と同じ設定(hook・セッションの ID・環境)で動いている。
    // PTY の持ち手が落ちるとセッションごと失われ、立て直すときに記録から組み直す
    sessionSettingsOk: bool,
    // 段の結果。checks が通ったか、レビューに重い指摘が無かったか(人がこのまま進めると決めたものも通ったと数える)
    passed: int -> bool,
    // PR の head(push のたびに進む)と、各段の結果がどの head のものか
    prHead: int,
    passedAt: int -> int,
    // head ごとの CI
    ci: int -> Ci,
    // 関門が見て通した head(通っていなければ -1)と、通したときの PR の head
    gatedHead: int,
    prHeadAtGate: int,
    // 人が自分の設定で、聞かずにマージすると決めている(いまの実装は使わず、いつも人に聞く。merge_permit.qnt)
    auto: bool,
    // マージしてよいかを聞いた head と、よいと答えた head
    askedHead: int,
    approvedHead: int,
    // 人かリードがワークフローをやめた
    stopped: bool,
    reply: Reply,
    // GitHub に送って、まだ届いても消えてもいないマージの頼みの数と、その頼みが指す head。
    // 本体からは見えないので、本体の動きの条件には使わない
    inflight: int,
    requestHead: int,
    // 本体の頼みで GitHub のマージが起きた回数と、マージした head
    merges: int,
    mergedHead: int,
    // PR がマージ済みか(手でマージされたものも含む)と、手でマージされたか
    prMerged: bool,
    byHand: bool,
    // やめたあとに、本体がマージを頼んだ
    requestedAfterStop: bool,
    crashes: int,
  }

  var s: State

  pure def runsInDaemon(k: Kind): bool = match k {
    | Interactive => false
    | _ => true
  }

  // checks とレビューの結果が、どちらも head h で通ったものか
  pure def resultsOk(x: State, h: int): bool =
    Set(1, REVIEW_STEP).forall(i => x.stage.get(i) == Done and x.passed.get(i) and x.passedAt.get(i) == h)

  // 不変条件:段は順に進む。始めた段より前の段は、全部終わっている
  val inv_order = STEPS.forall(i =>
    s.stage.get(i) != NotStarted implies STEPS.forall(j => j < i implies s.stage.get(j) == Done))
  // 不変条件:本体が落ちてマージの段を流し直しても、本体の頼みでマージが起きるのは1回だけ
  val inv_mergeOnce = s.merges <= 1
  // 不変条件:関門を通ったなら、checks・レビュー・CI は、どれもその head で通っている(前の head の結果では通らない)
  val inv_gateSameHead = s.gatedHead != -1 implies and {
    s.gatedHead == s.prHeadAtGate,
    resultsOk(s, s.gatedHead),
    s.ci.get(s.gatedHead) == Green,
  }
  // 不変条件:本体の頼みでマージされたのは、関門を通り、人がよいと答えた(か、聞かないと決めてある)head
  val inv_mergeAfterGate = s.merges > 0 implies and {
    s.mergedHead == s.gatedHead,
    s.auto or s.approvedHead == s.mergedHead,
  }
  // 不変条件:やめたあとに、マージが動き出さない(頼まない。本体の子として動く段も、立て直しで起きてこない)。
  // やめる前に頼んだものの返事を、本体が落ちて聞けなかったときだけは、やめたあとにマージが届きうる
  val inv_noMergeAfterStop = and {
    not(s.requestedAfterStop),
    s.stopped implies and {
      s.reply != Waiting,
      STEPS.forall(i => runsInDaemon(KIND.get(i)) implies not(s.alive.get(i))),
    },
  }
  // 不変条件:本体と PTY の持ち手が動いているとき、始めた段の実行は生きている
  // (どの段も、立て直したあとに止まったまま残らない。やめたワークフローは除く)
  val inv_noStuckStep = (s.daemonUp and s.holderUp and not(s.stopped)) implies
    STEPS.forall(i => s.stage.get(i) == Running implies s.alive.get(i))
  // 不変条件:resume で立て直したセッションも、最初の起動と同じ設定で動く
  val inv_resumeKeepsSettings =
    (s.holderUp and s.stage.get(0) == Running and s.alive.get(0)) implies s.sessionSettingsOk

  val inv = and {
    inv_order,
    inv_mergeOnce,
    inv_gateSameHead,
    inv_mergeAfterGate,
    inv_noMergeAfterStop,
    inv_noStuckStep,
    inv_resumeKeepsSettings,
  }

  action initWith(auto: bool): bool = s' = {
    stage: STEPS.mapBy(_ => NotStarted),
    alive: STEPS.mapBy(_ => false),
    daemonUp: true,
    holderUp: true,
    sessionSettingsOk: true,
    passed: STEPS.mapBy(_ => false),
    prHead: 0,
    passedAt: STEPS.mapBy(_ => -1),
    ci: HEADS.mapBy(_ => Pending),
    gatedHead: -1,
    prHeadAtGate: -1,
    auto: auto,
    askedHead: -1,
    approvedHead: -1,
    stopped: false,
    reply: NoRequest,
    inflight: 0,
    requestHead: -1,
    merges: 0,
    mergedHead: -1,
    prMerged: false,
    byHand: false,
    requestedAfterStop: false,
    crashes: 0,
  }

  action init = {
    nondet auto = Set(true, false).oneOf()
    initWith(auto)
  }

  // 関門が見るもの:checks・レビュー・CI が、どれも今の head で通っている
  def gateOk: bool = resultsOk(s, s.prHead) and s.ci.get(s.prHead) == Green

  // 本体がワークフローを進められる
  def going: bool = s.daemonUp and not(s.stopped)

  def canStart(i: int): bool = and {
    going,
    s.stage.get(i) == NotStarted,
    STEPS.forall(j => j < i implies s.stage.get(j) == Done),
    KIND.get(i) == Interactive implies s.holderUp,
    // 関門に落ちたまま、マージの段に進まない(手でマージされていれば、そう記録して終わるために進む)
    i == MERGE_STEP implies (s.passed.get(GATE_STEP) or s.prMerged),
  }

  action start(i: int): bool = all {
    canStart(i),
    s' = {
      ...s,
      stage: s.stage.set(i, Running),
      alive: s.alive.set(i, true),
      // 段は、始めたときの head を取り出して動く
      passedAt: s.passedAt.set(i, s.prHead),
    },
  }

  // 段を終える。checks・レビュー・関門は、通ったか(ok)も記録する。どの head で通ったかは、始めたときの head。
  // 関門は、待つあいだに head が動いていれば通らず、CI を待つだけのうちは落ちもしない。マージの段は、マージ済みなのを
  // 見て終わる(手でマージされたら、人の答えを待たずに終わる)
  def canFinish(i: int, ok: bool): bool = and {
    going,
    (s.stage.get(i) == Running and s.alive.get(i)) or (i == MERGE_STEP and s.stage.get(i) == Asking),
    (i == GATE_STEP and ok) implies (s.prMerged or (gateOk and s.passedAt.get(i) == s.prHead)),
    (i == GATE_STEP and not(ok)) implies or {
      s.ci.get(s.prHead) == Red,
      s.passedAt.get(i) != s.prHead,
      not(resultsOk(s, s.prHead)),
    },
    i == MERGE_STEP implies (s.prMerged and s.reply != Waiting),
  }

  action finish(i: int, ok: bool): bool = all {
    canFinish(i, ok),
    s' = {
      ...s,
      stage: s.stage.set(i, Done),
      alive: s.alive.set(i, false),
      passed: s.passed.set(i, ok or i == 0 or i == MERGE_STEP),
      gatedHead: if (i == GATE_STEP and ok and not(s.prMerged)) s.passedAt.get(i) else s.gatedHead,
      prHeadAtGate: if (i == GATE_STEP and ok and not(s.prMerged)) s.prHead else s.prHeadAtGate,
      reply: if (i == MERGE_STEP) NoRequest else s.reply,
    },
  }

  // レビューの答えに重い指摘があり、リードの判定を待つ。答えは記録してあるので、実行は要らない
  action answered: bool = all {
    going,
    s.stage.get(REVIEW_STEP) == Running,
    s.alive.get(REVIEW_STEP),
    s' = { ...s, stage: s.stage.set(REVIEW_STEP, Judging), alive: s.alive.set(REVIEW_STEP, false) },
  }

  // リードが判定する。採用した重い指摘が無ければ通る(ok)。どの head で通ったかは、レビューを始めたときの head
  action judge(ok: bool): bool = all {
    going,
    s.stage.get(REVIEW_STEP) == Judging,
    s' = { ...s, stage: s.stage.set(REVIEW_STEP, Done), passed: s.passed.set(REVIEW_STEP, ok) },
  }

  // 通らなかった段を、人がこのまま進めると決める。効くのは、人が見た結果の head だけ(そのあとに head が動いていたら
  // 受けない)
  def canProceed(i: int): bool = and {
    going,
    Set(1, REVIEW_STEP).contains(i),
    s.stage.get(i) == Done,
    not(s.passed.get(i)),
    s.passedAt.get(i) == s.prHead,
  }

  action proceed(i: int): bool = all {
    canProceed(i),
    s' = { ...s, passed: s.passed.set(i, true) },
  }

  // GitHub の CI が、今の head について終わる
  action ciEnds(ok: bool): bool = all {
    s.ci.get(s.prHead) == Pending,
    s' = { ...s, ci: s.ci.set(s.prHead, if (ok) Green else Red) },
  }

  // マージしてよいかを人に聞き、答えを待つ。前の頼みが届いたか分からないときは、聞かずにマージする設定でも、
  // 頼み直す前に聞く
  action askMerge: bool = all {
    going,
    s.stage.get(MERGE_STEP) == Running,
    s.alive.get(MERGE_STEP),
    not(s.prMerged),
    or {
      s.reply == Unknown,
      s.reply == NoRequest and not(s.auto) and s.approvedHead != s.gatedHead,
    },
    s' = {
      ...s,
      stage: s.stage.set(MERGE_STEP, Asking),
      alive: s.alive.set(MERGE_STEP, false),
      askedHead: s.gatedHead,
    },
  }

  // 人が、head h についての質問に、よいと答える。答えは h に結び付け、今聞いている質問への答えでなければ受けない。
  // 段は、はじめから流し直す(待つあいだに head が動いたかもしれない)
  def canApprove(h: int): bool = going and s.stage.get(MERGE_STEP) == Asking and s.askedHead == h

  action approve(h: int): bool = all {
    canApprove(h),
    // 置いている仮定:返事を聞けなかった頼みは、人が答えるまでに、届くか消えるかが決まっている
    s.inflight == 0,
    s' = {
      ...s,
      stage: s.stage.set(MERGE_STEP, Running),
      alive: s.alive.set(MERGE_STEP, true),
      approvedHead: h,
      reply: NoRequest,
    },
  }

  // マージを GitHub に頼む。直前に、もうマージされていないか・前の頼みの結果が分かっているか・関門を通った head のままかを見る。
  // やめるのと、頼むのは、同じ鍵の中でする(やめたあとに頼まない)
  def canRequest: bool = and {
    going,
    s.stage.get(MERGE_STEP) == Running,
    s.alive.get(MERGE_STEP),
    not(s.prMerged),
    s.reply == NoRequest,
    s.gatedHead == s.prHead,
    s.auto or s.approvedHead == s.gatedHead,
  }

  action requestMerge: bool = all {
    canRequest,
    s' = {
      ...s,
      reply: Waiting,
      inflight: s.inflight + 1,
      requestHead: s.gatedHead,
      requestedAfterStop: s.requestedAfterStop or s.stopped,
    },
  }

  // 返事を聞いた本体の記録。待っていなければ(本体が落ちていれば)、返事は届かない
  def heard: Reply = if (s.reply == Waiting) NoRequest else s.reply

  // 頼みが GitHub に届く(本体が落ちたあとに届くこともある)。GitHub は、指した head が今の head でないものと、
  // 手でマージ済みのものを断る。本体の頼みどうしの重なりは、GitHub に頼らずに本体が防ぐので、ここでは断らない
  action requestLands: bool = all {
    s.inflight > 0,
    if (s.requestHead == s.prHead and not(s.byHand))
      s' = {
        ...s,
        reply: heard,
        inflight: s.inflight - 1,
        merges: s.merges + 1,
        prMerged: true,
        mergedHead: s.requestHead,
      }
    else
      s' = { ...s, reply: heard, inflight: s.inflight - 1 },
  }

  // 頼みが届かずに消える(本体と一緒に落ちた、ネットワークが切れた)
  action requestLost: bool = all {
    s.inflight > 0,
    s' = { ...s, reply: heard, inflight: s.inflight - 1 },
  }

  // 人やリードが、GitHub の画面などから手でマージする
  action mergeByHand: bool = all {
    not(s.prMerged),
    s' = { ...s, prMerged: true, byHand: true },
  }

  // やめる。マージを頼んで返事を待っているあいだは断る(返事を聞いてからやめる)
  def canStop: bool = going and s.reply != Waiting

  action stop: bool = all {
    canStop,
    s' = {
      ...s,
      stopped: true,
      alive: STEPS.mapBy(i => if (runsInDaemon(KIND.get(i))) false else s.alive.get(i)),
    },
  }

  // 通らなかった段や、前の head の結果があれば、実装の段からやり直す
  action rework: bool = all {
    going,
    not(s.prMerged),
    s.reply == NoRequest,
    Set(1, REVIEW_STEP, GATE_STEP).exists(i =>
      s.stage.get(i) == Done and (not(s.passed.get(i)) or s.passedAt.get(i) != s.prHead)),
    s' = {
      ...s,
      stage: STEPS.mapBy(_ => NotStarted),
      alive: STEPS.mapBy(_ => false),
      passed: STEPS.mapBy(_ => false),
      passedAt: STEPS.mapBy(_ => -1),
      gatedHead: -1,
      prHeadAtGate: -1,
    },
  }

  // PR に新しいコミットが push され、head が進む(リードや人が、段の外で push することもある)
  action pushHead: bool = all {
    not(s.prMerged),
    s.prHead < MAX_HEADS,
    s' = { ...s, prHead: s.prHead + 1 },
  }

  // 本体が落ちる。本体の子として動いていた段(スクリプト・非対話・見張り)の実行も止まる。
  // PTY の持ち手の中の対話のセッションは生き残る。GitHub に送った頼みは、届くことも消えることもある
  action daemonCrash: bool = all {
    s.daemonUp,
    s.crashes < MAX_CRASHES,
    s' = {
      ...s,
      alive: STEPS.mapBy(i =>
        if (s.stage.get(i) == Running and runsInDaemon(KIND.get(i))) false else s.alive.get(i)),
      daemonUp: false,
      reply: if (s.reply == Waiting) Unknown else s.reply,
      crashes: s.crashes + 1,
    },
  }

  // PTY の持ち手が落ちる。対話のセッションが止まる
  action holderCrash: bool = all {
    s.holderUp,
    s.crashes < MAX_CRASHES,
    s' = {
      ...s,
      alive: STEPS.mapBy(i =>
        if (s.stage.get(i) == Running and KIND.get(i) == Interactive) false else s.alive.get(i)),
      holderUp: false,
      sessionSettingsOk: false,
      crashes: s.crashes + 1,
    },
  }

  // 本体が立ち上がり直す。始まりだけ残った段を、種類ごとに続ける:
  //   スクリプト・非対話・見張りの段は流し直す(スクリプトは流し直しても同じ結果になるように作る)
  //   対話の段は、PTY の持ち手が生きていればつなぎ直す。落ちていれば、持ち手を立て直し、
  //   最初の起動と同じ設定を記録から組み直して resume する
  // やめたワークフローの段は、続けない(対話のセッションは、段と関わりなく持ち手の中で生きている)
  action daemonRestart: bool = all {
    not(s.daemonUp),
    s' = {
      ...s,
      alive: STEPS.mapBy(i =>
        if (s.stage.get(i) == Running and not(s.stopped)) true else s.alive.get(i)),
      daemonUp: true,
      holderUp: true,
      sessionSettingsOk: if (s.holderUp) s.sessionSettingsOk else true,
    },
  }

  // 本体は動いたまま、PTY の持ち手だけを立て直して resume する
  action holderRestart: bool = all {
    s.daemonUp,
    not(s.holderUp),
    s' = {
      ...s,
      alive: STEPS.mapBy(i =>
        if (s.stage.get(i) == Running and KIND.get(i) == Interactive) true else s.alive.get(i)),
      holderUp: true,
      sessionSettingsOk: true,
    },
  }

  action keep: bool = s' = s

  // 起こりうることを全部並べる。乱択では、割り込み(落ちる・やめる・手でマージする・通らない・head が進む)が
  // 多いとマージまで届かず、不変条件が何も確かめないまま通るので、割り込みはまれにだけ選ぶ(選ばれないものは無い)
  action step = {
    nondet dice = 1.to(12).oneOf()
    any {
      {
        nondet i = STEPS.filter(i => canStart(i)).oneOf()
        start(i)
      },
      {
        nondet i = STEPS.filter(i => canFinish(i, dice > 1)).oneOf()
        finish(i, dice > 1)
      },
      judge(dice > 1),
      ciEnds(dice > 1),
      askMerge,
      {
        nondet h = HEADS.oneOf()
        approve(h)
      },
      requestMerge,
      requestLands,
      daemonRestart,
      holderRestart,
      rework,
      all { dice == 1, answered },
      all { dice == 2, proceed(1) },
      all { dice == 3, proceed(REVIEW_STEP) },
      all { dice == 4, pushHead },
      all { dice <= 5, requestLost },
      all { dice == 6, mergeByHand },
      all { dice == 7, stop },
      all { dice == 8, daemonCrash },
      all { dice == 9, holderCrash },
      keep,
    }
  }

  // ---- 筋書き ----

  // マージの段を始めたところまで(聞かずにマージするか、を選ぶ)
  run toMerge(auto: bool): bool =
    initWith(auto)
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2)).then(finish(2, true))
      .then(start(3)).then(ciEnds(true)).then(finish(3, true))
      .then(start(4))

  // マージが起きた直後、終わりを記録する前に本体が落ちる。
  // 立て直してマージの段を流し直しても、もう頼まず、マージは1回だけ
  run mergeThenCrashTest =
    toMerge(true)
      .then(requestMerge)
      .then(requestLands)
      .then(daemonCrash)
      .then(daemonRestart)
      .then(all { assert(not(canRequest)), keep })
      .then(finish(4, true))
      .then(all { assert(s.merges == 1 and inv), keep })

  // 頼みを送ったまま本体が落ち、立て直したあとに届く。届いたか分からないうちは、次を頼まない
  run requestOutlivesTheDaemonTest =
    toMerge(true)
      .then(requestMerge)
      .then(daemonCrash)
      .then(daemonRestart)
      .then(all { assert(not(canRequest)), keep })
      .then(requestLands)
      .then(all { assert(not(canRequest)), keep })
      .then(finish(4, true))
      .then(all { assert(s.merges == 1 and inv), keep })

  // 頼みが届かずに消えても、本体には分からない。聞かずにマージする設定でも、人に聞いてから頼み直す
  run lostRequestIsSentAgainAfterAskingTest =
    toMerge(true)
      .then(requestMerge)
      .then(daemonCrash)
      .then(requestLost)
      .then(daemonRestart)
      .then(all { assert(not(canRequest)), keep })
      .then(askMerge)
      .then(approve(0))
      .then(requestMerge)
      .then(requestLands)
      .then(finish(4, true))
      .then(all { assert(s.merges == 1 and inv), keep })

  // 既定では、人がよいと答えるまで頼まない。待つあいだに本体が落ちても、待ち続ける
  run mergeWaitsForTheHumanTest =
    toMerge(false)
      .then(all { assert(not(canRequest)), keep })
      .then(askMerge)
      .then(daemonCrash)
      .then(daemonRestart)
      .then(all { assert(not(canRequest)), keep })
      .then(approve(0))
      .then(requestMerge)
      .then(requestLands)
      .then(finish(4, true))
      .then(all { assert(s.merges == 1 and s.approvedHead == s.mergedHead and inv), keep })

  // 聞いているあいだに head が進んだら、よいと答えられても、進んだ head はマージしない
  run approvalIsForOneHeadTest =
    toMerge(false)
      .then(askMerge)
      .then(pushHead)
      .then(approve(0))
      .then(all { assert(not(canRequest)), keep })
      .then(rework)
      .then(all { assert(s.gatedHead == -1 and s.merges == 0 and inv), keep })

  // 前の head についての答えが、次の head について聞いているときに遅れて届いても、受けない
  run lateApprovalIsRefusedTest =
    toMerge(false)
      .then(askMerge)
      .then(pushHead)
      .then(approve(0))
      .then(rework)
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2)).then(finish(2, true))
      .then(start(3)).then(ciEnds(true)).then(finish(3, true))
      .then(start(4))
      .then(askMerge)
      .then(all { assert(not(canApprove(0)) and canApprove(1) and inv), keep })

  // 頼んだあとに head が進んだら、GitHub が断る(関門を通った head を指して頼むので)
  run headMovesUnderTheRequestTest =
    toMerge(true)
      .then(requestMerge)
      .then(pushHead)
      .then(requestLands)
      .then(all { assert(s.merges == 0 and not(s.prMerged) and inv), keep })
      .then(rework)

  // 答えを待つあいだにやめたら、遅れて答えが届いても、本体を立て直しても、マージは動き出さない
  run stopWhileAskingTest =
    toMerge(false)
      .then(askMerge)
      .then(stop)
      .then(all { assert(not(canApprove(0))), keep })
      .then(daemonCrash)
      .then(daemonRestart)
      .then(all { assert(not(canRequest)), keep })
      .then(all { assert(s.merges == 0 and not(s.alive.get(4)) and inv), keep })

  // マージの段を動かしているときにやめたら、本体を立て直しても、段は起きてこない
  run stoppedMergeStaysDownTest =
    toMerge(true)
      .then(stop)
      .then(daemonCrash)
      .then(daemonRestart)
      .then(all { assert(not(s.alive.get(4)) and not(canRequest) and inv), keep })

  // 頼んでいるあいだはやめられない。結果が出れば、やめられる
  run stopWaitsForTheRequestTest =
    toMerge(true)
      .then(requestMerge)
      .then(all { assert(not(canStop)), keep })
      .then(requestLands)
      .then(stop)
      .then(all { assert(s.merges == 1 and inv), keep })

  // 答えを待つあいだに手でマージされたら、答えを待たず、頼まずに終わる
  run mergedByHandTest =
    toMerge(false)
      .then(askMerge)
      .then(mergeByHand)
      .then(finish(4, true))
      .then(all { assert(s.merges == 0 and s.stage.get(4) == Done and inv), keep })

  // CI を待つあいだに本体が落ちても、立て直したあと待ち続け、通ってから進む
  run gateWaitsAcrossRestartTest =
    initWith(true)
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2)).then(finish(2, true))
      .then(start(3))
      .then(all { assert(not(canFinish(3, true)) and not(canFinish(3, false))), keep })
      .then(daemonCrash)
      .then(daemonRestart)
      .then(all { assert(s.alive.get(3)), keep })
      .then(ciEnds(true))
      .then(finish(3, true))
      .then(all { assert(s.gatedHead == 0 and inv), keep })

  // CI が落ちたら関門を通らず、実装の段からやり直す
  run redCiBlocksGateTest =
    initWith(true)
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2)).then(finish(2, true))
      .then(start(3)).then(ciEnds(false))
      .then(all { assert(not(canFinish(3, true))), keep })
      .then(finish(3, false))
      .then(all { assert(not(canStart(4))), keep })
      .then(rework)

  // レビューの途中で本体が落ちても、立て直したあとレビューは流し直されて終わる
  run reviewSurvivesDaemonRestartTest =
    initWith(false)
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2))
      .then(daemonCrash)
      .then(all { assert(not(s.alive.get(2))), keep })
      .then(daemonRestart)
      .then(all { assert(s.alive.get(2) and inv), keep })
      .then(finish(2, true))

  // レビューの答えが返ったあと、判定を待つあいだに本体が落ちても、流し直さずに判定を待ち続ける。
  // 判定で通ったのは、レビューを始めたときの head
  run judgingSurvivesDaemonRestartTest =
    initWith(false)
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2)).then(answered)
      .then(daemonCrash)
      .then(daemonRestart)
      .then(all { assert(s.stage.get(2) == Judging and not(s.alive.get(2)) and inv), keep })
      .then(pushHead)
      .then(judge(true))
      .then(all { assert(s.passedAt.get(2) == 0 and not(gateOk)), keep })

  // checks とレビューが通ったあとに head が進んだら、進んだ head の CI が通っても関門を通らず、やり直す
  run newHeadBlocksGateTest =
    initWith(true)
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, true))
      .then(start(2)).then(finish(2, true))
      .then(start(3))
      .then(pushHead)
      .then(ciEnds(true))
      .then(all { assert(not(canFinish(3, true))), keep })
      .then(rework)
      .then(all { assert(s.stage.get(0) == NotStarted and inv), keep })

  // checks の途中で head が進んだら、終わっても前の head の結果として扱い、関門を通らない
  run pushDuringChecksTest =
    initWith(true)
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(pushHead).then(finish(1, true))
      .then(start(2)).then(finish(2, true))
      .then(start(3)).then(ciEnds(true))
      .then(all { assert(s.passedAt.get(1) == 0 and s.prHead == 1), keep })
      .then(all { assert(not(canFinish(3, true))), keep })

  // 落ちたのを人が見たあとに head が進んだら、このまま進めるとは決められない(だれも見ていない head なので)
  run proceedAfterPushIsRefusedTest =
    initWith(true)
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, false))
      .then(all { assert(canProceed(1)), keep })
      .then(pushHead)
      .then(all { assert(not(canProceed(1))), keep })

  // checks が通らなければ関門を通れない。人がこのまま進めると決めれば通れるが、効くのはその head だけ
  run proceedIsForOneHeadTest =
    initWith(true)
      .then(start(0)).then(finish(0, true))
      .then(start(1)).then(finish(1, false))
      .then(start(2)).then(finish(2, true))
      .then(ciEnds(true))
      .then(all { assert(not(gateOk)), keep })
      .then(proceed(1))
      .then(all { assert(gateOk), keep })
      .then(pushHead)
      .then(ciEnds(true))
      .then(all { assert(not(gateOk)), keep })
      .then(rework)

  // 実装の途中で PTY の持ち手が落ちても、立て直すと最初の起動と同じ設定で続く
  run holderCrashResumesWithSettingsTest =
    initWith(false)
      .then(start(0))
      .then(holderCrash)
      .then(all { assert(not(s.sessionSettingsOk)), keep })
      .then(holderRestart)
      .then(all { assert(s.sessionSettingsOk and s.alive.get(0) and inv), keep })

  // 実装の途中で本体が落ちても、対話のセッションは PTY の持ち手の中で生き残る
  run interactiveSurvivesDaemonCrashTest =
    initWith(false)
      .then(start(0))
      .then(daemonCrash)
      .then(all { assert(s.alive.get(0)), keep })
      .then(daemonRestart)
      .then(finish(0, true))
}
