import AppKit
import GarenneLogic
import SwiftUI

// コマンドパレット(⌘⇧P):メニューの操作を、打って探して使う。キーのあるものは、右にそのキーを出す。
// 見た目と手触りは、切り替えの画面(⌘P)と同じ部品(PickerOverlay)

@MainActor
final class PaletteState: ObservableObject {
    static let shared = PaletteState()
    @Published private(set) var isOpen = false
    @Published var query = ""
    @Published var selected: String?
    /// 最近パレットから使ったもの(新しい順)。記録から読む
    private(set) var recent: [String] = PaletteLog.recent()
    static let recentCount = 5

    func toggle() { isOpen ? close() : open() }

    private let keys = KeyReturn()

    /// 後ろの画面(答えるモード・看板・ワークスペースの一覧)は閉じずに、上に重ねる。使った操作が、メニューから使ったのと
    /// 同じところで、同じように動くように(⌘P は、移る先を選ぶ画面なので閉じる)
    func open() {
        guard !isOpen else { return }
        SwitcherState.shared.close()
        let from = SheetState.shared.isOpen
        SheetState.shared.close()
        keys.hold(from: from)
        (query, selected, isOpen) = ("", nil, true)
        SwitcherState.releaseKeys()
    }

    func close() {
        guard isOpen else { return }
        (isOpen, query) = (false, "")
        // `run` は、このあとすぐに動かす
        keys.giveBack(keep: 0.5)
    }

    /// 閉じて、元のところにキーが戻ってから動かす
    func run(_ c: AppCommand, _ openWindow: OpenWindowAction) {
        guard c.isReady(), !c.isMissing() else { return }
        close()
        recent = [c.id] + recent.filter { $0 != c.id }
        if !c.unlogged { PaletteLog.ran(c) }
        whenFocused { c.run(openWindow) }
    }

    private func whenFocused(_ tries: Int = 10, _ f: @escaping @MainActor () -> Void) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.02) {
            MainActor.assumeIsolated {
                let w = KeyReturn.window
                if tries == 0 || !(w?.firstResponder == nil || w?.firstResponder === w) { f() } else { self.whenFocused(tries - 1, f) }
            }
        }
    }
}

/// 窓に重ねて出すあいだ、キーを受けていたものと選んであった文を覚えておき、閉じたら戻す(コマンドパレットとショートカットの一覧)
@MainActor
final class KeyReturn {
    private weak var before: NSResponder?
    /// 書く欄で選んでいたところ(カーソルの位置)
    private var selection: NSRange?
    static var window: NSWindow? { NSApp.windows.first { AppDelegate.isMain($0) } }

    /// `from`:もう片方の重ねたものから、直に移ったか
    func hold(from other: Bool) {
        let r = Self.window?.firstResponder
        // 書く欄は、打つあいだだけ窓の共用の欄を借りているので、欄そのものを覚える
        let editor = (r as? NSTextView).flatMap { $0.isFieldEditor ? $0 : nil }
        before = editor?.delegate as? NSResponder ?? r
        selection = editor?.selectedRange()
        Quote.shared.hold(keeping: other)
    }

    /// 作業の窓か、その吹き出しか
    static func covers(_ w: NSWindow?) -> Bool { w != nil && (w === window || w?.parent === window) }

    /// 閉じたことにしてから呼ぶ。選んであった文は、`keep` 秒だけ残す(選んだ操作が、あとから動くとき)
    func giveBack(keep: Double) {
        let window = Self.window
        // 元のところにキーを戻す。もう無ければ、手前のペインに戻す(重ねた画面が出ていれば、その画面が受け直す)
        if let v = before as? NSView, let w = v.window, Self.covers(w), !v.isHiddenOrHasHiddenAncestor, w.makeFirstResponder(v) {
            // 欄に戻しただけだと、書いた文の全部が選ばれ、続けて打つと消える
            if let at = selection, let t = w.firstResponder as? NSTextView, t.isFieldEditor, NSMaxRange(at) <= (t.string as NSString).length { t.setSelectedRange(at) }
        } else if SwitcherState.takesKeys {
            window?.makeFirstResponder(nil)
        } else {
            Workspace.shared.refocus()
        }
        (before, selection) = (nil, nil)
        // 選んであった文は、この回に使う分だけ
        DispatchQueue.main.asyncAfter(deadline: .now() + keep) {
            MainActor.assumeIsolated { if !PaletteState.shared.isOpen, !SheetState.shared.isOpen { Quote.shared.release() } }
        }
    }
}

