import AppKit
import Combine
import SwiftUI

// 質問のペイン:答えるモードから、質問をペインやワークスペースに移したもの。書きかけは質問の ID ごとにモデルが持つので、そのまま続きを
// 書ける。書いたリードのターミナルは、ふつうのセッションのペインとして隣に並ぶ(`Workspace.openAsk`)。

/// 質問のペインで覚えておくこと。view の @State は、ワークスペースを替えて窓から外れると消えるので、NSView のほうで持つ
@MainActor
final class AskMemory: ObservableObject {
    /// 最後に見えた中身(答えたあとも、閉じるまでは何の質問だったかを出しておく)
    @Published private(set) var last: Ask?
    /// ここの質問に答えたなら、それ
    @Published private(set) var answered: AnsweredAsk?
    /// 文の欄に受け手を移すよう頼んだ回数
    @Published var writes = 0
    private var watch: [AnyCancellable] = []

    init(_ id: String, _ model: SessionsModel) {
        watch = [
            // 同じ質問が、返事が付いてまた出ることがある
            model.$asks.map { $0.first { $0.id == id } }.removeDuplicates().sink { [weak self] a in
                if let self, let a { (last, answered) = (a, nil) }
            },
            model.$answered.dropFirst().sink { [weak self] all in if let a = all.first, a.ask == id { self?.answered = a } },
        ]
    }
}

/// ペインの中身の NSView。文の欄にいないあいだは、数字で選び、⌘↩ で答える
final class AskPaneView: NSHostingView<AnyView> {
    private let ask: String
    private let pane: UUID
    let memory: AskMemory
    private var watch: NSKeyValueObservation?
    private var hadFocus = false

    init(ask: String, pane: UUID) {
        (self.ask, self.pane, memory) = (ask, pane, AskMemory(ask, .shared))
        super.init(rootView: AnyView(EmptyView()))
        rootView = AnyView(AskPane(id: ask, model: .shared, memory: memory) { [weak self] in self?.take() })
        // 中身の大きさで、ペインの大きさを決めさせない
        sizingOptions = []
    }

    required init(rootView: AnyView) { fatalError("ask が要る") }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("使わない") }

    // MARK: キーの受け手

    override var acceptsFirstResponder: Bool { true }

    /// その受け手が、どれかの質問のペインの中にあるか
    static func contains(_ r: NSResponder?) -> Bool {
        var v = r as? NSView
        while let at = v, !(at is AskPaneView) { v = at.superview }
        return v != nil
    }

    private var responder: NSView? { (window?.firstResponder as? NSView).flatMap { $0.isDescendant(of: self) ? $0 : nil } }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        (watch, hadFocus) = (nil, false)
        watch = window?.observe(\.firstResponder) { [weak self] _, _ in MainActor.assumeIsolated { self?.moved() } }
    }

    /// 中のどれか(文の欄も)が受け手になったら、このペインを手前にする。書いていた欄が消えて(本体とのつなぎが切れたときなど)
    /// 受け手がいなくなったら、受け直す
    private func moved() {
        let has = responder != nil, had = hadFocus
        hadFocus = has
        if has, !had { DispatchQueue.main.async { [pane] in Workspace.shared.noteFocus(pane: pane) } }
        guard had, !has else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self, let w = window, w.firstResponder === w, Workspace.shared.focused == pane, !SwitcherState.takesKeys else { return }
            w.makeFirstResponder(self)
        }
    }

    /// 押したところが受け手にならないもの(余白・選択肢など)でも、キーを受ける。枠だけがここに付いて、打ったキーが隣のターミナルに
    /// 届かないように。文を選んでいるときは、選んだままにする
    private func take() {
        DispatchQueue.main.async { [weak self] in
            guard let self, !SwitcherState.takesKeys else { return }
            if let r = responder {
                guard let t = r as? NSText, !t.isEditable, t.selectedRange.length == 0 else { return }
            }
            window?.makeFirstResponder(self)
        }
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        if hit != nil, let e = NSApp.currentEvent, e.type == .leftMouseDown, e.window === window, responder == nil { take() }
        return hit
    }

    // MARK: キー

    private var current: Ask? { SessionsModel.shared.asks.first { $0.id == ask } }

    override func keyDown(with e: NSEvent) {
        // 重ねた画面の後ろで見えないあいだは、答えない
        guard !SwitcherState.takesKeys, e.modifierFlags.intersection([.command, .control, .option]).isEmpty, let a = current,
              let n = e.charactersIgnoringModifiers.flatMap(Int.init), a.choices.indices.contains(n - 1) else { return super.keyDown(with: e) }
        var d = SessionsModel.shared.drafts[a.id] ?? AskDraft()
        guard !d.sending else { return }
        d.choice = a.choices[n - 1].key
        SessionsModel.shared.drafts[a.id] = d
        // 文の要るものは、そのまま書けるように
        if a.choices[n - 1].text != nil { memory.writes += 1 }
    }

    override func performKeyEquivalent(with e: NSEvent) -> Bool {
        guard e.modifierFlags.intersection([.command, .control, .option, .shift]) == .command, e.charactersIgnoringModifiers == "\r",
              let r = responder, !SwitcherState.takesKeys else { return super.performKeyEquivalent(with: e) }
        // 変換の途中の文は、まだ書きかけに入っていない。すぐ送るので、欠けたまま送らないように、変換を終えるのを待つ
        if (r as? NSTextView)?.hasMarkedText() == true { return false }
        if let a = current, AnswerState.ready(a, SessionsModel.shared.drafts[a.id]) { SessionsModel.shared.answer(a) }
        return true
    }
}

private struct AskPane: View {
    let id: String
    @ObservedObject var model: SessionsModel
    @ObservedObject var memory: AskMemory
    let touched: () -> Void
    /// 背が低いか。長い説明や画像の下に選択肢が隠れて、見えないまま数字で選べてしまうので、選ぶところを先に出す
    @State private var low = false

    var body: some View {
        let ask = model.asks.first { $0.id == id }
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                if let ask {
                    AskCard(model: model, ask: ask, answersFirst: low, writes: memory.writes)
                    Text("1〜9 選ぶ   ⌘↩ 答える   ⌘⇧A 答えるモードで開く").font(.callout).foregroundStyle(.secondary)
                } else {
                    if let last = memory.last { Text(last.question).font(.headline).textSelection(.enabled) }
                    // つながっていないあいだは、質問が無くなったのではなく、読めないだけ
                    Text(model.linked ? closed : AnswerText.offline).foregroundStyle(.secondary)
                    if model.linked { Button("ペインを閉じる") { Workspace.shared.closeAsk(id) } }
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .onGeometryChange(for: Bool.self, of: { $0.size.height < 640 }) { low = $0 }
        .background(Color(nsColor: .windowBackgroundColor))
        .simultaneousGesture(TapGesture().onEnded(touched))
    }

    private var closed: String {
        memory.answered.map { AnswerText.sent($0.choice ?? $0.said ?? "") } ?? AnswerText.gone
    }
}
