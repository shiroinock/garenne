import AppKit
import GarenneLogic
import SwiftUI

// 答え待ちの画面(設計の文書(非公開)の「5. 画面」)。ツールバーの「○ 件が人を待っている」から開き、質問に答える・
// 人を待っているセッションのペインを出す。

extension Ask: Identifiable {
    /// 人が決めることか(そうでなければ、リードか窓口が決めてよい)
    var onlyHuman: Bool { human ?? false || stuck ?? false }

    /// どこの、何の話か
    @MainActor func source(_ model: SessionsModel) -> String {
        AskLine.about(repo: repo, about: about, from: from.map { "\(model.name(of: $0)) から" })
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

    /// ひとことの欄の案内
    static func hint(_ ask: Ask, _ picked: Choice?) -> String {
        if picked?.key == other { return picked?.text ?? "答え" }
        // 本体が聞いたもの(マージの許しなど)は、文だけでは進まない
        if picked == nil { return ask.from == nil ? "選ばずに書くと、文だけで伝える(許したことにはならない)" : "選ばずに書くと、文だけで答える" }
        return ask.from == nil ? "タスクリードへのひとこと(任意)" : "ひとこと(任意)"
    }

    /// 何も選ばずに書き始めたら、「どれでもない(文で答える)」を選んだことにする
    mutating func write(_ s: String, for ask: Ask) {
        note = s
        if choice == nil, !s.isEmpty, ask.choices.contains(where: { $0.key == Self.other }) { choice = Self.other }
    }
}

/// この画面で答えたもの
struct AnsweredAsk: Identifiable, Equatable {
    static let kept = 5
    /// 質問の ID は、聞き直しで同じものになることがある
    let id = UUID()
    let ask: String
    let question: String
    /// 選んだもの(文だけで答えたなら無し)
    let choice: String?
    /// 選んだもののキー(同じ名前の選択肢があっても、見分けられるように)
    let key: String
    /// 添えた文
    let said: String?
    let atMs: UInt64
    /// 答えたときの質問の全部(背景・ほかの選択肢)。あとから読み返せるように
    let full: Ask
}

/// ツールバーの、人を待っているものの印。押すと答えるモードを開く。待っているものが無ければ出さない
struct WaitingBadge: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var ws = Workspace.shared
    @ObservedObject private var state = AnswerState.shared

    var body: some View {
        let n = Waiting.count(model)
        let others = model.asks.filter { !$0.onlyHuman }
        // 出しているあいだは、最後の1件に答えても残す(同じところを押して閉じられるように)
        if n > 0 || !others.isEmpty || state.isOpen {
            Button { AnswerState.shared.toggle() } label: {
                Label(n > 0 || others.isEmpty ? "\(n) 件が人を待っている" : "タスクリードが対応中 \(others.count) 件",
                      systemImage: n > 0 ? "hand.raised.fill" : "ellipsis.bubble")
                    .labelStyle(.titleAndIcon)
                    .foregroundStyle(n > 0 ? .orange : .secondary)
            }
            .help("待っているものに、まとめて答える(⌘⇧A)")
        }
    }
}

/// 人を待っている件数(質問と、承認などで止まっているセッション)
enum Waiting {
    /// いま窓に出ているセッション(見ればわかる)は数えない
    @MainActor static func count(_ model: SessionsModel) -> Int {
        model.asks.count(where: \.onlyHuman) + model.waiting.count { !Workspace.shared.isShown($0) }
    }
}

/// 1つの質問。選んでから「答える」を押す(捨てる・やめるを、1回の押し間違いで決めないように)
struct AskCard: View {
    @ObservedObject var model: SessionsModel
    let ask: Ask
    /// 選ぶところを、長い説明より先に出す(看板)
    var answersFirst = false
    /// 質問のペインで、書いている欄を覚えておくところ。`writes` が増えたら、そこに受け手を移す
    var memory: AskMemory?
    var writes = 0
    /// 「答える」を押したとき(無ければ、そのまま送る)
    var send: (() -> Void)?
    /// 1枚だけを大きく見せる所(紙芝居):答えるモードと同じ大きさの字と番号で出す。どの仕事の話かは、囲む側が出す
    var large = false
    /// 「くわしく」を開いているか(キーで開け閉めする所が持つ。無ければ、押して開くだけ)
    var unfolded: Binding<Bool>?
    @State private var opened = false
    enum Field { case text, note }
    /// 選択肢までスクロールするときの目印
    static let choicesID = "choices"
    @FocusState private var field: Field?

