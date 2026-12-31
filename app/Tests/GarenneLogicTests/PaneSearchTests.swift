import AppKit
import GarenneLogic
import SwiftUI
import Testing

/// ペインの中の文字の検索(⌘F)。受けるキーと、入力欄の横に出す数と、GhosttyKit に渡す文
@MainActor
struct PaneSearchTests {
    /// ⌘⇧⌃⌥ の組み合わせの全部(16 通り)
    private static let everyModifiers: [NSEvent.ModifierFlags] = (0..<16).map { n in
        let all: [NSEvent.ModifierFlags] = [.command, .shift, .control, .option]
        return all.indices.filter { n & (1 << $0) != 0 }.reduce(into: NSEvent.ModifierFlags()) { $0.insert(all[$1]) }
    }

    // MARK: キー

    /// 修飾キーの 16 通りと文字の組み合わせを全部試し、表にないものは受けない(中のプログラムに渡る)
    @Test func terminal_keys() {
        let table: [(NSEvent.ModifierFlags, String, TerminalKey)] = [
            (.command, "f", .find), (.command, "g", .findNext), ([.command, .shift], "g", .findPrevious),
        ]
        // ビューワーだけのキー(r・+・-・0・9)と、⌃F が送る制御文字(U+0006)も、受けない
        let others = ["r", "+", "=", ";", "-", "0", "9", "1", "a", "c", "v", "n", "/", "\r", "\u{1B}", "\u{6}", "\u{7}", "", " ", "ff", "fg"]
        for mods in Self.everyModifiers {
            for c in ["f", "g"] + others {
                let want = table.first { $0.0 == mods && $0.1 == c }?.2
                // ⇧ や Caps Lock で大文字になっても同じ
                for chars in [c, c.uppercased()] {
                    #expect(TerminalKey(chars: chars, modifiers: mods) == want, "\(mods.rawValue) \(chars.debugDescription)")
                    #expect(TerminalKey(chars: chars, modifiers: mods.union(.capsLock)) == want, "Caps Lock \(mods.rawValue) \(chars.debugDescription)")
                }
            }
            #expect(TerminalKey(chars: nil, modifiers: mods) == nil)
        }
        #expect(Set(TerminalKey.allCases) == [.find, .findNext, .findPrevious])
        #expect(TerminalKey.allCases.count == 3)
    }

    /// 割り当ては、ビューワーの検索と同じ
    @Test func terminal_keys_are_the_same_as_the_viewer() {
        let pairs: [(TerminalKey, ViewerKey, String)] = [
            (.find, .find, "⌘F"), (.findNext, .findNext, "⌘G"), (.findPrevious, .findPrevious, "⇧⌘G"),
        ]
        for (terminal, viewer, label) in pairs {
            #expect(terminal.key.label == label)
            #expect(terminal.key.key == viewer.key.key, "\(label)")
            #expect(terminal.key.modifiers == viewer.key.modifiers, "\(label)")
        }
    }

    // MARK: ショートカットの一覧(⌘/)

    @Test func every_terminal_key_is_listed() {
        let listed = CheatSheet.lines(.terminal)
        for k in TerminalKey.allCases {
            #expect(listed.contains(k.line), "\(k)")
            #expect(k.line.keys.contains(k.key.label), "\(k): \(k.line.keys)")
            #expect(!k.line.title.isEmpty, "\(k)")
        }
        // 3つの操作が、別々の行になる
        #expect(Set(TerminalKey.allCases.map(\.line)).count == 3)
    }

    @Test func the_older_terminal_lines_remain() {
        let listed = CheatSheet.lines(.terminal)
        #expect(listed.contains(KeyLine("Codex などの画面の文を、引いて選ぶ", "⇧ドラッグ")))
        #expect(listed.contains(KeyLine("リンクやファイルを開く", "⌘クリック")))
    }

    // MARK: 件数

    @Test func a_new_search_is_empty() {
        let s = PaneSearch()
        #expect(s.text == "")
        #expect(s.total == nil)
        #expect(s.selected == nil)
        #expect(s == PaneSearch(text: "", total: nil, selected: nil))
        #expect(s != PaneSearch(text: "a"))
        #expect(PaneSearch(text: "a", total: 4) != PaneSearch(text: "a", total: 4, selected: 0))
    }

