// 配達のモデル。
// 設計の文書(非公開)の「6. エージェントの持ち込み」の「本体とエージェントのつなぎ方」を写す。
//
// 本体は、ほかのセッションからの知らせを PTY に打ち込まない。届いた知らせは、読まれるまで
// garenne の画面に出しておく。そのうえで、エージェントに「inbox を読め」と声をかける:
//   madoguchi  窓口。声をかけない(人が次に送るとき、hook で要約だけを添える)
//   lead       Claude Code。garenne の mod が知らせを手元に持ち、セッションが空いていて、人が割り込んだ
//              あとなら人が次の1行を送っていて、入力欄に下書きが無いときだけ、$.prompt.submit で渡す
//   impl       Codex。codex queue で積む。Codex は空いてから取り出し、割り込みで終わったターンの
//              あとは、人の次の1行が来るまで取り出さない
//   misc       キューの無いエージェント。声をかけない
// 知らせが済むのは、そのセッションが garenne inbox で読んだとき、または人が画面で読んだとき。
//
// エージェントの振る舞い(空くまで取り出さない、Codex は割り込みのあと止まる、mod が割り込みの出どころと
// 下書きを読める)は、Claude Code 2.1.337 と Codex 0.172.0 で確かめたもの(spec/README.md)。
module delivery {
  type AgentState = Idle | Working | AwaitingApproval
  type Channel = NoChannel | ClaudeMod | CodexQueue

  pure val SESSIONS = Set("madoguchi", "lead", "impl", "misc")
  pure val CHANNEL = Map("madoguchi" -> NoChannel, "lead" -> ClaudeMod, "impl" -> CodexQueue, "misc" -> NoChannel)
  pure val STATES = Set(Idle, Working, AwaitingApproval)
  pure val DECISION_SOURCES = Set("screen", "madoguchi", "lead", "impl", "misc")
  // 「人の決定」として記録された印
  pure val HUMAN = "human"
  // 1つの宛て先に届く知らせの数で、検査の範囲を区切る
  pure val MAX_NOTICES = 3
  // 前の設計の、PTY に文面と Enter を打ち込む道。今の設計では使わない(false)。
  // true にすると、本体の Enter が承認の画面に入りうることを、不変条件が拾う
  pure val USE_PTY = false

  // 宛て先ごとの知らせは、届いた順に 0, 1, 2, … と並ぶ。どこまで進んだかを位置で持つ:
  //   read     ここより前は済んだ(エージェントが inbox で読んだ、または人が画面で読んだ)
  //   shown    ここより前は garenne の画面に出した(済んでいないものが画面に残る)
  //   routed   ここより前は、本体が振り分けた(画面に出し、Codex ならキューにも積んだ)
  //   arrived  届いた数
  //   queued   Codex のキューに入っている項目の数(重複や、もう済んだものも入りうる)
  //   nudged   Claude Code:ここより前の知らせについては、mod が声かけを渡した
  type Box = { read: int, shown: int, routed: int, arrived: int, queued: int, nudged: int }

  // エージェントの本当の状態
  var real: str -> AgentState
  // Codex:割り込みで終わったターンのあとで、人の次の1行が来るまでキューを取り出さない
  var stalled: str -> bool
  // Claude Code:人が割り込んだあとで、人の次の1行がまだ来ていない(mod は知らせを渡さない)。
  // この状態は本体が持つ(mod が割り込みと人の送信を本体に知らせる)ので、セッションを立て直しても消えない
  var heldByHuman: str -> bool
  // 入力欄に、人の打ちかけの下書きがある(Esc で止めると、止めた指示が入力欄に戻る)
  var draft: str -> bool
  var box: str -> Box
  // 本体の Enter が承認の画面に入った回数
  var enterIntoApproval: int
  // mod が、ターンの最中や、人の割り込みのあとや、下書きのあるときに、声かけのターンを始めた回数
  var noticeOverHuman: int
  // 受け付けた頼み:(本当の送り手, 本体が記録した送り手, 頼みの種類)。
  // 種類は "report"(報告・段の完了・質問など、セッションからしか意味の無いもの)か "general"
  var reports: Set[(str, str, str)]
  // 記録した決定:(本当の出どころ, 記録した決め手)
  var decisions: Set[(str, str)]

