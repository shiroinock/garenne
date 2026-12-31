import GarenneLogic
import Testing

/// 答える画面の、右のターミナルの開け閉め
struct TerminalColumnTests {
    @Test func a_question_does_not_open_the_terminal() {
        var c = TerminalColumn()
        c.pick(waits: false, wide: true)
        #expect(!c.isOpen)
    }

    @Test func only_opening_a_closed_terminal_is_counted() {
        var c = TerminalColumn()
        #expect(c.ask() && !c.ask() && c.isOpen)
        c.close()
        #expect(!c.isOpen && c.ask())
    }

    /// 承認などを待っているものを選ぶと出て、質問に移ると閉じる。人が移っても、聞き直したとは数えない
    @Test func an_approval_opens_the_terminal_until_a_question_is_picked() {
        var c = TerminalColumn()
        c.pick(waits: true, wide: true)
        #expect(c.isOpen && !c.ask())
        c.pick(waits: false, wide: true)
        #expect(!c.isOpen)
    }

    @Test func a_narrow_window_does_not_open_it_by_itself() {
        var c = TerminalColumn()
        c.pick(waits: true, wide: false)
        #expect(!c.isOpen)
    }

    /// 人が出したものは、ほかの質問に移っても残る
    @Test func a_terminal_the_person_opened_stays() {
        var c = TerminalColumn()
        _ = c.ask()
        c.pick(waits: true, wide: true)
        c.pick(waits: false, wide: true)
        #expect(c.isOpen)
    }
}
