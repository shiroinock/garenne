import AppKit
import GarenneLogic
import SwiftUI

// 答えるモード:人を待っているものを、窓いっぱいに重ねて片付ける。左に一覧、右に選んだ質問を出し、聞き直すときだけ、
// 質問の右に、それを書いたセッションのターミナルを足す。⌘⇧A で開き、もう一度押すと、元のペインに戻る。

/// 答えるモードで見せる言葉(ほかのところに直に書かない)
enum AnswerText {
    static let title = "答える"
    static func rest(_ n: Int) -> String { n > 0 ? "答える(残り \(n) 件)" : "答える" }
    static let mine = "あなたの答えを待っている", panes = "ターミナルで待っている", others = "タスクリードが対応中", later = "あとで", answered = "答えたもの"
    static let close = "閉じる(⌘⇧A)", talk = "タスクリードに聞く", talkHelp = "質問を書いたセッションのターミナルを出して、そこに移る(⌘])"
    static let notMoved = "ほかへ移ったか、質問が無くなったので、質問をペインに出さなかった"
    static let out = "ほかに出す", toPane = "ペインに出す(⌘D)", toSpace = "新しいワークスペースに出す(⌘N)"
    static let back = "ターミナルを閉じる", backHelp = "ターミナルを閉じて、質問に戻る(⌘[)"
    /// ショートカットの一覧に出す、答えるモードでの ⌘D・⌘N・⌘]・⌘[ の名前
    static let moveToPane = "質問をペインに出す", moveToSpace = "質問を新しいワークスペースに出す", talkKey = "ターミナルに移る", backKey = "ターミナルを閉じる・前の列に戻る"
    static let skip = "あとで", skipHelp = "飛ばして、次へ進む。一覧の「あとで」に残る"
    static let send = "答える", sending = "送っている…", next = "次へ"
    static let undo = "取り消す"
    static func sent(_ label: String) -> String { "「\(label)」と答えた" }
    static let empty = "待っているものは無い", finished = "全部済んだ"
    static func left(_ n: Int) -> String { "あとに回したものが \(n) 件ある" }
    static let gone = "もう答えを待っていない。話の中でタスクリードが受け取ったか、ほかで答えたか、取り下げられた"
    static let offline = "本体につながっていない。つながり直すのを待っている"
    static let unsent = "本体につながっていないので、答えを送れなかった。書いたものは残してある"
    static func late(_ label: String) -> String { "「\(label)」は送らなかった。その質問は、もう答えを待っていない" }
    static func refused(_ label: String, _ why: String) -> String { "「\(label)」という答えは通らなかった(\(why))" }
    static func again(_ why: String) -> String { "通っていない答えがある(\(why))。⌘⇧A で開いて、答え直す" }
    static let through = "もう待っていない"
    static let inPane = "ターミナルで、承認か答えを待っている"
    static let nobody = "話せる相手がいない。タスクリードもメインエージェントも動いていない"
    static let away = "いま開いていないシェルの中で動いている", bringBack = "シェルをペインに戻す"
    /// いまいる列で効くキー
    static func keys(_ c: AnswerState.Column, list: Bool) -> String {
        switch c {
        case .list: "↑↓ 質問を選ぶ   → 質問へ   ⌘↩ 答えて次へ   ⌘] ターミナルに打つ"
        case .question: "↑↓ 選択肢   space 選ぶ   1〜9 すぐ選ぶ   0 くわしく   tab 書く   ⌘↩ 答えて次へ" + (list ? "   ← 一覧へ" : "   ← → 前後の質問") + "   ⌘] ターミナルに打つ"
        case .terminal: "⌘[ ターミナルを閉じる   ほかのキーは、全部ターミナルに届く"
        }
    }
}

/// 答えるモードの様子。メニューの命令からも触るので、共有の1つを使う
@MainActor
final class AnswerState: ObservableObject {
    static let shared = AnswerState()
    /// 答えてから、本体に送るまでの間(そのあいだは取り消せる)
    static let grace = 5.0

    /// 送るのを待っている答え
    struct Pending: Equatable {
        let ask: Ask
        let label: String
        /// 答えたときに選んでいたもの(待つあいだに、書きかけが片付けられることがある)
        let draft: AskDraft
    }

    @Published private(set) var isOpen = false
    /// 選んでいるもの(質問の ID か、ターミナルで待っているセッションの ID)
    @Published private(set) var picked: String?
    /// 選んだときの、並びの中の番目(選んでいるものが一覧から消えても、そこから続けられるように)
    private var place = 0
    /// 選んでいる質問の、最後に見えた中身(閉じたあとも、次へ進むまでは出しておく)
    @Published private(set) var shown: Ask?
    /// 読み返している、答えたもの(読むだけ)
    @Published private(set) var past: AnsweredAsk?
    @Published private(set) var skipped: Set<String> = []
    @Published private(set) var pending: Pending?
    /// 質問の右に、ターミナルを出しているか。答えるときは質問に集中できるように、聞き直すときだけ出す。
    /// 3列は入らない幅では、一覧の代わりに出す
    var talking: Bool { terminal.isOpen }
    @Published private var terminal = TerminalColumn()
    /// 「答えたもの」を開いているか(読み返すときだけ開く)
    @Published var answeredOpen = false
    /// 開いたばかりで、まだ幅が分からないか
    private var unsized = false
    /// 1列しか出せない幅か(ターミナルを出すと、質問が見えない)
    var narrow = false
    /// どの列にいるか(いつも1つだけ。枠で見せる)
    enum Column { case list, question, terminal }
    /// 質問の中の、どこにいるか。選択肢は、いるだけでは選んだことにならない
    enum Spot: Equatable { case choice(Int), text, note, send }
    @Published private(set) var column = Column.question
    @Published private(set) var spot = Spot.choice(0)
    /// 一覧と質問とターミナルを、3列とも出せる幅か
    var wide = false { didSet { if unsized { follow() } } }
    /// 質問の左の端(ターミナルを出しても動かないことを、画面テストで見る)
    var left: CGFloat = 0
    /// 一覧が見えているか
    var listShown: Bool { wide || (!narrow && !talking) }
    /// 選んだものに合わせて、ターミナルを出すか閉じる
    private func follow() {
        unsized = false
        terminal.pick(waits: shown == nil && model.waiting.contains { $0.id == picked }, wide: wide)
    }
    /// ターミナルを出す。閉じていたのを出したときだけ、聞き直した回数に数える。いつも出しておくほうがよいかを、答えた回数(answer)と
    /// 比べて決める。打った中身は残さない
    private func openTalk() {
        if terminal.ask() { ViewerLog.write("ask-lead", to: "answer.jsonl", [:]) }
    }
    /// キーを受けているのがターミナルか
    var typing: Bool { column == .terminal }
    /// ターミナルに受け手を移すよう頼んだ回数
    @Published private(set) var moves = 0
    /// 受け手を移し終えた回数
    var moved = 0
    /// 書く欄に受け手を移すよう頼んだ回数
    @Published private(set) var writes = 0
    /// いま見えている選択肢(質問の ID と番目)。長い質問では、開いたときに画面の外にある
    var seen: Set<String> = []
    /// キーで移った先を、見えるところまで送ってほしい(文を押して枠が戻ったときは、読んでいるところを動かさない)
    @Published private(set) var steps = 0
    /// いる選択肢を、見えるところまで送ってほしい
    @Published private(set) var reveals = 0
    /// 質問の文の頭まで戻してほしい
    @Published private(set) var tops = 0
    /// 質問のほうに受け手を戻してほしい
    @Published private(set) var returns = 0
    /// ペインに出ていないセッションの、このモードだけのターミナル
    private var own: [String: Pane] = [:]
    /// つないだ時刻(ペインの ID ごと)
    private var born: [UUID: Date] = [:]
    private var timer: DispatchWorkItem?
    private var opened = Date()
    private var model: SessionsModel { .shared }

