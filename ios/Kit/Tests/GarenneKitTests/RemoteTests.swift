import Foundation
import Synchronization
import Testing

@testable import GarenneKit

/// Mac の振り。送られたものを溜め、頼んだものを届ける
private final class FakeLine: Line {
    let sent = Mutex<[Frame]>([])
    let closed = Mutex(false)
    private let out: AsyncStream<Result<Frame, Trouble>>
    private let to: AsyncStream<Result<Frame, Trouble>>.Continuation

    init() { (out, to) = AsyncStream.makeStream() }

    func give(_ s: String) { to.yield(.success(.text(s))) }
    func give(_ d: Data) { to.yield(.success(.bytes(d))) }
    func cut(_ t: Trouble) { to.yield(.failure(t)) }

    func send(_ f: Frame) async throws(Trouble) { sent.withLock { $0.append(f) } }
    func next() async throws(Trouble) -> Frame {
        for await r in out { return try r.get() }
        throw .unreachable
    }
    func close() {
        closed.withLock { $0 = true }
        to.finish()
    }

    /// 送られた頼み(中身の鍵の並びに寄らないように、読み戻す)
    var asks: [OperateIn] {
        sent.withLock { $0 }.compactMap {
            guard case .text(let s) = $0 else { return nil }
            return try? JSONDecoder().decode(OperateIn.self, from: Data(s.utf8))
        }
    }
    var typed: [Data] {
        sent.withLock { $0 }.compactMap { if case .bytes(let d) = $0 { d } else { nil } }
    }
}

/// 署名の代わりに、署名する文をそのまま返す
private struct FakeHand: Hand {
    var yes = true
    func unlock(_ seal: Data) async throws -> (@Sendable (Data) throws -> Data)? {
        let echo: @Sendable (Data) throws -> Data = { $0 }
        return yes ? echo : nil
    }
}

@Suite @MainActor struct RemoteTests {
    private let r = Registration(at: Address("100.64.0.1:47826")!, token: "t", id: "ph-1", seal: Data([1]))

    private func until(_ ok: () -> Bool) async {
        for _ in 0..<400 {
            if ok() { return }
            try? await Task.sleep(for: .milliseconds(5))
        }
        Issue.record("待っても、そうならない")
    }

