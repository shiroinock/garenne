import Foundation
import Security

/// 登録した Mac と、この端末のトークン
struct Registration: Codable, Equatable, Sendable {
    let at: Address
    let token: String
    /// Mac の付けた、この端末の ID(前の版の Mac は付けない)
    var id: String? = nil
    /// 操作の鍵の包み(`Seal.blob`)。登録と一緒に置き、一緒に消える。無ければ、答えるだけ
    var seal: Data? = nil
}

/// 登録の置き場
protocol Keep: Sendable {
    func load() throws -> Registration?
    func save(_ r: Registration) throws
    func clear() throws
}

struct KeepError: LocalizedError {
    let status: OSStatus
    var errorDescription: String? { "キーチェーンを使えない(\(status))" }
}

/// キーチェーンに置く。ロックを解いているあいだだけ読め、バックアップやほかの端末には写らない
struct KeychainKeep: Keep {
    private var query: [CFString: Any] {
        [
            kSecClass: kSecClassGenericPassword, kSecAttrService: "garenne.phone", kSecAttrAccount: "mac",
            kSecUseDataProtectionKeychain: true,
        ]
    }

    func load() throws -> Registration? {
        var q = query
        q[kSecReturnData] = true
        var out: CFTypeRef?
        let s = SecItemCopyMatching(q as CFDictionary, &out)
        if s == errSecItemNotFound { return nil }
        guard s == errSecSuccess else { throw KeepError(status: s) }
        // 読めない形(古い版のもの)なら、登録し直してもらう
        return (out as? Data).flatMap { try? JSONDecoder().decode(Registration.self, from: $0) }
    }

    func save(_ r: Registration) throws {
        try clear()
        var q = query
        q[kSecValueData] = try JSONEncoder().encode(r)
        q[kSecAttrAccessible] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        let s = SecItemAdd(q as CFDictionary, nil)
        guard s == errSecSuccess else { throw KeepError(status: s) }
    }

    func clear() throws {
        let s = SecItemDelete(query as CFDictionary)
        guard s == errSecSuccess || s == errSecItemNotFound else { throw KeepError(status: s) }
    }
}