    // MARK: 並び

    var mine: [Ask] { model.asks.filter { $0.onlyHuman && $0.id != pending?.ask.id && !isSent($0) } }
    var fresh: [Ask] { mine.filter { !skipped.contains($0.id) } }
    var later: [Ask] { mine.filter { skipped.contains($0.id) } }
    var others: [Ask] { model.asks.filter { !$0.onlyHuman && $0.id != pending?.ask.id && !isSent($0) } }
    /// ↑↓ で動く順
    private var order: [String] { fresh.map(\.id) + model.waiting.map(\.id) + others.map(\.id) + later.map(\.id) }

    /// 答えが通って、一覧から消えるのを待っている
    private func isSent(_ a: Ask) -> Bool { model.drafts[a.id].map { $0.sent || $0.sending } ?? false }

    /// 選んでいる質問が、まだ答えを待っているか
    var stillAsked: Bool { past == nil && shown.map { a in model.asks.contains { $0.id == a.id } } ?? false }

    // MARK: 開け閉め

    /// 上に重ねたもの(ショートカットの一覧など)だけが残らないように、先に閉じる
    func toggle() {
        SwitcherState.closeSearch()
        guard !isOpen else { return close() }
        // 質問のペインからは、その質問を選んで開く
        if case .ask(let id) = Workspace.shared.focusedPane?.content { open(id) } else { open() }
    }

    /// 見ている質問を、ペインやワークスペースに移せるか
    var canMove: Bool { isOpen && shown != nil && stillAsked }

    /// 見ている質問と、それを書いたリードのターミナルを、ペインか新しいワークスペースに移して、このモードを閉じる。
    /// 書きかけはモデルが持っているので、そのまま続きを書ける
    func moveOut(newSpace: Bool) {
        guard canMove, let a = shown else { return }
        let s = partner, talk = s.flatMap(pane(of:)), wide = wide, ws = Workspace.shared
        // このモードだけのターミナルは、つなぎ直さずに渡す(閉じても外さないように、先に手放す)
        if let s, let mine = own.removeValue(forKey: s.id) { born[mine.id] = nil }
        ViewerLog.write("out", to: "answer.jsonl", ["to": newSpace ? "space" : "pane"])
        SwitcherState.closeSearch()
        close()
        // 重ねて出している看板に隠れないように(見えない質問が、キーを受けてしまう)
        Overlays.yield()
        let (space, front) = (ws.current, ws.focused)
        func place(_ talk: Pane?) -> Bool {
            // シェルを確かめているあいだに、人がほかへ移ったか、質問が無くなった。いま打っているところに割り込まない
            guard ws.current == space, ws.focused == front, !SwitcherState.takesKeys, SessionsModel.shared.asks.contains(where: { $0.id == a.id }) else {
                SessionsModel.shared.error = AnswerText.notMoved
                return false
            }
            // シェルを確かめているあいだに、ほかで戻されていれば、それを使う
            ws.openAsk(a.id, name: String(a.question.prefix(20)), talk: talk ?? s.flatMap(ws.pane(showing:)), newSpace: newSpace, wide: wide)
            return true
        }
        // 離しておいたシェルの中で動いているなら、シェルを戻して一緒に出す
        if talk == nil, let s, s.isPane, let key = ws.detached.first(where: { Launch.shellPty($0) == s.pty }) {
            ws.attach(key, place: place)
        } else { _ = place(talk) }
    }

    /// `id` があれば、それを選んで見せる
    func open(_ id: String? = nil) {
        if !isOpen {
            SwitcherState.closeSearch()
            OverviewState.shared.close()
            KanbanState.shared.close()
            (isOpen, terminal, column, opened) = (true, TerminalColumn(), .question, Date())
            // 隠れたところで選んであった画像を、入れないように
            PicturePick.shared.clear()
            SwitcherState.releaseKeys()
            ViewerLog.write("open", to: "answer.jsonl", ["asks": mine.count, "chosen": id != nil])
            pick(id.flatMap(has) ?? order.first)
            unsized = true
        } else if let id = id.flatMap(has) {
            // 答えたばかりのものを開き直したら、まだ送っていない答えを取り消す(前の答えが先に届かないように)
            if id == pending?.ask.id { undo() } else { pick(id) }
        }
    }

    /// まだあるもの(答えを送っている途中で、一覧に出していないものも)
    private func has(_ id: String) -> String? { order.contains(id) || model.asks.contains { $0.id == id } ? id : nil }

    func close() {
        guard isOpen else { return }
        flush()
        (isOpen, terminal, column) = (false, TerminalColumn(), .question)
        PicturePick.shared.clear()
        ViewerLog.write("close", to: "answer.jsonl", began: opened, ["left": mine.count])
        TerminalStore.shared.giveBack()
        // ペインに出ていたターミナルは元のペインに戻り、このモードだけのものは外す(セッションは動き続ける)。消えていく動きの
        // あいだに中身が抜けないよう、終わってから外す
        DispatchQueue.main.asyncAfter(deadline: .now() + KanbanState.duration + 0.1) { [self] in
            // すぐに開き直していれば、そのまま使う
            guard !isOpen else { return }
            own.values.forEach { TerminalStore.shared.drop($0.id) }
            (own, born) = ([:], [:])
        }
        Workspace.shared.refocus()
    }

    // MARK: 選ぶ

    /// 選んで見せる。`column` は、そのあといる列(質問なら、すぐ答えられる)
    func pick(_ id: String?, in column: Column = .question) {
        if let at = order.firstIndex(where: { $0 == id }) { place = at }
        picked = id
        past = nil
        shown = model.asks.first { $0.id == id }
        if let id { skipped.remove(id) }
        spot = home
        toQuestion(keepTalking: true)
        follow()
        if column == .list, listShown { self.column = .list }
    }

