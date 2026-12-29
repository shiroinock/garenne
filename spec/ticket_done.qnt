// チケットが済みになる条件のモデル。
// 1枚のチケットに結び付いた「出す予定の PR」の様子から、本体がチケットを済みにする。
//
// 本体は、PR の様子を読んでから、チケットの記録を書く。そのあいだに予定を足されないよう、足すのと済みにするのは同じ鍵で
// 1つずつにする(looking)。済んだあとに予定が足されたら、担当ありに戻す。
module ticket_done {
  type PrState = NotCreated | Open | Merged | Closed | Superseded | Cancelled

  pure val MAX_PRS = 4

  var prState: int -> PrState
  // これがチケットの最後の PR だと言ってあるか
  var last: int -> bool
  // 予定の中の順。置き換えた先は、元の予定のところに入る
  var place: int -> int
  var nextPr: int
  // チケットが済んでいるか(済んでいなければ、担当あり)
  var done: bool
  // 担当ありになってから、マージされた PR があるか
  var mergedSince: bool
  // 済んだあとに、続きがあると分かって担当ありに戻した
  var reopened: bool
  // 本体が鍵を持って PR の様子を読み、済みにしてよいと見た。まだ書いていない
  var looking: bool
  // 人が、片付いていない PR があっても済みにした
  var forced: bool

  pure def isTerminal(s: PrState): bool = or { s == Merged, s == Superseded, s == Cancelled }

  val settled = prState.keys().forall(p => isTerminal(prState.get(p)))
  val merged = prState.keys().filter(p => prState.get(p) == Merged)
  // いちばん後の、マージされた PR に、続きがあると言ってある
  val moreSaid = merged.exists(p => and { merged.forall(q => place.get(q) <= place.get(p)), not(last.get(p)) })

  action init = all {
    prState' = Map(), last' = Map(), nextPr' = 1,
    done' = false, mergedSince' = false, looking' = false, forced' = false, place' = Map(), reopened' = false,
  }

  action keep = all { done' = done, looking' = looking, forced' = forced, reopened' = reopened }

  // 予定を足す。鍵を待つので、本体が読んでから書くまでのあいだには起きない。済んでいれば、担当ありに戻る
  action plan(isLast: bool): bool = all {
    not(looking), nextPr <= MAX_PRS,
    prState' = prState.put(nextPr, NotCreated),
    last' = last.put(nextPr, isLast),
    nextPr' = nextPr + 1,
    done' = false,
    mergedSince' = if (done) false else mergedSince,
    looking' = looking,
    forced' = false,
    place' = place.put(nextPr, nextPr),
    reopened' = (reopened or done),
  }

  // 最後かどうかを言い直す。続きがあると言えば、担当ありに戻る
  action mark(p: int, isLast: bool): bool = all {
    not(looking),
    last' = last.set(p, isLast),
    done' = if (isLast) done else false,
    mergedSince' = if (done and not(isLast)) false else mergedSince,
    prState' = prState, nextPr' = nextPr, looking' = looking,
    forced' = if (isLast) forced else false,
    place' = place,
    reopened' = (reopened or (done and not(isLast))),
  }

  action turn(p: int, before: Set[PrState], after: PrState): bool = all {
    before.contains(prState.get(p)),
    prState' = prState.set(p, after),
    mergedSince' = (mergedSince or after == Merged),
    last' = last, nextPr' = nextPr, place' = place, keep,
  }

  // 閉じた PR を、置き換える(出し直す)。置き換えた先も、同じチケットのもの。鍵は待たない
  action replace(p: int): bool = all {
    prState.get(p) == Closed, nextPr <= MAX_PRS,
    prState' = prState.set(p, Superseded).put(nextPr, NotCreated),
    last' = last.put(nextPr, last.get(p)),
    nextPr' = nextPr + 1,
    place' = place.put(nextPr, place.get(p)),
    // 人が押し切って済みにしたあとでも、予定が増えたので、担当ありに戻る
    mergedSince' = if (done) false else mergedSince,
    done' = false, forced' = false, reopened' = (reopened or done), looking' = looking,
  }

