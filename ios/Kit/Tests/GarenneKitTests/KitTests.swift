import Foundation
import Synchronization
import Testing

@testable import GarenneKit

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
    {"id":"q-1","source":"窓口 から","question":"マージしてよいか","images":[],"choices":[{"key":"y","label":"はい"}],"mine":true,"agent":true},
    {"id":"q-2","source":"","question":"リードの番","images":[],"choices":[],"mine":false,"agent":true}],"leads":[]}}
    """

@MainActor @Suite(.serialized) struct MacTests {
    let at = Address("100.100.1.2")!

    func mac(_ keep: MemoryKeep) -> Mac {
        let s = FakeDoor.session
        return Mac(keep: keep) { Door(at: $0, session: s, tailnet: { true }) }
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

    /// Tailscale が切れているあいだは、番号もトークンも送らない
    @Test func nothingIsSentWithoutTailscale() async {
        FakeDoor.answer { _ in .success((200, [:], listJSON)) }
        let door = Door(at: at, session: FakeDoor.session, tailnet: { false })
        await #expect(throws: Trouble.noTailnet) { try await door.pair(code: "ABCD2345") }
        await #expect(throws: Trouble.noTailnet) { try await door.state(token: "t0", since: nil) }
        #expect(FakeDoor.seen.isEmpty)
        #expect(Tailnet.holds(interface: "utun4", ip: 0x6440_0001) && Tailnet.holds(interface: "utun4", ip: 0x647f_ffff))
        #expect(!Tailnet.holds(interface: "pdp_ip0", ip: 0x6440_0001) && !Tailnet.holds(interface: "utun4", ip: 0x6480_0000))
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