    /// 答えたものを、読むだけの形で出す
    func read(_ a: AnsweredAsk) {
        pick(nil)
        (past, shown) = (a, a.full)
        // 同じ ID で聞き直されていても、読んでいるのは前に答えたほう
        ViewerLog.write("read", to: "answer.jsonl", [:])
    }

    func move(_ step: Int) {
        let all = order
        guard !all.isEmpty else { return }
        guard let at = all.firstIndex(where: { $0 == picked }) else {
            // 選んでいたものは、もう無い。次のものが、同じ番目に来ている
            return select(all[min(max(step > 0 ? place : place - 1, 0), all.count - 1)])
        }
        select(all[min(max(at + step, 0), all.count - 1)])
    }

    /// 見るだけ(「あとで」のものを通っても、印は外さない)
    private func select(_ id: String) {
        let was = skipped.contains(id)
        pick(id, in: .list)
        if was { skipped.insert(id) }
    }

    /// 今のものの次へ。残りが無ければ、終わりの画面にする
    func next() {
        let ids = fresh.map(\.id) + model.waiting.map(\.id)
        let at = ids.firstIndex { $0 == picked }
        let from = min(place, ids.count)
        let rest = at.map { Array(ids[($0 + 1)...] + ids[..<$0]) } ?? Array(ids[from...] + ids[..<from])
        pick(rest.first)
    }

    func skip() {
        guard let id = picked, shown != nil else { return }
        ViewerLog.write("later", to: "answer.jsonl", [:])
        next()
        skipped.insert(id)
        if picked == id { pick(nil); skipped.insert(id) }
    }

    /// 一覧が届いたとき:見ているものの中身を新しくする。何も選んでいなければ、来たものを選ぶ
    func sync() {
        // つながっていないあいだは、質問が無くなったのではなく、読めないだけ
        guard model.linked else { return }
        skipped.formIntersection(model.asks.map(\.id))
        if let now = model.asks.first(where: { $0.id == picked }) { if now != shown { shown = now } }
        // 答えたものを読み返しているあいだは、新しい質問が届いても移らない
        else if picked == nil, past == nil, let first = fresh.first?.id ?? model.waiting.first?.id { pick(first) }
    }

    /// 「くわしく」を開いている質問
    @Published var unfolded: String?

    /// 「くわしく」を開け閉めする
    func unfold() {
        guard let a = shown, a.detail != nil else { return }
        unfolded = unfolded == a.id ? nil : a.id
    }

    /// `n` 番目の選択肢を選ぶ(送るのは ⌘↩)
    func choose(_ n: Int) {
        guard let a = shown, stillAsked, a.choices.indices.contains(n - 1) else { return }
        var d = model.drafts[a.id] ?? AskDraft()
        d.choice = a.choices[n - 1].key
        model.drafts[a.id] = d
        // 文の要るものは、そのまま書けるように
        go(a.choices[n - 1].text == nil ? .choice(n - 1) : a.choices[n - 1].key == AskDraft.other ? .note : .text)
    }

    // MARK: どこにいるか

    /// 質問に来たときの場所:選んであるもの、無ければ1つ目の選択肢
    private var home: Spot {
        .choice(shown.flatMap { a in a.choices.firstIndex { $0.key == model.drafts[a.id]?.choice } } ?? 0)
    }

    /// tab で回る順:選択肢 → 選んだものに添える文(要るとき)→ ひとこと → 答える(押せるとき)
    private var stops: [Spot] {
        guard let a = shown, stillAsked else { return [] }
        let d = model.drafts[a.id], c = a.choices.first { $0.key == d?.choice }
        let at: Spot = if case .choice = spot { spot } else { home }
        return [at] + (c?.text != nil && c?.key != AskDraft.other ? [.text] : []) + [.note] + (Self.ready(a, d) ? [.send] : [])
    }

    /// 質問の中の、その場所に移る
    func go(_ to: Spot) {
        guard shown != nil, stillAsked else { return }
        // つながるのを待っているターミナルに、あとからキーを取らせない
        moved = moves
        (spot, column) = (to, .question)
        steps += 1
        // 質問の文を選んでいるなら、選んだままにする(キーは見張りが受けるので、⌘⇧C で引用もできる)
        if to == .text || to == .note { writes += 1 } else if !reading { returns += 1 }
    }

    func tab(_ step: Int) {
        let all = stops
        guard !all.isEmpty else { return }
        // 一覧からは、質問に入るだけ
        guard column == .question else { return go(all[0]) }
        let at = all.firstIndex(of: spot) ?? 0
        go(all[(at + step + all.count) % all.count])
    }

    /// 選択肢を、前後に移る。はじめの選択肢より前へは、質問の文の頭まで戻す
    func step(_ n: Int) {
        // 選択肢の無いもの(ターミナルで待っているもの、もう答えの要らないもの)を見ているなら、前後のものへ
        guard let a = shown, stillAsked, !a.choices.isEmpty else { return move(n) }
        guard case .choice(let i) = spot else { return go(.choice(n < 0 ? a.choices.count - 1 : 0)) }
        if n > 0, !sees(a, i) { return reveal(a, i) }
        if i + n < 0 { tops += 1 } else { go(.choice(min(i + n, a.choices.count - 1))) }
    }

    /// いるところで return か space
    func press() {
        // つながっていないあいだは、質問が無くなったのではなく、読めないだけ
        guard model.linked else { return }
        guard shown != nil, stillAsked else {
            // ターミナルで待っているものは、そのターミナルへ。もう答えの要らないものなら、次へ
            if let w = model.waiting.first(where: { $0.id == picked }) {
                pane(of: w) == nil ? bringBack(w) : toTerminal()
            } else if picked != nil { next() }
            return
        }
        switch spot {
        // 見えていないものは、選ばずに、まず見せる
        case .choice(let i): if let a = shown { sees(a, i) ? choose(i + 1) : reveal(a, i) }
        case .send: answer()
        case .text, .note: break
        }
    }

    private func sees(_ a: Ask, _ i: Int) -> Bool { seen.contains("\(a.id)/\(i)") }

    /// 見えるところまで送る(送ったら、次は選べる)
    private func reveal(_ a: Ask, _ i: Int) {
        reveals += 1
        seen.insert("\(a.id)/\(i)")
    }

    /// 幅が変わって一覧が隠れたら、質問に移る(見えない一覧を、キーで動かさないように)
    func fit() { if column == .list, !listShown { column = .question } }

    /// 1列しか出せない幅になったら、いた列を見せる(質問にいるのに、ターミナルだけが見えないように)
    func narrowed() { if narrow, column != .terminal, moved == moves { terminal.close() } }

    func toList() {
        SwitcherState.closeSearch()
        guard listShown, !order.isEmpty else { return }
        moved = moves
        (column, returns) = (.list, returns + 1)
    }

