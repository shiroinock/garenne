import Foundation
import Observation

/// 質問に答えていく流れ。どれを見ているか・あとで回したもの・まだ送っていない答えを持つ。
///
/// 答えは、取り消せるように少し待ってから送る。待つあいだと送っているあいだは、一覧から外しておく。
@MainActor @Observable
final class Round {
    /// まだ送っていない答え
    struct Pending: Equatable {
        let ask: AskShown
        let choice: Choice
        let text: String?
        /// 答えたときの登録先(待つあいだに登録し直しても、別の Mac に送らない)
        fileprivate let to: Registration
    }

    /// 見ている質問が替わったわけ。画面の動きの向きを決める
    enum Move: Equatable {
        /// 選んだ・次へ進んだ
        case step
        case postponed
        case answered
        /// あとに回したのを戻した
        case unpostponed
        /// 答えを取り消した
        case undone
    }

    private(set) var pending: Pending?
    private(set) var move = Move.step
    /// あとに回したばかりのもの(少しのあいだ、戻せる)
    private(set) var justPostponed: AskShown?
    /// いま見ている質問。一覧が変わっても、見ている中身は動かさない
    private(set) var current: AskShown?
    /// あとで回したもの
    private(set) var later: Set<String> = []
    /// 答えて、まだ一覧から消えていないもの
    private(set) var answered: Set<String> = []
    /// 送れなかったわけ(質問の ID ごと)
    private(set) var failures: [String: String] = [:]
    /// 書いている文(質問の ID ごと)。送れなかったか取り消したら、書き直さずに続けられるように、届くまで持っておく
    var drafts: [String: String] = [:]
    /// 質問が閉じていて届かなかった、文の答え(写し取れるように、人が見るまで持っておく)
    var lost: Lost?
    struct Lost: Equatable {
        let question: String
        let text: String
    }
    /// この回に答えたもの
    private var run: Set<String> = []
    /// この回に答えた数
    var count: Int { run.count }

    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private var noticeTimer: Task<Void, Never>?
    @ObservationIgnored private var sending: [Int: Task<Void, Never>] = [:]
    @ObservationIgnored private var turn = 0
    @ObservationIgnored private var movedAt: ContinuousClock.Instant?
    private let mac: Mac
    private let hold: Duration
    private let gap: Duration
    private let notice: Duration

    /// `hold` は取り消せる長さ、`gap` は次の質問に替わった直後の、続けて押したものを受けない長さ
    /// `notice` は、あとに回したことと「戻す」を出しておく長さ
    init(mac: Mac, hold: Duration = .seconds(5), gap: Duration = .milliseconds(500), notice: Duration = .seconds(3)) {
        self.notice = notice
        self.mac = mac
        self.hold = hold
        self.gap = gap
    }

    private var left: [AskShown] { mac.asks.filter { !answered.contains($0.id) } }
    /// これから答えるもの
    var todo: [AskShown] { left.filter { !later.contains($0.id) } }
    /// あとで回したもの
    var postponed: [AskShown] { left.filter { later.contains($0.id) } }

    /// 見ている質問が、ほかで答えられたか取り下げられた
    var isGone: Bool {
        guard let c = current, mac.state != nil else { return false }
        return !mac.asks.contains { $0.id == c.id }
    }

    /// 選んだ質問から始める(無ければ、いちばん上から)
    func start(_ ask: AskShown? = nil) {
        run = []
        move = .step
        clearNotice()
        if let ask { later.remove(ask.id) }
        current = ask ?? todo.first
    }

    /// 見るのをやめて、一覧に戻る
    func leave() {
        move = .step
        current = nil
    }

    /// あとで回したものを、もう一度見る
    func again() {
        later = []
        start()
    }

    func postpone() {
        guard let c = current else { return }
        later.insert(c.id)
        next()
        move = .postponed
        clearNotice()
        justPostponed = c
        noticeTimer = Task { [weak self, notice] in
            guard (try? await Task.sleep(for: notice)) != nil else { return }
            self?.justPostponed = nil
        }
    }

    /// あとに回したばかりのものを、戻す
    func unpostpone() {
        guard let ask = justPostponed else { return }
        clearNotice()
        later.remove(ask.id)
        movedAt = .now
        move = .unpostponed
        current = ask
    }

    private func clearNotice() {
        noticeTimer?.cancel()
        justPostponed = nil
    }

    /// 一覧の並びで、見ているものの次へ。終わりまで行ったら頭に戻る
    func next() {
        movedAt = .now
        move = .step
        let all = mac.asks
        let at = all.firstIndex { $0.id == current?.id }.map { $0 + 1 } ?? 0
        let open = Set(todo.map(\.id))
        let here = current?.id
        current = (all[at...] + all[..<at]).first { open.contains($0.id) && $0.id != here }
    }

    /// 文で答えるときの、本体が受け付ける長さ(文字)
    static let maxText = 300

    /// 本体と同じ数え方の長さ(見た目の1字が、いくつかに数えられることがある)
    static func length(_ text: String) -> Int { text.unicodeScalars.count }

