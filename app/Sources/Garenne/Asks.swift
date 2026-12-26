import AppKit
import SwiftUI

// 答え待ちの画面(設計の文書(非公開)の「5. 画面」)。ツールバーの「○ 件が人を待っている」から開き、質問に答える・
// 人を待っているセッションのペインを出す。

extension Ask: Identifiable {
    /// 人が決めることか(そうでなければ、リードか窓口が決めてよい)
    var onlyHuman: Bool { human ?? false }

    /// 何についての、誰からのものか
    @MainActor func source(_ model: SessionsModel) -> String {
        [task.map { title ?? $0 }, from.map { "\(model.name(of: $0)) から" }].compactMap { $0 }.joined(separator: " · ")
    }
}

/// 書きかけの答え。一覧を閉じても残るよう、モデルが質問の ID ごとに持つ
struct AskDraft: Equatable {
    var choice: String?
    /// 選んだものに添える文(要るものだけ。「どれでもない」の文は note に書く)
    var text = ""
    var note = ""
    var sending = false
    /// 答えが通った(次の一覧で、質問ごと消える)
    var sent = false
    var error: String?

    /// 「どれでもない(文で答える)」。エージェントが聞いたものにだけある
    static let other = "other"

    /// 選んだものに添える文
    func said(_ c: Choice) -> String { (c.key == Self.other ? note : text).trimmingCharacters(in: .whitespaces) }
}

/// 一覧を出しているか(試しの手順からも開くので、共有の1つを使う)
@MainActor
final class WaitingState: ObservableObject {
    static let shared = WaitingState()
    @Published var isOpen = false

    /// ペインを閉じる命令:一覧を開いているあいだは、一覧だけを閉じる(後ろのペインのシェルを止めないように)
    static func closeOr(_ f: () -> Void) {
        if shared.isOpen { shared.isOpen = false } else if OverviewState.shared.isOpen { OverviewState.shared.close() }
        else if InboxState.shared.isOpen { InboxState.shared.close() } else if BoardState.shared.isOpen { BoardState.shared.close() } else { f() }
    }
}

/// ツールバーの、重い処理(ビルド・試験・検査)の列の数。何も無ければ出さない
struct QueueBadge: View {
    @ObservedObject var model: SessionsModel

    static func shows(_ model: SessionsModel) -> Bool { model.queue.map { $0.running + $0.waiting > 0 } ?? false }

    var body: some View {
        if let q = model.queue, Self.shows(model) {
            Label(q.waiting > 0 ? "\(q.running)・待ち \(q.waiting)" : "\(q.running)", systemImage: "hourglass")
                .labelStyle(.titleAndIcon).monospacedDigit().foregroundStyle(.secondary).padding(.horizontal, 6)
                .help("重い処理の列:動いているもの \(q.running) 件、待っているもの \(q.waiting) 件。中身は `garenne queue` で見る")
        }
    }
}

/// ツールバーの、人を待っているものの印。押すと一覧を出す。待っているものが無ければ出さない
struct WaitingBadge: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var ws = Workspace.shared
    @ObservedObject private var state = WaitingState.shared

    var body: some View {
        // いま窓に出ているもの(見ればわかる)は数えない
        let sessions = model.waiting.filter { !ws.isShown($0) }
        let mine = model.asks.filter(\.onlyHuman)
        let others = model.asks.filter { !$0.onlyHuman }
        let n = mine.count + sessions.count
        // 開いているあいだは、最後の1件に答えても閉じずに、待っているものが無いと出す
        if n > 0 || !others.isEmpty || state.isOpen {
            Button {
                SwitcherState.shared.close()
                OverviewState.shared.close()
                state.isOpen.toggle()
            } label: {
                Label(n > 0 || others.isEmpty ? "\(n) 件が人を待っている" : "リードが対応中 \(others.count) 件",
                      systemImage: n > 0 ? "hand.raised.fill" : "ellipsis.bubble")
                    .labelStyle(.titleAndIcon)
                    .foregroundStyle(n > 0 ? .orange : .secondary)
            }
            .help("待っているものの一覧を出す")
            .popover(isPresented: $state.isOpen, arrowEdge: .bottom) {
                WaitingList(model: model, mine: mine, others: others, sessions: sessions)
            }
        }
    }
}

