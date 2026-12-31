import AppKit
import GarenneLogic
import SwiftUI
import Testing

/// ショートカットの一覧(⌘/)に出す中身と、画面ごとのキーの対応
@MainActor
struct CheatSheetTests {
    // MARK: 使うもの

    /// ⌘⇧⌃⌥ の組み合わせの全部(16 通り)
    private static let everyModifiers: [NSEvent.ModifierFlags] = (0..<16).map { n in
        let all: [NSEvent.ModifierFlags] = [.command, .shift, .control, .option]
        return all.indices.filter { n & (1 << $0) != 0 }.reduce(into: NSEvent.ModifierFlags()) { $0.insert(all[$1]) }
    }

    private func command(_ title: String, _ keys: String, _ group: String = "セッション", spots: Set<AppSpot> = AppSpot.everywhere,
                         ready: Bool = true, series: String? = nil) -> SheetCommand {
        SheetCommand(title: title, keys: keys, group: group, spots: spots, isReady: ready, series: series)
    }

    /// ワークスペース 1〜count
    private func workspaces(_ count: Int = 9, spots: Set<AppSpot> = AppSpot.everywhere, ready: (Int) -> Bool = { _ in true }) -> [SheetCommand] {
        (1...count).map { command("ワークスペース \($0)", "⌘\($0)", "ワークスペース", spots: spots, ready: ready($0), series: "workspace") }
    }

    /// 今のアプリと同じくらいの量。まとめたあとで `rows` 行、4つのグループ
    private func realistic(_ rows: Int = 20) -> [SheetCommand] {
        let groups = ["セッション", "ペイン", "ワークスペース", "画面"]
        return (0..<(rows - 1)).map { command("操作の名前がこのくらい \($0)番", "⇧⌘A", groups[$0 * groups.count / (rows - 1)]) } + workspaces()
    }

    private func texts(_ rows: [SheetRow]) -> [String] { rows.map { "\($0.title)|\($0.keys)" } }
    private func texts(_ lines: [KeyLine]) -> [String] { lines.map { "\($0.title)|\($0.keys)" } }

    private func common(_ commands: [SheetCommand], at here: AppSpot = .terminal) -> [SheetSection] {
        CheatSheet.sections(at: here, commands: commands).filter { $0.kind == .common }
    }

    // MARK: 場所と、コマンドのキー

    @Test func every_spot_has_its_own_name() {
        #expect(AppSpot.ask.rawValue == "質問のペイン")
        #expect(AppSpot.everywhere == Set(AppSpot.allCases))
        #expect(AppSpot.allCases.count == 7)
        #expect(AppSpot.allCases.allSatisfy { !$0.rawValue.isEmpty })
    }

    /// メニューと同じ並び(⌃⌥⇧⌘)で書く
    @Test func a_command_key_is_written_like_the_menu() {
        #expect(CommandKey("p").label == "⌘P")
        #expect(CommandKey("a", [.command, .shift]).label == "⇧⌘A")
        #expect(CommandKey("k", [.command, .shift, .option, .control]).label == "⌃⌥⇧⌘K")
        #expect(CommandKey("/").label == "⌘/")
        #expect(CommandKey("]").label == "⌘]")
        #expect(CommandKey("0").label == "⌘0")
        #expect(CommandKey("\r").label == "⌘↩")
    }

    // MARK: 画面ごとのキー(今の動きを変えない)

