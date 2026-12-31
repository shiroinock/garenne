import CryptoKit
import Foundation
import Synchronization
import Testing

@testable import GarenneKit

@Suite struct NoticeTests {
    @Test func onlyZeroClears() {
        #expect(Notice.clears(["aps": ["badge": 0, "content-available": 1]]))
        #expect(!Notice.clears(["aps": ["badge": 2, "content-available": 1]]))
        #expect(!Notice.clears(["aps": ["badge": 0]]) && !Notice.clears([:]))
    }
}

@Suite struct AddressTests {
    @Test(arguments: ["100.64.0.0:1", "100.127.255.255:65535", "100.100.1.2:47826"])
    func tailscale(_ s: String) { #expect(Address(s)?.text == s) }

    @Test func portCanBeLeftOut() { #expect(Address("100.100.1.2")?.text == "100.100.1.2:47826") }

    @Test(arguments: [
        "", "100.63.255.255:1", "100.128.0.0:1", "192.168.0.2:1", "10.0.0.1:1", "8.8.8.8:1", "example.com:1",
        "100.100.1:1", "100.100.1.2.3:1", "100.100.1.256:1", "100.0100.1.2:1", "100.100.1.2:0", "100.100.1.2:65536",
        "100.100.1.2:", "100.100.1.2:+80", "100.100.1.2:80/x", "a@100.100.1.2:80", "100.100.1.2:80@8.8.8.8", " 100.100.1.2",
        "100.100.1.２:80", "[::1]:80",
    ])
    func others(_ s: String) { #expect(Address(s) == nil) }
}

@Suite struct PairLinkTests {
    @Test func scanned() {
        let l = PairLink(scanned: "garenne://pair?at=100.100.1.2:47826&code=ABCD2345")
        #expect(l?.at.text == "100.100.1.2:47826")
        #expect(l?.code == "ABCD2345")
    }

    @Test func typedCodeIsForgiving() throws {
        let at = try #require(Address("100.100.1.2"))
        #expect(PairLink(at: at, code: " abcd-2345 ")?.code == "ABCD2345")
        for bad in ["", "ABCD234", "ABCD23456", "ABCD234あ", "ABCD\"234"] { #expect(PairLink(at: at, code: bad) == nil) }
    }

    @Test(arguments: [
        "https://100.100.1.2/#ABCD2345", "garenne://pair?at=8.8.8.8:80&code=ABCD2345", "garenne://pair?code=ABCD2345",
        "garenne://pair?at=100.100.1.2:1&at=100.100.1.3:1&code=ABCD2345", "garenne://other?at=100.100.1.2:1&code=ABCD2345",
        "https://pair?at=100.100.1.2:1&code=ABCD2345", "ABCD2345",
    ])
    func notOurs(_ s: String) { #expect(PairLink(scanned: s) == nil) }
}

/// 口の振り。頼みを覚えて、決めた答えを返す
final class FakeDoor: URLProtocol {
    struct Seen { let request: URLRequest, body: Data }
    typealias Answer = @Sendable (URLRequest) -> Result<(Int, [String: String], String), URLError>
    static let state = Mutex<(answer: Answer, seen: [Seen])>(({ _ in .failure(URLError(.timedOut)) }, []))

    static func answer(_ a: @escaping Answer) { state.withLock { $0 = (a, []) } }
    static var seen: [Seen] { state.withLock { $0.seen } }
    static var session: URLSession {
        let c = Door.config()
        c.protocolClasses = [FakeDoor.self]
        return URLSession(configuration: c)
    }

    override class func canInit(with _: URLRequest) -> Bool { true }
    override class func canonicalRequest(for r: URLRequest) -> URLRequest { r }
    override func stopLoading() {}
    override func startLoading() {
        var body = Data()
        if let s = request.httpBodyStream {
            s.open()
            var buf = [UInt8](repeating: 0, count: 4096)
            while case let n = s.read(&buf, maxLength: buf.count), n > 0 { body.append(contentsOf: buf[..<n]) }
        }
        let seen = Seen(request: request, body: body)
        let answer = Self.state.withLock { s in
            s.seen.append(seen)
            return s.answer
        }
        // 先の頼みが待っていても、あとの頼みに答えられるように、別の列で答える
        nonisolated(unsafe) let me = self
        DispatchQueue.global().async { me.reply(answer(me.request)) }
    }

    private func reply(_ r: Result<(Int, [String: String], String), URLError>) {
        switch r {
        case .failure(let e): client?.urlProtocol(self, didFailWithError: e)
        case .success(let (status, head, body)):
            let head = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1", headerFields: head)!
            client?.urlProtocol(self, didReceive: head, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: Data(body.utf8))
            client?.urlProtocolDidFinishLoading(self)
        }
    }
}

final class MemoryKeep: Keep {
    let held: Mutex<Registration?>
    init(_ r: Registration? = nil) { held = Mutex(r) }
    func load() -> Registration? { held.withLock { $0 } }
    func save(_ r: Registration) { held.withLock { $0 = r } }
    func clear() { held.withLock { $0 = nil } }
}

let listJSON = """
    {"stamp":"0000abcd","state":{"asks":[
    {"id":"q-1","source":"メインエージェント から","question":"マージしてよいか","images":[],"choices":[{"key":"y","label":"はい"}],"mine":true,"agent":true},
    {"id":"q-2","source":"","question":"タスクリードの番","images":[],"choices":[],"mine":false,"agent":true}],"leads":[]}}
    """

@MainActor @Suite(.serialized) struct MacTests {
    let at = Address("100.100.1.2")!

    func mac(_ keep: MemoryKeep) -> Mac {
        let s = FakeDoor.session
        return Mac(keep: keep, door: { Door(at: $0, session: s, tailnet: { true }) })
    }

    @Test func pairsAndReads() async throws {
        FakeDoor.answer { r in
            switch r.url!.path {
            case "/api/pair": .success((200, [:], #"{"token":"t0"}"#))
            default: r.url!.query == nil ? .success((200, [:], listJSON)) : .success((204, [:], ""))
            }
        }
        let keep = MemoryKeep()
        let m = mac(keep)
        try await m.pair(PairLink(at: at, code: "ABCD2345")!)
        #expect(keep.load() == Registration(at: at, token: "t0"))
        await m.refresh()
        await m.refresh()
        #expect(m.asks.map(\.id) == ["q-1"])
        #expect(m.trouble == nil)

        let seen = FakeDoor.seen
        #expect(seen.map { $0.request.url!.absoluteString } == [
            "http://100.100.1.2:47826/api/pair", "http://100.100.1.2:47826/api/state",
            "http://100.100.1.2:47826/api/state?since=0000abcd",
        ])
        #expect(try JSONDecoder().decode([String: String].self, from: seen[0].body) == ["code": "ABCD2345"])
        #expect(seen[0].request.value(forHTTPHeaderField: "Authorization") == nil)
        for s in seen {
            #expect(s.request.value(forHTTPHeaderField: "x-garenne") == "1")
            #expect(s.request.value(forHTTPHeaderField: "Origin") == nil)
        }
        #expect(seen[1].request.value(forHTTPHeaderField: "Authorization") == "Bearer t0")
    }

    /// 鍵を知らない版のアプリが残した登録で、答える・候補を選ぶ・通知の届け先を渡すが、登録し直さずに動く
    @Test func anOldRegistrationKeepsWorking() async throws {
        let keep = MemoryKeep()
        let old = try JSONDecoder().decode(Registration.self, from: Data(#"{"at":"100.100.1.2:47826","token":"t"}"#.utf8))
        keep.save(old)
        let session = FakeDoor.session
        let mac = Mac(keep: keep, seal: { Issue.record("登録のほかで、鍵を作った"); return nil }, door: { Door(at: $0, session: session, tailnet: { true }) })
        FakeDoor.answer { r in
            switch r.url!.path {
            case "/api/state": .success((200, [:], listJSON))
            case "/api/board": .success((200, [:], #"{"stamp":"0a","state":{"tickets":[{"id":"a","title":"a","state":"candidate","waiting":[],"steps":[],"moved_ms":1}],"loose":[]}}"#))
            default: .success((200, [:], #"{"ok":true}"#))
            }
        }
        await mac.refresh()
        #expect(mac.asks.count == 1 && mac.trouble == nil)
        try await mac.answer(AnswerReq(ask: "q-1", choice: "1", note: nil, text: nil), to: old)
        #expect(await mac.tell(PushReq(token: "ab12", topic: "dev.garenne.phone")))
        let board = Board(mac: mac)
        await board.refresh()
        await board.pick("a")
        #expect(board.picks["a"] == .done)
        let seen = FakeDoor.seen
        #expect(Set(seen.compactMap { $0.request.url?.path }) == ["/api/state", "/api/answer", "/api/push", "/api/board", "/api/pick"])
        #expect(seen.allSatisfy { $0.request.value(forHTTPHeaderField: "Authorization") == "Bearer t" })
        // 登録は、書き換わりも外れもしない
        #expect(mac.registration == old && keep.load() == old)
    }

    @Test func theKeyIsGivenOnlyWhenPairing() async throws {
        let seal = Seal(blob: Data([1, 2]), open: Data([4, 5]))
        let session = FakeDoor.session
        for (reply, id, kept) in [(#"{"token":"t0","id":"ph-abc123"}"#, "ph-abc123", Data([1, 2])), (#"{"token":"t0"}"#, nil, nil)] as [(String, String?, Data?)] {
            FakeDoor.answer { _ in .success((200, [:], reply)) }
            let keep = MemoryKeep()
            let m = Mac(keep: keep, seal: { seal }) { Door(at: $0, session: session, tailnet: { true }) }
            try await m.pair(PairLink(at: at, code: "ABCD2345")!)
            #expect(try JSONDecoder().decode(PairReq.self, from: FakeDoor.seen[0].body) == PairReq(code: "ABCD2345", key: "BAU="))
            // 前の版の Mac は鍵を受け取っていないので、持っておかない
            #expect(keep.load() == Registration(at: at, token: "t0", id: id, seal: kept))
        }
        // 前の版のアプリの登録も、そのまま読める
        let old = try JSONDecoder().decode(Registration.self, from: Data(#"{"at":"100.100.1.2:47826","token":"t"}"#.utf8))
        #expect(old == Registration(at: at, token: "t"))
    }

    @Test func refusedPairKeepsNothing() async {
        FakeDoor.answer { _ in .success((403, [:], #"{"error":"番号が違う"}"#)) }
        let keep = MemoryKeep()
        let m = mac(keep)
        await #expect(throws: Trouble.refused("番号が違う")) { try await m.pair(PairLink(at: at, code: "ABCD2345")!) }
        #expect(m.registration == nil && keep.load() == nil)
    }

    @Test func removedOnTheMac() async {
        FakeDoor.answer { _ in .success((401, [:], #"{"error":"まだ登録していない"}"#)) }
        let keep = MemoryKeep(Registration(at: at, token: "t0"))
        let m = mac(keep)
        await m.refresh()
        #expect(m.registration == nil && keep.load() == nil && m.parted != nil)
    }

    @Test func troubleKeepsTheList() async {
        FakeDoor.answer { _ in .success((200, [:], listJSON)) }
        let keep = MemoryKeep(Registration(at: at, token: "t0"))
        let m = mac(keep)
        await m.refresh()
        for (answer, want): (Result<(Int, [String: String], String), URLError>, Trouble) in [
            (.failure(URLError(.timedOut)), .unreachable),
            (.failure(URLError(.notConnectedToInternet)), .offline),
            (.success((503, [:], #"{"error":"スマホの口が切れている"}"#)), .refused("スマホの口が切れている")),
            (.success((200, [:], "{}")), .mismatch),
            (.success((502, [:], "<html>")), .mismatch),
        ] {
            FakeDoor.answer { _ in answer }
            await m.refresh()
            #expect(m.trouble == want)
            #expect(m.asks.count == 1 && keep.load() != nil)
        }
        FakeDoor.answer { _ in .success((204, [:], "")) }
        await m.refresh()
        #expect(m.trouble == nil)
    }

    /// ロックしているあいだに立ち上がって読めなくても、読めるようになったら登録が戻る
    @Test func registrationComesBackAfterUnlock() {
        final class Locked: Keep {
            let locked = Mutex(true), held: Registration
            init(_ r: Registration) { held = r }
            func load() throws -> Registration? {
                if locked.withLock({ $0 }) { throw KeepError(status: errSecInteractionNotAllowed) }
                return held
            }
            func save(_: Registration) {}
            func clear() {}
        }
        let keep = Locked(Registration(at: at, token: "t0")), m = Mac(keep: keep)
        #expect(m.registration == nil && m.parted != nil)
        keep.locked.withLock { $0 = false }
        m.wake()
        #expect(m.registration == keep.held && m.parted == nil)
    }

    @Test func whereToNotifyIsToldOnce() async throws {
        let keep = MemoryKeep()
        keep.save(Registration(at: try #require(Address("100.100.1.2:1")), token: "t"))
        let mac = mac(keep)
        FakeDoor.answer { _ in .failure(URLError(.timedOut)) }
        await mac.tell(PushReq(token: "ab12", topic: "dev.garenne.phone"))
        FakeDoor.answer { _ in .success((200, [:], #"{"ok":true}"#)) }
        // 届かなかったものは、また渡す。届いたものは、くり返さない
        for t in ["ab12", "ab12", nil] { await mac.tell(PushReq(token: t, topic: "dev.garenne.phone")) }
        #expect(FakeDoor.seen.map(\.request.url?.path) == ["/api/push", "/api/push"])
        #expect(try JSONDecoder().decode(PushReq.self, from: try #require(FakeDoor.seen.first).body).token == "ab12")
    }

    /// Tailscale が切れているあいだは、番号もトークンも送らない
    @Test func nothingIsSentWithoutTailscale() async {
        FakeDoor.answer { _ in .success((200, [:], listJSON)) }
        let door = Door(at: at, session: FakeDoor.session, tailnet: { false })
        await #expect(throws: Trouble.noTailnet) { try await door.pair(code: "ABCD2345", key: nil) }
        await #expect(throws: Trouble.noTailnet) { try await door.state(token: "t0", since: nil) }
        #expect(FakeDoor.seen.isEmpty)
        #expect(Tailnet.holds(interface: "utun4", ip: 0x6440_0001) && Tailnet.holds(interface: "utun4", ip: 0x647f_ffff))
        #expect(!Tailnet.holds(interface: "pdp_ip0", ip: 0x6440_0001) && !Tailnet.holds(interface: "utun4", ip: 0x6480_0000))
    }

    @Test func candidatesArePickedOnce() async throws {
        let keep = MemoryKeep()
        keep.save(Registration(at: at, token: "t"))
        let mac = mac(keep)
        let board = Board(mac: mac)
        func ticket(_ id: String, _ priority: String, _ state: String) -> String {
            #"{"id":"\#(id)","title":"\#(id)","priority":"\#(priority)","state":"\#(state)","waiting":[],"steps":[],"moved_ms":1}"#
        }
        let all = [ticket("a", "low", "candidate"), ticket("b", "high", "candidate"), ticket("c", "high", "todo"), ticket("d", "high", "candidate")]
        func serve(_ tickets: [String], pick: Result<(Int, [String: String], String), URLError>) {
            let json = #"{"stamp":"0a","state":{"tickets":[\#(tickets.joined(separator: ","))],"loose":[]}}"#
            FakeDoor.answer { r in
                switch r.url!.path {
                case "/api/board": .success((200, [:], json))
                case "/api/pick": pick
                default: .success((200, [:], listJSON))
                }
            }
        }
        serve(all, pick: .success((409, [:], #"{"error":"もう候補ではない"}"#)))
        await board.refresh()
        // 候補だけを、優先度の高いものから
        #expect(board.candidates?.map(\.id) == ["b", "d", "a"])
        await board.pick("b")
        guard case .failed(let why) = board.picks["b"] else { Issue.record("断られたのに、済んだ"); return }
        #expect(why.contains("もう候補ではない") && board.candidates?.count == 3)

        serve(all, pick: .success((200, [:], #"{"ok":true}"#)))
        async let first: Void = board.pick("b")
        async let second: Void = board.pick("b")
        _ = await (first, second)
        await board.pick("b")
        #expect(board.picks["b"] == .done && board.candidates?.map(\.id) == ["d", "a"])
        let sent = FakeDoor.seen.filter { $0.request.url?.path == "/api/pick" }
        #expect(sent.count == 1)
        #expect(try JSONDecoder().decode(PickReq.self, from: sent[0].body).ticket == "b")
        // 人が候補に戻したら、また選べる
        await board.refresh()
        #expect(board.picks["b"] == nil)
        // 登録を外したら、残さない
        try mac.part()
        board.reset()
        #expect(board.candidates == nil && board.picks.isEmpty)
    }

    /// 先に頼んだものの答えが遅れて届いても、新しい一覧を戻さない
    @Test func lateAnswersAreDropped() async {
        let turn = Mutex(0)
        FakeDoor.answer { _ in
            if turn.withLock({ $0 += 1; return $0 }) == 1 {
                Thread.sleep(forTimeInterval: 0.5)
                return .failure(URLError(.timedOut))
            }
            return .success((200, [:], listJSON))
        }
        let m = mac(MemoryKeep(Registration(at: at, token: "t0")))
        async let old: Void = m.refresh()
        while FakeDoor.seen.isEmpty { try? await Task.sleep(for: .milliseconds(5)) }
        await m.refresh()
        await old
        #expect(m.asks.count == 1 && m.trouble == nil)
    }

    /// 何も待っていないポートは、Mac に届かないのと分ける(本物のつなぎで)
    @Test func nothingListening() async {
        await #expect(throws: Trouble.closed) {
            try await Door(at: Address("127.0.0.1:1")!).state(token: "t0", since: nil)
        }
    }
}

extension MacTests {
    func asks(_ ids: [String]) -> String {
        let all = ids.map {
            #"{"id":"\#($0)","source":"","question":"\#($0)","images":[],"choices":[{"key":"y","label":"はい"},{"key":"o","label":"文","text":"答え"}],"mine":true,"agent":true}"#
        }
        return #"{"stamp":"00","state":{"asks":[\#(all.joined(separator: ","))],"leads":[]}}"#
    }

    /// 残っている質問を覚えて、答えたものを外す口の振り
    func serve(_ ids: [String], answer: @escaping @Sendable () -> Result<(Int, [String: String], String), URLError>) {
        let lists = (0...ids.count).map { asks(Array(ids[$0...])) }
        let done = Mutex(0)
        FakeDoor.answer { r in
            guard r.url!.path == "/api/answer" else { return .success((200, [:], lists[done.withLock { $0 }])) }
            let a = answer()
            if case .success((200, _, _)) = a { done.withLock { $0 += 1 } }
            return a
        }
    }

    func round(hold: Duration, gap: Duration = .zero) async -> (Mac, Round) {
        let m = mac(MemoryKeep(Registration(at: at, token: "t0")))
        await m.refresh()
        return (m, Round(mac: m, hold: hold, gap: gap))
    }

    var sent: [AnswerReq] {
        FakeDoor.seen.filter { $0.request.url!.path == "/api/answer" }.map { try! JSONDecoder().decode(AnswerReq.self, from: $0.body) }
    }

    @Test func answersWaitAndCanBeUndone() async {
        serve(["a", "b", "c"]) { .success((200, [:], #"{"ok":true}"#)) }
        let (_, r) = await round(hold: .seconds(60))
        r.start()
        r.answer(r.current!.choices[0], to: r.current!)
        #expect(r.current?.id == "b" && r.todo.map(\.id) == ["b", "c"] && sent.isEmpty)
        r.undo()
        #expect(r.current?.id == "a" && r.pending == nil && r.todo.count == 3 && r.count == 0)

        // 前の回の答えを取り消しても、数がおかしくならない
        r.drafts["a"] = "書いた"
        r.answer(r.current!.choices[1], to: r.current!, text: "書いた")
        r.start()
        r.undo()
        // 文の要らない答えを押して取り消しても、書いた文は残る
        r.answer(r.current!.choices[0], to: r.current!)
        r.undo()
        #expect(r.count == 0 && r.drafts["a"] == "書いた")

        // 次に答えたら、前の答えはその場で送る
        r.answer(r.current!.choices[1], to: r.current!, text: "こうする")
        r.answer(r.current!.choices[0], to: r.current!)
        await r.settle()
        #expect(Set(sent.map(\.ask)) == ["a", "b"] && sent.first { $0.ask == "a" }?.text == "こうする")
        #expect(r.todo.map(\.id) == ["c"] && r.answered.isEmpty && r.count == 2)
    }

    @Test func answersAreSentAfterTheHold() async {
        serve(["a"]) { .success((200, [:], #"{"ok":true}"#)) }
        let (_, r) = await round(hold: .milliseconds(30))
        r.start()
        r.answer(r.current!.choices[0], to: r.current!)
        #expect(r.current == nil && r.pending != nil)
        for _ in 0..<200 where sent.isEmpty { try? await Task.sleep(for: .milliseconds(10)) }
        await r.settle()
        #expect(sent.map(\.choice) == ["y"] && r.pending == nil && r.todo.isEmpty)
    }

    /// 送れなければ、質問を戻して、わけを出す。もう聞いていないなら、済んだとする
    @Test func failedAnswersComeBack() async {
        for (got, back): (Result<(Int, [String: String], String), URLError>, Bool) in [
            (.failure(URLError(.timedOut)), true),
            (.success((409, [:], #"{"error":"文が要る"}"#)), true),
            (.success((410, [:], #"{"error":"聞いていない"}"#)), false),
        ] {
            serve(["a"]) { got }
            let (_, r) = await round(hold: .seconds(60))
            r.start()
            r.drafts["a"] = "長い文"
            #expect(r.answer(r.current!.choices[1], to: r.current!, text: "長い文"))
            await r.settle()
            #expect((r.failures["a"] != nil) == back && r.answered.isEmpty)
            // 書いた文は、届くまで残る。届かなかったものは、答えた数に入れない
            #expect(r.drafts["a"] == (back ? "長い文" : nil) && r.count == 0)
            #expect(r.lost?.text == (back ? nil : "長い文"))
            if back { #expect(r.todo.map(\.id) == ["a"]) }
        }
    }

    @Test func laterGoesAroundAndDoubleTapsAreIgnored() async {
        serve(["a", "b"]) { .success((200, [:], #"{"ok":true}"#)) }
        let (m, r) = await round(hold: .seconds(60), gap: .seconds(60))
        r.start(m.asks[1])
        r.postpone()
        #expect(r.current?.id == "a" && r.postponed.map(\.id) == ["b"])
        // 替わった直後に続けて押しても、次の質問の答えにならない
        r.answer(r.current!.choices[0], to: r.current!)
        #expect(r.pending == nil && r.current?.id == "a")
        r.postpone()
        #expect(r.current == nil && r.todo.isEmpty)

        // あとに回したばかりのものは、戻せる。動きの向きが分かるように、替わったわけも持つ
        let (_, t) = await round(hold: .seconds(60))
        t.start()
        t.postpone()
        #expect(t.move == .postponed && t.justPostponed?.id == "a" && t.current?.id == "b")
        t.unpostpone()
        #expect(t.move == .unpostponed && t.current?.id == "a" && t.postponed.isEmpty && t.justPostponed == nil)
        #expect(t.answer(t.current!.choices[0], to: t.current!) && t.move == .answered)
        t.postpone()
        #expect(t.pending?.ask.id == "a" && t.justPostponed?.id == "b")
        t.undo()
        #expect(t.move == .undone && t.current?.id == "a" && t.justPostponed == nil && t.postponed.map(\.id) == ["b"])

        // 払った指が選択肢の上で離れても、答えにならない
        let (_, s) = await round(hold: .seconds(60), gap: .milliseconds(50))
        s.start()
        s.swiping()
        #expect(!s.answer(s.current!.choices[0], to: s.current!) && s.pending == nil)
        try? await Task.sleep(for: .milliseconds(80))
        #expect(s.answer(s.current!.choices[0], to: s.current!))
        #expect(Round.line(" 一\n\n 二 ") == "一 二")
        // 選んだ文は、書きかけを残したまま足し、送るときは、まとまりごとにくくる
        let ask = m.asks[0]
        r.drafts[ask.id] = "これは \n"
        r.quote("•\tあ\n\n い ", for: ask)
        #expect(r.drafts[ask.id] == "これは\n\n> • あ\n> い\n")
        r.quote(" \n", for: ask)
        r.quote("う", for: ask)
        let draft = (r.drafts[ask.id] ?? "") + "続き"
        #expect(draft == "これは\n\n> • あ\n> い\n\n> う\n続き")
        #expect(Round.line(draft) == "これは 「• あ い」 「う」 続き")
        #expect(Round.line("> あ\n>\n> い") == "「あ い」")
        #expect(Round.line("> \u{1B}[31m赤\u{7}\tい\n続\u{0}き") == "「[31m赤 い」 続き")
        // 自分で書いた記号は、消さない
        #expect(Round.line("5 > 3\n>") == "5 > 3 >" && Round.line(">") == ">")
        r.again()
        #expect(r.current?.id == "a" && r.todo.count == 2)
    }

    /// 見ているあいだに、ほかで答えられたら、押せなくする。待つあいだに登録を外しても、答えた先に送る
    @Test func goneAndUnregistered() async throws {
        serve(["a", "b"]) { .success((200, [:], #"{"ok":true}"#)) }
        let (m, r) = await round(hold: .seconds(60))
        r.start()
        let first = r.current!
        r.answer(first.choices[0], to: first)
        try m.part()
        r.reset()
        await r.settle()
        #expect(sent.map(\.ask) == ["a"] && r.failures.isEmpty)

        let (m2, r2) = await round(hold: .seconds(60))
        r2.start()
        FakeDoor.answer { [list = asks([])] _ in .success((200, [:], list)) }
        await m2.refresh()
        #expect(r2.isGone && r2.current != nil)
        #expect(!r2.answer(r2.current!.choices[0], to: r2.current!) && r2.pending == nil)
        // 見ているものと違う質問への答えは、受け付けない
        let (m3, r3) = await round(hold: .seconds(60))
        #expect(m3.asks.isEmpty && !r3.answer(first.choices[0], to: first))
        #expect(Round.length("👍🏽") == 2)
    }
}

/// Mac の側の試験(`crates/garenne/src/operate.rs`)と同じ見本
@Suite struct SealTests {
    @Test func signsTheSameWordsAsTheMac() throws {
        let at = try #require(Address("100.64.0.1:47826"))
        let nonce = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"
        let text = Seal.text(at: at, id: "ph-abc123", nonce: nonce)
        #expect(String(decoding: text, as: UTF8.self) == "garenne-operate-v1\n100.64.0.1:47826\nph-abc123\n\(nonce)")
        let open = try #require(Data(base64Encoded: "BB4YUy/UdUwC8wQdnHXOszuD/9gax85P6ILMscmLxYlupGwxHE4v9A3ZajZT5uRURdMt/khuztdcepDGoYiBwKM="))
        let key = try P256.Signing.PublicKey(x963Representation: open)
        for s in [
            "OigBgRCY3TDNNpHPYFvudQt4wQC+MpFGzjbU36mkdNdl8fUIZpqSLz3KQlbgn4GA6jfyC3FESx3WcC1P0oFk3w==",
            "OigBgRCY3TDNNpHPYFvudQt4wQC+MpFGzjbU36mkdNeaDgr2mWVt0cI1vakfYH5+0q8IojXTU2cdSZ1zKeHAcg==",
        ] {
            let sig = try P256.Signing.ECDSASignature(rawRepresentation: #require(Data(base64Encoded: s)))
            #expect(key.isValidSignature(sig, for: text))
        }
    }
}

struct SwipeTests {
    let left = CGSize(width: -80, height: 5)

    @Test func movesOnlyWhenNothingElseIsGoingOn() {
        var s = Swipe()
        let up = CGSize(width: -40, height: 60)
        #expect(!s.moved(from: .zero, by: up, .init()) && s.pull == 0)
        #expect(s.moved(from: .zero, by: left, .init()) && s.pull == -80)
        // 払い始めたら、斜めになっても付いてくる。右には行かない
        #expect(s.moved(from: .zero, by: up, .init()) && s.pull == -40)
        #expect(s.moved(from: .zero, by: CGSize(width: 30, height: 0), .init()) && s.pull == 0)
    }

    @Test(arguments: [Swipe.Now(picking: true), .init(writing: true), .init(sideways: true), .init(moving: true)])
    func stays(_ now: Swipe.Now) {
        var s = Swipe()
        #expect(!s.moved(from: .zero, by: left, now) && s.pull == 0)
    }

    @Test func theFingerThatPickedNeverSwipes() {
        var s = Swipe()
        let at = CGPoint(x: 9, y: 9)
        #expect(s.moved(from: at, by: left, .init()) && s.pull == -80)
        #expect(!s.moved(from: at, by: left, .init(picking: true)) && s.pull == 0)
        // 選んだところが途中で外れても、離すまでは動かない
        #expect(!s.moved(from: at, by: left, .init()) && s.pull == 0)
        s.lifted()
        #expect(s.moved(from: at, by: left, .init()) && s.pull == -80)
    }
}

@Suite struct BlockTests {
    @Test func splits() {
        let i = ImageShown(key: "k", name: "1.png", text: "/t/1.png"), j = ImageShown(key: "l", name: "2.png", text: "/t/2.png")
        let text = "# 題\n本文 **太字**\n\n- 一\n見本:/t/1.png\n![x](/t/2.png)\n|a|b|\n|-|-|\n```\n# 字のまま\n```\n終わり"
        #expect(Block.split(text, images: [i, j]) == [
            .heading("題"), .line("本文 **太字**"), .item("•", "一"), .line("見本:/t/1.png"), .image(i), .image(j),
            .code("|a|b|"), .code("# 字のまま"), .line("終わり"),
        ])
        #expect(Block.split("", images: []).isEmpty)
        // 続いている文は、題から1つにまとめ、コードと画像で区切る
        let all: [Block] = [.title("t"), .heading("h"), .item("•", "x"), .code("c"), .code("d"), .line("l"), .image(i), .image(j)]
        #expect(Block.parts(all).map(\.count) == [3, 1, 1, 1, 1, 1])
        #expect(Block.parts([]).isEmpty)
    }
}
