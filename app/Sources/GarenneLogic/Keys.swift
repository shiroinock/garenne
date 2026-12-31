import AppKit
import SwiftUI

// 画面ごとのキー。キーを処理するコードと、ショートカットの一覧(CheatSheet)の両方が、ここの enum を使う
// (キーを足したのに、一覧に出し忘れることが無いように)

/// 操作のキー(⌘⇧D など)。メニューに付けるものと、画面に出す文を、同じところから作る
public struct CommandKey: Sendable {
    public let key: KeyEquivalent
    public let modifiers: EventModifiers

    public init(_ key: Character, _ modifiers: EventModifiers = .command) { (self.key, self.modifiers) = (KeyEquivalent(key), modifiers) }

    public var shortcut: KeyboardShortcut { KeyboardShortcut(key, modifiers: modifiers) }

    /// メニューと同じ並び(⌃⌥⇧⌘)の文
    public var label: String {
        [(EventModifiers.control, "⌃"), (.option, "⌥"), (.shift, "⇧"), (.command, "⌘")]
            .filter { modifiers.contains($0.0) }.map(\.1).joined() + (key.character == "\r" ? "↩" : String(key.character).uppercased())
    }

    /// `chars` は `charactersIgnoringModifiers`。⌃⌥⇧⌘ のほかのフラグ(Caps Lock など)は見ない
    func matches(_ chars: String?, _ flags: NSEvent.ModifierFlags) -> Bool {
        let held = [(NSEvent.ModifierFlags.control, EventModifiers.control), (.option, .option), (.shift, .shift), (.command, .command)]
            .filter { flags.contains($0.0) }.reduce(into: EventModifiers()) { $0.insert($1.1) }
        return chars?.lowercased() == String(key.character) && held == modifiers
    }

    /// 質問に答える・答えたのを取り消す(答えるモードと質問のペイン)
    public static let send = CommandKey("\r"), undo = CommandKey("z")
}

/// 操作を使うところ
public enum AppSpot: String, CaseIterable, Sendable {
    case terminal = "ターミナル", viewer = "ビューワー", ask = "質問のペイン", answer = "答えるモード", slides = "読んでいない出来事", kanban = "看板", overview = "ワークスペースの一覧"
    public static let everywhere = Set(allCases)
}

/// 一覧の1行の中身
public struct KeyLine: Hashable, Sendable {
    public let title: String
    public let keys: String
    public init(_ title: String, _ keys: String) { (self.title, self.keys) = (title, keys) }
}

private func digit(_ chars: String?) -> Int? { chars.flatMap { Int($0) }.flatMap { (0...9).contains($0) ? $0 : nil } }

/// ターミナルのペインが受けているときのキー(ほかのキーは、中のプログラムに渡す)
public enum TerminalKey: CaseIterable, Hashable, Sendable {
    case find, findNext, findPrevious

    public init?(chars: String?, modifiers: NSEvent.ModifierFlags) {
        guard let k = Self.allCases.first(where: { $0.key.matches(chars, modifiers) }) else { return nil }
        self = k
    }

    public var key: CommandKey {
        switch self {
        case .find: CommandKey("f")
        case .findNext: CommandKey("g")
        case .findPrevious: CommandKey("g", [.command, .shift])
        }
    }

    /// 一致のあいだを移る向き(検索を始めるキーなら nil)
    public var move: PaneSearch.Move? {
        switch self {
        case .find: nil
        case .findNext: .older
        case .findPrevious: .newer
        }
    }

    public var line: KeyLine {
        switch self {
        case .find: KeyLine("ペインの中を検索", key.label)
        case .findNext: KeyLine("次の一致(上へ)", key.label)
        case .findPrevious: KeyLine("前の一致(下へ)", key.label)
        }
    }
}

/// ビューワーが受けているときのキー
public enum ViewerKey: CaseIterable, Hashable, Sendable {
    case find, findNext, findPrevious, reload, zoomIn, zoomOut, actualSize, fit

    public init?(chars: String?, modifiers: NSEvent.ModifierFlags) {
        guard let k = Self.allCases.first(where: { $0.combos.contains { $0.matches(chars, modifiers) } }) else { return nil }
        self = k
    }

    /// 画面に出すキー
    public var key: CommandKey { combos[0] }

