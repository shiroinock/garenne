import SwiftUI

/// 質問を1件ずつ見て答える。答えると、次の質問に替わる
struct RunView: View {
    let mac: Mac
    let round: Round
    /// 文を添えて答える選択肢
    @State private var writing: Writing?
    /// 画面に出している質問。答えるのも回すのも、流れ(`round`)の側はその場で済み、画面は動きのあとから追う
    @State private var shown: AskShown?
    /// 払っているところ。動きを減らす設定では、カードは動かさず、印だけで見せる
    @State private var swipe = Swipe()
    private var pull: Double { swipe.pull }
    @State private var offset = CGSize.zero
    @State private var opacity = 1.0
    @State private var moving = false
    @State private var size = CGSize.zero
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var sideways = false
    @State private var picking = Picking()
    /// 引用した回数(書く欄を、書ける大きさに開き直すきっかけ)
    @State private var quoted = 0
    /// 書く欄が、画面の下から隠している高さ
    @State private var cover = 0.0

    var body: some View {
        ZStack {
            if let ask = shown {
                // 動きは、質問ごとに作り直される中身(id)の外に付ける(中に付けると、新しいカードは終わりの位置で現れ、入ってこない)
                card(ask).id(ask.id)
                    .offset(x: offset.width + (still ? 0 : pull), y: offset.height)
                    .opacity(opacity)
                    // 動いているあいだに押したものは、どの質問への答えにもしない
                    .allowsHitTesting(!moving)
                    .background(alignment: .trailing) { if !still { mark } }
                    // カードが動かないときは、裏の印が見えないので、上に出す
                    .overlay(alignment: .trailing) { if still { mark } }
            } else {
                finished
            }
        }
        .onGeometryChange(for: CGSize.self) { $0.size } action: { size = $0 }
        .background(Color(.systemGroupedBackground))
        .navigationTitle(round.current == nil ? "" : "残り \(round.todo.count)件")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if round.current != nil {
                // 入れ替わっているあいだに続けて押しても、まだ見ていない次のものを回さない
                Button(round.isGone ? "次へ" : "あとで") { round.isGone ? round.next() : round.postpone() }
                    // 書いている質問が、後ろで替わらないように
                    .disabled(moving || writing != nil)
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) { Foot(mac: mac, round: round) }
        // キーボードが出るのは、書く欄の側だけ。後ろの質問は押し上げない
        .ignoresSafeArea(.keyboard)
        .sheet(item: $writing, onDismiss: { cover = 0 }) { c in
            WriteView(ask: c.ask, choice: c.choice, round: round, quoted: quoted) { cover = $0 }.veiled()
        }
        .onAppear { shown = round.current }
        .onChange(of: round.current?.id) { follow() }
        .onChange(of: sideways) { if sideways { swipe.pull = 0 } }
        .onChange(of: picking.on) { if picking.on { swipe.pull = 0 } }
        #if DEBUG
        // 試しの撮影で、文の欄を開く
        .task { if ProcessInfo.processInfo.environment["GARENNE_TRIAL_SHOW"] == "write" { writing = round.current.flatMap { a in a.choices.last.map { Writing(ask: a, choice: $0) } } } }
        #endif
    }

    /// 離すと「あとで」になるところまで払っている
    private var armed: Bool { !moving && !round.isGone && pull < -110 }

    /// 流れの側で替わった質問に、画面を合わせる。前のものは、したことの向きに抜ける(あとで=左、答えた=上)。戻したものは、
    /// 抜けた側から帰ってくる
    private func follow() {
        guard !moving, shown?.id != round.current?.id else { return }
        moving = true
        sideways = false
        picking.clear()
        // 払ったところから抜ける
        if !still { offset.width = pull }
        swipe.pull = 0
        let move = round.move
        // 画面の外まで抜けるものは、どこへ行ったかが見えるように、薄れさせずに動かす
        let leaves = !still && (move == .postponed || move == .answered)
        withAnimation(still ? .easeIn(duration: 0.12) : .easeInOut(duration: leaves ? 0.3 : 0.18)) {
            if !leaves { opacity = 0 }
            if !still { offset = away(move) }
        } completion: {
            opacity = 0
            shown = round.current
            offset = still ? .zero : from(move)
            Task {
                // 出てくる位置で1度描かせてから、動かす(同じ更新にまとまると、抜けた側から帰ってくる)
                try? await Task.sleep(for: .milliseconds(20))
                withAnimation(still ? .easeOut(duration: 0.12) : .snappy(duration: 0.24)) {
                    opacity = 1
                    offset = .zero
                } completion: {
                    moving = false
                    // 動いているあいだに、また替わっていれば追う
                    follow()
                }
            }
        }
    }