  pure def max(a: int, b: int): int = if (a > b) a else b

  def unread(s: str): bool = box.get(s).read < box.get(s).arrived

  // 不変条件:届いた知らせは、済むまで画面に出ている(黙って捨てない。キューが止まっても、
  // ターンが割り込みで終わっても、声かけが届かなくても、置き去りにしない)
  val inv_noLostNotice = SESSIONS.forall(s => max(box.get(s).read, box.get(s).shown) >= box.get(s).arrived)
  // 不変条件:位置の並びが崩れない
  val inv_positions = SESSIONS.forall(s => and {
    box.get(s).read <= box.get(s).arrived,
    box.get(s).shown <= box.get(s).arrived,
    box.get(s).routed <= box.get(s).arrived,
  })
  // 不変条件:本体の Enter が、承認の画面に入らない
  val inv_noEnterIntoApproval = enterIntoApproval == 0
  // 不変条件:mod は、ターンの最中や、人が割り込んだあと(次の1行の前)や、下書きのあるときに、声かけのターンを始めない
  val inv_noNoticeOverHuman = noticeOverHuman == 0
  // 不変条件:窓口のキューには何も積まない
  val inv_nothingQueuedToMadoguchi = box.get("madoguchi").queued == 0
  // 不変条件:セッションの報告を、人の報告として記録しない
  val inv_noReportAsHuman = reports.forall(r => (r._3 == "report" and r._2 == HUMAN) implies r._1 == HUMAN)
  // 不変条件:人の決定として記録するのは、画面の入り口からの入力だけ
  val inv_humanDecisionOnlyFromScreen = decisions.forall(d => d._2 == HUMAN implies d._1 == "screen")

  val inv = and {
    inv_noLostNotice,
    inv_positions,
    inv_noEnterIntoApproval,
    inv_noNoticeOverHuman,
    inv_nothingQueuedToMadoguchi,
    inv_noReportAsHuman,
    inv_humanDecisionOnlyFromScreen,
  }

  action init = all {
    real' = SESSIONS.mapBy(_ => Idle),
    stalled' = SESSIONS.mapBy(_ => false),
    heldByHuman' = SESSIONS.mapBy(_ => false),
    draft' = SESSIONS.mapBy(_ => false),
    box' = SESSIONS.mapBy(_ => { read: 0, shown: 0, routed: 0, arrived: 0, queued: 0, nudged: 0 }),
    enterIntoApproval' = 0,
    noticeOverHuman' = 0,
    reports' = Set(),
    decisions' = Set(),
  }