    /// GhosttyKit は「無い」を負の数で送る。0 は「0件」や「いちばん下」なので、nil にしない
    @Test func a_negative_count_means_none() {
        for n in [-1, -2, Int.min] { #expect(PaneSearch.count(n) == nil, "\(n)") }
        for n in [0, 1, 4, Int.max] { #expect(PaneSearch.count(n) == n, "\(n)") }
    }

    @Test func the_label_is_empty_until_there_is_something_to_say() {
        // 言葉が空なら、前の検索の数が残っていても出さない
        for total in [nil, 0, 4] as [Int?] {
            for selected in [nil, 0, 2] as [Int?] {
                #expect(PaneSearch(text: "", total: total, selected: selected).label == "", "\(String(describing: total)) \(String(describing: selected))")
            }
        }
        // まだ件数が分からない
        for selected in [nil, 0, 2] as [Int?] { #expect(PaneSearch(text: "a", total: nil, selected: selected).label == "") }
    }

    @Test func the_label_says_when_nothing_is_found() {
        for selected in [nil, 0, 3] as [Int?] { #expect(PaneSearch(text: "a", total: 0, selected: selected).label == "見つからない") }
    }

    /// 選ぶ前は件数だけ。選んだら 1 から数える。件数が減った直後は、「5/4」を出さず件数だけにする
    @Test func the_label_counts_from_one() {
        #expect(PaneSearch(text: "a", total: 4).label == "4件")
        #expect(PaneSearch(text: "a", total: 4, selected: 0).label == "1/4")
        #expect(PaneSearch(text: "a", total: 4, selected: 3).label == "4/4")
        #expect(PaneSearch(text: "a", total: 4, selected: 4).label == "4件")
        #expect(PaneSearch(text: "a", total: 1, selected: 0).label == "1/1")
        for total in 1...12 {
            #expect(PaneSearch(text: "a", total: total).label == "\(total)件")
            for selected in 0...15 {
                let want = selected < total ? "\(selected + 1)/\(total)" : "\(total)件"
                #expect(PaneSearch(text: "a", total: total, selected: selected).label == want, "\(selected) \(total)")
            }
        }
    }

    /// 言葉があり、1件以上のときだけ。どれかを選んでいるかは関係ない
    @Test func moving_needs_a_word_and_a_match() {
        for selected in [nil, 0, 9] as [Int?] {
            for total in [nil, 0, 1, 4] as [Int?] {
                #expect(!PaneSearch(text: "", total: total, selected: selected).canMove)
                #expect(PaneSearch(text: "a", total: total, selected: selected).canMove == ((total ?? 0) > 0), "\(String(describing: total))")
            }
        }
    }

    // MARK: GhosttyKit に渡す文

    /// 言葉は、1バイトも変えない
    @Test func the_word_is_passed_as_it_is() {
        let words = ["error", "Error", "two words", "  前後の空白 ", "\ttab\t", "a:b", ":", "search:x", "end_search", "日本語", "👩‍👩‍👧 🇯🇵", "\"'\\n%20=,", "か\u{3099}", "が"]
        for w in words {
            // String の == は、合成のしかたが違う「が」を同じとみなすので、UTF-8 で比べる
            #expect(Array(PaneSearch.find(w).utf8) == Array("search:".utf8) + Array(w.utf8), "\(w.debugDescription)")
        }
    }

    @Test func an_empty_word_stops_the_search() {
        #expect(PaneSearch.find("") == "search:")
        #expect(PaneSearch.end == "end_search")
    }

    /// GhosttyKit の next は、新しいほうから古いほうへ移る
    @Test func moving_to_older_is_next_for_ghostty() {
        #expect(PaneSearch.Move.older.action == "navigate_search:next")
        #expect(PaneSearch.Move.newer.action == "navigate_search:previous")
    }

    /// 新しい出力は下にあるので、「次」は上(古いほう)へ移る
    @Test func next_goes_up_to_older() {
        #expect(TerminalKey.find.move == nil)
        #expect(TerminalKey.findNext.move == .older)
        #expect(TerminalKey.findPrevious.move == .newer)
    }

    /// エージェントのペインで、さかのぼる分をターミナルが持っていないときだけ、見えている分だけだと書く
    @Test func an_agent_without_history_says_only_what_is_shown() {
        #expect(PaneSearch.Scope(isAgent: true, total: 30, shown: 30) == .visible)
        #expect(PaneSearch.Scope(isAgent: true, total: 31, shown: 30) == .everything)
        #expect(PaneSearch.Scope(isAgent: false, total: 30, shown: 30) == .everything)
        #expect(PaneSearch.Scope.visible.placeholder != PaneSearch.Scope.everything.placeholder)
        #expect(PaneSearch(text: "a", total: 0, scope: .visible).label == "見える分には無い")
        #expect(PaneSearch(text: "a", total: 2, scope: .visible).label == "2件")
    }

    /// 大文字・小文字だけを変えても、数は消えない(GhosttyKit は、送り直してこない)
    @Test func changing_only_the_case_keeps_the_count() {
        let was = PaneSearch(text: "error", total: 4, selected: 1, scope: .visible)
        #expect(was.typing("ERROR") == PaneSearch(text: "ERROR", total: 4, selected: 1, scope: .visible))
        #expect(was.typing("errors") == PaneSearch(text: "errors", scope: .visible))
        #expect(was.typing("") == PaneSearch(scope: .visible))
        // GhosttyKit がまとめるのは英字だけ
        #expect(PaneSearch(text: "é", total: 1).typing("É").total == nil)
    }
}
