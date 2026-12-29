import Foundation

/// この端末の Tailscale がつながっているか。
///
/// 100.64.0.0/10 は、携帯の回線の中でも使われることがある。Tailscale が切れているときに送ると、番号やトークンが、そこにいる
/// 別の相手に届きうる。そこで、VPN の口(utun)が、Tailscale の配るアドレスを持っているときだけ送る。
enum Tailnet {
    static func isUp() -> Bool {
        var first: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&first) == 0 else { return false }
        defer { freeifaddrs(first) }
        return sequence(first: first, next: { $0?.pointee.ifa_next }).contains { p in
            guard let i = p?.pointee, let a = i.ifa_addr, a.pointee.sa_family == UInt8(AF_INET),
                i.ifa_flags & UInt32(IFF_UP) != 0
            else { return false }
            let ip = a.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { UInt32(bigEndian: $0.pointee.sin_addr.s_addr) }
            return holds(interface: String(cString: i.ifa_name), ip: ip)
        }
    }

    static func holds(interface: String, ip: UInt32) -> Bool {
        interface.hasPrefix("utun") && ip & 0xffc0_0000 == 0x6440_0000
    }
}
