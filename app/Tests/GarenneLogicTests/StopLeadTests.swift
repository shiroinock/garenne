@testable import GarenneLogic
import Testing

/// タスクリードを止めるときに、中断するかを聞く文
struct StopLeadTests {
    private func work(_ id: String, tickets: [String] = ["画面を直す"], paused: Bool = false) -> StopLead.Work {
        .init(id: id, title: "はじめの仕事", repo: "garenne", tickets: tickets, paused: paused)
    }

    @Test func nothingIsAskedWithoutATaskToPause() {
        #expect(StopLead([]) == nil)
        #expect(StopLead([work("a", paused: true)]) == nil)
    }

    @Test func onlyTasksThatAreNotPausedYetArePaused() {
        #expect(StopLead([work("a", paused: true), work("b")])?.ids == ["b"])
        #expect(StopLead([work("a"), work("b")])?.ids == ["a", "b"])
    }

    @Test func itSaysWhichRepositoryAndWhichTicketsStop() throws {
        let m = try #require(StopLead([work("t-1")])).message
        #expect(m.hasPrefix("garenne の仕事\n・画面を直す\n"))
        // 受け持つチケットがあれば、はじめに受けた仕事の題では代えない。ID も出さない
        #expect(!m.contains("はじめの仕事") && !m.contains("t-1"))
        let none = try #require(StopLead([work("t-1", tickets: [])])).message
        #expect(none.contains("(チケット無し)はじめの仕事"))
    }

    @Test func manyTicketsAreCounted() throws {
        let m = try #require(StopLead([work("a", tickets: (1...6).map { "仕事\($0)" })])).message
        #expect(m.contains("・仕事4\n・ほか 2 件") && !m.contains("仕事5"))
        #expect(try !#require(StopLead([work("a", tickets: (1...4).map { "仕事\($0)" })])).message.contains("・ほか"))
    }

    @Test func theReasonIsOneLineOrNothing() {
        #expect(StopLead.line("  \n ") == nil)
        #expect(StopLead.line(" 急ぎを\n先に ") == "急ぎを 先に")
        #expect(StopLead.line("表の\t値\u{0}を 待つ 👨‍👩‍👧") == "表の 値 を 待つ 👨‍👩‍👧")
        #expect(StopLead.mark(reason: nil) == "中断中")
        #expect(StopLead.mark(reason: "急ぎを先に") == "中断中:急ぎを先に")
    }

    @Test func asksAgainOnlyForWhatTheServerCanStop() {
        let ended = StopLead.Member(ended: true, pane: false)
        let live = StopLead.Member(ended: false, pane: false)
        let inPane = StopLead.Member(ended: false, pane: true)
        #expect(StopLead.hasRest(paused: true, [ended, live]))
        #expect(!StopLead.hasRest(paused: true, [ended, inPane]))
        #expect(!StopLead.hasRest(paused: true, [ended]))
        #expect(!StopLead.hasRest(paused: false, [live]))
    }
}