    /// 書く欄が、押されるなどしてキーを受けた(無くなったら nil)
    func wrote(_ s: Spot?) {
        writing = s != nil
        if let s { (reading, watching, spot, column, moved) = (false, false, s, .question, moves) }
        // 見張りがキーを受けたほうが先なら、ここで枠を戻す
        else if watching { landed() }
    }

    /// 質問の文を押すか選んだ:質問にいる。書く欄からは出ているので、枠は選択肢に戻す
    func reads() {
        (reading, watching, column, moved) = (true, false, .question, moves)
        leaveField()
    }

    /// 質問の文を選んでいるか
    private(set) var reading = false
    /// 見張りがキーを受けているか
    private var watching = false

    /// 見張りがキーを受けた。書いていた欄が消えたなら(本体とのつなぎが切れたときなど)、枠を選択肢に戻す
    func landed() {
        (reading, watching) = (false, true)
        if column == .question, !writing { leaveField() }
    }

    private func leaveField() { if spot == .text || spot == .note { spot = home } }

    /// ターミナルがキーを受けたか、受けなくなった
    func terminal(_ on: Bool) {
        if on { (reading, watching) = (false, false) }
        if on != typing { column = on ? .terminal : .question }
    }

    // MARK: 答える

    static func ready(_ a: Ask, _ d: AskDraft?) -> Bool {
        guard let d, !d.sending, !d.sent, let c = a.choices.first(where: { $0.key == d.choice }) else { return false }
        return c.text == nil || !d.said(c).isEmpty
    }

    /// 選んだもので答えて、次へ進む。本体には、取り消せる間が過ぎてから送る
    func answer() {
        guard let a = shown, stillAsked, let d = model.drafts[a.id], Self.ready(a, d), let c = a.choices.first(where: { $0.key == d.choice }) else { return }
        flush()
        model.drafts[a.id]?.error = nil
        let label = c.key == AskDraft.other ? d.said(c) : c.label
        next()
        pending = Pending(ask: a, label: label, draft: d)
        // 次が無ければ、答えたばかりのものを選んだままにしない
        if picked == a.id { pick(nil) }
        let work = DispatchWorkItem { MainActor.assumeIsolated { AnswerState.shared.flush() } }
        timer = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.grace, execute: work)
    }

    func undo() {
        guard let p = pending else { return }
        timer?.cancel()
        pending = nil
        ViewerLog.write("undo", to: "answer.jsonl", [:])
        // 枠が選んであったものに付くように、書きかけを先に戻す
        if model.asks.contains(where: { $0.id == p.ask.id }) { model.drafts[p.ask.id] = p.draft }
        pick(p.ask.id)
        // もう聞いていなければ、そうと出す
        if shown == nil { shown = p.ask }
    }

    /// 待っている答えを、いま送る
    func flush() {
        guard let p = pending else { return }
        timer?.cancel()
        defer { pending = nil }
        guard model.linked else {
            // つながり直せば、書きかけのまま一覧に戻る
            model.drafts[p.ask.id] = p.draft
            // 窓の下に出すわけは、つなぎ直すたびに替わるので、質問のほうに残す
            model.drafts[p.ask.id]?.error = AnswerText.unsent
            model.noteUnanswered(p.ask.id, AnswerText.unsent)
            ViewerLog.write("unsent", to: "answer.jsonl", ["why": "offline"])
            return
        }
        guard model.asks.contains(where: { $0.id == p.ask.id }) else {
            model.error = AnswerText.late(p.label)
            model.noteUnanswered(p.ask.id, AnswerText.late(p.label))
            ViewerLog.write("unsent", to: "answer.jsonl", ["why": "gone"])
            return
        }
        ViewerLog.write("answer", to: "answer.jsonl", [:])
        model.drafts[p.ask.id] = p.draft
        // 送っている印が付いてから外す(一覧に、一瞬戻って見えないように)
        model.answer(p.ask) { why in
            // その質問を見ていなければ、わけが見えない(狭い窓では、一覧も出ていない)
            if !AnswerState.shared.isOpen || AnswerState.shared.picked != p.ask.id { SessionsModel.shared.error = AnswerText.refused(p.label, why) }
        }
    }

    // MARK: ターミナル

    /// 話す相手:聞いたセッション。いなければ、そのタスクのリード、それもいなければ窓口
    var partner: SessionView? {
        if let s = model.sessions.first(where: { $0.id == picked }) { return s }
        return shown.flatMap(Self.partner(of:))
    }

    static func partner(of a: Ask) -> SessionView? {
        let model = SessionsModel.shared
        let lead = model.tasks.first { $0.id == a.task }?.lead
        let desk = model.sessions.first { $0.role == .desk }?.id
        // 本体につながらないあいだは、動いているか分からないものがある。話している相手を替えないように、終わったと分かるものだけを除く
        return [a.from, lead, desk].lazy.compactMap { id in model.sessions.first { $0.id == id && !$0.isEnded } }.first
    }

    /// 相手のターミナル。もうペインに出ていれば、それを借りる(同じセッションに2つつなぐと、大きさを取り合うので)
    func pane(of s: SessionView) -> Pane? {
        if let p = Workspace.shared.pane(showing: s) {
            // あとからペインに開かれたら、このモードだけのつなぎは外す(同じセッションに2つつながないように)
            if let mine = own.removeValue(forKey: s.id) { TerminalStore.shared.drop(mine.id) }
            return p
        }
        if s.isPane { return nil }
        if let p = own[s.id] { return p }
        // 閉じていくあいだに描き直されても、新しくはつながない
        guard isOpen else { return nil }
        let p = Pane(content: .session(s.id))
        own[s.id] = p
        born[p.id] = Date()
        return p
    }

    /// このモードだけのターミナルのペイン
    func ownPane(_ id: UUID) -> Pane? { own.values.first { $0.id == id } }

    /// このモードだけのターミナルのつなぎが終わった。外して、つなぎ直す(ほかのペインのものなら false)
    func ended(_ id: UUID) -> Bool {
        guard let at = own.first(where: { $0.value.id == id })?.key else { return false }
        own[at] = nil
        TerminalStore.shared.drop(id)
        // いる列は変えない。`own` は見張られていないので、つなぎ直すように描き直しを頼む
        if typing || moved != moves { toQuestion(keepTalking: true) } else { objectWillChange.send() }
        return true
    }

    /// いまキーを受けているターミナルのセッション
    var typingTo: SessionView? { isOpen && typing ? partner : nil }

    /// 書く欄が、キーを受けているか
    var writing = false

    /// 出している相手のターミナル(狭い窓で畳んでいれば、出してつながるのを少し待つ)
    func openTerminal() async -> TerminalNSView? {
        openTalk()
        fit()
        for i in 0..<30 {
            if let s = partner, let p = pane(of: s), let v = TerminalStore.shared.existing(p.id) as? TerminalNSView,
               (v.superview as? TerminalContainer)?.front == true, v.hasOutput {
                // つないだばかりなら、貼り付けの受け方が伝わるまで待つ
                let young = born[p.id].map { 1 + $0.timeIntervalSinceNow } ?? 0
                if i > 0 || young > 0 { try? await Task.sleep(for: .seconds(max(young, 0.2))) }
                return isOpen ? v : nil
            }
            try? await Task.sleep(for: .milliseconds(100))
            if !isOpen { return nil }
        }
        return nil
    }

    /// 離しておいたシェルを、ペインに戻してそこへ移る(このモードは閉じる)
    func bringBack(_ s: SessionView) {
        close()
        // 重ねて出している看板に隠れないように
        Overlays.yield()
        model.show(s)
    }

    func toTerminal() {
        guard isOpen, partner != nil else { return }
        SwitcherState.closeSearch()
        openTalk()
        fit()
        moves += 1
        ViewerLog.write("talk", to: "answer.jsonl", [:])
    }

    /// 1つ左の列へ:ターミナルから質問へ、質問から一覧へ
    func back() {
        // 移る途中(ターミナルがつながるのを待っている)なら、ターミナルにいるのと同じ
        switch moved == moves ? column : .terminal {
        case .terminal: toQuestion()
        // ターミナルを出したまま質問や一覧に移っていたら、まずターミナルを閉じる
        case .question: if talking || !listShown { toQuestion() } else { toList() }
        case .list: terminal.close()
        }
    }

    /// 質問に戻る。`keepTalking` なら、狭い窓で出しているターミナルは、出したままにする
    func toQuestion(keepTalking: Bool = false) {
        SwitcherState.closeSearch()
        // 見えない質問を、キーで動かさないように
        if !keepTalking || narrow { terminal.close() }
        moved = moves
        column = .question
        if spot == .text || spot == .note { spot = home }
        returns += 1
    }
}

