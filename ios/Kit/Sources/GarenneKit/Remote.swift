import Foundation
import Observation

/// 持ち主が手に持っていることを確かめて、署名する。顔・指紋は `unlock` で済ませ、返したもので、待たせずに1回だけ署名する
protocol Hand: Sendable {
    /// 人がやめたら nil
    func unlock(_ seal: Data) async throws -> (@Sendable (Data) throws -> Data)?
}

/// Mac のターミナルの操作。1回つなぐごとに顔・指紋で確かめ、切れたら、つなぎ直さない(もう一度確かめるところから)。
///
/// ターミナルに出たものと打ったものは、どこにも残さず、`output` に渡すだけ。
@MainActor @Observable
final class Remote {
    enum Phase: Equatable {
        /// つないでいない。わけがあれば、人に見せる
        case off(Trouble?)
        /// 確かめている・つないでいる
        case starting
        case on
    }

    /// 開いているターミナルに起きたこと。大きさが替わったあとの中身は、その大きさ向けに書かれているので、届いた順のまま渡す
    enum Show: Equatable {
        case size(cols: Int, rows: Int)
        case bytes(Data)
    }

    /// 開いているターミナル
    struct Screen: Equatable {
        let session: String
        var cols: UInt16
        var rows: UInt16
        /// 大きさを決めているのが、この端末か(でなければ、この大きさのまま見せる)
        var mine = true
    }

    private(set) var phase = Phase.off(nil)
    private(set) var sessions: [OperateSession]?
    private(set) var screen: Screen?
    /// 選んで、まだ開いていないセッション
    private(set) var opening: String?
    /// Mac が頼みを断ったわけ
    var refused: String?
    /// 受け取ったら、その場で(次を受け取る前に)当てる画面と、その当て方
    @ObservationIgnored private weak var stage: AnyObject?
    @ObservationIgnored private var output: ((Show) -> Void)?
    /// 開くよう頼んで、まだ返事の無い数。返事は頼んだ順に来るので、選び直す前のものへの返事を、いまのものと取り違えない
    @ObservationIgnored private var owed = 0
    /// 前に開いていたものが閉じた知らせを待っている。それより前に断られたのは、前のものに打った分
    @ObservationIgnored private var closing = false
    /// 開いたものの大きさを、この端末が決めたと知らされた。それまでに届くのは、つなぐ前のころの大きさの知らせ
    @ObservationIgnored private var settled = false

    @ObservationIgnored private var run: Task<Void, Never>?
    @ObservationIgnored private var line: (any Line)?
    @ObservationIgnored private var mail: AsyncStream<Frame>.Continuation?
    @ObservationIgnored private var touchedAt: ContinuousClock.Instant?
    /// つないだ回の番号。切ったあとに届いたものを、次の回に混ぜない
    @ObservationIgnored private var turn = 0
    private let hand: any Hand
    private let connect: @Sendable (Registration) throws(Trouble) -> any Line

    /// 1通に載せる長さ(本体は 16 KB まで受ける)
    static let chunk = 8 << 10
    /// 触ったことを伝える間
    static let quiet = Duration.seconds(3)

    init(
        hand: any Hand,
        connect: @escaping @Sendable (Registration) throws(Trouble) -> any Line = { r throws(Trouble) in try Door(at: r.at).operate(token: r.token) }
    ) {
        self.hand = hand
        self.connect = connect
    }

    /// 鍵のある登録か(無ければ、登録し直すまで操作はできない)
    static func can(_ r: Registration?) -> Bool { r?.id != nil && r?.seal != nil }

    func start(_ r: Registration) {
        guard case .off = phase, let id = r.id, let seal = r.seal else { return }
        phase = .starting
        refused = nil
        turn += 1
        let n = turn
        run = Task { [weak self, hand, connect] in
            do {
                // 乱数の期限(30 秒)が人を待つあいだに切れないように、顔・指紋を先に済ませる
                guard let sign = try await hand.unlock(seal) else {
                    self?.end(n, nil)
                    return
                }
                guard let self, self.turn == n else { return }
                let line = try connect(r)
                self.line = line
                try await self.talk(line, n) { nonce in
                    try sign(Seal.text(at: r.at, id: id, nonce: nonce))
                }
            } catch {
                self?.end(n, error as? Trouble ?? .refused("持ち主かを確かめられなかった。"))
            }
        }
    }

    /// 切る。裏に回ったとき・画面を離れたときに呼ぶ
    func stop() { end(turn, nil) }

    private func end(_ n: Int, _ why: Trouble?) {
        guard n == turn, phase != .off(nil) || why != nil else { return }
        turn += 1
        run?.cancel()
        mail?.finish()
        line?.close()
        (run, mail, line, touchedAt) = (nil, nil, nil, nil)
        (sessions, screen, opening) = (nil, nil, nil)
        (owed, closing, settled) = (0, false, false)
        phase = .off(why)
    }

