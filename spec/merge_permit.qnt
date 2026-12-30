// マージを、だれの許しで頼んでよいかのモデル。README の「ワークフロー」の `merge` の段から起こした。
//
// いまは、本体がマージを頼めるのは、人が、その head を「マージしてよいか」と聞かれて、よいと答えたときだけ。任せる範囲の表が
// どうなっていても、窓口とリードだけでは決められない。人が関門や段を「通してよい」と答えたことは、マージの許しに数えない。
// よいと答えたあとで、人が口を出すか、やめれば、前の許しは取り消される。
module merge_permit {
  type Level = Go | Tell | Ask
  type Asking = Nothing | AskGate(int) | AskMerge(int)

  pure val MAX_HEAD = 3

  // 任せる範囲の表(何になっていても、効かないことを見るために置く)
  var level: Level
  var tip: int
  // CI が緑で、レビューと検査が通っているか(head ごと)
  var fine: int -> bool
  // 人が、欠けたまま関門を通してよいと答えた head
  var gateOk: Set[int]
  // マージの許し(head ごと)
  var humanOk: Set[int]
  var asking: Asking
  // 関門を通った head(無ければ 0)
  var passedGate: int
  // 頼むと決めた head(無ければ 0)
  var sending: int
  var merged: int
  // 下は、検査のためだけの記録:いま効いているはずの、人の「マージしてよい」と、頼むと決めたときにそれが効いていたか
  var yes: Set[int]
  var sentWithYes: bool

  action init = {
    nondet l = Set(Go, Tell, Ask).oneOf()
    initAt(l)
  }
  action initAt(l: Level): bool = all {
    level' = l, tip' = 1, fine' = Map(1 -> false), gateOk' = Set(), humanOk' = Set(), asking' = Nothing,
    passedGate' = 0, sending' = 0, merged' = 0, yes' = Set(), sentWithYes' = false,
  }

  action still = all { level' = level, sending' = sending, merged' = merged, sentWithYes' = sentWithYes }
  action oks = all { gateOk' = gateOk, humanOk' = humanOk, yes' = yes }
  action place = all { tip' = tip, fine' = fine }

  action push = all {
    merged == 0, tip < MAX_HEAD,
    tip' = tip + 1, fine' = fine.put(tip + 1, false), passedGate' = 0, asking' = asking, oks, still,
  }
  action checks(ok: bool): bool = all {
    tip' = tip, fine' = fine.set(tip, ok), passedGate' = passedGate, asking' = asking, oks, still,
  }
  action askGate = all {
    merged == 0, asking == Nothing, not(fine.get(tip)),
    asking' = AskGate(tip), place, passedGate' = passedGate, oks, still,
  }
  action gate = all {
    merged == 0, asking == Nothing, fine.get(tip) or gateOk.contains(tip),
    passedGate' = tip, asking' = asking, place, oks, still,
  }
  // マージの段は、いつも人に聞く
  action askMerge = all {
    merged == 0, sending == 0, asking == Nothing, passedGate == tip, not(humanOk.contains(tip)),
    asking' = AskMerge(tip), place, passedGate' = passedGate, oks, still,
  }
  action humanAllows = all {
    asking != Nothing, asking' = Nothing,
    gateOk' = match asking { | AskGate(h) => gateOk.union(Set(h)) | _ => gateOk },
    humanOk' = match asking { | AskMerge(h) => humanOk.union(Set(h)) | _ => humanOk },
    yes' = match asking { | AskMerge(h) => yes.union(Set(h)) | _ => yes },
    place, passedGate' = passedGate, still,
  }
  // 人が、許す以外を答える・言葉を添える・やめる(聞いていないときも)。頼むと決めるのと、同じ鍵で1つずつにする
  action humanObjects = all {
    merged == 0, sending == 0,
    humanOk' = Set(), yes' = Set(), gateOk' = gateOk, asking' = Nothing, place, passedGate' = passedGate, still,
  }
  // 窓口かリードが、やり直す・始め直す
  action agentRestarts = all {
    asking' = Nothing, passedGate' = 0, place, oks, still,
  }
  action decide = all {
    merged == 0, sending == 0, passedGate == tip, humanOk.contains(tip),
    sending' = tip, sentWithYes' = yes.contains(tip),
    level' = level, merged' = merged, asking' = asking, place, passedGate' = passedGate, oks,
  }
  // GitHub は、頼みの指す head から動いていれば断る
  action send = all {
    sending != 0, sending' = 0, merged' = if (sending == tip) tip else merged,
    level' = level, sentWithYes' = sentWithYes, asking' = asking, place, passedGate' = passedGate, oks,
  }

  action step = any {
    push,
    nondet ok = Set(true, false).oneOf()
    checks(ok),
    askGate, gate, askMerge, humanAllows, humanObjects, agentRestarts, decide, send,
  }

  // 人が、その head のマージをよいと言い、取り消していないときだけ、マージされる
  val onlyTheHuman = merged != 0 implies sentWithYes
  val inv = onlyTheHuman and humanOk.subseteq(yes)

  // 表が「聞かずに進める」でも、人がよいと言うまで進まない
  run goDoesNotOpenTest = initAt(Go).then(checks(true)).then(gate).then(decide).fail()
  // 関門を通してよいと答えても、マージの許しにはならない
  run gateIsNotTheMergeTest = initAt(Tell).then(askGate).then(humanAllows).then(gate).then(decide).fail()
  // よいと言ったあとでやめたら、始め直しても、前の許しでは進まない
  run objectionTakesItBackTest =
    initAt(Tell).then(checks(true)).then(gate).then(askMerge).then(humanAllows).then(humanObjects).then(agentRestarts)
      .then(gate).then(decide).fail()
  // よいと言ったあとで head が動いたら、もう一度聞く
  run newHeadIsAskedAgainTest =
    initAt(Tell).then(checks(true)).then(gate).then(askMerge).then(humanAllows).then(push).then(checks(true)).then(gate)
      .then(decide).fail()
  run humanMergesTest =
    initAt(Ask).then(checks(true)).then(gate).then(askMerge).then(humanAllows).then(decide).then(send)
      .then(all { assert(merged == 1), init })
}