/// 窓に重ねる、答えるモード
struct AnswerOverlay: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = AnswerState.shared

    var body: some View {
        ZStack {
            if state.isOpen { AnswerView(model: model).environment(\.pictureLayer, .answer).transition(.opacity) }
        }
        .animation(KanbanState.motion, value: state.isOpen)
        .allowsHitTesting(state.isOpen)
    }
}

struct AnswerView: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = AnswerState.shared
    /// 3列にする幅と、2列にする幅
    static let three: CGFloat = 1160, two: CGFloat = 720

    var body: some View {
        GeometryReader { geo in
            let w = geo.size.width
            let wide = w >= Self.three, list = wide || (w >= Self.two && !state.talking)
            VStack(spacing: 0) {
                header
                Divider()
                HStack(spacing: 0) {
                    if list {
                        AnswerList(model: model).frame(width: 280).modifier(ColumnFrame(on: state.column == .list))
                        Divider()
                    }
                    if w >= Self.two || !state.talking {
                        AnswerQuestion(narrow: w < Self.two, model: model)
                            .modifier(ColumnFrame(on: state.column == .question))
                            .frame(width: !state.talking ? nil : wide ? max(400, (w - 280) * 0.42) : w * 0.42)
                            .frame(maxWidth: state.talking ? nil : .infinity)
                            .onGeometryChange(for: CGFloat.self, of: { $0.frame(in: .global).minX }) { state.left = $0 }
                    }
                    if state.talking {
                        AnswerTerminal(model: model).frame(maxWidth: .infinity).modifier(ColumnFrame(on: state.column == .terminal))
                    }
                }
                .frame(maxHeight: .infinity)
                Divider()
                Text(AnswerText.keys(state.column, list: list)).font(.callout).foregroundStyle(.secondary)
                    .lineLimit(2).multilineTextAlignment(.center).padding(.vertical, 6).padding(.horizontal, 12)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(Color(nsColor: .windowBackgroundColor))
        .background(AnswerKeys(returns: state.returns).frame(width: 0, height: 0))
        .onGeometryChange(for: Bool.self, of: { $0.size.width < Self.two }) { state.narrow = $0; state.narrowed(); state.fit() }
        .onGeometryChange(for: Bool.self, of: { $0.size.width >= Self.three }) { state.wide = $0; state.fit() }
        .onChange(of: model.asks) { state.sync() }
        // 質問は、つながったと決まる前に届くことがある
        .onChange(of: model.linked) { state.sync() }
        .onChange(of: model.waiting.map(\.id)) { state.sync() }
        // 答えが断られて、質問が一覧に戻ったとき
        .onChange(of: state.fresh.map(\.id)) { state.sync() }
        // すき間を押しても、後ろのペインに届かないように
        .contentShape(Rectangle())
        .onTapGesture {}
        // 欄に書いている途中の esc は、一覧と選択肢のキーに戻す
        .onExitCommand { state.toQuestion(keepTalking: true) }
        .environment(\.openURL, OpenURLAction { url in
            NoticeText.open(url)
            return .handled
        })
    }

    private var header: some View {
        HStack(spacing: 10) {
            Text(AnswerText.rest(state.fresh.count + model.waiting.count)).font(.title3.bold())
            Spacer(minLength: 0)
            if state.talking || state.partner != nil {
                if state.talking {
                    Button(AnswerText.back) { state.toQuestion() }.help(AnswerText.backHelp)
                } else {
                    Button(AnswerText.talk) { state.toTerminal() }.help(AnswerText.talkHelp)
                }
            }
            if state.canMove {
                Menu(AnswerText.out) {
                    Button(AnswerText.toPane) { state.moveOut(newSpace: false) }
                    Button(AnswerText.toSpace) { state.moveOut(newSpace: true) }
                }
                .fixedSize()
            }
            Button(AnswerText.close, systemImage: "xmark") { state.close() }.labelStyle(.iconOnly).help(AnswerText.close)
        }
        .padding(.horizontal, 16).padding(.vertical, 12)
    }
}

/// 書く欄の tab(shift+tab)で、質問の中を回る。変換中は、変換に使わせる
private struct TabStop: ViewModifier {
    func body(content: Content) -> some View {
        content.onKeyPress(keys: [.tab, KeyEquivalent("\u{19}")]) { p in
            guard !NSApp.windows.contains(where: { ($0.firstResponder as? NSTextView)?.hasMarkedText() == true }) else { return .ignored }
            AnswerState.shared.tab(p.modifiers.contains(.shift) || p.key.character == "\u{19}" ? -1 : 1)
            return .handled
        }
    }
}

/// いまキーを受けている列の枠(ペインの、手前のものの枠と同じ色)
private struct ColumnFrame: ViewModifier {
    let on: Bool
    func body(content: Content) -> some View {
        content.overlay {
            if on {
                RoundedRectangle(cornerRadius: PaneFrame.radius, style: .continuous).strokeBorder(PaneFrame.border(true), lineWidth: 2)
                    .padding(2).allowsHitTesting(false)
            }
        }
    }
}

/// 質問の中で、いまいるところの枠(標準のフォーカスの枠の色)
private struct SpotRing: ViewModifier {
    let on: Bool
    var outside: CGFloat = 0
    func body(content: Content) -> some View {
        content.overlay {
            if on {
                RoundedRectangle(cornerRadius: 6 + outside, style: .continuous).strokeBorder(Color(nsColor: .keyboardFocusIndicatorColor), lineWidth: 3)
                    .padding(-outside).allowsHitTesting(false)
            }
        }
    }
}

private struct AnswerList: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = AnswerState.shared

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    group(AnswerText.mine, state.fresh)
                    if !model.waiting.isEmpty {
                        head(AnswerText.panes)
                        ForEach(model.waiting) { s in row(s.id, model.name(of: s.id), model.openTitle(of: s.id)) }
                    }
                    group(AnswerText.others, state.others)
                    group(AnswerText.later, state.later)
                    if state.mine.isEmpty && model.waiting.isEmpty && state.others.isEmpty {
                        Text(AnswerText.empty).foregroundStyle(.secondary).padding(10)
                    }
                    AnsweredList(answered: model.answered)
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .scrollBounceBehavior(.basedOnSize)
            .onChange(of: state.picked) { _, id in if let id { proxy.scrollTo(id) } }
            // 通知から開いたときは、下のほうのものが選ばれていることがある
            .onAppear { DispatchQueue.main.async { if let id = state.picked { proxy.scrollTo(id) } } }
        }
    }

    @ViewBuilder private func group(_ title: String, _ asks: [Ask]) -> some View {
        if !asks.isEmpty {
            head(title)
            ForEach(asks) { a in row(a.id, a.question, a.source(model), error: model.drafts[a.id]?.error != nil) }
        }
    }

    private func head(_ s: String) -> some View {
        Text(s).font(.callout.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 10).padding(.top, 10).padding(.bottom, 2)
    }

    private func row(_ id: String, _ title: String, _ from: String?, error: Bool = false) -> some View {
        let on = state.picked == id
        return Button { state.pick(id, in: .list) } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).fontWeight(.medium).lineLimit(2)
                if let from, !from.isEmpty { Text(from).font(.callout).foregroundStyle(on ? AnyShapeStyle(.white.opacity(0.8)) : AnyShapeStyle(.secondary)).lineLimit(1) }
                if error { Label("答えが通らなかった", systemImage: "exclamationmark.triangle").font(.callout) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 10).padding(.vertical, 7)
            .foregroundStyle(on ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
            .background(on ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.clear), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .id(id)
    }
}