    var body: some View {
        let draft = Binding(get: { model.drafts[ask.id] ?? AskDraft() }, set: { model.drafts[ask.id] = $0 })
        let d = draft.wrappedValue
        let picked = ask.choices.first { $0.key == d.choice }
        let all = VStack(alignment: .leading, spacing: large ? 12 : 8) {
            if !large {
                Text(ask.source(model)).font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                    .help([ask.task, ask.from].compactMap { $0 }.joined(separator: "\n"))
            }
            Text(ask.question).font(large ? .title2.weight(.semibold) : .headline).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if !later { background }
            Picker("答え", selection: draft.choice) {
                ForEach(Array(ask.choices.enumerated()), id: \.element.key) { i, c in
                    c.shown(large ? "\(i + 1). \(c.label)" : c.label).tag(String?.some(c.key))
                }
            }
            .pickerStyle(.radioGroup)
            .labelsHidden()
            .disabled(d.sending)
            .id(Self.choicesID)
            .onScrollVisibilityChange(threshold: 0.98) { memory?.sees = $0 }
            .onScrollVisibilityChange(threshold: 0.01) { memory?.glimpses = $0 }
            .onDisappear {
                memory?.sees = false
                memory?.glimpses = false
            }
            // 「どれでもない」の文は、下の欄に書く。ほかの文(置き換え先の PR の題など)は、ひとことと取り違えないよう、欄を分ける
            if let picked, let what = picked.text, picked.key != AskDraft.other {
                AskField(what, text: draft.text, locked: d.sending).focused($field, equals: .text)
            }
            HStack(alignment: .bottom) {
                AskField(AskDraft.hint(ask, picked), text: Binding(get: { d.note }, set: { draft.wrappedValue.write($0, for: ask) }), locked: d.sending)
                    .focused($field, equals: .note)
                Button(d.sending ? "送っている…" : "答える") { if Self.blocked { return }; if let send { send() } else { model.answer(ask) } }.buttonStyle(.borderedProminent)
                    .keyboardShortcut(large ? CommandKey.send.shortcut : nil)
                    .disabled(d.sending || (picked.map { $0.text != nil && d.said($0).isEmpty } ?? true))
            }
            if let e = d.error {
                Text(e).foregroundStyle(.red).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if later { background }
        }
        return Group { if large { all } else { all.card() } }
        // 選んだばかりの欄が並んでから移る
        .onChange(of: writes) { DispatchQueue.main.async { field = memory?.field } }
        .onChange(of: field) { if let field { memory?.field = field } }
        .environment(\.openURL, OpenURLAction { url in
            NoticeText.open(url)
            return .handled
        })
    }

    /// キーで答えようとしたのを、止めるか:ほかの画面が手前に重なっている・変換の途中の文が、まだ書きかけに入っていない
    private static var blocked: Bool {
        guard NSApp.currentEvent?.type == .keyDown else { return false }
        return SwitcherState.searching || (NSApp.currentEvent?.window?.firstResponder as? NSTextView)?.hasMarkedText() == true
    }

    /// 短い本文は、答える前に読めるように、いつも先に出す(許しの質問の対象と注意が、「答える」の下に隠れないように)
    private var later: Bool { answersFirst && ask.brief == nil }

    @ViewBuilder private var background: some View {
        if let b = ask.brief ?? ask.background {
            // 知らせの本文と同じに、URL とファイルを押せるようにする
            NoticeBody(text: b, cwd: model.cwd(of: ask))
        }
        if let d = ask.detail {
            DisclosureGroup("くわしく", isExpanded: unfolded ?? $opened) {
                NoticeBody(text: d, cwd: model.cwd(of: ask)).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

}

/// 答えたものを読み返すときの、選んだものと、ほかの選択肢と、添えた文
struct AnsweredChoices: View {
    let one: AnsweredAsk

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(one.full.choices, id: \.key) { c in
                let mine = c.key == one.key
                Label { c.shown(c.label) } icon: { Image(systemName: mine ? "largecircle.fill.circle" : "circle").foregroundStyle(mine ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)) }
                    .foregroundStyle(mine ? .primary : .secondary)
                    .accessibilityLabel(mine ? "選んだもの:\(c.label)" : c.label)
            }
            if let s = one.said {
                Text("あなたのひとこと").font(.callout).foregroundStyle(.secondary).padding(.top, 4)
                Text(s).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            Text("\(ShortTime.text(one.atMs)) に答えた").font(.callout).foregroundStyle(.secondary)
        }
    }
}

extension Choice {
    /// 案の名前と、選ぶと何が起きるか
    func shown(_ name: String) -> Text {
        guard let effect else { return Text(name) }
        return Text("\(Text(name))\n\(Text(effect).font(.callout).foregroundStyle(.secondary))")
    }
}

/// 答えに添える文の欄。長ければ折り返して伸びる。
///
/// 送っているあいだも `.disabled` にはせず、変えられないだけにする(`locked`)。欄が並ぶところで、受け手だった欄を止めてから戻すと、
/// macOS がログインの欄と取り違えて、自動入力の候補の窓(SPRoundedWindow)を重ねるので。autocorrectionDisabled、NSTextField の
/// isAutomaticTextCompletionEnabled = false・contentType = nil・oneTimeCode では消えなかった(2026-12-27 に、試しの手順 asks で確かめた)
struct AskField: View {
    let prompt: String
    @Binding var text: String
    let locked: Bool

    init(_ prompt: String, text: Binding<String>, locked: Bool = false) {
        self.prompt = prompt
        _text = text
        self.locked = locked
    }

    static func oneLine(_ s: String) -> String {
        let bad = CharacterSet.newlines.union(.controlCharacters)
        return String(String.UnicodeScalarView(s.unicodeScalars.map { bad.contains($0) && $0.properties.generalCategory != .format ? " " : $0 }))
    }

    var body: some View {
        // 1行のものなので、改行やタブ(貼ったものも)は空白にする(本体は制御文字を断る)
        TextField(prompt, text: Binding(get: { text }, set: { if !locked { text = Self.oneLine($0) } }), axis: .vertical)
            .textFieldStyle(.roundedBorder)
            .accessibilityLabel(prompt)
    }
}
