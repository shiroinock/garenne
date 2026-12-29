import AppKit
import SwiftUI

// 答え待ちの画面(設計の文書(非公開)の「5. 画面」)。ツールバーの「○ 件が人を待っている」から開き、質問に答える・
// 人を待っているセッションのペインを出す。

extension Ask: Identifiable {
    /// 人が決めることか(そうでなければ、リードか窓口が決めてよい)
    var onlyHuman: Bool { human ?? false || stuck ?? false }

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

/// この画面で答えたもの
struct AnsweredAsk: Identifiable, Equatable {
    static let kept = 5
    let id: String, question: String
    /// 選んだもの(文だけで答えたなら無し)
    let choice: String?
    /// 添えた文
    let said: String?
    let atMs: UInt64
}

/// ステータスバーの、重い処理(ビルド・試験・検査)の列の数。何も無ければ出さない
struct QueueBadge: View {
    @ObservedObject var model: SessionsModel

    static func shows(_ model: SessionsModel) -> Bool { model.queue.map { $0.running + $0.waiting > 0 } ?? false }

    var body: some View {
        if let q = model.queue, Self.shows(model) {
            Label(q.waiting > 0 ? "重い処理 \(q.running)・待ち \(q.waiting)" : "重い処理 \(q.running)", systemImage: "hourglass")
                .labelStyle(.titleAndIcon).monospacedDigit().foregroundStyle(.secondary).lineLimit(1).fixedSize()
                .help("重い処理の列:動いているもの \(q.running) 件、待っているもの \(q.waiting) 件。中身は `garenne queue` で見る")
        }
    }
}

/// ツールバーの、人を待っているものの印。押すと一覧を出す。待っているものが無ければ出さない
struct WaitingBadge: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var ws = Workspace.shared
    @ObservedObject private var state = SidebarState.shared

    var body: some View {
        let n = WaitingList.count(model)
        let others = model.asks.filter { !$0.onlyHuman }
        // 出しているあいだは、最後の1件に答えても残す(同じところを押して閉じられるように)
        if n > 0 || !others.isEmpty || (state.isOpen && state.tab == .waiting) {
            Button { state.toggle(.waiting) } label: {
                Label(n > 0 || others.isEmpty ? "\(n) 件が人を待っている" : "リードが対応中 \(others.count) 件",
                      systemImage: n > 0 ? "hand.raised.fill" : "ellipsis.bubble")
                    .labelStyle(.titleAndIcon)
                    .foregroundStyle(n > 0 ? .orange : .secondary)
            }
            .help("待っているものの一覧を、サイドバーに出す")
        }
    }
}

/// 待っているものの一覧
struct WaitingList: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var ws = Workspace.shared
    @ObservedObject private var notifier = Notifier.shared

    /// 人を待っている件数
    @MainActor static func count(_ model: SessionsModel) -> Int { model.asks.count(where: \.onlyHuman) + sessions(model).count }

    /// いま窓に出ているもの(見ればわかる)は数えない
    @MainActor private static func sessions(_ model: SessionsModel) -> [SessionView] { model.waiting.filter { !Workspace.shared.isShown($0) } }

    var body: some View {
        let mine = model.asks.filter(\.onlyHuman), others = model.asks.filter { !$0.onlyHuman }, sessions = Self.sessions(model)
        ScrollViewReader { proxy in
            list(mine, others, sessions)
                // 通知を押して開いた質問まで送る(並びが決まってから)
                .onChange(of: notifier.target, initial: true) { _, id in
                    guard let id else { return }
                    DispatchQueue.main.async { proxy.scrollTo(id, anchor: .top) }
                }
        }
    }

    private func list(_ mine: [Ask], _ others: [Ask], _ sessions: [SessionView]) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if mine.isEmpty && others.isEmpty && sessions.isEmpty {
                    ContentUnavailableView("待っているものは無い", systemImage: "hand.raised")
                }
                if !mine.isEmpty {
                    header("あなたの答えを待っている")
                    ForEach(mine) { AskCard(model: model, ask: $0).modifier(TargetMark(on: notifier.target == $0.id)).id($0.id) }
                }
                if !sessions.isEmpty {
                    header("セッションが待っている(押すとペインを出す)")
                    ForEach(sessions) { s in
                        Button {
                            SidebarState.shared.yield()
                            model.show(s)
                        } label: {
                            SessionRow(session: s, name: model.name(of: s.id), task: model.openTitle(of: s.id)).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).card()
                    }
                }
                if !others.isEmpty {
                    header("リードが対応中(ここから答えてもよい)")
                    ForEach(others) { AskCard(model: model, ask: $0) }
                }
                if !model.answered.isEmpty {
                    header("答えたもの")
                    ForEach(model.answered) { a in
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(alignment: .firstTextBaseline) {
                                Label(a.choice ?? "文で答えた", systemImage: "checkmark.circle").font(.headline).foregroundStyle(.secondary)
                                Spacer(minLength: 0)
                                Text(ShortTime.text(a.atMs)).font(.caption).foregroundStyle(.secondary).fixedSize()
                            }
                            Text(a.question).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            if let s = a.said { Text(s).font(.callout).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }
                        }
                        .card()
                    }
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollBounceBehavior(.basedOnSize)
    }

    private func header(_ s: String) -> some View {
        Text(s).font(.headline)
    }
}

/// 1つの質問。選んでから「答える」を押す(捨てる・やめるを、1回の押し間違いで決めないように)
struct AskCard: View {
    @ObservedObject var model: SessionsModel
    let ask: Ask
    /// 選ぶところを、長い説明より先に出す(看板)
    var answersFirst = false

    var body: some View {
        let draft = Binding(get: { model.drafts[ask.id] ?? AskDraft() }, set: { model.drafts[ask.id] = $0 })
        let d = draft.wrappedValue
        let picked = ask.choices.first { $0.key == d.choice }
        VStack(alignment: .leading, spacing: 8) {
            Text(ask.source(model)).font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                .help([ask.task, ask.from].compactMap { $0 }.joined(separator: "\n"))
            Text(ask.question).font(.headline).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if !answersFirst { background }
            Picker("答え", selection: draft.choice) {
                ForEach(ask.choices, id: \.key) { Text($0.label).tag(String?.some($0.key)) }
            }
            .pickerStyle(.radioGroup)
            .labelsHidden()
            .disabled(d.sending)
            // 「どれでもない」の文は、下の欄に書く。ほかの文(置き換え先の PR の題など)は、ひとことと取り違えないよう、欄を分ける
            if let picked, let what = picked.text, picked.key != AskDraft.other {
                AskField(what, text: draft.text, locked: d.sending)
            }
            HStack(alignment: .bottom) {
                AskField(hint(picked), text: Binding(get: { d.note }, set: { write($0, to: draft) }), locked: d.sending)
                Button(d.sending ? "送っている…" : "答える") { model.answer(ask) }.buttonStyle(.borderedProminent)
                    .disabled(d.sending || (picked.map { $0.text != nil && d.said($0).isEmpty } ?? true))
            }
            if let e = d.error {
                Text(e).foregroundStyle(.red).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if answersFirst { background }
        }
        .card()
        .environment(\.openURL, OpenURLAction { url in
            NoticeText.open(url)
            return .handled
        })
    }

    @ViewBuilder private var background: some View {
        if let b = ask.background {
            // 知らせの本文と同じに、URL とファイルを押せるようにする
            NoticeBody(text: b, cwd: model.cwd(of: ask))
        }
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
