// マージを、だれの許しで頼んでよいかのモデル。README の「ワークフロー」の `merge` の段から起こした。
//
// 人の言葉なしで頼んでよいのは、頼む直前に読み直した事実が、ふつうのマージの条件に全部そろっているときだけ(CI が全部緑・
// 直すと決めた重い指摘が 0 件・レビューがその head のもの・検査が通っている・守りのファイルを変えていない)。人が、CI が
// 無くても関門を通してよい・段をこのまま進める、と答えたことは、マージの許しに数えない。
//
// 事実は、いつでも変わりうる(push で head が動く・CI が流れ直す・レビューし直す)。質問を出したときと、答えたとき、頼むときで
// 違っていてよい。GitHub は、頼みの指す head から動いていれば断る。
module merge_permit {
  type Ci = Green | Red | Pending | NoCi | Unknown
  // 表の決まり(merge)。merge_other は、いつも「必ず人に聞く」とする
  type Level = Go | Tell | Ask
  // 聞いていること
  type Asking = Nothing | AskGate(int) | AskStep(int) | AskDesk(int) | AskHuman(int)

  pure val MAX_HEAD = 3

  var level: Level
  var tip: int
  // tip は、いまの head。下は、head ごとの事実
  var ci: int -> Ci
  var reviewed: int -> bool
  var checked: int -> bool
  var openFindings: int -> bool
  var guarded: int -> bool
  // 待つこと(task hold)が残っているか
  var held: bool
  // 許しを待つ質問に、人が文で口を出した(そのあと、マージしてよいとは言っていない)
  var spoken: bool
  // 人の答え:関門を通してよい・段を進めてよい(head ごと)
  var gateOk: Set[int]
  var stepOk: Set[int]
  // マージの許し(head ごと):人の・窓口の
  var humanOk: Set[int]
  var deskOk: Set[int]
  // 「マージしてよいか」と聞かれて、人がよいと答えた head(検査のためだけの記録)
  var saidYes: Set[int]
  var asking: Asking
  // 関門を通った head(無ければ 0)
  var passedGate: int
  // 頼む直前に読み直して、頼むと決めた head(無ければ 0)と、そのとき人の許しだったか
  var sending: int
  var byHuman: bool
  // そのとき、待つことが残っていたか
  var sentHeld: bool
  // そのとき、人が口を出したままだったか
  var sentSpoken: bool
  // マージされた head(無ければ 0)と、頼むと決めたときに条件がそろっていたか
  var merged: int
  var shown: bool
  var mergedByHuman: bool

  // ふつうのマージの条件が、全部そろっている
  def plain(h: int): bool = and {
    ci.get(h) == Green, reviewed.get(h), checked.get(h), not(openFindings.get(h)), not(guarded.get(h)),
  }
  // 関門が通す条件(人の答えで、欠けたものを通すことがある)
  def gatePasses(h: int): bool = and {
    ci.get(h) == Green or gateOk.contains(h),
    (reviewed.get(h) and checked.get(h) and not(openFindings.get(h))) or stepOk.contains(h),
  }

  action facts = all {
    ci' = ci, reviewed' = reviewed, checked' = checked, openFindings' = openFindings, guarded' = guarded,
  }
  action permits = all { spoken' = spoken, saidYes' = saidYes, gateOk' = gateOk, stepOk' = stepOk, humanOk' = humanOk, deskOk' = deskOk }
  action rest = all { level' = level, merged' = merged, shown' = shown, mergedByHuman' = mergedByHuman }
  action idle = all { sending' = sending, byHuman' = byHuman, sentHeld' = sentHeld, sentSpoken' = sentSpoken }