    private var combos: [CommandKey] {
        switch self {
        case .find: [CommandKey("f")]
        case .findNext: [CommandKey("g")]
        case .findPrevious: [CommandKey("g", [.command, .shift])]
        case .reload: [CommandKey("r")]
        // 「+」は、US の配列では ⌘=(⇧ を押しても)、JIS では ⌘; に当たる。⌘0 と ⌘9 は、メニューが使っている
        case .zoomIn: [CommandKey("+"), CommandKey("="), CommandKey(";"), CommandKey("+", [.command, .shift])]
        case .zoomOut: [CommandKey("-")]
        case .actualSize: [CommandKey("0", [.command, .option])]
        case .fit: [CommandKey("9", [.command, .option])]
        }
    }

    public var line: KeyLine {
        switch self {
        case .find: KeyLine("ファイルの中を検索", key.label)
        case .findNext: KeyLine("次の一致", key.label)
        case .findPrevious: KeyLine("前の一致", key.label)
        case .reload: KeyLine("読み直す", key.label)
        case .zoomIn: KeyLine("画像を拡大", key.label)
        case .zoomOut: KeyLine("画像を縮小", key.label)
        case .actualSize: KeyLine("画像を等倍にする", key.label)
        case .fit: KeyLine("画像の全体を出す", key.label)
        }
    }
}

/// 答えるモードのキー(文を書いているあいだと、ターミナルに打っているあいだは、受けない)
public enum AnswerKey: CaseIterable, Hashable, Sendable {
    case close, down, up, left, right, press, nextStop, previousStop, detail, choose

    /// ⌘⌃⌥ を押しているときは、呼ばない
    public init?(code: UInt16, chars: String?, shift: Bool) {
        switch code {
        // 選んだ文を伸び縮みさせるキーは、奪わない
        case 123...126 where shift: return nil
        case 53: self = .close
        case 125: self = .down
        case 126: self = .up
        case 123: self = .left
        case 124: self = .right
        case 36, 76, 49: self = .press
        case 48: self = shift ? .previousStop : .nextStop
        default:
            guard let n = digit(chars) else { return nil }
            self = n == 0 ? .detail : .choose
        }
    }

    public var line: KeyLine {
        switch self {
        case .up, .down: KeyLine("質問や選択肢を移る", "↑ ↓")
        case .left, .right: KeyLine("一覧と質問を行き来する", "← →")
        case .press: KeyLine("選ぶ", "↩ / space")
        case .choose: KeyLine("選択肢を番号で選ぶ", "1〜9")
        case .detail: KeyLine("「くわしく」を開く・閉じる", "0")
        case .nextStop, .previousStop: KeyLine("選択肢と入力欄を順に移る", "tab / ⇧tab")
        case .close: KeyLine("閉じる", "esc")
        }
    }
}

/// 看板のキー
public enum KanbanKey: CaseIterable, Hashable, Sendable {
    case close, down, up

    public init?(code: UInt16) {
        switch code {
        case 53: self = .close
        case 125: self = .down
        case 126: self = .up
        default: return nil
        }
    }

    public var line: KeyLine {
        switch self {
        case .up, .down: KeyLine("詳細の経過・定期の作業を選ぶ", "↑ ↓")
        case .close: KeyLine("前に戻る・看板を閉じる", "esc")
        }
    }
}

/// ワークスペースの一覧のキー
public enum OverviewKey: CaseIterable, Hashable, Sendable {
    case left, right, down, up, open, close, go

    /// `plain` は、⌘⌃⌥ のどれも押していないか(数字だけが見る)
    public init?(code: UInt16, chars: String?, plain: Bool) {
        switch code {
        case 123: self = .left
        case 124: self = .right
        case 125: self = .down
        case 126: self = .up
        case 36, 76: self = .open
        case 53: self = .close
        default:
            guard plain, let n = digit(chars), n > 0 else { return nil }
            self = .go
        }
    }

    public var line: KeyLine {
        switch self {
        case .left, .right, .up, .down: KeyLine("ワークスペースを選ぶ", "← → ↑ ↓")
        case .open: KeyLine("選んだワークスペースに移る", "↩")
        case .go: KeyLine("番号のワークスペースに移る", "1〜9")
        case .close: KeyLine("閉じる", "esc")
        }
    }
}

/// 質問のペインのキー(数字は、文の欄にいないあいだ)
public enum AskKey: CaseIterable, Hashable, Sendable {
    case choose, send

    public init?(chars: String?, modifiers: NSEvent.ModifierFlags) {
        if CommandKey.send.matches(chars, modifiers) {
            self = .send
        } else if modifiers.isDisjoint(with: [.command, .control, .option]), let n = digit(chars), n > 0 {
            self = .choose
        } else { return nil }
    }

    public var line: KeyLine {
        switch self {
        case .choose: KeyLine("選択肢を番号で選ぶ", "1〜9")
        case .send: KeyLine("答える", CommandKey.send.label)
        }
    }
}
