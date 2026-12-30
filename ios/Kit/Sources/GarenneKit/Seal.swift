import CryptoKit
import Foundation
import Security

/// 操作(ターミナルに打つなど)を始めるときに、持ち主がいま手に持っていることを示す鍵。登録のときに作り、公開鍵だけを Mac に渡す。
///
/// 鍵は Secure Enclave の中で作り、この端末の外に出ない。使うたびに、顔・指紋・パスコードのどれかが要る。`blob` は、この端末の
/// Secure Enclave だけが開ける包みで、鍵そのものではない。
struct Seal: Equatable, Sendable {
    let blob: Data
    /// 公開鍵(X9.63 の圧縮しない形)
    let open: Data

    /// 作れなければ nil(パスコードを決めていない、など)。そのときは、鍵の無い登録になり、答えるだけができる
    static func make() -> Seal? {
        guard SecureEnclave.isAvailable, let lock = lock(),
            let key = try? SecureEnclave.P256.Signing.PrivateKey(accessControl: lock)
        else { return nil }
        return Seal(blob: key.dataRepresentation, open: key.publicKey.x963Representation)
    }

    /// 鍵の使い方の決まり。使う前の確かめでも、同じものを見せる
    static func lock() -> SecAccessControl? {
        SecAccessControlCreateWithFlags(
            nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, [.privateKeyUsage, .userPresence], nil)
    }

    /// 署名する文。Mac の側(`crates/garenne/src/operate.rs`)と、1バイトも違わないようにする
    static func text(at: Address, id: String, nonce: String) -> Data {
        Data(["garenne-operate-v1", at.text, id, nonce].joined(separator: "\n").utf8)
    }
}