    /// ビューワー。修飾キーの 16 通りと文字の組み合わせを全部試し、表にないものは受けない
    @Test func viewer_keys() {
        let table: [(NSEvent.ModifierFlags, String, ViewerKey)] = [
            (.command, "f", .find), (.command, "g", .findNext), ([.command, .shift], "g", .findPrevious), (.command, "r", .reload),
            // 「+」は、US の配列では ⌘=(⇧ を押すと「+」)、JIS では ⌘;(⇧ を押すと「+」)、テンキーでは ⌘+
            (.command, "+", .zoomIn), (.command, "=", .zoomIn), (.command, ";", .zoomIn), ([.command, .shift], "+", .zoomIn),
            (.command, "-", .zoomOut), ([.command, .option], "0", .actualSize), ([.command, .option], "9", .fit),
        ]
        for mods in Self.everyModifiers {
            for c in ["f", "g", "r", "+", "=", ";", "-", "0", "9", "1", "a", "/", "\r", ""] {
                let want = table.first { $0.0 == mods && $0.1 == c }?.2
                #expect(ViewerKey(chars: c, modifiers: mods) == want, "\(mods.rawValue) \(c)")
                // ⇧ や Caps Lock で大文字になっても同じ
                #expect(ViewerKey(chars: c.uppercased(), modifiers: mods) == want, "\(mods.rawValue) \(c.uppercased())")
            }
            #expect(ViewerKey(chars: nil, modifiers: mods) == nil)
        }
        #expect(Set(table.map(\.2)) == Set(ViewerKey.allCases))
    }

    /// Caps Lock・テンキー・fn のフラグは、見ない
    @Test func flags_other_than_the_four_modifiers_are_ignored() {
        #expect(ViewerKey(chars: "F", modifiers: [.command, .capsLock]) == .find)
        #expect(ViewerKey(chars: "+", modifiers: [.command, .numericPad]) == .zoomIn)
        #expect(ViewerKey(chars: "-", modifiers: [.command, .numericPad, .function]) == .zoomOut)
        #expect(AskKey(chars: "1", modifiers: [.numericPad]) == .choose)
        #expect(AskKey(chars: "1", modifiers: [.capsLock]) == .choose)
        #expect(AskKey(chars: "\r", modifiers: [.command, .capsLock]) == .send)
    }

    /// 答えるモード。キーコードの全部を試し、表にないものは受けない
    @Test func answer_keys_by_code() {
        let table: [UInt16: AnswerKey] = [53: .close, 125: .down, 126: .up, 123: .left, 124: .right, 36: .press, 76: .press, 49: .press, 48: .nextStop]
        for code in UInt16(0)...127 {
            #expect(AnswerKey(code: code, chars: nil, shift: false) == table[code], "\(code)")
            // ⇧+矢印は、選んだ文を伸び縮みさせるキーなので、受けない。⇧+Tab は前へ。ほかは ⇧ があっても同じ
            let shifted: AnswerKey? = (123...126).contains(code) ? nil : code == 48 ? .previousStop : table[code]
            #expect(AnswerKey(code: code, chars: nil, shift: true) == shifted, "⇧ \(code)")
        }
        // 矢印のキーが実際に送る文字が付いていても同じ
        #expect(AnswerKey(code: 126, chars: "\u{F700}", shift: false) == .up)
        #expect(AnswerKey(code: 126, chars: "\u{F700}", shift: true) == nil)
    }

