import SwiftUI

/// 質問を1件ずつ見て答える。答えると、次の質問に替わる
struct RunView: View {
    let mac: Mac
    let round: Round
    /// 文を添えて答える選択肢
    @State private var writing: Writing?
    @State private var drag = 0.0
    @State private var sideways = false

    var body: some View {
        ZStack {
            if let ask = round.current {
                card(ask).id(ask.id)
            } else {
                finished
            }
        }
        .background(Color(.systemGroupedBackground))
        .navigationTitle(round.current == nil ? "" : "残り \(round.todo.count)件")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if round.current != nil {
                Button(round.isGone ? "次へ" : "あとで") { round.isGone ? round.next() : round.postpone() }
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) { Foot(mac: mac, round: round) }
        .sheet(item: $writing) { c in
            WriteView(ask: c.ask, choice: c.choice, round: round).veiled()
        }
        .onChange(of: round.current?.id) {
            drag = 0
            sideways = false
        }
        .onChange(of: sideways) { if sideways { drag = 0 } }
        #if DEBUG
        // 試しの撮影で、文の欄を開く
        .task { if ProcessInfo.processInfo.environment["GARENNE_TRIAL_SHOW"] == "write" { writing = round.current.flatMap { a in a.choices.last.map { Writing(ask: a, choice: $0) } } } }
        #endif
    }

