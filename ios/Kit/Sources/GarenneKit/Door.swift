import Foundation

/// うまくいかなかったわけ。人が次に何をすればよいかで分ける
enum Trouble: Error, Equatable, Sendable {
    /// この iPhone がどこにもつながっていない
    case offline
    /// この端末の Tailscale がつながっていない
    case noTailnet
    /// Mac まで届かない(Mac が眠っている、など)
    case unreachable
    /// Mac には届いたが、口が待っていない(切ってあるか、garenne が動いていない)
    case closed
    /// 登録が無い(Mac で取り消された)
    case unregistered
    /// もう聞いていない(ほかで答えたか、取り下げられた)
    case gone
    /// 口が断った。わけは本体の言葉のまま
    case refused(String)
    /// 答えの形が分からない(アプリと本体の版が合わない)
    case mismatch
}

/// スマホの口との話し方。画面のことは知らない。
/// 一覧は取り直しで読む。ターミナルの操作は、流し続けるつなぎにする(`Line.swift`)。
struct Door: Sendable {
    let at: Address
    private let session: URLSession
    private let tailnet: @Sendable () -> Bool

    init(at: Address, session: URLSession = Door.plain, tailnet: @escaping @Sendable () -> Bool = Tailnet.isUp) {
        self.at = at
        self.session = session
        self.tailnet = tailnet
    }

    static let plain = URLSession(configuration: config(), delegate: NoRedirect(), delegateQueue: nil)

    static func config() -> URLSessionConfiguration {
        // 答えも Cookie も、端末に残さない
        let c = URLSessionConfiguration.ephemeral
        c.httpCookieStorage = nil
        c.urlCache = nil
        c.requestCachePolicy = .reloadIgnoringLocalCacheData
        c.timeoutIntervalForRequest = 10
        c.waitsForConnectivity = false
        // Wi-Fi の設定のプロキシに、トークンを渡さない(http なので、中身が見える)
        c.connectionProxyDictionary = [:]
        return c
    }

    /// 番号と操作の公開鍵を渡して、この端末のトークンを受け取る。鍵を渡せるのは、このときだけ
    func pair(code: String, key: Data?) async throws(Trouble) -> Paired {
        let (_, data) = try await send("/api/pair", token: nil, body: PairReq(code: code, key: key?.base64EncodedString()))
        return try decode(Paired.self, data)
    }

    /// 一覧。前に受け取った印から変わっていなければ nil
    func state(token: String, since: String?) async throws(Trouble) -> StateReply? {
        let (status, data) = try await send("/api/state" + Self.since(since), token: token, body: Never?.none)
        return status == 204 ? nil : try decode(StateReply.self, data)
    }

    /// 質問に答える
    func answer(_ a: AnswerReq, token: String) async throws(Trouble) {
        _ = try await send("/api/answer", token: token, body: a)
    }

    /// 看板。前に受け取った印から変わっていなければ nil
    func board(token: String, since: String?) async throws(Trouble) -> BoardReply? {
        let (status, data) = try await send("/api/board" + Self.since(since), token: token, body: Never?.none)
        return status == 204 ? nil : try decode(BoardReply.self, data)
    }

    /// 候補を、着手してよいにする
    func pick(_ ticket: String, token: String) async throws(Trouble) {
        _ = try await send("/api/pick", token: token, body: PickReq(ticket: ticket))
    }

    // 印は本体の作った16進。それ以外なら付けない
    private static func since(_ s: String?) -> String {
        s.flatMap { $0.utf8.allSatisfy { $0.isHexDigit } ? "?since=\($0)" : nil } ?? ""
    }

    /// 通知の届け先を渡す
    func push(_ p: PushReq, token: String) async throws(Trouble) {
        _ = try await send("/api/push", token: token, body: p)
    }

    /// 背景に書かれた画像の中身
    func image(_ key: String, token: String) async throws(Trouble) -> Data {
        // 名前は本体が付けたもの。道の区切りになる字が混ざっていれば頼まない
        guard !key.isEmpty, key.utf8.allSatisfy({ $0.isAsciiAlphanumeric }) else { throw .mismatch }
        return try await send("/api/image/" + key, token: token, body: Never?.none).1
    }

    /// 操作のつなぎ(`Line.swift`)。画面と履歴を戻すものは大きいので、受け取れる長さを広げる
    func operating(token: String) throws(Trouble) -> URLSessionWebSocketTask {
        let t = session.webSocketTask(with: try request("/api/operate", token: token, scheme: "ws"))
        t.maximumMessageSize = 16 << 20
        return t
    }

    /// つないでよい相手かを見て、口の印とトークンを付ける
    private func request(_ path: String, token: String?, scheme: String = "http") throws(Trouble) -> URLRequest {
        guard let url = URL(string: "\(scheme)://\(at.text)\(path)") else { throw .mismatch }
        guard at.isLoopback || tailnet() else { throw .noTailnet }
        var r = URLRequest(url: url)
        r.setValue("1", forHTTPHeaderField: "x-garenne")
        if let token { r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        return r
    }

    private func send(_ path: String, token: String?, body: (some Encodable)?) async throws(Trouble) -> (Int, Data) {
        var r = try request(path, token: token)
        if let body {
            r.httpMethod = "POST"
            r.setValue("application/json", forHTTPHeaderField: "Content-Type")
            do { r.httpBody = try JSONEncoder().encode(body) } catch { throw .mismatch }
        }
        let data: Data
        let res: URLResponse
        do { (data, res) = try await session.data(for: r) } catch { throw Self.trouble(error) }
        guard let status = (res as? HTTPURLResponse)?.statusCode else { throw .mismatch }
        switch status {
        case 200, 204: return (status, data)
        case 401: throw .unregistered
        case 410: throw .gone
        default:
            guard let why = try? JSONDecoder().decode(Refused.self, from: data).error else { throw .mismatch }
            throw .refused(why)
        }
    }

    private func decode<T: Decodable>(_: T.Type, _ data: Data) throws(Trouble) -> T {
        do { return try JSONDecoder().decode(T.self, from: data) } catch { throw .mismatch }
    }

    static func trouble(_ e: Error) -> Trouble {
        guard let e = e as? URLError else { return .unreachable }
        switch e.code {
        case .notConnectedToInternet, .dataNotAllowed, .internationalRoamingOff: return .offline
        case .cannotConnectToHost:
            // 断られたなら Mac は起きていて、そこで待つものが無い
            return posix(e) == ECONNREFUSED ? .closed : .unreachable
        default: return .unreachable
        }
    }

    private static func posix(_ e: URLError) -> Int32? {
        var next: NSError? = e as NSError
        while let n = next {
            if n.domain == NSPOSIXErrorDomain { return Int32(n.code) }
            if let code = n.userInfo["_kCFStreamErrorCodeKey"] as? Int, n.userInfo["_kCFStreamErrorDomainKey"] as? Int == 1 {
                return Int32(code)
            }
            next = n.userInfo[NSUnderlyingErrorKey] as? NSError
        }
        return nil
    }
}

extension UInt8 {
    fileprivate var isAsciiAlphanumeric: Bool { (48...57).contains(self) || (97...122).contains(self) || (65...90).contains(self) }
    fileprivate var isHexDigit: Bool { (48...57).contains(self) || (97...102).contains(self) }
}

/// 口は、よそへ送り直させない。送り直されたら、付いていかない
private final class NoRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _: URLSession, task _: URLSessionTask, willPerformHTTPRedirection _: HTTPURLResponse, newRequest _: URLRequest
    ) async -> URLRequest? { nil }
}