    /// 答えるモードの数字。0 は詳しい説明、1〜9 は選択肢。文字で見るので、テンキー(コード 83 など)でも同じ
    @Test func answer_keys_by_digit() {
        for shift in [false, true] {
            #expect(AnswerKey(code: 29, chars: "0", shift: shift) == .detail)
            #expect(AnswerKey(code: 82, chars: "0", shift: shift) == .detail)
            for n in 1...9 { #expect(AnswerKey(code: 83, chars: "\(n)", shift: shift) == .choose, "\(n)") }
            for c in ["a", "!", "/", "", " "] { #expect(AnswerKey(code: 0, chars: c, shift: shift) == nil, "\(c)") }
        }
    }

    @Test func kanban_keys() {
        let table: [UInt16: KanbanKey] = [53: .close, 125: .down, 126: .up]
        for code in UInt16(0)...127 { #expect(KanbanKey(code: code) == table[code], "\(code)") }
        #expect(Set(table.values) == Set(KanbanKey.allCases))
    }

    /// ワークスペースの一覧。`plain` は、数字にだけ効く
    @Test func overview_keys() {
        let table: [UInt16: OverviewKey] = [123: .left, 124: .right, 125: .down, 126: .up, 36: .open, 76: .open, 53: .close]
        for code in UInt16(0)...127 {
            for plain in [true, false] {
                #expect(OverviewKey(code: code, chars: nil, plain: plain) == table[code], "\(code) \(plain)")
            }
        }
        for n in 1...9 {
            #expect(OverviewKey(code: 83, chars: "\(n)", plain: true) == .go, "\(n)")
            #expect(OverviewKey(code: 83, chars: "\(n)", plain: false) == nil, "\(n)")
        }
        for c in ["0", "a", "!", "", " "] { #expect(OverviewKey(code: 29, chars: c, plain: true) == nil, "\(c)") }
        #expect(Set(table.values).union([.go]) == Set(OverviewKey.allCases))
    }

    /// 質問のペイン。数字は ⌘⌃⌥ のどれも無いとき(⇧ は見ない)、送るのは ⌘ だけのとき
    @Test func ask_keys() {
        for mods in Self.everyModifiers {
            let digits = mods.isDisjoint(with: [.command, .control, .option])
            for n in 1...9 { #expect(AskKey(chars: "\(n)", modifiers: mods) == (digits ? .choose : nil), "\(mods.rawValue) \(n)") }
            #expect(AskKey(chars: "\r", modifiers: mods) == (mods == .command ? .send : nil), "\(mods.rawValue)")
            // 0 には選択肢が無い。テンキーの enter(U+0003)では送らない
            for c in ["0", "a", "", "\u{3}"] { #expect(AskKey(chars: c, modifiers: mods) == nil, "\(mods.rawValue) \(c)") }
            #expect(AskKey(chars: nil, modifiers: mods) == nil)
        }
        #expect(Set(AskKey.allCases) == [.choose, .send])
    }

    // MARK: 見落としが無いこと

    /// 処理するキーの全部が、その場所の一覧に出ている
    @Test func every_handled_key_is_listed() {
        let all: [(AppSpot, [KeyLine])] = [
            (.viewer, ViewerKey.allCases.map(\.line)), (.answer, AnswerKey.allCases.map(\.line)), (.kanban, KanbanKey.allCases.map(\.line)), (.slides, SlideKey.allCases.map(\.line)),
            (.overview, OverviewKey.allCases.map(\.line)), (.ask, AskKey.allCases.map(\.line)),
        ]
        for (spot, lines) in all {
            let listed = CheatSheet.lines(spot)
            for l in lines { #expect(listed.contains(l), "\(spot.rawValue): \(l.title)") }
        }
    }

    /// 書いてあるキーが、処理するキーと同じ
    @Test func a_line_names_the_key_that_works() {
        func has(_ line: KeyLine, _ key: String) { #expect(line.keys.contains(key), "\(line.title): \(line.keys) に \(key) が無い") }
        has(ViewerKey.find.line, "⌘F")
        has(ViewerKey.findNext.line, "⌘G")
        has(ViewerKey.findPrevious.line, "⇧⌘G")
        has(ViewerKey.reload.line, "⌘R")
        has(ViewerKey.zoomIn.line, "⌘+")
        has(ViewerKey.zoomOut.line, "⌘")
        has(ViewerKey.actualSize.line, "⌥⌘0")
        has(ViewerKey.fit.line, "⌥⌘9")
        for (line, key) in [(AnswerKey.down.line, "↓"), (AnswerKey.up.line, "↑"), (AnswerKey.left.line, "←"), (AnswerKey.right.line, "→"),
                            (AnswerKey.press.line, "↩"), (AnswerKey.previousStop.line, "⇧"), (AnswerKey.detail.line, "0"), (AnswerKey.choose.line, "1"),
                            (KanbanKey.down.line, "↓"), (KanbanKey.up.line, "↑"),
                            (SlideKey.next(held: false).line, "→"), (SlideKey.previous.line, "←"), (SlideKey.down.line, "↓"), (SlideKey.up.line, "↑"), (SlideKey.escape.line, "esc"),
                            (OverviewKey.left.line, "←"), (OverviewKey.right.line, "→"), (OverviewKey.down.line, "↓"), (OverviewKey.up.line, "↑"),
                            (OverviewKey.open.line, "↩"), (OverviewKey.go.line, "1"),
                            (AskKey.choose.line, "1"), (AskKey.send.line, "⌘↩")] { has(line, key) }
    }

    /// どの場所にも行があり、空の文も、同じ行の繰り返しも無い
    @Test func lines_are_filled_and_unique() {
        for spot in AppSpot.allCases {
            let lines = CheatSheet.lines(spot)
            #expect(!lines.isEmpty, "\(spot.rawValue)")
            #expect(Set(lines).count == lines.count, "\(spot.rawValue)")
            #expect(lines.allSatisfy { !$0.title.isEmpty && !$0.keys.isEmpty }, "\(spot.rawValue)")
        }
    }

    /// キーだけでない3つの技が、使える場所にだけ載っている
    @Test func tips_are_listed_where_they_work() {
        func has(_ spot: AppSpot, _ words: String...) -> Bool {
            CheatSheet.lines(spot).contains { l in words.allSatisfy { (l.title + " " + l.keys).contains($0) } }
        }
        #expect(has(.terminal, "⇧", "引"))
        #expect(has(.terminal, "⌘", "クリック"))
        #expect(has(.viewer, "ピンチ"))
        for spot in AppSpot.allCases where spot != .viewer { #expect(!has(spot, "ピンチ"), "\(spot.rawValue)") }
        for spot in AppSpot.allCases where spot != .terminal { #expect(!has(spot, "クリック"), "\(spot.rawValue)") }
    }

    // MARK: 並べる順

    /// いまいる所 → どこでも使うもの → ほかの場所
    @Test func where_you_are_comes_first() {
        for here in AppSpot.allCases {
            let s = CheatSheet.sections(at: here, commands: realistic())
            let kinds = s.map(\.kind)
            #expect(kinds == [.here] + Array(repeating: .common, count: 4) + Array(repeating: .elsewhere, count: 6), "\(here.rawValue)")
            guard let first = s.first else { continue }
            #expect(first.title.contains(here.rawValue))
            #expect(texts(first.rows) == texts(CheatSheet.lines(here)))
            #expect(first.rows.allSatisfy { !$0.isDim })
            // ほかの場所は、1つずつ、中身の全部が出る
            let others = s.filter { $0.kind == .elsewhere }
            for spot in AppSpot.allCases where spot != here {
                #expect(others.filter { $0.title.contains(spot.rawValue) && texts($0.rows) == texts(CheatSheet.lines(spot)) }.count == 1,
                        "\(here.rawValue) → \(spot.rawValue)")
            }
        }
    }

    /// グループは出てきた順。離れて出てきても、1つにまとめる
    @Test func commands_are_grouped_in_order() {
        let s = common([command("い", "⌘I", "乙"), command("ろ", "⌘R", "甲"), command("は", "⌘H", "乙")])
        #expect(s.map(\.title) == ["乙", "甲"])
        #expect(s.map { texts($0.rows) } == [["い|⌘I", "は|⌘H"], ["ろ|⌘R"]])
        #expect(common([]).isEmpty)
    }

    /// いまの場所で使えないものと、いまは使えないものは、消さずに薄くする
    @Test func what_does_not_work_here_is_dim() {
        let rows = common([
            command("使える", "⌘1"), command("ここでは使えない", "⌘2", spots: [.viewer, .kanban]),
            command("いまは使えない", "⌘3", ready: false), command("どちらも", "⌘4", spots: [.viewer], ready: false),
            command("ここだけ", "⌘5", spots: [.terminal]),
        ]).flatMap(\.rows)
        #expect(rows.map(\.isDim) == [false, true, true, true, false])
        let viewer = common([command("ビューワーだけ", "⌘2", spots: [.viewer])], at: .viewer).flatMap(\.rows)
        #expect(viewer.map(\.isDim) == [false])
    }

    // MARK: 番号の続くコマンド

    @Test func a_series_is_one_row() {
        let s = common([command("一覧", "⇧⌘E", "ワークスペース")] + workspaces() + [command("閉じる", "⌘K", "ワークスペース")])
        #expect(s.map { texts($0.rows) } == [["一覧|⇧⌘E", "ワークスペース 1〜9|⌘1 〜 ⌘9", "閉じる|⌘K"]])
        #expect(common(workspaces(3)).map { texts($0.rows) } == [["ワークスペース 1〜3|⌘1 〜 ⌘3"]])
    }

    /// 別の series と、series の無いものは、まとめない
    @Test func only_the_same_series_is_merged() {
        let tabs = (1...2).map { command("タブ \($0)", "⌥⌘\($0)", "ワークスペース", series: "tab") }
        let loose = (1...2).map { command("ふつう \($0)", "⌃\($0)", "ワークスペース") }
        #expect(common(workspaces() + tabs + loose).map { texts($0.rows) }
            == [["ワークスペース 1〜9|⌘1 〜 ⌘9", "タブ 1〜2|⌥⌘1 〜 ⌥⌘2", "ふつう 1|⌃1", "ふつう 2|⌃2"]])
    }

    @Test func a_series_is_dim_only_when_none_works() {
        func dim(_ c: [SheetCommand]) -> [Bool] { common(c).flatMap(\.rows).map(\.isDim) }
        #expect(dim(workspaces()) == [false])
        #expect(dim(workspaces { $0 == 1 }) == [false])
        #expect(dim(workspaces { $0 == 5 }) == [false])
        #expect(dim(workspaces { _ in false }) == [true])
        #expect(dim(workspaces(spots: [.viewer])) == [true])
        // 「ここの場所だが使えない」と「使えるがほかの場所」がそろっても、使えるものは無い
        #expect(dim([command("ワークスペース 1", "⌘1", ready: false, series: "w"), command("ワークスペース 2", "⌘2", spots: [.viewer], series: "w")]) == [true])
    }

    // MARK: 列に分ける

    /// `heights` を、順番のまま `count` 列以下に分けたときの、いちばん高い列の最小(総当たり)
    private func best(_ heights: ArraySlice<CGFloat>, _ count: Int) -> CGFloat {
        if heights.isEmpty { return 0 }
        if count == 1 { return heights.reduce(0, +) }
        return (1...heights.count).map { max(heights.prefix($0).reduce(0, +), best(heights.dropFirst($0), count - 1)) }.min()!
    }

    /// 長さ 0〜5 の全部の並びで、総当たりと同じ高さになる
    @Test func columns_are_the_best_split() {
        var lists: [[CGFloat]] = [[]]
        var last = lists
        for _ in 0..<5 {
            last = last.flatMap { l in [CGFloat(1), 3, 7].map { l + [$0] } }
            lists += last
        }
        lists += [[180, 90, 260, 40, 120, 75, 200, 60], [10, 10, 10, 10, 10, 10, 100], [100, 10, 10, 10, 10, 10, 10]]
        for heights in lists {
            for count in 1...4 {
                let c = CheatSheet.columns(heights, count: count)
                #expect(c.flatMap { $0 } == Array(heights.indices), "\(heights) \(count): \(c)")
                #expect(c.count <= count && c.allSatisfy { !$0.isEmpty }, "\(heights) \(count): \(c)")
                // 順番が違う答えでも、範囲の外を読んで落ちないようにする
                let tallest = c.map { $0.filter(heights.indices.contains).reduce(0) { $0 + heights[$1] } }.max() ?? 0
                #expect(tallest == best(heights[...], count), "\(heights) \(count): \(c)")
            }
        }
    }

    // MARK: 1枚に収める

    @Test func a_longer_section_is_taller() {
        let heights = (1...12).compactMap { n in common((0..<n).map { command("操作 \($0)番", "⌘A") }).first.map(CheatSheet.height) }
        #expect(heights.count == 12 && heights[0] > 0)
        #expect(zip(heights, heights.dropFirst()).allSatisfy { $0 < $1 }, "\(heights)")
    }

    /// 1400×900 なら、どこにいても、全部が1枚に入る
    @Test func everything_fits_a_usual_window() {
        for here in AppSpot.allCases {
            let s = CheatSheet.sections(at: here, commands: realistic())
            #expect(s.filter { $0.kind == .common }.flatMap(\.rows).count == 20)
            #expect(s.filter { $0.kind == .elsewhere }.count == 6)
            let p = CheatSheet.plan(s, in: CGSize(width: 1400, height: 900))
            #expect(p.fits, "\(here.rawValue)")
            #expect(p.columns.flatMap { $0 } == s, "\(here.rawValue)")
        }
    }

    /// 狭くても、いまいる所のものと、どこでも使うものは残る
    @Test func a_small_window_keeps_here_and_common() {
        for here in AppSpot.allCases {
            let s = CheatSheet.sections(at: here, commands: realistic())
            let p = CheatSheet.plan(s, in: CGSize(width: 420, height: 360))
            #expect(p.columns.flatMap { $0 }.filter { $0.kind != .elsewhere } == s.filter { $0.kind != .elsewhere }, "\(here.rawValue)")
        }
        // どうやっても入らない量なら、入らないと答え、それでも落とさない
        let s = CheatSheet.sections(at: .viewer, commands: realistic(200))
        let p = CheatSheet.plan(s, in: CGSize(width: 420, height: 360))
        #expect(!p.fits)
        #expect(p.columns.flatMap { $0 } == s.filter { $0.kind != .elsewhere })
    }

    /// どの大きさでも、中身は「全部」か「ほかの場所を外したもの」のどちらかで、順番も変わらない。入ると答えたら、本当に入っている
    @Test func a_plan_never_loses_anything_silently() {
        for here in AppSpot.allCases {
            let s = CheatSheet.sections(at: here, commands: realistic()), kept = s.filter { $0.kind != .elsewhere }
            for width in stride(from: CGFloat(300), through: 2000, by: 170) {
                for height in stride(from: CGFloat(200), through: 1400, by: 120) {
                    let p = CheatSheet.plan(s, in: CGSize(width: width, height: height)), flat = p.columns.flatMap { $0 }
                    let at = "\(here.rawValue) \(width)x\(height)"
                    #expect(flat == s || flat == kept, "\(at)")
                    #expect(p.columns.allSatisfy { !$0.isEmpty }, "\(at)")
                    if p.fits {
                        #expect(p.columns.allSatisfy { $0.map(CheatSheet.height).reduce(0, +) <= height }, "\(at)")
                    } else {
                        #expect(flat == kept, "\(at)")
                    }
                    // 読めない細さの列にして、入ったことにしない
                    if p.columns.count > 1 { #expect(width / CGFloat(p.columns.count) >= 180, "\(at): \(p.columns.count) 列") }
                }
            }
        }
    }

    /// 低くしていくと、全部 → ほかの場所を外す → 入らない、の順に変わる
    @Test func elsewhere_is_dropped_before_giving_up() {
        let s = CheatSheet.sections(at: .terminal, commands: realistic())
        let steps = stride(from: CGFloat(900), through: 60, by: -10).map { h -> Int in
            let p = CheatSheet.plan(s, in: CGSize(width: 1400, height: h))
            return !p.fits ? 2 : p.columns.flatMap { $0 } == s ? 0 : 1
        }
        #expect(steps == steps.sorted(), "\(steps)")
        #expect(Set(steps) == [0, 1, 2], "\(steps)")
    }
}