    private func card(_ ask: AskShown) -> some View {
        GeometryReader { g in
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if !ask.source.isEmpty { Text(ask.source).font(.subheadline).foregroundStyle(.secondary) }
                    Text(ask.question).font(.title2.bold()).textSelection(.enabled)
                    AskText(ask: ask, mac: mac, sideways: $sideways)
                    Spacer(minLength: 20)
                    choices(ask)
                }
                .padding(18)
                .frame(minHeight: g.size.height, alignment: .top)
            }
            .background(Color(.secondarySystemGroupedBackground))
        }
        .clipShape(.rect(cornerRadius: 24))
        .padding(.horizontal, 12)
        .offset(x: drag)
        .background(alignment: .trailing) {
            Label("あとで", systemImage: "clock").font(.title3.bold()).foregroundStyle(.orange).padding(24).opacity(drag < 0 ? 1 : 0)
        }
        // 払うと「あとで」。答えは、払っただけでは決まらない
        .simultaneousGesture(
            DragGesture(minimumDistance: 24)
                .onChanged { v in
                    if sideways { return }
                    let d = v.translation
                    if drag < 0 || (d.width < 0 && abs(d.width) > abs(d.height) * 2) {
                        drag = min(0, d.width)
                        round.swiping()
                    }
                }
                .onEnded { _ in
                    if drag < 0 { round.swiping() }
                    if drag < -110, !round.isGone { round.postpone() } else { withAnimation(.snappy) { drag = 0 } }
                })
        .accessibilityAction(named: "あとで") { round.postpone() }
    }

    private func choices(_ ask: AskShown) -> some View {
        VStack(spacing: 10) {
            // 高さが変わらないように、いつも1行ぶん空けておく
            Text(round.isGone ? "この質問は、もう閉じている" : round.failures[ask.id] ?? " ")
                .font(.footnote).foregroundStyle(.orange).frame(maxWidth: .infinity, alignment: .leading)
            ForEach(ask.choices, id: \.key) { c in
                Button {
                    // 払っている指が、この上で離れただけのものは、答えにしない
                    guard drag == 0 else { return }
                    if c.text == nil { round.answer(c, to: ask) } else { writing = Writing(ask: ask, choice: c) }
                } label: {
                    Text(c.label).multilineTextAlignment(.center).frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .controlSize(.large)
            }
        }
        .disabled(round.isGone)
    }

    private var finished: some View {
        let later = round.postponed.count, left = round.todo
        return ContentUnavailableView {
            // 送れずに戻ってきたものや、見ているあいだに増えたものがあれば、済んだとは言わない
            if let first = left.first {
                Label(round.failures[first.id] == nil ? "まだ \(left.count)件ある" : "送れなかった答えがある", systemImage: "exclamationmark.circle")
            } else {
                Label(later > 0 ? "ひととおり見た" : "全部済んだ", systemImage: "checkmark.circle.fill")
            }
        } description: {
            if let why = left.compactMap({ round.failures[$0.id] }).first { Text(why) }
            Text("答えた \(round.count)件" + (later > 0 ? " · あとで \(later)件" : ""))
        } actions: {
            if !left.isEmpty {
                Button("\(left.count)件に答える") { round.start() }.buttonStyle(.borderedProminent)
            }
            if later > 0 {
                Button("あとに回した\(later)件に答える") { round.again() }.buttonStyle(.borderedProminent)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// 文を書いて答える
private struct WriteView: View {
    let ask: AskShown
    let choice: Choice
    @Bindable var round: Round
    /// 手元の文。質問が閉じて、流れの側から消えても、写し取れるように残す
    @State private var text = ""
    @FocusState private var focused: Bool
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let said = Round.line(text), over = Round.length(said) - Round.maxText
        NavigationStack {
            Form {
                Section {
                    TextField(choice.text ?? "答え", text: $text, axis: .vertical).lineLimit(4...12).focused($focused)
                } footer: {
                    if round.isGone {
                        Text("この質問は、もう閉じている。書いた文が要るなら、写しておく").foregroundStyle(.orange)
                    } else {
                        Text(over > 0 ? "\(over) 文字多い" : "\(Round.maxText) 文字まで。改行は空白になる").foregroundStyle(over > 0 ? .orange : .secondary)
                    }
                }
            }
            .navigationTitle(choice.label)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("やめる", role: .cancel) { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("答える") { if round.answer(choice, to: ask, text: said) { dismiss() } }
                        .disabled(said.isEmpty || over > 0 || round.isGone)
                }
            }
        }
        .onAppear {
            text = round.drafts[ask.id] ?? ""
            focused = true
        }
        .onChange(of: text) { round.drafts[ask.id] = text.isEmpty ? nil : text }
        .presentationDetents([.medium, .large])
        .interactiveDismissDisabled(!said.isEmpty)
    }
}

/// 下の帯。答えた直後は取り消しを、ほかのときはつながり具合を出す。いつも同じ高さを取り、上の部品を動かさない
/// (リードのターミナルを足すときは、そのつまみをここに置く)
struct Foot: View {
    let mac: Mac
    let round: Round
    @State private var showsTrouble = false

    var body: some View {
        ZStack {
            if let p = round.pending {
                HStack {
                    Text("「\(p.choice.label)」と答えた").lineLimit(1)
                    Spacer()
                    Button("取り消す") { round.undo() }.bold()
                }
                .padding(.horizontal, 18)
                .frame(maxWidth: .infinity, minHeight: 50)
                .glassEffect(in: .capsule)
                .padding(.horizontal, 12)
            } else if let at = mac.readAt {
                status(at)
            }
        }
        .frame(height: 64)
        .frame(maxWidth: .infinity)
        .alert(mac.trouble?.title ?? "つながった", isPresented: $showsTrouble) {
        } message: {
            Text(mac.trouble?.hint ?? "")
        }
    }

    private func status(_ at: Date) -> some View {
        Button {
            showsTrouble = true
        } label: {
            Group {
                if let t = mac.trouble {
                    Label("\(t.title)(\(at.formatted(date: .omitted, time: .shortened)) の一覧)", systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                } else {
                    Label("つながっている", systemImage: "checkmark.circle").foregroundStyle(.secondary)
                }
            }
            .font(.footnote)
            .lineLimit(1)
            .frame(maxWidth: .infinity, minHeight: 44)
        }
        .buttonStyle(.plain)
        .allowsHitTesting(mac.trouble != nil)
    }
}

/// 文を書いている質問と選択肢
private struct Writing: Identifiable {
    let ask: AskShown
    let choice: Choice
    var id: String { "\(ask.id) \(choice.key)" }
}