/// 質問。選んでから送る。取り消しの帯の場所は、いつも空けておく(出るたびに、上のものが動かないように)
/// 答えた跡(読むだけ。文を選べると、質問の文を押したのと区別がつかない)
private struct AnsweredList: View {
    let answered: [AnsweredAsk]
    @ObservedObject private var state = AnswerState.shared

    var body: some View {
        if !answered.isEmpty {
            DisclosureGroup(isExpanded: $state.answeredOpen) { rows } label: {
                Text("\(AnswerText.answered)(\(answered.count))").font(.callout.weight(.semibold)).foregroundStyle(.secondary)
            }
            // 中の行は、選んだ色の端が切れないように、見出しより外まで使う
            .padding(.top, 10)
        }
    }

    private var rows: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(answered) { a in
                let on = state.past?.id == a.id
                Button { state.read(a) } label: { VStack(alignment: .leading, spacing: 2) {
                    Text(a.question).lineLimit(2)
                    HStack(spacing: 4) {
                        Text(AskLine.answer(a.choice)).lineLimit(1).help(a.choice ?? "")
                        // 名前が長くても、時刻は隠さない
                        Text("· \(ShortTime.text(a.atMs))").fixedSize()
                        // 添えた文があるものだけ。文は、上に載せると出る
                        if let s = a.said { Image(systemName: "text.bubble").help(s).accessibilityLabel("ひとこと:\(s)") }
                    }
                    .font(.callout).foregroundStyle(on ? AnyShapeStyle(.white.opacity(0.8)) : AnyShapeStyle(.secondary))
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 10).padding(.vertical, 7)
                .foregroundStyle(on ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
                .background(on ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.clear), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .contentShape(Rectangle()) }
                .buttonStyle(.plain)
                .help("押すと、質問とほかの選択肢を読み返せる")
                .accessibilityElement(children: .combine)
            }
        }
    }
}

private struct AnswerQuestion: View {
    /// 一覧が出ない幅か(答えた跡を、質問の下に出す)
    let narrow: Bool
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = AnswerState.shared
    private enum Field { case text, note }
    @FocusState private var field: Field?
    /// 質問を出しているところの高さ
    @State private var height: CGFloat = 0

    var body: some View {
        VStack(spacing: 0) {
            Group {
                if let a = state.shown {
                    ScrollViewReader { proxy in
                        ScrollView {
                            VStack(spacing: 0) {
                                question(a).padding(20).frame(maxWidth: .infinity, alignment: .leading).id("top")
                                if narrow { trail }
                            }
                        }
                        .onChange(of: state.steps) {
                            switch state.spot {
                            case .choice(let i): proxy.scrollTo("choice-\(i)")
                            case .text, .note, .send: proxy.scrollTo("send")
                            }
                        }
                        .onChange(of: state.reveals) { if case .choice(let i) = state.spot { proxy.scrollTo("choice-\(i)", anchor: .center) } }
                        .onChange(of: state.tops) { proxy.scrollTo("top", anchor: .top) }
                    }
                    .scrollBounceBehavior(.basedOnSize)
                    // 画像は、選ぶところも少し見えるくらいまでにする
                    .environment(\.pictureCap, height * 0.7)
                    .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { height = $0 }
                    // 別の質問に移ったら、上から見せる
                    .id(a.id)
                } else if !model.linked {
                    ContentUnavailableView(AnswerText.offline, systemImage: "bolt.horizontal.circle")
                } else if let id = state.picked, !model.waiting.contains(where: { $0.id == id }) {
                    // 承認などが済んだ。ターミナルはそのままにして、人が次へ進む
                    ContentUnavailableView {
                        Label(AnswerText.through, systemImage: "checkmark.circle")
                    } description: {
                        Text(model.fullName(of: id))
                    } actions: {
                        next
                    }
                } else if let s = model.waiting.first(where: { $0.id == state.picked }) {
                    ContentUnavailableView(model.fullName(of: s.id), systemImage: "terminal", description: Text(AnswerText.inPane))
                } else {
                    ContentUnavailableView {
                        Label(state.pending == nil && state.later.isEmpty ? AnswerText.empty : AnswerText.finished, systemImage: "checkmark.circle")
                    } description: {
                        if !state.later.isEmpty { Text(AnswerText.left(state.later.count)) }
                    }
                }
            }
            .frame(maxHeight: .infinity)
            // 質問を出していないとき(出しているときは、質問の下に続ける)
            if narrow, state.shown == nil, !model.answered.isEmpty { ScrollView { trail }.scrollBounceBehavior(.basedOnSize) }
            undo.frame(height: 56).padding(.horizontal, 16)
        }
        .onChange(of: field) { _, f in state.wrote(f.map { $0 == .text ? .text : .note }) }
        .onChange(of: state.writes) {
            // 選んだものの欄が出てから移す
            DispatchQueue.main.async { field = state.spot == .text ? .text : .note }
        }
    }

