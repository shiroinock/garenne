import GarenneLogic
import Testing

private func deck(_ n: Int = 3) -> SlideDeck {
    SlideDeck((0..<n).map { .init(id: "p\($0)", keys: ["k\($0)a", "k\($0)b"]) })
}

@Test func onlyTurningForwardReadsAndOnlyThatPage() {
    var d = deck()
    // 前へ・記録を出す・下へ送る・たたむ・押しっぱなしでは、読んだことにならない
    d.previous()
    #expect(!d.down() && d.detailed && d.down())
    #expect(d.next(held: true) == nil && d.at == 0)
    #expect(!d.escape() && d.done.isEmpty)
    let m = d.next()
    #expect(m?.read == true && m?.keys == ["k0a", "k0b"] && d.done == ["p0"] && d.at == 1)
}

@Test func goingBackKeepsTheMarksAndNeverReadsTwice() {
    var d = deck()
    _ = d.next()
    _ = d.next()
    d.previous()
    #expect(d.at == 1 && !d.forward && d.done == ["p0", "p1"])
    // もう読んだ1枚をめくり直しても、2度は頼まない
    #expect(d.next() == nil && d.at == 2 && d.forward)
}

@Test func aPageCanBePutBack() {
    var d = deck()
    #expect(d.putBack() == nil)
    _ = d.next()
    d.previous()
    let m = d.putBack()
    #expect(m?.read == false && m?.keys == ["k0a", "k0b"] && d.done.isEmpty && d.at == 0)
    // 戻したものは、先へ進むために通っても、読んだことにならない
    #expect(d.next() == nil && d.at == 1 && d.done.isEmpty)
    // 「残りも全部読んだ」は、はっきり言ったことなので、戻したものも読んだとする
    d.previous()
    #expect(d.readAll()?.pages.count == 3)
}

@Test func readingAllCoversOnlyTheRestAndCanBeUndone() {
    var d = deck(4)
    _ = d.next()
    let all = d.readAll()
    #expect(all?.keys == ["k1a", "k1b", "k2a", "k2b", "k3a", "k3b"] && d.page == nil && d.done.count == 4)
    #expect(d.readAll() == nil)
    let back = d.undoAll()
    // はじめに自分でめくった1枚は、読んだまま
    #expect(back?.read == false && back?.keys == all?.keys && d.at == 1 && d.done == ["p0"])
    #expect(d.undoAll() == nil)
}

@Test func readingAllAfterGoingBackLeavesReadPagesAlone() {
    var d = deck(3)
    _ = d.next()
    _ = d.next()
    d.previous()
    d.previous()
    // 0 と 1 はもう読んだので、頼むのは 2 だけ。取り消しても、0 と 1 は読んだまま
    #expect(d.readAll()?.keys == ["k2a", "k2b"])
    _ = d.undoAll()
    #expect(d.done == ["p0", "p1"] && d.at == 2)
}

@Test func undoingReadAllKeepsWhatWasPutBack() {
    var d = deck(3)
    _ = d.next()
    d.previous()
    _ = d.putBack()
    _ = d.readAll()
    #expect(d.left == 0)
    _ = d.undoAll()
    #expect(d.at == 0 && d.left == 3)
    // 「読んでいない」に戻した1枚は、もう1度めくって通っても、読んだとしない
    #expect(d.next() == nil && d.done.isEmpty)
    _ = d.next()
    _ = d.next()
    // 終わりまで来ても、残っている
    #expect(d.page == nil && d.left == 1)
}

@Test func aMarkThatWasNotSavedIsTakenBack() {
    var d = deck()
    let read = d.next()!
    d.revert(read)
    #expect(d.done.isEmpty && d.at == 1)
    _ = d.next()
    d.previous()
    let back = d.putBack()!
    d.revert(back)
    #expect(d.done == ["p1"])
}

@Test func theEndAndAnEmptyDeckDoNothing() {
    var d = deck(1)
    _ = d.next()
    #expect(d.page == nil && d.next() == nil && !d.down() && !d.detailed && SlideWords.position(d) == nil)
    var none = SlideDeck()
    #expect(none.next() == nil && none.readAll() == nil && none.page == nil && !none.canGoBack)
    let closes = none.escape()
    #expect(closes)
}

@Test func turningFoldsTheRecords() {
    var d = deck()
    _ = d.down()
    _ = d.next()
    #expect(!d.detailed && d.escape())
}

@Test func theTrailCountsOnlyRepeatsInARow() {
    #expect(SlideWords.trail(["開いた", "CI が落ちた", "CI が落ちた", "CI が通った", "CI が落ちた"]) == "開いた → CI が落ちた(2 回) → CI が通った → CI が落ちた")
    #expect(SlideWords.trail([]).isEmpty)
}

@Test func everyPageSaysWhichRepositoryAndTicketEvenWhenUnknown() {
    let known = SlideWords.place(repo: "garenne", work: "検索")
    #expect(known.repo == "garenne" && known.work == "検索")
    let none = SlideWords.place(repo: nil, work: "")
    #expect(none.repo == "リポジトリの分からないもの" && none.work == "チケットの無いもの")
    #expect(SlideWords.position(deck(8)) == "1 / 8 枚")
}

@Test func onlyWhatHappenedAfterOpeningIsOfferedAsNew() {
    var d = deck(2)
    // 開いたとき:4件とも、ここにある
    #expect(d.newer(count: 4, settled: true) == 0)
    #expect(d.newer(count: 7, settled: true) == 3)
    let m = d.next()!
    // めくった印の答えを待つあいだは、前の数のままなので、増えたとは言わない
    #expect(d.newer(count: 4, settled: false) == 0)
    #expect(d.newer(count: 2, settled: true) == 0)
    #expect(d.newer(count: 3, settled: true) == 1)
    // 記録できなかったときも、自分の1枚を、新しく起きたものと取り違えない
    d.revert(m)
    #expect(d.newer(count: 4, settled: true) == 0)
}

@Test func keysWithModifiersAreLeftAlone() {
    #expect(SlideKey(code: 124, held: false, modified: false) == .next(held: false))
    #expect(SlideKey(code: 124, held: true, modified: false) == .next(held: true))
    #expect(SlideKey(code: 18, chars: "1", held: false, modified: false) == .choose(1) && SlideKey(code: 29, chars: "0", held: false, modified: false) == .detail)
    #expect(SlideKey(code: 18, chars: "1", held: false, modified: true) == nil && SlideKey(code: 0, chars: "a", held: false, modified: false) == nil)
    #expect(SlideKey(code: 124, held: false, modified: true) == nil && SlideKey(code: 0, held: false, modified: false) == nil)
}

@Test func aLostConnectionIsNotAnAnsweredQuestion() {
    #expect(SlideAsk.of(asks: true, listed: true, linked: true) == .open)
    #expect(SlideAsk.of(asks: true, listed: false, linked: true) == .gone)
    #expect(SlideAsk.of(asks: true, listed: false, linked: false) == .unknown)
    #expect(SlideAsk.of(asks: false, listed: false, linked: true) == .none)
}