/// パレットから使ったものの記録(`$XDG_STATE_HOME/garenne/screen/palette.jsonl`)。名前とキーの有無だけを残し、打った字は残さない
enum PaletteLog {
    private static let file = "palette.jsonl"

    @MainActor static func ran(_ c: AppCommand) {
        ViewerLog.write("run", to: file, ["command": c.id, "key": c.key != nil])
    }

    /// 新しい順の、重なりの無い名前。終わりの 64 KB だけを読む
    static func recent() -> [String] {
        guard let h = FileHandle(forReadingAtPath: Launch.stateDir() + "/" + file) else { return [] }
        defer { try? h.close() }
        let end = (try? h.seekToEnd()) ?? 0
        try? h.seek(toOffset: end > 65536 ? end - 65536 : 0)
        var seen = Set<String>()
        return ((try? h.readToEnd()) ?? Data()).split(separator: 0x0A).reversed().compactMap { l in
            (try? JSONSerialization.jsonObject(with: Data(l)) as? [String: Any])?["command"] as? String
        }.filter { seen.insert($0).inserted }
    }
}

struct PaletteOverlay: View {
    @ObservedObject private var state = PaletteState.shared
    // 使えるか・ワークスペースの名前・入り切りの印が変わったら、描き直す
    @ObservedObject private var ws = Workspace.shared
    @ObservedObject private var model = SessionsModel.shared
    @ObservedObject private var answer = AnswerState.shared
    @Environment(\.openWindow) private var openWindow

    /// いま出せる操作。並べ方と絞り込みは `PaletteList` が決める
    private static var items: [PaletteItem] {
        Commands.now.filter { $0.id != "palette" && !$0.isMissing() }.map { c in
            PaletteItem(id: c.id, title: c.title, words: [c.words, c.detail() ?? ""].joined(separator: " "), group: c.group.rawValue, ready: c.isReady())
        }
    }

    static func sections(_ query: String, recent: [String]) -> [PaletteList.Section] {
        PaletteList.sections(items, groups: AppCommand.Group.allCases.map(\.rawValue), recent: recent, atMost: PaletteState.recentCount, query)
    }

    var body: some View {
        if state.isOpen {
            let sections = Self.sections(state.query, recent: state.recent)
            let commands = Dictionary(Commands.now.map { ($0.id, $0) }) { first, _ in first }
            PickerOverlay(query: $state.query, selected: $state.selected,
                          ids: sections.flatMap(\.items).filter(\.ready).map(\.id),
                          isEmpty: sections.isEmpty, placeholder: "操作を探す(名前・読み・英語)",
                          hint: "↑↓ で選ぶ · ⏎ で使う · esc で閉じる",
                          best: { PaletteList.best(Self.items, state.query) },
                          onSubmit: { id in Commands.now.first { $0.id == id }.map { state.run($0, openWindow) } },
                          onCancel: { state.close() }, header: { EmptyView() }, footer: { EmptyView() }) { pointer in
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(sections) { s in
                        Text(s.title).font(.caption.bold()).foregroundStyle(.secondary)
                            .padding(.horizontal, 10).padding(.top, 8).padding(.bottom, 2)
                        ForEach(s.items) { i in if let c = commands[i.id] { row(c, pointer, group: s.mixed ? i.group : nil) } }
                    }
                }
                .padding(8)
            }
        }
    }

    @ViewBuilder private func row(_ c: AppCommand, _ pointer: PickerPointer, group: String?) -> some View {
        let ready = c.isReady()
        let line = HStack(spacing: 8) {
            Image(systemName: "checkmark").opacity(c.isOn?() ?? false ? 1 : 0).frame(width: 16)
                .accessibilityHidden(!(c.isOn?() ?? false))
            Text(c.title).lineLimit(1)
            if let d = c.detail() { Text(d).foregroundStyle(.secondary).lineLimit(1) }
            // 何に対する操作か
            if let group { Text(group).font(.caption).foregroundStyle(.secondary).lineLimit(1).fixedSize() }
            Spacer()
            if let k = c.key { Text(k.label).foregroundStyle(.secondary) }
        }
        .padding(.vertical, 4)
        if ready {
            line.pickerRow(id: c.id, selected: $state.selected, pointer: pointer) { state.run(c, openWindow) }.help(c.about)
        } else {
            line.opacity(0.4).padding(.horizontal, 10).padding(.vertical, 2).id(c.id).help("いまは使えない")
        }
    }
}