    private func talk(_ line: any Line, _ n: Int, prove: (String) throws -> Data) async throws {
        while true {
            let f = try await line.next()
            guard n == turn else { return }
            switch f {
            case .bytes(let d):
                // 選び直したあとに届いた、前のターミナルの残りは捨てる
                if screen != nil { output?(.bytes(d)) }
            case .text(let s):
                guard let m = try? JSONDecoder().decode(OperateOut.self, from: Data(s.utf8)) else { throw Trouble.mismatch }
                switch m {
                case .prove(let p):
                    guard phase == .starting, mail == nil else { throw Trouble.mismatch }
                    begin(line, n)
                    ask(.proof(.init(signature: try prove(p.nonce).base64EncodedString())))
                case .ready:
                    phase = .on
                    ask(.list)
                case .sessions(let s): sessions = s.sessions
                case .opened(let o):
                    owed = max(0, owed - 1)
                    guard owed == 0, o.session == opening else { continue }
                    opening = nil
                    settled = false
                    screen = Screen(session: o.session, cols: o.cols, rows: o.rows)
                    output?(.size(cols: Int(o.cols), rows: Int(o.rows)))
                case .size(let s):
                    // 持ち手は、つないだあとに、覚えている昔の大きさを順に知らせてから、この端末が持ち主になったことを知らせる。
                    // 昔のものを当てると、戻したばかりの画面が崩れる
                    guard screen != nil, settled || s.mine else { continue }
                    settled = true
                    screen?.cols = s.cols
                    screen?.rows = s.rows
                    screen?.mine = s.mine
                    output?(.size(cols: Int(s.cols), rows: Int(s.rows)))
                case .closed:
                    // 選び直したときの、前のものが閉じた知らせでは、いま開こうとしているものを消さない
                    screen = nil
                    closing = false
                    if opening == nil { ask(.list) }
                case .refused(let r):
                    // 前のものに打った分を断られても、もう見ていない
                    if closing { continue }
                    if screen == nil, owed > 0 {
                        owed -= 1
                        // 選び直す前のものを開けなかっただけなら、もう用は無い
                        if owed > 0 || opening == nil { continue }
                        opening = nil
                    }
                    refused = r.error
                }
            }
        }
    }

    /// 送るものを、頼んだ順に1つずつ送り始める
    private func begin(_ line: any Line, _ n: Int) {
        let (all, to) = AsyncStream.makeStream(of: Frame.self)
        mail = to
        Task { [weak self] in
            for await f in all {
                do throws(Trouble) { try await line.send(f) } catch {
                    // 切れたわけは、受けるほうにも届く。先に届いたほうを使う
                    self?.end(n, error)
                    return
                }
            }
        }
    }

    private func ask(_ m: OperateIn) {
        guard let d = try? JSONEncoder().encode(m) else { return }
        mail?.yield(.text(String(decoding: d, as: UTF8.self)))
    }

    // MARK: 画面

    /// 開いているターミナルに起きたことを `s` に渡す
    func show(on s: AnyObject, _ f: @escaping (Show) -> Void) { (stage, output) = (s, f) }

    /// `s` には、もう渡さない。次の画面に替わっていれば、何もしない(前の画面は、遅れて片付くことがある)
    func hide(from s: AnyObject) { if stage === s { (stage, output) = (nil, nil) } }

    // MARK: 人がすること

    /// 人が読み直した
    func list() {
        guard phase == .on else { return }
        refused = nil
        touched()
        ask(.list)
    }

    /// 人が選んで開く
    func open(_ session: String, cols: Int, rows: Int) {
        guard phase == .on, let (c, r) = Self.fits(cols, rows) else { return }
        if screen != nil { closing = true }
        screen = nil
        refused = nil
        opening = session
        owed += 1
        ask(.open(.init(cols: c, rows: r, session: session)))
        touchedAt = nil
        touched()
    }

    func close() {
        guard phase == .on, screen != nil || opening != nil else { return }
        if screen != nil { closing = true }
        (screen, opening) = (nil, nil)
        ask(.close)
    }

    /// 人が触った(打った・押した・動かした)。Mac が大きさを決めているときは、この端末の大きさに戻すために、すぐ伝える
    func touched() {
        guard phase == .on else { return }
        if screen?.mine != false, let t = touchedAt, t.duration(to: .now) < Self.quiet { return }
        touchedAt = .now
        ask(.touch)
    }

    /// 人が打ったもの
    func type(_ d: Data) {
        guard screen != nil else { return }
        touched()
        reply(d)
    }

    /// 端末の部品が自分で返すもの(問い合わせへの返事)。触ったことにはしない
    func reply(_ d: Data) {
        guard phase == .on, screen != nil else { return }
        var left = d[...]
        while !left.isEmpty {
            mail?.yield(.bytes(Data(left.prefix(Self.chunk))))
            left = left.dropFirst(Self.chunk)
        }
    }

    /// この端末で見せられる大きさが変わった
    func resize(cols: Int, rows: Int) {
        guard phase == .on, screen != nil || opening != nil, let (c, r) = Self.fits(cols, rows) else { return }
        ask(.resize(.init(cols: c, rows: r)))
    }

    /// 本体が受ける大きさ
    private static func fits(_ cols: Int, _ rows: Int) -> (UInt16, UInt16)? {
        (2...500).contains(cols) && (1...300).contains(rows) ? (UInt16(cols), UInt16(rows)) : nil
    }
}
