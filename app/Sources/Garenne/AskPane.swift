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
    /// 書いていた欄(余白や選択肢を押して離れたら無し)。受け手が戻ったら、そこに戻す
    var field: AskCard.Field?
    /// `field` に受け手を移すよう頼んだ回数
    @Published var writes = 0
    /// 選択肢の全部が見えているか
    var sees = false { didSet { if oldValue, !sees { revealed = false } } }
    /// 選択肢が、少しでも見えているか(全部は入りきらないものも、画面から外れたら、また見せるところから)
    var glimpses = false { didSet { if oldValue, !glimpses { revealed = false } } }
    /// 見えていないときに押した数字で、選択肢までスクロールした(全部は入りきらないこともあるので、次は選べるようにする)
    private(set) var revealed = false
    /// 選択肢までスクロールするよう頼んだ回数
    @Published private(set) var reveals = 0
    private var watch: [AnyCancellable] = []

    func reveal() {
        revealed = true
        reveals += 1
    }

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
        rootView = AnyView(AskPane(id: ask, model: .shared, memory: memory, touched: { [weak self] in self?.take() }, back: { [weak self] in self?.resume() })
            .onExitCommand { [weak self] in self?.take(leave: true) })
        // 中身の大きさで、ペインの大きさを決めさせない
        sizingOptions = []
    }

    required init(rootView: AnyView) { fatalError("ask が要る") }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("使わない") }

    // MARK: キーの受け手

    override var acceptsFirstResponder: Bool { true }

    /// ほかの画面から戻ったときなど。書いている途中だったなら、その欄に戻す(続けて打った数字で、選択肢が替わらないように)
    override func becomeFirstResponder() -> Bool {
        let ok = super.becomeFirstResponder()
        if ok { DispatchQueue.main.async { [weak self] in self?.resume() } }
        return ok
    }

    private func resume() {
        guard memory.field != nil, current != nil, window?.firstResponder === self, !SwitcherState.takesKeys else { return }
        write()
    }

    /// 文の欄に移り、続きを書けるよう、カーソルを終わりに置く(移っただけだと全部が選ばれ、打つと消える)
    private func write() {
        memory.writes += 1
        // 欄に移るのは、描き直したあと。混んでいると遅れるので、移るまで見る
        func end(_ left: Int) {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.02) { [weak self] in
                guard let self, memory.field != nil else { return }
                guard let t = responder as? NSTextView, t.isEditable else { return left > 0 ? end(left - 1) : () }
                // もう打ち始めていれば、触らない
                guard !t.hasMarkedText(), t.selectedRange().length == (t.string as NSString).length else { return }
                t.setSelectedRange(NSRange(location: (t.string as NSString).length, length: 0))
            }
        }
        end(100)
    }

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
    /// 届かないように。文を選んでいるときは、選んだままにする。`leave` なら、書いていた欄や、選んだ文からも離れる
    private func take(leave: Bool = false) {
        DispatchQueue.main.async { [weak self] in
            guard let self, !SwitcherState.takesKeys else { return }
            // 押した時点で、もう受けている。前に書いていた欄には戻さない
            if window?.firstResponder === self { memory.field = nil; return }
            if let r = responder {
                guard let t = r as? NSText, leave || (!t.isEditable && t.selectedRange.length == 0) else { return }
            }
            memory.field = nil
            window?.makeFirstResponder(self)
        }
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        if hit != nil, let e = NSApp.currentEvent, e.type == .leftMouseDown, e.window === window {
            // 欄の外を押したら、書いていた欄から出る(数字で選び直せるように)。文の上なら、引いて選び始めたのかもしれないので、離してから
            // 決める(`TapGesture`)
            if !(hit is NSText || hit is NSTextField) { take(leave: true) }
        }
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
        // 押し続けて、見せるのと選ぶのが続けて起きないように
        guard !e.isARepeat else { return }
        // 選択肢が画面の外にあるなら、選ばずに、まず見せる(大きい画像の下にあるときなど)
        guard memory.sees || memory.revealed else { return memory.reveal() }
        d.choice = a.choices[n - 1].key
        SessionsModel.shared.drafts[a.id] = d
        // 文の要るものは、そのまま書けるように
        memory.field = a.choices[n - 1].text == nil ? nil : d.choice == AskDraft.other ? .note : .text
        if memory.field != nil { write() }
    }

    override func performKeyEquivalent(with e: NSEvent) -> Bool {
        guard e.modifierFlags.intersection([.command, .control, .option, .shift]) == .command, e.charactersIgnoringModifiers == "\r",
              let r = responder, !SwitcherState.takesKeys else { return super.performKeyEquivalent(with: e) }
        // 変換の途中の文は、まだ書きかけに入っていない。すぐ送るので、欠けたまま送らないように、変換を終えるのを待つ
        if (r as? NSTextView)?.hasMarkedText() == true { return false }
        if let a = current, AnswerState.ready(a, SessionsModel.shared.drafts[a.id]) { Self.send(a) }
        return true
    }

    /// 答える。断られたときに、このペインが見えていなければ(ほかのワークスペースに移った、など)、わけを窓の下に出す
    static func send(_ a: Ask) {
        let model = SessionsModel.shared, d = model.drafts[a.id], c = a.choices.first { $0.key == d?.choice }
        let label = c.map { $0.key == AskDraft.other ? d?.said($0) ?? "" : $0.label } ?? ""
        model.answer(a) { why in
            guard SwitcherState.takesKeys || !Workspace.shared.panes.contains(where: { $0.content == .ask(a.id) }) else { return }
            SessionsModel.shared.error = AnswerText.refused(label, why)
        }
    }
}

private struct AskPane: View {
    let id: String
    @ObservedObject var model: SessionsModel
    @ObservedObject var memory: AskMemory
    let touched: () -> Void
    /// 質問がまた見えた(本体とつながり直したときなど)
    let back: () -> Void
    /// ペインの高さ
    @State private var height: CGFloat = 0

    /// 背が低いときは、長い説明の下に選択肢が隠れるので、選ぶところを先に出す
    private var low: Bool { height < 640 }

    var body: some View {
        let ask = model.asks.first { $0.id == id }
        ScrollViewReader { proxy in ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                if let ask {
                    AskCard(model: model, ask: ask, answersFirst: low, memory: memory, writes: memory.writes, send: { AskPaneView.send(ask) })
                        .environment(\.pictureCap, height * 0.7)
                        .onAppear { DispatchQueue.main.async(execute: back) }
                    Text("1〜9 選ぶ   esc 欄から出る   ⌘↩ 答える   ⌘⇧A 答えるモードで開く").font(.callout).foregroundStyle(.secondary)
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
        .onChange(of: memory.reveals) { proxy.scrollTo(AskCard.choicesID, anchor: .center) }
        }
        .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { height = $0 }
        .background(Color(nsColor: .windowBackgroundColor))
        .simultaneousGesture(TapGesture().onEnded(touched))
    }

    private var closed: String {
        memory.answered.map { AnswerText.sent($0.choice ?? $0.said ?? "") } ?? AnswerText.gone
    }
}