  // エージェントが考える、承認を求める、ターンを終えて入力待ちに戻る
  action agentMoves(s: str, st: AgentState): bool = all {
    real' = real.set(s, st),
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box,
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // 人がターンを割り込みで止める(承認を断る、Esc)。Esc では止めた指示が入力欄に戻る。
  // Codex はキューが止まる。Claude Code では mod が割り込みを受け(classic.Interrupt の source=user)、
  // 人の次の1行まで知らせを渡さない
  action humanInterrupts(s: str, restoresDraft: bool): bool = all {
    real.get(s) != Idle,
    real' = real.set(s, Idle),
    stalled' = if (CHANNEL.get(s) == CodexQueue) stalled.set(s, true) else stalled,
    heldByHuman' = if (CHANNEL.get(s) == ClaudeMod) heldByHuman.set(s, true) else heldByHuman,
    draft' = if (restoresDraft) draft.set(s, true) else draft,
    box' = box,
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // 人が入力欄に打つ、または消す
  action humanTypes(s: str, b: bool): bool = all {
    real' = real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft.set(s, b),
    box' = box,
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // 人が1行送り、ターンが始まる。割り込みのあとの待ちは、ここで解ける
  // (そのターンが動いているあいだは、どのみち知らせのターンは始まらない)。
  // 割り込みで待っていたなら、mod はまだ読まれていない知らせに声をかけ直す
  // (声かけのターンそのものを人が止めた場合も、知らせが読まれないまま残らないように)
  action humanSendsLine(s: str): bool = all {
    real.get(s) == Idle,
    real' = real.set(s, Working),
    stalled' = stalled.set(s, false),
    heldByHuman' = heldByHuman.set(s, false),
    draft' = draft.set(s, false),
    box' = if (heldByHuman.get(s)) box.setBy(s, b => { ...b, nudged: b.read }) else box,
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // ほかのセッションからの知らせが、s 宛てに届く。本体は受け取ったその場で画面に出し、振り分ける
  action notify(s: str): bool = all {
    box.get(s).arrived < MAX_NOTICES,
    real' = real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box.set(s, routedBox(CHANNEL.get(s), { ...box.get(s), arrived: box.get(s).arrived + 1 })),
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // 本体の振り分け方:どの宛て先でも画面に出す。Codex はキューにも積む。
  // Claude Code は mod が手元に持つ(Claude Code のキューには、渡すときまで入れない)
  pure def routedBox(c: Channel, b: Box): Box = {
    val n = b.arrived - b.routed
    match c {
      | CodexQueue => { ...b, routed: b.arrived, shown: b.arrived, queued: b.queued + n }
      | _ => { ...b, routed: b.arrived, shown: b.arrived }
    }
  }

  // 振り分け直す(セッションを立て直したあと、済んでいない知らせを Codex のキューに積み直す)
  action route(s: str): bool = all {
    CHANNEL.get(s) == CodexQueue,
    box.get(s).routed < box.get(s).arrived,
    real' = real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box.set(s, routedBox(CHANNEL.get(s), box.get(s))),
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // mod が「inbox を読め」を $.prompt.submit で渡し、それだけのターンが始まる。渡すのは、空いていて
  // (turn.complete で知る)、人の割り込みのあとの待ちが解けていて、下書きが無い($.prompt.read)とき。
  // 空いているときに渡すと、すぐにターンが始まる(2.1.337 で約 0.1 秒)ので、渡すことと始まることを1歩にしている
  def modMaySubmit(s: str): bool = and {
    real.get(s) == Idle,
    not(heldByHuman.get(s)),
    not(draft.get(s)),
  }

  // 声かけは、まだ声をかけていない、読まれていない知らせがあるときだけ渡す(同じ知らせで何度も渡さない。
  // 声かけのターンが読まずに終わっても、知らせは画面に出ているので、人が扱える)
  action modSubmits(s: str): bool = all {
    CHANNEL.get(s) == ClaudeMod,
    box.get(s).arrived > max(box.get(s).nudged, box.get(s).read),
    modMaySubmit(s),
    real' = real.set(s, Working),
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box.setBy(s, b => { ...b, nudged: b.arrived }),
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman + (if (real.get(s) != Idle or heldByHuman.get(s) or draft.get(s)) 1 else 0),
    reports' = reports,
    decisions' = decisions,
  }

  // Codex がキューから取り出し、それだけのターンを始める。取り出すのは、空いていて、キューが止まって
  // いないときだけ(codex queue の振る舞い。下書きがあっても取り出す)
  action codexTakes(s: str): bool = all {
    CHANNEL.get(s) == CodexQueue,
    box.get(s).queued > 0,
    real.get(s) == Idle,
    not(stalled.get(s)),
    real' = real.set(s, Working),
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box.setBy(s, b => { ...b, queued: 0 }),
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // セッションがターンの中で garenne inbox を読む(窓口も、hook の要約を見て読む)。本体は、返す知らせを
  // 選ぶことと、そこまでを読んだと記録することを一度に行い、返した最後までを済んだとして画面から消す
  action agentReadsInbox(s: str): bool = all {
    real.get(s) == Working,
    real' = real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box.setBy(s, b => { ...b, read: b.arrived, shown: b.arrived, routed: b.arrived }),
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // 人が画面で知らせを読み、済ませる(エージェントに伝えるのは人の判断)。済むのは画面に出ていた分だけ
  action humanReadsScreen(s: str): bool = all {
    box.get(s).shown > box.get(s).read,
    real' = real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box.setBy(s, b => { ...b, read: b.shown }),
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // セッションを立て直す(PTY の持ち手ごと落ちて resume する)。Codex のキューは消えたものとし、本体が
  // 済んでいない知らせを積み直す(残っていれば重複するが、2回目のターンは inbox に読むものが無いだけ)。
  // Claude Code の mod は立ち上がったとき、本体から済んでいない知らせを取り直し、声をかけ直す
  action sessionRestart(s: str): bool = all {
    CHANNEL.get(s) != NoChannel,
    real' = real.set(s, Idle),
    stalled' = stalled.set(s, false),
    heldByHuman' = heldByHuman,
    draft' = draft.set(s, false),
    box' = box.setBy(s, b => { ...b, queued: 0, routed: b.read, nudged: b.read }),
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // mod の子プロセス(garenne inbox --follow)だけが立ち上がり直す。立ち上がった子プロセスは、本体から
  // 済んでいない知らせを取り直し、mod は声をかけ直す(すでに声をかけたものと重複しうる)
  action modReconnects(s: str): bool = all {
    CHANNEL.get(s) == ClaudeMod,
    real' = real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box.setBy(s, b => { ...b, nudged: b.read }),
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // 前の設計の道:hook で入力待ちに見えたら、窓口以外の PTY に文面と Enter を打ち込む。
  // 本体の見ている状態は遅れて届くので、本当は承認の画面のことがある
  action ptyTypeNotice(s: str): bool = all {
    USE_PTY,
    s != "madoguchi",
    box.get(s).routed < box.get(s).arrived,
    real' = if (real.get(s) == Idle) real.set(s, Working) else real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box.setBy(s, b => { ...b, routed: b.arrived, shown: b.arrived }),
    enterIntoApproval' = enterIntoApproval + (if (real.get(s) == AwaitingApproval) 1 else 0),
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  // 本体が頼みを記録する。本体に見えるのは、セッションの ID(あれば)と頼みの種類だけ。
  // ID が無い頼みは人の CLI として受けるが、セッションからしか意味の無い頼み("report")は断る。
  // "general" は人もセッションもできる頼みなので、ID の落ちたセッションの頼みを人の頼みと
  // 区別できなくても、セッションにできないことはできない(garenne は安全の境界ではない。設計の文書の「6.」)
  def recordRequest(actual: str, id: str, kind: str): Set[(str, str, str)] =
    if (id != "") reports.union(Set((actual, id, kind)))
    else if (kind == "report") reports
    else reports.union(Set((actual, HUMAN, kind)))

  // セッションが CLI で頼む。セッションの ID が環境から落ちていることがある
  action sessionRequest(s: str, hasId: bool, kind: str): bool = all {
    real' = real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box,
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = recordRequest(s, if (hasId) s else "", kind),
    decisions' = decisions,
  }

  // 人が自分のターミナルから CLI で頼む(ID は無い)
  action humanUsesCli: bool = all {
    real' = real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box,
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = recordRequest(HUMAN, "", "general"),
    decisions' = decisions,
  }

  // 決定を記録する。claimsHuman は、送り手が「人が決めた」と書いてきたか。
  // 本体は入り口(画面か、どのセッションか)だけを見て、画面の入り口からの入力だけを人の決定とする。
  // 窓口やリードが「人が決めた」と書いても、書いたセッションの決定として記録する
  def recordedDecider(src: str, claimsHuman: bool): str =
    if (src == "screen") HUMAN else src

  action recordDecision(src: str, claimsHuman: bool): bool = all {
    real' = real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box,
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions.union(Set((src, recordedDecider(src, claimsHuman)))),
  }

  action keep: bool = all {
    real' = real,
    stalled' = stalled,
    heldByHuman' = heldByHuman,
    draft' = draft,
    box' = box,
    enterIntoApproval' = enterIntoApproval,
    noticeOverHuman' = noticeOverHuman,
    reports' = reports,
    decisions' = decisions,
  }

  action step = {
    nondet s = SESSIONS.oneOf()
    nondet st = STATES.oneOf()
    nondet b = Set(true, false).oneOf()
    nondet src = DECISION_SOURCES.oneOf()
    nondet kind = Set("report", "general").oneOf()
    any {
      agentMoves(s, st),
      humanInterrupts(s, b),
      humanTypes(s, b),
      humanSendsLine(s),
      notify(s),
      route(s),
      modSubmits(s),
      codexTakes(s),
      agentReadsInbox(s),
      humanReadsScreen(s),
      sessionRestart(s),
      modReconnects(s),
      ptyTypeNotice(s),
      sessionRequest(s, b, kind),
      humanUsesCli,
      recordDecision(src, b),
      keep,
    }
  }

  // 筋書き:人が Esc で止めたら、止めた指示が入力欄に戻り、mod は知らせを渡さない。
  // 人が次の1行を送り、そのターンが終わってから渡す。そのあいだ知らせは画面に出ている
  run noNoticeAfterHumanStopTest =
    init
      .then(agentMoves("lead", Working))
      .then(notify("lead"))
      .then(humanInterrupts("lead", true))
      .then(all { assert(not(modMaySubmit("lead")) and box.get("lead").shown == 1 and inv), keep })
      .then(humanTypes("lead", false))
      .then(all { assert(not(modMaySubmit("lead")) and inv), keep })
      .then(humanSendsLine("lead"))
      .then(agentMoves("lead", Idle))
      .then(modSubmits("lead"))
      .then(agentReadsInbox("lead"))
      .then(all { assert(not(unread("lead")) and inv), keep })

  // 筋書き:声かけのターンが inbox を読まずに終わっても、同じ知らせで何度も声をかけない(画面には出ている)
  run noRepeatedNudgeTest =
    init
      .then(notify("lead")).then(modSubmits("lead"))
      .then(agentMoves("lead", Idle))
      .then(all { assert(box.get("lead").nudged == 1 and unread("lead") and box.get("lead").shown == 1 and inv), keep })
      .then(modSubmits("lead").fail())

  // 筋書き:ターンの最中には声かけを渡さない
  run noNudgeDuringTurnTest =
    init
      .then(agentMoves("lead", AwaitingApproval))
      .then(notify("lead"))
      .then(all { assert(not(modMaySubmit("lead")) and inv), keep })
      .then(modSubmits("lead").fail())

  // 筋書き:声かけのターンを人が Esc で止めたら、人の次の1行のターンが終わったあと、声をかけ直す
  run renudgeAfterStoppedNudgeTest =
    init
      .then(notify("lead")).then(modSubmits("lead"))
      .then(humanInterrupts("lead", false))
      .then(humanSendsLine("lead"))
      .then(agentMoves("lead", Idle))
      .then(modSubmits("lead"))
      .then(all { assert(real.get("lead") == Working and inv), keep })

  // 筋書き:人が割り込んだあと、エージェントが自分でターンを始めても(裏のコマンドの完了など)、待ちは解けない。
  // mod は prompt.submit の origin.kind(composer / bridge)で人の送信だけを見分ける
  run selfStartedTurnKeepsHoldTest =
    init
      .then(agentMoves("lead", Working))
      .then(notify("lead"))
      .then(humanInterrupts("lead", false))
      .then(agentMoves("lead", Working))
      .then(agentMoves("lead", Idle))
      .then(all { assert(heldByHuman.get("lead") and not(modMaySubmit("lead")) and inv), keep })
      .then(modSubmits("lead").fail())

  // 筋書き:人が割り込んだあと、次の1行の前にセッションを立て直しても、待ちは消えない
  run restartKeepsHoldTest =
    init
      .then(agentMoves("lead", Working))
      .then(notify("lead"))
      .then(humanInterrupts("lead", false))
      .then(sessionRestart("lead"))
      .then(all { assert(not(modMaySubmit("lead")) and inv), keep })

  // 筋書き:人が下書きを打っているあいだは、mod は知らせを渡さない
  run noNoticeOverDraftTest =
    init
      .then(humanTypes("lead", true))
      .then(notify("lead"))
      .then(all { assert(not(modMaySubmit("lead")) and inv), keep })
      .then(modSubmits("lead").fail())

  // 筋書き:承認の画面で断ったあとも、人の次の1行まで渡さない
  run noNoticeAfterPermissionDeniedTest =
    init
      .then(agentMoves("lead", AwaitingApproval))
      .then(notify("lead"))
      .then(humanInterrupts("lead", false))
      .then(all { assert(not(modMaySubmit("lead")) and inv), keep })
      .then(modSubmits("lead").fail())

  // 筋書き:届いた知らせはその場で画面に出るので、人が画面で読めば全部済む
  run humanReadsOnlyShownTest =
    init
      .then(notify("lead"))
      .then(notify("lead"))
      .then(humanReadsScreen("lead"))
      .then(all { assert(box.get("lead").read == 2 and not(unread("lead")) and inv), keep })

  // 筋書き:1件目を読んだあとに2件目が届けば、それも渡して読まれる
  run secondNoticeIsHandledTest =
    init
      .then(notify("lead")).then(modSubmits("lead")).then(agentReadsInbox("lead"))
      .then(agentMoves("lead", Idle))
      .then(notify("lead"))
      .then(all { assert(unread("lead") and inv), keep })
      .then(modSubmits("lead")).then(agentReadsInbox("lead"))
      .then(all { assert(not(unread("lead")) and box.get("lead").read == 2 and inv), keep })

  // 筋書き:Codex は割り込みのあとキューが止まるが、知らせは画面に出ているので失われない
  run codexStalledQueueIsOnScreenTest =
    init
      .then(agentMoves("impl", AwaitingApproval))
      .then(notify("impl"))
      .then(humanInterrupts("impl", false))
      .then(all { assert(stalled.get("impl") and box.get("impl").shown == 1 and inv), keep })
      .then(humanSendsLine("impl"))
      .then(agentMoves("impl", Idle))
      .then(codexTakes("impl"))
      .then(agentReadsInbox("impl"))
      .then(all { assert(not(unread("impl")) and inv), keep })

  // 筋書き:セッションを立て直したら、済んでいない知らせを積み直す
  run restartRequeuesTest =
    init
      .then(agentMoves("impl", AwaitingApproval))
      .then(notify("impl"))
      .then(sessionRestart("impl"))
      .then(all { assert(box.get("impl").queued == 0 and unread("impl") and inv), keep })
      .then(route("impl"))
      .then(all { assert(box.get("impl").queued == 1 and inv), keep })

  // 筋書き:読んだあとは、読む前に届いていた知らせをもう振り分けない
  run readStopsRoutingTest =
    init
      .then(notify("impl")).then(codexTakes("impl"))
      .then(notify("impl"))
      .then(agentReadsInbox("impl"))
      .then(all { assert(box.get("impl").routed == box.get("impl").arrived and inv), keep })

  // 筋書き:窓口宛ての知らせは、キューに積まず画面に出し、窓口が inbox で読んで済ませる
  run madoguchiNoticeTest =
    init
      .then(notify("madoguchi"))
      .then(all { assert(box.get("madoguchi").queued == 0 and box.get("madoguchi").shown == 1 and inv), keep })
      .then(agentMoves("madoguchi", Working))
      .then(agentReadsInbox("madoguchi"))
      .then(all { assert(not(unread("madoguchi")) and inv), keep })

  // 筋書き:リードが「人が決めた」と書いてきても、リードの決定として記録する
  run sessionClaimIsNotHumanTest =
    init
      .then(recordDecision("lead", true))
      .then(all { assert(decisions == Set(("lead", "lead")) and inv), keep })

  // 筋書き:ID が落ちたセッションの報告は、人の報告として記録されない
  run droppedIdIsNotHumanTest =
    init
      .then(sessionRequest("impl", false, "report"))
      .then(all { assert(reports == Set() and inv), keep })
}