    /// 上のバーと切り欠きの高さより大きい値(その裏まで抜けきるように、足して動かす)
    private let bars = 200.0

    private func away(_ m: Round.Move) -> CGSize {
        switch m {
        case .postponed: CGSize(width: -size.width, height: 0)
        case .answered: CGSize(width: 0, height: -size.height - bars)
        case .step, .unpostponed, .undone: CGSize(width: 0, height: 60)
        }
    }

    private func from(_ m: Round.Move) -> CGSize {
        switch m {
        case .unpostponed: CGSize(width: -size.width, height: 0)
        case .undone: CGSize(width: 0, height: -size.height - bars)
        case .step, .postponed, .answered: CGSize(width: 0, height: 60)
        }
    }

    private var mark: some View {
        Label("あとで", systemImage: armed ? "clock.fill" : "clock")
            .font(.title3.bold())
            .foregroundStyle(armed ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
            .scaleEffect(armed ? 1.25 : 1, anchor: .trailing)
            .animation(still ? nil : .snappy(duration: 0.15), value: armed)
            .padding(still ? 14 : 24)
            .background { if still { Capsule().fill(.regularMaterial) } }
            .opacity(pull < 0 && !round.isGone ? 1 : 0)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }

    /// 「詳しく」だけに書かれた画像か
    private func inDetail(_ i: ImageShown, _ ask: AskShown) -> Bool {
        ask.detail?.contains(i.text) == true && ask.background?.contains(i.text) != true
    }

    private func card(_ ask: AskShown) -> some View {
        GeometryReader { g in
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if !ask.source.isEmpty { Text(ask.source).font(.subheadline).foregroundStyle(.secondary) }
                    AskText(
                        title: ask.question, text: ask.background ?? "", images: ask.images.filter { !inDetail($0, ask) },
                        mac: mac, sideways: $sideways, picking: picking, quote: quoting(ask),
                        // 書く欄の上には重ねて開けない(閉じたあとで、不意に開いてしまう)
                        opens: writing == nil)
                    if let d = ask.detail {
                        DisclosureGroup("詳しく") {
                            AskText(
                                text: d, images: ask.images.filter { inDetail($0, ask) }, mac: mac, sideways: $sideways,
                                picking: picking, quote: quoting(ask), opens: writing == nil)
                                .padding(.top, 6)
                        }
                        // 別の質問に移ると、閉じたところから始める
                        .id(ask.id)
                    }
                    Spacer(minLength: 20)
                    choices(ask)
                }
                .padding(18)
                .frame(minHeight: g.size.height, alignment: .top)
            }
            // 書く欄に隠れるところまで、送って読めるように(いちばん大きくしたときは、後ろは見えない)
            .contentMargins(.bottom, min(max(0, cover - Foot.height), g.size.height * 0.8), for: .scrollContent)
            .background(Color(.secondarySystemGroupedBackground))
        }
        .clipShape(.rect(cornerRadius: 24))
        .padding(.horizontal, 12)
        // 離すとどうなるかが、離す前に手でも分かるように
        .sensoryFeedback(trigger: armed) { _, now in now ? .impact(weight: .light) : nil }
        // 払うと「あとで」。答えは、払っただけでは決まらない
        .simultaneousGesture(
            DragGesture(minimumDistance: 24)
                .onChanged { v in
                    let now = Swipe.Now(picking: picking.on, writing: writing != nil, sideways: sideways, moving: moving)
                    if swipe.moved(from: v.startLocation, by: v.translation, now) { round.swiping() }
                }
                .onEnded { _ in
                    swipe.lifted()
                    if moving { return }
                    if pull < 0 { round.swiping() }
                    if armed { round.postpone() } else { withAnimation(still ? nil : .snappy) { swipe.pull = 0 } }
                })
        .accessibilityAction(named: "あとで") { if !moving, writing == nil { round.postpone() } }
    }

    /// 選んだ文を引用して、文で答える欄を開く。文で答えられないか、もう閉じている質問なら nil
    private func quoting(_ ask: AskShown) -> ((String) -> Void)? {
        guard !round.isGone, let c = writing?.choice ?? ask.choices.last(where: { $0.text != nil }) else { return nil }
        return { text in
            round.quote(text, for: ask)
            quoted += 1
            if writing == nil { writing = Writing(ask: ask, choice: c) }
        }
    }

    private func choices(_ ask: AskShown) -> some View {
        VStack(spacing: 10) {
            // 高さが変わらないように、いつも1行ぶん空けておく
            Text(round.isGone ? "この質問は、もう閉じている" : round.failures[ask.id] ?? " ")
                .font(.footnote).foregroundStyle(.orange).frame(maxWidth: .infinity, alignment: .leading)
            ForEach(ask.choices, id: \.key) { c in
                Button {
                    // 払っている指が、この上で離れただけのものは、答えにしない
                    guard pull == 0, !moving else { return }
                    if c.text == nil { round.answer(c, to: ask) } else { writing = Writing(ask: ask, choice: c) }
                } label: {
                    Text(c.label).multilineTextAlignment(.center).frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .controlSize(.large)
            }
        }
        .disabled(round.isGone || writing != nil)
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
    /// 引用した回数。増えたら、続きを書けるように開き直す
    let quoted: Int
    /// 画面の下から隠している高さを伝える
    let covers: (Double) -> Void
    /// 後ろの質問を読むための、書きかけの頭だけが見える高さ
    @ScaledMetric private var low = 190.0
    @State private var detent = PresentationDetent.medium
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
                        Text(over > 0 ? "\(over) 文字多い" : "\(Round.maxText) 文字まで。改行は空白になり、引用(>)は「」でくくって送る").foregroundStyle(over > 0 ? .orange : .secondary)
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
        .onChange(of: quoted) {
            text = round.drafts[ask.id] ?? text
            if detent == lowest { detent = .medium }
            focused = true
        }
        .onChange(of: detent) { if detent == lowest { focused = false } }
        .onChange(of: focused) { if focused, detent == lowest { detent = .medium } }
        .onGeometryChange(for: Double.self) {
            // キーボードの高さは、下の余白に入っている
            $0.size.height + $0.safeAreaInsets.top + $0.safeAreaInsets.bottom
        } action: { covers($0) }
        .presentationDetents([lowest, .medium, .large], selection: $detent)
        .presentationBackgroundInteraction(.enabled(upThrough: .medium))
        .interactiveDismissDisabled(!said.isEmpty)
    }

    private var lowest: PresentationDetent { .height(min(low, 300)) }
}

