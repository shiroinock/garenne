import Foundation

/// Mac から届く通知
enum Notice {
    /// 答え待ちが無くなったので、出ている通知を消すもの
    static func clears(_ info: [AnyHashable: Any]) -> Bool {
        guard let aps = info["aps"] as? [String: Any] else { return false }
        return aps["content-available"] as? Int == 1 && aps["badge"] as? Int == 0
    }
}