    /// 本体は1行の文だけを受け付けるので、改行は空白にする。続いている引用(`> `)は、どこまでかが分かるように、1つの「」でくくる
    /// 色の指定などの制御文字は、本体が断るので落とす
    static func line(_ text: String) -> String {
        var out: [String] = [], quoted: [String] = []
        func close() {
            if !quoted.isEmpty { out.append("「\(quoted.joined(separator: " "))」") }
            quoted = []
        }
        for raw in text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let seen = raw.replacing("\t", with: " ").unicodeScalars.filter { $0.properties.generalCategory != .control }
            let l = String(String.UnicodeScalarView(seen)).trimmingCharacters(in: .whitespaces)
            // 引用の中の、空の行
            if l == ">", !quoted.isEmpty { continue }
            if l.hasPrefix("> ") {
                quoted.append(l.dropFirst(2).trimmingCharacters(in: .whitespaces))
            } else {
                close()
                if !l.isEmpty { out.append(l) }
            }
        }
        close()
        return out.joined(separator: " ")
    }

    /// 選んだ文を、引用の形で、書きかけの続きに足す。そのあとに続きを書ける
    func quote(_ picked: String, for ask: AskShown) {
        let lines = picked.split(whereSeparator: \.isNewline)
            .map { $0.replacing("\t", with: " ").trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        if lines.isEmpty { return }
        var draft = drafts[ask.id] ?? ""
        while draft.last?.isWhitespace == true { draft.removeLast() }
        // 続けて足した引用がくっつかないように、1行空ける
        if !draft.isEmpty { draft += "\n\n" }
        drafts[ask.id] = draft + lines.map { "> \($0)\n" }.joined()
    }

    /// 払っているあいだ、呼び続ける。払った指が選択肢の上で離れても答えにならないように、すぐあとの答えを受けない
    func swiping() { movedAt = .now }

    /// 受け付けたか。見ている質問が `ask` から替わっていたり、もう閉じていたりすれば、受け付けない
    @discardableResult
    func answer(_ choice: Choice, to ask: AskShown, text: String? = nil) -> Bool {
        guard ask == current, !isGone, let to = mac.registration, ask.choices.contains(choice) else { return false }
        // 続けて2回押したものが、次の質問への答えにならないように
        if let movedAt, movedAt.duration(to: .now) < gap { return false }
        flush()
        failures[ask.id] = nil
        answered.insert(ask.id)
        run.insert(ask.id)
        pending = Pending(ask: ask, choice: choice, text: text, to: to)
        timer = Task { [weak self, hold] in
            guard (try? await Task.sleep(for: hold)) != nil else { return }
            self?.flush()
        }
        next()
        move = .answered
        clearNotice()
        return true
    }

    /// まだ送っていない答えを取り消して、その質問に戻る
    func undo() {
        guard let p = pending else { return }
        timer?.cancel()
        pending = nil
        answered.remove(p.ask.id)
        run.remove(p.ask.id)
        clearNotice()
        movedAt = .now
        move = .undone
        current = p.ask
    }

    /// 待っている答えを、いま送る
    func flush() {
        guard let p = pending else { return }
        timer?.cancel()
        pending = nil
        turn += 1
        let n = turn
        sending[n] = Task {
            await send(p)
            sending[n] = nil
        }
    }

    /// 待っている答えを送り、送り終わるまで待つ(アプリが閉じるとき)
    func settle() async {
        flush()
        for t in sending.values { await t.value }
    }

    /// 登録が替わった。待っている答えは、答えたときの登録先に送る
    func reset() {
        flush()
        clearNotice()
        current = nil
        later = []
        answered = []
        failures = [:]
        drafts = [:]
        lost = nil
        run = []
    }

    private func send(_ p: Pending) async {
        let id = p.ask.id
        do {
            try await mac.answer(AnswerReq(ask: id, choice: p.choice.key, note: nil, text: p.text), to: p.to)
        } catch {
            // 登録が替わっていたら、いまの一覧には関係ない
            guard mac.registration == p.to else { return }
            switch error {
            // もう聞いていない(ほかで答えたか、前に送った答えが届いていた)
            case .gone:
                run.remove(id)
                if let text = p.text { lost = Lost(question: p.ask.question, text: text) }
            case .unreachable, .mismatch:
                failures[id] = "「\(p.choice.label)」が届いたか分からない。つながったあとも残っていれば、もう一度答える。"
                giveBack(id)
                return
            default:
                failures[id] = "「\(p.choice.label)」を送れなかった。\(error.hint)"
                giveBack(id)
                return
            }
        }
        drafts[id] = nil
        await mac.refresh()
        // 送ったあとに読んだ一覧にまだあれば、同じことをもう一度聞いている
        if mac.trouble == nil { answered.remove(id) }
    }

    private func giveBack(_ id: String) {
        answered.remove(id)
        run.remove(id)
    }

    /// 一覧が替わった。もう無いものの印を片付ける
    func tidy() {
        guard mac.state != nil else { return }
        let ids = Set(mac.asks.map(\.id))
        later.formIntersection(ids)
        answered = answered.filter { ids.contains($0) || $0 == pending?.ask.id }
        failures = failures.filter { ids.contains($0.key) }
    }
}
