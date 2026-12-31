import GarenneLogic
import Testing

/// ツールバーの幅の割り当て
struct ToolbarRoomTests {
    private let widths = stride(from: 420.0, through: 2600, by: 10)

    /// 出すものの幅を足しても、ウィンドウの幅を超えない(超えると macOS が項目ごと隠す)
    @Test func what_is_shown_always_fits() {
        for w in widths {
            for (task, operating) in [(true, true), (true, false), (false, true), (false, false)] {
                let r = ToolbarRoom(width: w, task: task, operating: operating, skill: true)
                if task, r.taskInBar { #expect(r.taskWidth >= 260, "\(w) \(r)") }
                if operating, r.operatingInBar { #expect(r.taskWidth >= 0, "\(w) \(r)") }
                if r.skill == .text { #expect(r.taskWidth >= 0, "\(w) \(r)") }
            }
        }
    }

    /// skill のボタンが出ても、操作中の印とタスクの進み具合を置く場所は変わらない
    @Test func the_skill_button_moves_nothing_else() {
        for w in widths where w < 970 || w >= 1014 {
            for task in [true, false] {
                let a = ToolbarRoom(width: w, task: task, operating: true, skill: false)
                let b = ToolbarRoom(width: w, task: task, operating: true, skill: true)
                #expect(a.taskInBar == b.taskInBar && a.operatingInBar == b.operatingInBar, "\(w)")
            }
        }
    }

    @Test func a_narrow_window_drops_the_text_first() {
        #expect(ToolbarRoom(width: 1100, task: true, operating: false, skill: true).skill == .icon)
        #expect(ToolbarRoom(width: 1300, task: true, operating: false, skill: true).skill == .text)
        #expect(ToolbarRoom(width: 1300, task: true, operating: true, skill: true).skill == .icon)
        #expect(ToolbarRoom(width: 1300, task: true, operating: true, skill: false).skill == .none)
    }
}