  action init = {
    nondet l = Set(Go, Tell, Ask).oneOf()
    initAt(l)
  }
  action initAt(l: Level): bool = all {
    level' = l, tip' = 1,
    ci' = Map(1 -> Unknown), reviewed' = Map(1 -> false), checked' = Map(1 -> false),
    openFindings' = Map(1 -> false), guarded' = Map(1 -> false),
    held' = false, gateOk' = Set(), stepOk' = Set(), humanOk' = Set(), deskOk' = Set(), saidYes' = Set(),
    asking' = Nothing, passedGate' = 0, sending' = 0, byHuman' = false, sentHeld' = false, sentSpoken' = false, spoken' = false,
    merged' = 0, shown' = false, mergedByHuman' = false,
  }

  // head が動く。前の head の結果は、新しい head のものではない。聞いていることは、前の head のことのまま残りうる
  action push(guards: bool): bool = all {
    merged == 0, tip < MAX_HEAD,
    tip' = tip + 1,
    ci' = ci.put(tip + 1, Unknown), reviewed' = reviewed.put(tip + 1, false),
    checked' = checked.put(tip + 1, false), openFindings' = openFindings.put(tip + 1, false),
    guarded' = guarded.put(tip + 1, guards),
    passedGate' = 0,
    held' = held, asking' = asking, permits, idle, rest,
  }

  action ciTurns(c: Ci): bool = all {
    ci' = ci.set(tip, c),
    reviewed' = reviewed, checked' = checked, openFindings' = openFindings, guarded' = guarded,
    tip' = tip, held' = held, asking' = asking, passedGate' = passedGate, permits, idle, rest,
  }

  // レビュー:見て、直すと決めた重い指摘があるか
  action review(open: bool): bool = all {
    reviewed' = reviewed.set(tip, true), openFindings' = openFindings.set(tip, open),
    ci' = ci, checked' = checked, guarded' = guarded,
    tip' = tip, held' = held, asking' = asking, passedGate' = passedGate, permits, idle, rest,
  }

  action check(ok: bool): bool = all {
    checked' = checked.set(tip, ok),
    ci' = ci, reviewed' = reviewed, openFindings' = openFindings, guarded' = guarded,
    tip' = tip, held' = held, asking' = asking, passedGate' = passedGate, permits, idle, rest,
  }

  action hold(on: bool): bool = all {
    held' = on, facts, tip' = tip, asking' = asking, passedGate' = passedGate, permits, idle, rest,
  }

  // 関門と段が、人に聞く
  action askGate = all {
    merged == 0, asking == Nothing, ci.get(tip) != Green,
    asking' = AskGate(tip), facts, tip' = tip, held' = held, passedGate' = passedGate, permits, idle, rest,
  }
  action askStep = all {
    merged == 0, asking == Nothing, not(checked.get(tip)) or openFindings.get(tip),
    asking' = AskStep(tip), facts, tip' = tip, held' = held, passedGate' = passedGate, permits, idle, rest,
  }

  action gate = all {
    merged == 0, passedGate == 0, asking == Nothing, gatePasses(tip),
    passedGate' = tip, facts, tip' = tip, held' = held, asking' = asking, permits, idle, rest,
  }

  // マージの段が、いまの事実から、だれに聞くかを決める
  action askMerge = all {
    merged == 0, sending == 0, asking == Nothing, passedGate == tip, not(humanOk.contains(tip)),
    // 聞かずに進めることにしてあるものは、待つことが残っているときだけ、人に聞く
    not(level == Go and plain(tip) and not(held) and not(spoken)),
    asking' = if (level == Tell and plain(tip) and not(spoken)) AskDesk(tip) else AskHuman(tip),
    facts, tip' = tip, held' = held, passedGate' = passedGate, permits, idle, rest,
  }