/// 待っているものの一覧
struct WaitingList: View {
    @ObservedObject var model: SessionsModel
    let mine: [Ask]
    let others: [Ask]
    let sessions: [SessionView]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if mine.isEmpty && others.isEmpty && sessions.isEmpty {
                    Text("待っているものは無い").foregroundStyle(.secondary)
                }
                if !mine.isEmpty {
                    header("あなたの答えを待っている")
                    ForEach(mine) { AskCard(model: model, ask: $0) }
                }
                if !sessions.isEmpty {
                    header("セッションが待っている(押すとペインを出す)")
                    ForEach(sessions) { s in
                        Button {
                            WaitingState.shared.isOpen = false
                            model.show(s)
                        } label: {
                            SessionRow(session: s, name: model.name(of: s.id), task: model.openTask(of: s.id)?.title).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
                if !others.isEmpty {
                    header("リードが対応中(ここから答えてもよい)")
                    ForEach(others) { AskCard(model: model, ask: $0) }
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(width: 520)
        .frame(maxHeight: 560)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func header(_ s: String) -> some View {
        Text(s).font(.caption.bold()).foregroundStyle(.secondary)
    }
}

/// 1つの質問。選んでから「答える」を押す(捨てる・やめるを、1回の押し間違いで決めないように)
struct AskCard: View {
    @ObservedObject var model: SessionsModel
    let ask: Ask

    var body: some View {
        let draft = Binding(get: { model.drafts[ask.id] ?? AskDraft() }, set: { model.drafts[ask.id] = $0 })
        let d = draft.wrappedValue
        let picked = ask.choices.first { $0.key == d.choice }
        VStack(alignment: .leading, spacing: 8) {
            Text(ask.source(model)).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                .help([ask.task, ask.from].compactMap { $0 }.joined(separator: "\n"))
            Text(ask.question).font(.headline).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if let b = ask.background {
                // 知らせの本文と同じに、URL とファイルを押せるようにする
                NoticeBody(text: b, cwd: model.cwd(of: ask))
            }
            Picker("答え", selection: draft.choice) {
                ForEach(ask.choices, id: \.key) { Text($0.label).tag(String?.some($0.key)) }
            }
            .pickerStyle(.radioGroup)
            .labelsHidden()
            // 「どれでもない」の文は、下の欄に書く。ほかの文(置き換え先の PR の題など)は、ひとことと取り違えないよう、欄を分ける
            if let picked, let what = picked.text, picked.key != AskDraft.other {
                AskField(what, text: draft.text)
            }
            HStack(alignment: .bottom) {
                AskField(hint(picked), text: Binding(get: { d.note }, set: { write($0, to: draft) }))
                Button(d.sending ? "送っている…" : "答える") { model.answer(ask) }
                    .disabled(picked.map { $0.text != nil && d.said($0).isEmpty } ?? true)
            }
            if let e = d.error {
                Text(e).font(.caption).foregroundStyle(.red).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .disabled(d.sending)
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(.quaternary.opacity(0.5)))
        .environment(\.openURL, OpenURLAction { url in
            NoticeText.open(url)
            return .handled
        })
    }

    private func hint(_ picked: Choice?) -> String {
        if picked?.key == AskDraft.other { return picked?.text ?? "答え" }
        if ask.from == nil { return "リードへのひとこと(任意)" }
        return picked == nil ? "選ばずに書くと、文だけで答える" : "ひとこと(任意)"
    }

    /// 何も選ばずに書き始めたら、「どれでもない(文で答える)」を選んだことにする(あるのは、エージェントが聞いたものだけ)
    private func write(_ s: String, to draft: Binding<AskDraft>) {
        draft.wrappedValue.note = s
        if draft.wrappedValue.choice == nil, !s.isEmpty, ask.choices.contains(where: { $0.key == AskDraft.other }) {
            draft.wrappedValue.choice = AskDraft.other
        }
    }
}

/// 答えに添える文の欄。長ければ折り返して伸びる。TextField(NSTextField)だと、一覧に欄がいくつも並んだとき、macOS が
/// ログインの欄と取り違えて、自動入力の候補の窓を重ねるので、NSTextView の TextEditor にする
struct AskField: View {
    let prompt: String
    @Binding var text: String

    init(_ prompt: String, text: Binding<String>) {
        self.prompt = prompt
        _text = text
    }

    static func oneLine(_ s: String) -> String {
        let bad = CharacterSet.newlines.union(.controlCharacters)
        return String(String.UnicodeScalarView(s.unicodeScalars.map { bad.contains($0) && $0.properties.generalCategory != .format ? " " : $0 }))
    }

    var body: some View {
        // 1行のものなので、改行やタブ(貼ったものも)は空白にする(本体は制御文字を断る)
        TextEditor(text: Binding(get: { text }, set: { text = Self.oneLine($0) }))
            // Tab(⇧Tab は U+0019)は、文字を入れずに次(前)の欄へ移る。組み立て中の文があれば、IME に任せる
            .onKeyPress(keys: [.tab, KeyEquivalent("\u{19}")]) { press in
                guard let w = NSApp.currentEvent?.window ?? NSApp.keyWindow, (w.firstResponder as? NSTextView)?.hasMarkedText() != true else { return .ignored }
                if press.modifiers.contains(.shift) { w.selectPreviousKeyView(nil) } else { w.selectNextKeyView(nil) }
                return .handled
            }
            .font(.body)
            .scrollContentBackground(.hidden)
            .scrollDisabled(true)
            .fixedSize(horizontal: false, vertical: true)
            .overlay(alignment: .topLeading) {
                if text.isEmpty {
                    Text(prompt).foregroundStyle(.placeholder).padding(.leading, 5).allowsHitTesting(false)
                }
            }
            .padding(.vertical, 4)
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color(nsColor: .textBackgroundColor)))
            .accessibilityLabel(prompt)
    }
}