    private var trail: some View {
        VStack(alignment: .leading, spacing: 2) { AnsweredList(answered: model.answered) }.padding(10).frame(maxWidth: .infinity, alignment: .leading)
    }

    private var next: some View {
        Button(AnswerText.next) { state.next() }.buttonStyle(.borderedProminent)
            .keyboardShortcut(state.typing ? nil : CommandKey.send.shortcut)
    }

    @ViewBuilder private var undo: some View {
        if let p = state.pending {
            HStack {
                Text(AnswerText.sent(p.label)).lineLimit(1)
                Spacer(minLength: 8)
                Button(AnswerText.undo) { state.undo() }
                    // 書いている途中の ⌘Z は、書いた文を戻すほうに使う
                    .keyboardShortcut(state.typing || field != nil ? nil : CommandKey.undo.shortcut)
            }
            .padding(.horizontal, 12).padding(.vertical, 6)
            .background(.quaternary, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        } else {
            Color.clear
        }
    }

    /// 答えたものを読み返すときの、選んだものと、ほかの選択肢
    private func answered(_ r: AnsweredAsk) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(r.full.choices, id: \.key) { c in
                let mine = c.key == r.key
                Label { c.shown(c.label) } icon: { Image(systemName: mine ? "largecircle.fill.circle" : "circle").foregroundStyle(mine ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)) }
                    .foregroundStyle(mine ? .primary : .secondary)
                    .accessibilityLabel(mine ? "選んだもの:\(c.label)" : c.label)
            }
            if let s = r.said {
                Text("あなたのひとこと").font(.callout).foregroundStyle(.secondary).padding(.top, 4)
                Text(s).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            Text("\(ShortTime.text(r.atMs)) に答えた").font(.callout).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private func question(_ a: Ask) -> some View {
        let draft = Binding(get: { model.drafts[a.id] ?? AskDraft() }, set: { model.drafts[a.id] = $0 })
        let d = draft.wrappedValue
        let picked = a.choices.first { $0.key == d.choice }
        VStack(alignment: .leading, spacing: 12) {
            Text(a.source(model)).font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
            Text(a.question).font(.title2.weight(.semibold)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if let b = a.brief ?? a.background { NoticeBody(text: b, cwd: model.cwd(of: a)) }
            if let more = a.detail {
                DisclosureGroup("くわしく", isExpanded: Binding(get: { state.unfolded == a.id }, set: { state.unfolded = $0 ? a.id : nil })) {
                    NoticeBody(text: more, cwd: model.cwd(of: a)).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            if state.stillAsked {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(Array(a.choices.enumerated()), id: \.element.key) { i, c in
                        // 1つずつ別の Picker にする(まとめると、↑↓ で移っただけで選ばれてしまい、いるところの枠も付けられない)
                        Picker(c.label, selection: Binding(get: { d.choice }, set: { draft.wrappedValue.choice = $0; state.go(.choice(i)) })) {
                            c.shown("\(i + 1). \(c.label)").tag(String?.some(c.key))
                        }
                        .pickerStyle(.radioGroup).labelsHidden().disabled(d.sending)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 8).padding(.vertical, 4)
                        .modifier(SpotRing(on: state.column == .question && state.spot == .choice(i)))
                        // 背景の文の部品も番号で並んでいるので、番号だけにしない
                        .id("choice-\(i)")
                        .onScrollVisibilityChange(threshold: 0.5) { on in
                            if on { state.seen.insert("\(a.id)/\(i)") } else { state.seen.remove("\(a.id)/\(i)") }
                        }
                        // 戻ってきたときは、また頭から見せるので
                        .onDisappear { state.seen.remove("\(a.id)/\(i)") }
                    }
                }
                .padding(.horizontal, -8)
                if let picked, let what = picked.text, picked.key != AskDraft.other {
                    AskField(what, text: draft.text, locked: d.sending).focused($field, equals: .text).modifier(TabStop())
                }
                AskField(AskDraft.hint(a, picked), text: Binding(get: { d.note }, set: { draft.wrappedValue.write($0, for: a) }), locked: d.sending).focused($field, equals: .note).modifier(TabStop())
                if let e = d.error { Text(e).foregroundStyle(.red).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }
                HStack {
                    Button(AnswerText.skip) { state.skip() }.help(AnswerText.skipHelp)
                    Spacer(minLength: 0)
                    Button(d.sending ? AnswerText.sending : AnswerText.send) { state.answer() }
                        .buttonStyle(.borderedProminent)
                        .keyboardShortcut(state.typing ? nil : CommandKey.send.shortcut)
                        .disabled(!AnswerState.ready(a, d))
                        .modifier(SpotRing(on: state.column == .question && state.spot == .send, outside: 3))
                }
                .id("send")
            } else if let r = state.past {
                answered(r)
            } else if !model.linked {
                Label(AnswerText.offline, systemImage: "bolt.horizontal.circle").foregroundStyle(.secondary)
            } else {
                Label(AnswerText.gone, systemImage: "checkmark.circle").foregroundStyle(.secondary)
                next
            }
        }
    }
}

/// 話す相手のターミナル
private struct AnswerTerminal: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = AnswerState.shared
    /// 出している相手。↑↓ で通り過ぎるだけのものには、つながない(つなぐたびに、中のプログラムが描き直すので)
    @State private var settled: String?

    var body: some View {
        let s = state.partner
        VStack(spacing: 0) {
            HStack {
                Text(s.map { model.fullName(of: $0.id) } ?? " ").lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
            }
            .font(.callout).foregroundStyle(.secondary).padding(.horizontal, 12).padding(.vertical, 7)
            Group {
                if let s, s.id == settled {
                    if let p = state.pane(of: s) {
                        TerminalHost(pane: p, wantsFocus: true, focusMoves: state.moves, front: true)
                            .id(p.id)
                            .padding(PaneFrame.inset)
                            .background(Color(nsColor: GhosttyRuntime.shared.background))
                    } else {
                        ContentUnavailableView {
                            Label(AnswerText.away, systemImage: "terminal")
                        } actions: {
                            Button(AnswerText.bringBack) { state.bringBack(s) }.buttonStyle(.borderedProminent)
                        }
                    }
                } else if s == nil, state.shown != nil {
                    ContentUnavailableView(AnswerText.nobody, systemImage: "person.slash")
                } else {
                    Color(nsColor: GhosttyRuntime.shared.background)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .task(id: s?.id) {
            if settled != nil { try? await Task.sleep(for: .milliseconds(200)) }
            if !Task.isCancelled { settled = s?.id }
        }
    }
}

/// 質問のほうのキーを受けるところ。何も書いていないあいだは、ここが受ける
/// 答えるモードで押した return か space と、ショートカットの一覧を閉じた esc の、押したままの続き。離すまで、どこにも渡さない:移った先のターミナルに届くと、承認の画面を、
/// 読む前に通してしまう。シェルをペインに戻すときは、このモードが閉じたあとも続くので、画面の部品には持たせない
@MainActor
enum HeldKey {
    private static var code: UInt16?
    private static var watch: Any?

    static func hold(_ c: UInt16) {
        code = c
        if watch == nil {
            watch = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .keyUp]) { e in MainActor.assumeIsolated { takes(e) } ? nil : e }
        }
    }

    /// 押したままの続きか(離すか、ほかのキーを押したら、終わり)
    static func takes(_ e: NSEvent) -> Bool {
        guard code != nil else { return false }
        if e.type == .keyDown, e.isARepeat { return e.keyCode == code }
        if e.type == .keyDown || e.keyCode == code {
            code = nil
            watch.map(NSEvent.removeMonitor)
            watch = nil
        }
        return false
    }
}

struct AnswerKeys: NSViewRepresentable {
    let returns: Int
    func makeNSView(context: Context) -> KeyView { KeyView() }
    func updateNSView(_ v: KeyView, context: Context) {
        guard v.returns != returns else { return }
        v.returns = returns
        DispatchQueue.main.async { [weak v] in if let v, AnswerState.shared.isOpen { v.window?.makeFirstResponder(v) } }
    }

    final class KeyView: NSView {
        var returns = -1
        private var watch: NSKeyValueObservation?
        private weak var left: NSWindow?
        private var keys: Any?
        override var acceptsFirstResponder: Bool { true }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            watch = nil
            keys.map(NSEvent.removeMonitor)
            keys = nil
            guard let window else {
                // 消えていく動きの終わりに、受け手のまま外れたら、ペインに受け直させる(ほかが受けていれば、奪わない)
                DispatchQueue.main.async { [weak left] in
                    if let left, left.firstResponder === left, !SwitcherState.takesKeys { Workspace.shared.refocus() }
                }
                return
            }
            left = window
            guard AnswerState.shared.isOpen else { return }
            window.makeFirstResponder(self)
            // 質問の文を選んでいるあいだは、その文がキーを受けている。そのときも、選ぶキーは効くようにする
            keys = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] e in
                MainActor.assumeIsolated { self?.takes(e) ?? false } ? nil : e
            }
            watch = window.observe(\.firstResponder) { [weak self] _, _ in
                MainActor.assumeIsolated { DispatchQueue.main.async { self?.look() } }
            }
        }

