import Foundation

/// つなぐ先(Mac のスマホの口)。Tailscale が端末に配るアドレス(100.64.0.0/10)だけを受け付ける。
/// http で話すので、Tailscale の中でないところに、トークンや番号を送らないようにするため。
struct Address: Equatable, Sendable, Codable {
    let host: String
    let port: UInt16

    static let defaultPort: UInt16 = 47826

    /// `100.x.y.z:ポート`(ポートは省ける)
    init?(_ text: String) {
        let parts = text.split(separator: ":", omittingEmptySubsequences: false)
        guard (1...2).contains(parts.count) else { return nil }
        let octets = parts[0].split(separator: ".", omittingEmptySubsequences: false).map { Self.number($0, max: 255) }
        guard octets.count == 4, !octets.contains(nil) else { return nil }
        let ip = octets.compactMap { $0 }
        guard Self.allowed(ip) else { return nil }
        if parts.count == 2 {
            guard let p = Self.number(parts[1], max: 65535), p > 0 else { return nil }
            port = UInt16(p)
        } else {
            port = Self.defaultPort
        }
        host = ip.map(String.init).joined(separator: ".")
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        guard let a = Address(try c.decode(String.self)) else {
            throw DecodingError.dataCorruptedError(in: c, debugDescription: "つなぐ先でない")
        }
        self = a
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        try c.encode(text)
    }

    var text: String { "\(host):\(port)" }

    /// 試しの本体(この Mac の中)か
    var isLoopback: Bool { host == "127.0.0.1" }

    private static func allowed(_ ip: [Int]) -> Bool {
        if ip[0] == 100, (64...127).contains(ip[1]) { return true }
        #if DEBUG && (targetEnvironment(simulator) || os(macOS))
        // 試しの本体は、この Mac の中だけで待つ(scripts/verify.sh phone)
        if ip == [127, 0, 0, 1] { return true }
        #endif
        return false
    }

    /// 頭に 0 の付いたもの(8進と読むところがある)や、符号・空白の付いたものは受け付けない
    private static func number(_ s: Substring, max: Int) -> Int? {
        guard !s.isEmpty, s.count <= 5, s.utf8.allSatisfy({ (48...57).contains($0) }), s == "0" || s.first != "0",
            let n = Int(s), n <= max
        else { return nil }
        return n
    }
}

/// Mac の画面に出る登録の QR(`garenne://pair?at=<アドレス>&code=<番号>`)の中身。
///
/// `garenne://` は、アプリの中のカメラで読んだときに見分ける印にだけ使い、URL の仕組みとしては登録しない。登録すると、ほかの
/// アプリやページから、別の Mac への登録に誘える。
struct PairLink: Equatable, Sendable, Identifiable {
    let at: Address
    let code: String

    var id: String { "\(at.text) \(code)" }

    init?(at: Address, code: String) {
        // Mac の画面では大文字。手で打つときは、小文字や、間の空白・ハイフンも受け付ける
        let c = code.uppercased().filter { !$0.isWhitespace && $0 != "-" }
        guard c.count == 8, c.utf8.allSatisfy({ (48...57).contains($0) || (65...90).contains($0) }) else { return nil }
        self.at = at
        self.code = c
    }

    init?(scanned: String) {
        guard let u = URLComponents(string: scanned), u.scheme == "garenne", u.host == "pair", let items = u.queryItems
        else { return nil }
        func one(_ name: String) -> String? {
            let all = items.filter { $0.name == name }
            return all.count == 1 ? all[0].value : nil
        }
        guard let at = one("at").flatMap(Address.init), let code = one("code") else { return nil }
        self.init(at: at, code: code)
    }
}