/// 下の帯。答えた直後は取り消しを、ほかのときはつながり具合を出す。いつも同じ高さを取り、上の部品を動かさない
/// (リードのターミナルを足すときは、そのつまみをここに置く)
struct Foot: View {
    static let height = 64.0
    let mac: Mac
    let round: Round
    @State private var showsTrouble = false

    var body: some View {
        ZStack {
            if round.justPostponed != nil || round.pending != nil {
                band
            } else if let at = mac.readAt {
                status(at)
            }
        }
        .frame(height: Self.height)
        .frame(maxWidth: .infinity)
        .alert(mac.trouble?.title ?? "つながった", isPresented: $showsTrouble) {
        } message: {
            Text(mac.trouble?.hint ?? "")
        }
    }

    /// 「戻す」はいつも左の端、答えの取り消しはいつも右の端。どちらの期限が先に切れても、押そうとした所が別の操作に替わらない
    private var band: some View {
        HStack(spacing: 12) {
            if round.justPostponed != nil { Button("戻す") { round.unpostpone() }.bold() }
            Text(said).lineLimit(1).truncationMode(.middle).frame(maxWidth: .infinity, alignment: .leading)
            if round.pending != nil {
                Button(round.justPostponed == nil ? "取り消す" : "答えを取り消す") { round.undo() }.bold()
            }
        }
        // 大きな文字でも、両方の操作が帯の中に収まるように
        .lineLimit(1)
        .minimumScaleFactor(0.7)
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .padding(.horizontal, 18)
        .frame(maxWidth: .infinity, minHeight: 50)
        .glassEffect(in: .capsule)
        .padding(.horizontal, 12)
    }

    private var said: String {
        if let a = round.justPostponed { return round.pending == nil ? "「\(a.question)」をあとに回した" : "あとに回した" }
        return round.pending.map { "「\($0.choice.label)」と答えた" } ?? ""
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