        /// ここに出しているターミナルに移ったら、そうと覚える。後ろのペインに移ったか、書いていた欄が消えたら、受け直す
        private func look() {
            let state = AnswerState.shared
            guard state.isOpen, let w = window else { return }
            let r = w.firstResponder
            // ターミナルの中の検索の欄も、ターミナルにいるのと同じ
            if ((r as? TerminalNSView ?? SearchBarHost.holding(r))?.superview as? TerminalContainer)?.front == true {
                state.terminal(true)
                return
            }
            state.terminal(false)
            // 後ろの画面の書く欄に移った(ここの欄なら、少しあとに writing が立つ)
            if let t = r as? NSTextView, t.isFieldEditor, t.isEditable {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { [weak self] in
                    if let self, state.isOpen, !state.writing, !SwitcherState.searching, self.window?.firstResponder === t { self.window?.makeFirstResponder(self) }
                }
                return
            }
            // 質問の文を選んでいる(ここの見張りなので、このモードの文だけが来る)
            if let t = r as? NSText, !t.isEditable, !PaneContent.holds(t) { return state.reads() }
            if r === self { return state.landed() }
            if SwitcherState.searching { return }
            if r == nil || r === w || r is TerminalNSView || r is FocusSink.SinkView || PaneContent.holds(r) { w.makeFirstResponder(self) }
        }

        /// 窓に届く前に、ここで扱うキーか
        func takes(_ e: NSEvent) -> Bool { HeldKey.takes(e) || (e.type == .keyDown && reading(e)) }

        /// 書き込めない文が受けているキーなら、こちらで扱う
        private func reading(_ e: NSEvent) -> Bool {
            guard AnswerState.shared.isOpen, !SwitcherState.searching, let w = window, e.window === w, w.attachedSheet == nil,
                  let r = w.firstResponder as? NSView, r !== self, !(r is TerminalNSView), !(r is NSControl), (r as? NSText)?.isEditable != true,
                  !(r is NSTextInputClient && !(r is NSText)) else { return false }
            return handle(e)
        }

        override func keyDown(with event: NSEvent) { _ = handle(event) }

        /// 扱ったら true
        private func handle(_ event: NSEvent) -> Bool {
            guard event.modifierFlags.isDisjoint(with: [.command, .control, .option]) else { return false }
            let state = AnswerState.shared, chars = event.charactersIgnoringModifiers, shift = event.modifierFlags.contains(.shift)
            let key = AnswerKey(code: event.keyCode, chars: chars, shift: shift)
            // 選んだ文を伸び縮みさせるキーは、奪わない
            if key == nil, shift, (123...126).contains(event.keyCode) { return false }
            // 押し続けて、何段も進まないように
            if key == .press {
                if event.isARepeat { return true }
                HeldKey.hold(event.keyCode)
            }
            // 狭い窓でターミナルだけが見えているあいだは、見えない質問を動かさない
            if state.narrow, state.talking {
                if key == .close { state.toQuestion() }
                return true
            }
            switch key {
            case .close: state.close()
            case .down: state.column == .list ? state.move(1) : state.step(1)
            case .up: state.column == .list ? state.move(-1) : state.step(-1)
            // 一覧が出ていなければ、← と → で前後の質問へ
            case .left: state.listShown ? state.toList() : state.move(-1)
            // 一覧からは、→ か return で質問に入る
            case .right: if state.column == .list { state.toQuestion(keepTalking: true) } else if !state.listShown { state.move(1) }
            case .press: state.column == .list ? state.toQuestion(keepTalking: true) : state.press()
            case .nextStop: state.tab(1)
            case .previousStop: state.tab(-1)
            case .detail: state.unfold()
            case .choose: chars.flatMap { Int($0) }.map(state.choose)
            case nil: return false
            }
            return true
        }
    }
}