  // 本体が PR の様子を読む。担当になってからマージされたものがあるか、済んだあとに足した続きが無くなったとき
  action look = all {
    not(done), not(looking), settled, not(moreSaid), mergedSince or reopened,
    looking' = true,
    prState' = prState, last' = last, nextPr' = nextPr, done' = done, mergedSince' = mergedSince, forced' = forced,
    place' = place, reopened' = if (looking) false else reopened,
  }

  // 読んだとおりに、済みにする
  action write = all {
    looking,
    looking' = false, done' = true,
    prState' = prState, last' = last, nextPr' = nextPr, mergedSince' = mergedSince, forced' = forced,
    place' = place, reopened' = if (looking) false else reopened,
  }

  // 済ませたと伝える(PR の無い仕事など)。片付いていない PR があれば、人が押し切ったときだけ通る
  action tell(anyway: bool): bool = all {
    not(done), not(looking), (settled and not(moreSaid)) or anyway,
    place' = place, reopened' = false, done' = true, forced' = not(settled),
    prState' = prState, last' = last, nextPr' = nextPr, mergedSince' = mergedSince, looking' = looking,
  }

  action step = any {
    nondet isLast = Set(true, false).oneOf()
    plan(isLast),
    all {
      prState.keys().size() > 0,
      nondet p = prState.keys().oneOf()
      nondet isLast = Set(true, false).oneOf()
      any {
        turn(p, Set(NotCreated, Closed), Open),
        turn(p, Set(Open, Closed), Merged),
        turn(p, Set(Open), Closed),
        turn(p, Set(NotCreated, Closed), Cancelled),
        replace(p),
        mark(p, isLast),
      },
    },
    look,
    write,
    nondet anyway = Set(true, false).oneOf()
    tell(anyway),
  }

  // 片付いていない PR があるのに「済み」にならない(人が押し切ったときだけは別)
  val noOpenPrWhenDone = done and not(forced) implies settled
  // 本体は、片付いていない PR があるものを、済みにしようとしない
  val looksOnlySettled = looking implies (settled and not(moreSaid))

  val inv = noOpenPrWhenDone and looksOnlySettled

  // 2本のうち1本だけマージされても済まない。2本目もマージされたら済む
  run bothMustMergeTest =
    init.then(plan(false)).then(plan(true))
      .then(turn(1, Set(NotCreated), Open)).then(turn(1, Set(Open), Merged))
      .then(all { assert(not(settled)), turn(2, Set(NotCreated), Open) })
      .then(turn(2, Set(Open), Merged)).then(look).then(write)
      .then(all { assert(done), init })

  // 済んだあとに足した予定を取りやめたら、済みに戻る
  run droppedTest =
    init.then(tell(false)).then(plan(true)).then(turn(1, Set(NotCreated), Cancelled)).then(look).then(write)
      .then(all { assert(done), init })

  // 先の予定を出し直しても、最後と言ってある予定で決まる
  run replacedFirstTest =
    init.then(plan(false)).then(plan(true)).then(turn(1, Set(NotCreated), Open)).then(turn(1, Set(Open), Closed))
      .then(turn(2, Set(NotCreated), Open)).then(turn(2, Set(Open), Merged)).then(replace(1))
      .then(turn(3, Set(NotCreated), Open)).then(turn(3, Set(Open), Merged)).then(look).then(write)
      .then(all { assert(done), init })

  // 閉じて出し直したら、出し直した先がマージされてから済む
  run replacedTest =
    init.then(plan(true)).then(turn(1, Set(NotCreated), Open)).then(turn(1, Set(Open), Closed)).then(replace(1))
      .then(all { assert(not(settled)), turn(2, Set(NotCreated), Open) })
      .then(turn(2, Set(Open), Merged)).then(look).then(write)
      .then(all { assert(done), init })

  // 済んだあとに足したら、担当ありに戻る
  run reopenedTest =
    init.then(plan(true)).then(turn(1, Set(NotCreated), Open)).then(turn(1, Set(Open), Merged)).then(look).then(write)
      .then(plan(true)).then(all { assert(not(done) and not(settled)), init })
}