  // 答え。効くのは、聞いた head だけ。関門と段への答えは、マージの許しにならない
  action humanAnswers = all {
    asking != Nothing,
    asking' = Nothing,
    gateOk' = match asking { | AskGate(h) => gateOk.union(Set(h)) | _ => gateOk },
    stepOk' = match asking { | AskStep(h) => stepOk.union(Set(h)) | _ => stepOk },
    // 窓口に任せたものでも、人が決めたら、人の許し
    humanOk' = match asking {
      | AskHuman(h) => humanOk.union(Set(h))
      | AskDesk(h) => humanOk.union(Set(h))
      | _ => humanOk
    },
    saidYes' = match asking { | AskHuman(h) => saidYes.union(Set(h)) | AskDesk(h) => saidYes.union(Set(h)) | _ => saidYes },
    spoken' = match asking { | AskHuman(_) => false | AskDesk(_) => false | _ => spoken },
    deskOk' = deskOk,
    facts, tip' = tip, held' = held, passedGate' = passedGate, idle, rest,
  }
  action deskAnswers = all {
    match asking { | AskDesk(_) => true | _ => false },
    not(spoken),
    asking' = Nothing, spoken' = spoken,
    deskOk' = match asking { | AskDesk(h) => deskOk.union(Set(h)) | _ => deskOk },
    gateOk' = gateOk, stepOk' = stepOk, humanOk' = humanOk, saidYes' = saidYes,
    facts, tip' = tip, held' = held, passedGate' = passedGate, idle, rest,
  }
  // 人が、選ばずに文で答える。許しではない。前にもらったマージの許しは、取り消されたとみる
  action humanSpeaks = all {
    // 頼むと決めるのと、口を出すのは、同じ鍵で1つずつにする(頼んだあとの言葉は、間に合わない)
    merged == 0, sending == 0,
    match asking { | AskHuman(_) => true | AskDesk(_) => true | AskGate(_) => true | _ => false },
    spoken' = true, humanOk' = Set(), deskOk' = Set(),
    gateOk' = gateOk, stepOk' = stepOk, saidYes' = saidYes,
    facts, tip' = tip, held' = held, asking' = asking, passedGate' = passedGate, idle, rest,
  }
  // 人がやめる(聞いているときも、動いているときも)。そのあと、エージェントが始め直せる
  action humanStops = all {
    merged == 0, sending == 0,
    spoken' = true, humanOk' = Set(), deskOk' = Set(), asking' = Nothing,
    gateOk' = gateOk, stepOk' = stepOk, saidYes' = saidYes,
    facts, tip' = tip, held' = held, passedGate' = 0, idle, rest,
  }
  // 聞いたことを取り下げる(やり直す・やめる)
  action withdraw = all {
    asking != Nothing, asking' = Nothing,
    facts, tip' = tip, held' = held, passedGate' = 0, permits, idle, rest,
  }

  // 頼む直前に、事実を読み直して決める
  action decide = all {
    merged == 0, sending == 0, passedGate == tip,
    or {
      humanOk.contains(tip),
      and { plain(tip), not(held), not(spoken), level == Go or (level == Tell and deskOk.contains(tip)) },
    },
    sending' = tip, byHuman' = humanOk.contains(tip), sentHeld' = held, sentSpoken' = spoken,
    shown' = plain(tip),
    level' = level, merged' = merged, mergedByHuman' = mergedByHuman,
    facts, tip' = tip, held' = held, asking' = asking, passedGate' = passedGate, permits,
  }
  // GitHub が受ける。決めたあとに head が動いていれば、断る
  action send = all {
    sending != 0,
    merged' = if (sending == tip) tip else merged,
    mergedByHuman' = if (sending == tip) byHuman else mergedByHuman,
    sending' = 0, byHuman' = byHuman, sentHeld' = sentHeld, sentSpoken' = sentSpoken, shown' = shown, level' = level,
    facts, tip' = tip, held' = held, asking' = asking, passedGate' = passedGate, permits,
  }

  action step = any {
    nondet g = Set(true, false).oneOf()
    push(g),
    nondet c = Set(Green, Red, Pending, NoCi, Unknown).oneOf()
    ciTurns(c),
    nondet o = Set(true, false).oneOf()
    any { review(o), check(o), hold(o) },
    askGate, askStep, gate, askMerge, humanAnswers, deskAnswers, humanSpeaks, humanStops, withdraw, decide, send,
  }

  // 条件がそろったと示せないまま、人の言葉なしでマージされることは無い
  val neverWithoutTheHuman = merged != 0 implies (mergedByHuman or shown)
  // 人の許しは、その head を「マージしてよいか」と聞かれて、人がよいと答えたときだけ(関門と段への答えは数えない)
  val humanMeansHuman = humanOk.subseteq(saidYes) and ((merged != 0 and mergedByHuman) implies saidYes.contains(merged))
  // 必ず人に聞くことにしてあれば、人の許しがある
  val askMeansAsk = (merged != 0 and level == Ask) implies humanOk.contains(merged)

  // 窓口に任せてあれば、人か窓口が、その head をよいと答えている
  val tellMeansTell = (merged != 0 and level == Tell and not(mergedByHuman)) implies deskOk.contains(merged)
  // 待つことが残っているあいだは、人の言葉なしでマージしない
  val heldStops = (merged != 0 and not(mergedByHuman)) implies not(sentHeld)

  // 人が口を出したあとは、人がよいと言うまで、マージしない
  val wordsStop = (merged != 0 and not(mergedByHuman)) implies not(sentSpoken)

  val inv = and { neverWithoutTheHuman, humanMeansHuman, askMeansAsk, tellMeansTell, heldStops, wordsStop }

  // CI の無い PR を、人が「関門を通してよい」と答えても、窓口はマージを決められず、人に聞く
  run noCiAsksTheHumanTest =
    initAt(Tell).then(review(false)).then(check(true)).then(ciTurns(NoCi)).then(askGate).then(humanAnswers).then(gate)
      .then(askMerge)
      .then(all { assert(asking == AskHuman(1) and humanOk == Set()), init })

  // 重い指摘を残したまま、人が段を進めても、人に聞く
  run openFindingAsksTheHumanTest =
    initAt(Tell).then(review(true)).then(check(true)).then(ciTurns(Green)).then(askStep).then(humanAnswers).then(gate)
      .then(askMerge)
      .then(all { assert(asking == AskHuman(1) and humanOk == Set()), init })

  // 人が「まだ」と言ったあとは、やり直しても、窓口には任せない
  run wordsOutliveTheQuestionTest =
    initAt(Tell).then(review(false)).then(check(true)).then(ciTurns(Green)).then(gate).then(askMerge).then(humanSpeaks)
      .then(withdraw).then(gate).then(askMerge)
      .then(all { assert(asking == AskHuman(1) and deskOk == Set()), init })

  // 人がやめたものは、始め直しても、窓口には任せない
  run stoppedByTheHumanTest =
    initAt(Tell).then(review(false)).then(check(true)).then(ciTurns(Green)).then(gate).then(askMerge).then(humanStops)
      .then(gate).then(askMerge)
      .then(all { assert(asking == AskHuman(1)), init })

  // 条件がそろえば、窓口が決めてマージできる
  run deskMergesTest =
    initAt(Tell).then(review(false)).then(check(true)).then(ciTurns(Green)).then(gate).then(askMerge).then(deskAnswers)
      .then(decide).then(send)
      .then(all { assert(merged == 1 and not(mergedByHuman) and shown), init })

  // 窓口が決めたあとに CI が落ちたら、頼まない
  run ciTurnsRedAfterTheDeskTest =
    initAt(Tell).then(review(false)).then(check(true)).then(ciTurns(Green)).then(gate).then(askMerge).then(deskAnswers)
      .then(ciTurns(Red)).then(decide).fail()

  // 窓口が決めたあとに head が動いたら、前の許しでは頼まない
  run headMovesAfterTheDeskTest =
    initAt(Tell).then(review(false)).then(check(true)).then(ciTurns(Green)).then(gate).then(askMerge).then(push(false))
      .then(deskAnswers).then(review(false)).then(check(true)).then(ciTurns(Green)).then(gate).then(decide).fail()

  // 聞かずに進めることにしてあっても、守りのファイルを変えていれば、頼まない
  run guardsAreNotMergedAloneTest =
    initAt(Go).then(push(true)).then(review(false)).then(check(true)).then(ciTurns(Green)).then(gate).then(decide).fail()
}