    /// 一覧が出たところまで進める
    private func ready() async -> (Remote, FakeLine) {
        let line = FakeLine()
        let m = Remote(hand: FakeHand(), connect: { _ throws(Trouble) in line })
        m.start(r)
        #expect(m.phase == .starting)
        line.give(#"{"t":"prove","nonce":"00ff"}"#)
        await until { line.asks.count == 1 }
        line.give(#"{"t":"ready"}"#)
        line.give(#"{"t":"sessions","sessions":[{"id":"s1","name":"メインエージェント"}]}"#)
        await until { m.sessions != nil }
        return (m, line)
    }

    @Test func provesThenLists() async {
        let (m, line) = await ready()
        let text = Data("garenne-operate-v1\n100.64.0.1:47826\nph-1\n00ff".utf8)
        #expect(line.asks == [.proof(.init(signature: text.base64EncodedString())), .list])
        #expect(m.phase == .on && m.sessions?.map(\.name) == ["メインエージェント"])
    }

    @Test func nothingStartsWithoutTheHand() async {
        let line = FakeLine()
        let m = Remote(hand: FakeHand(yes: false), connect: { _ throws(Trouble) in line })
        m.start(r)
        await until { m.phase == .off(nil) }
        #expect(line.sent.withLock { $0.isEmpty })
        // 鍵の無い登録では、始まらない
        let old = Registration(at: r.at, token: "t", id: "ph-1")
        #expect(!Remote.can(old) && Remote.can(r))
        m.start(old)
        #expect(m.phase == .off(nil))
    }

    @Test func onlyTheOpenTerminalIsShown() async {
        let (m, line) = await ready()
        var shown: [Remote.Show] = []
        m.show(on: line) { shown.append($0) }
        // 前の画面が遅れて片付いても、いまの画面への道は消えない
        m.hide(from: m)
        m.type(Data("x".utf8))
        m.open("s1", cols: 60, rows: 40)
        // 開くまでは、打っても送らず、届いても見せない
        m.type(Data("y".utf8))
        line.give(Data("前の残り".utf8))
        line.give(#"{"t":"opened","session":"s1","cols":60,"rows":40}"#)
        line.give(Data("画面".utf8))
        await until { shown.count == 2 }
        #expect(shown == [.size(cols: 60, rows: 40), .bytes(Data("画面".utf8))] && m.opening == nil)
        #expect(line.asks.suffix(2) == [.open(.init(cols: 60, rows: 40, session: "s1")), .touch])
        #expect(line.typed.isEmpty)

        // 続けて打っても、触ったことは何度も伝えない。長いものは分ける
        m.type(Data(repeating: 65, count: Remote.chunk + 1))
        await until { line.typed.count == 2 }
        #expect(line.typed.map(\.count) == [Remote.chunk, 1])
        #expect(line.asks.filter { $0 == .touch }.count == 1)

        // Mac が大きさを決めているときに触ったら、すぐ伝える。部品の返事では伝えない
        // つなぐ前のころの大きさは当てない。この端末が持ち主になってから、替わるたびに当てる
        line.give(#"{"t":"size","cols":80,"rows":24,"mine":false}"#)
        line.give(#"{"t":"size","cols":200,"rows":50,"mine":false}"#)
        line.give(#"{"t":"size","cols":60,"rows":40,"mine":true}"#)
        await until { shown.count == 3 }
        #expect(shown.last == .size(cols: 60, rows: 40) && m.screen?.mine == true)
        // 替わった大きさは、その大きさ向けの中身より先に、届いた順で渡す
        line.give(#"{"t":"size","cols":200,"rows":50,"mine":false}"#)
        line.give(Data("広い".utf8))
        await until { shown.count == 5 }
        #expect(shown.suffix(2) == [.size(cols: 200, rows: 50), .bytes(Data("広い".utf8))])
        m.reply(Data("r".utf8))
        m.type(Data("z".utf8))
        await until { line.typed.count == 4 }
        #expect(m.screen?.cols == 200 && line.asks.filter { $0 == .touch }.count == 2)

        // 別のものを選ぶ。前のものに打った分を断られても、閉じた知らせが来ても、開きかけのものを消さない
        m.open("s2", cols: 60, rows: 40)
        line.give(#"{"t":"refused","error":"前のものが読まない"}"#)
        line.give(#"{"t":"closed"}"#)
        line.give(#"{"t":"opened","session":"s2","cols":60,"rows":40}"#)
        await until { m.screen?.session == "s2" }
        #expect(m.refused == nil)

        line.give(#"{"t":"refused","error":"中のプログラムが読まない"}"#)
        await until { m.refused != nil }
        #expect(m.screen?.session == "s2", "断られても、開いているものは閉じない")
    }

    @Test func anAnswerToAnEarlierOpenIsNotTaken() async {
        let (m, line) = await ready()
        var shown: [Remote.Show] = []
        m.show(on: line) { shown.append($0) }
        m.open("s1", cols: 60, rows: 40)
        m.close()
        m.open("s1", cols: 60, rows: 40)
        // 初めの頼みへの返事と、それが閉じた知らせ
        line.give(#"{"t":"opened","session":"s1","cols":60,"rows":40}"#)
        line.give(Data("前".utf8))
        line.give(#"{"t":"closed"}"#)
        line.give(#"{"t":"opened","session":"s1","cols":61,"rows":40}"#)
        line.give(Data("今".utf8))
        await until { shown.count >= 2 }
        #expect(shown == [.size(cols: 61, rows: 40), .bytes(Data("今".utf8))] && m.screen?.cols == 61)

        // 選び直す前のものを断られても、いまのものは待ち続ける
        m.open("s2", cols: 60, rows: 40)
        m.open("s3", cols: 60, rows: 40)
        line.give(#"{"t":"closed"}"#)
        line.give(#"{"t":"refused","error":"s2 は無い"}"#)
        line.give(#"{"t":"opened","session":"s3","cols":60,"rows":40}"#)
        await until { m.screen?.session == "s3" }
        #expect(m.refused == nil)
    }

    @Test func aRefusedOpenGoesBackToTheList() async {
        let (m, line) = await ready()
        m.open("s1", cols: 1, rows: 40)
        #expect(m.opening == nil, "本体が受けない大きさでは頼まない")
        m.open("s1", cols: 60, rows: 40)
        line.give(#"{"t":"refused","error":"もう動いていない"}"#)
        await until { m.opening == nil }
        #expect(m.refused == "もう動いていない" && m.screen == nil && m.phase == .on)
    }

    @Test func theEndLeavesNothing() async {
        let (m, line) = await ready()
        line.cut(.refused("取り消された"))
        await until { m.phase == .off(.refused("取り消された")) }
        #expect(m.sessions == nil && line.closed.withLock { $0 })

        // 自分で切ったら、わけは出さない。あとから届いたものも使わない
        let (n, two) = await ready()
        n.stop()
        two.give(#"{"t":"sessions","sessions":[]}"#)
        try? await Task.sleep(for: .milliseconds(30))
        #expect(n.phase == .off(nil) && n.sessions == nil && two.closed.withLock { $0 })
    }

    @Test func anUnknownWordEndsIt() async {
        let (m, line) = await ready()
        line.give(#"{"t":"later"}"#)
        await until { m.phase == .off(.mismatch) }
    }
}
