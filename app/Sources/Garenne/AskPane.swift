import AppKit
import SwiftUI

// 質問のペイン:答えるモードから、質問をペインやワークスペースに移したもの。書きかけは質問の ID ごとにモデルが持つので、そのまま続きを
// 書ける。書いたリードのターミナルは、ふつうのセッションのペインとして隣に並ぶ(`Workspace.openAsk`)。

/// ペインの中身の NSView。文の欄にいないあいだは、数字で選び、⌘↩ で答える
final class AskPaneView: NSHostingView<AnyView> {
    private let ask: String
    private let onFocus: () -> Void

    init(ask: String, onFocus: @escaping () -> Void) {
        self.ask = ask
        self.onFocus = onFocus
        super.init(rootView: AnyView(AskPane(id: ask, model: .shared, touched: onFocus)))
        // 中身の大きさで、ペインの大きさを決めさせない
        sizingOptions = []
    }

    required init(rootView: AnyView) { fatalError("ask が要る") }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("使わない") }

    override var acceptsFirstResponder: Bool { true }

    override func becomeFirstResponder() -> Bool {
        let ok = super.becomeFirstResponder()
        // 受け手が移っている途中で描き直しを起こさないよう、あとで伝える
        if ok { DispatchQueue.main.async { [weak self] in self?.onFocus() } }
        return ok
    }

    private var current: Ask? { SessionsModel.shared.asks.first { $0.id == ask } }

    override func keyDown(with e: NSEvent) {
        guard e.modifierFlags.intersection([.command, .control, .option]).isEmpty, let a = current,
              let n = e.charactersIgnoringModifiers.flatMap(Int.init), a.choices.indices.contains(n - 1) else { return super.keyDown(with: e) }
        var d = SessionsModel.shared.drafts[a.id] ?? AskDraft()
        guard !d.sending else { return }
        d.choice = a.choices[n - 1].key
        SessionsModel.shared.drafts[a.id] = d
    }

    override func performKeyEquivalent(with e: NSEvent) -> Bool {
        if e.modifierFlags.intersection([.command, .control, .option, .shift]) == .command, e.charactersIgnoringModifiers == "\r",
           let r = window?.firstResponder as? NSView, r.isDescendant(of: self) {
            if let a = current, AnswerState.ready(a, SessionsModel.shared.drafts[a.id]) { SessionsModel.shared.answer(a) }
            return true
        }
        return super.performKeyEquivalent(with: e)
    }
}

private struct AskPane: View {
    let id: String
    @ObservedObject var model: SessionsModel
    let touched: () -> Void
    /// 最後に見えた中身(答えたあとも、閉じるまでは何の質問だったかを出しておく)
    @State private var last: Ask?
    /// 背が低いか。長い説明や画像の下に選択肢が隠れて、見えないまま数字で選べてしまうので、選ぶところを先に出す
    @State private var low = false

    var body: some View {
        let ask = model.asks.first { $0.id == id }
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                if let ask {
                    AskCard(model: model, ask: ask, answersFirst: low)
                    Text("1〜9 選ぶ   ⌘↩ 答える   ⌘⇧A 答えるモードで開く").font(.callout).foregroundStyle(.secondary)
                } else {
                    if let last { Text(last.question).font(.headline).textSelection(.enabled) }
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
        .onAppear { last = ask }
        .onChange(of: ask) { if let ask { last = ask } }
    }

    private var closed: String {
        guard let last, let a = model.answered.first(where: { $0.question == last.question }) else { return AnswerText.gone }
        return AnswerText.sent(a.choice ?? a.said ?? "")
    }
}
