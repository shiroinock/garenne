import Darwin
import Foundation

/// 本体の画面用の口(`garenne screen-socket` が出すソケット)のつなぎ。型は `ScreenProtocol.swift`(Schema から書き出したもの)。
/// 切れたら自分でつなぎ直す。一覧が届くたびに `onSnapshot` を呼ぶ
@MainActor
final class ScreenClient {
    /// 一覧の全体が届いた
    var onSnapshot: ([SessionView]) -> Void = { _ in }
    /// つながった(nil)か、切れた(理由)
    var onLink: (String?) -> Void = { _ in }

    private(set) var linked = false
    private var fd: Int32 = -1
    private var source: DispatchSourceRead?
    private var buffer = Data()
    private var nextID: UInt64 = 1
    private var pending: [UInt64: CheckedContinuation<Reply, Error>] = [:]
    private var connecting = false
    private var retryScheduled = false
    /// つなぎ直すまでの間(失敗が続くと延ばす。つながったら戻す)
    private var backoff: TimeInterval = 1
    /// 書くのは、作業スレッドで順に(本体が読むのを待っても、画面を止めないように)。ソケットを閉じるのもここで
    /// (閉じたあとに、同じ番号の別のファイルへ書かないように)
    private let writeQueue = DispatchQueue(label: "garenne.screen.write")

    enum ScreenError: LocalizedError {
        case message(String)
        var errorDescription: String? { if case .message(let m) = self { m } else { nil } }
    }

    func start() {
        Task { await link() }
    }

    /// 頼みを送り、答えを待つ。断られたら、本体の理由で失敗する
    @discardableResult
    func ask(_ op: ScreenRequestOp, timeout: TimeInterval = 10) async throws -> Reply {
        let r = try await send(op, timeout: timeout)
        guard r.ok else { throw ScreenError.message(r.error ?? "本体に断られた") }
        return r
    }

    private func send(_ op: ScreenRequestOp, timeout: TimeInterval) async throws -> Reply {
        guard fd >= 0 else { throw ScreenError.message("本体につながっていない") }
        let id = nextID
        nextID += 1
        var data = try JSONEncoder().encode(ScreenRequest(id: id, op: op))
        data.append(0x0A)
        let fd = self.fd
        return try await withCheckedThrowingContinuation { cont in
            pending[id] = cont
            writeQueue.async { [weak self] in
                if !Self.writeAll(fd, data) {
                    DispatchQueue.main.async { MainActor.assumeIsolated { self?.fail(id, "本体に送れない") } }
                }
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + timeout) { [weak self] in
                MainActor.assumeIsolated { self?.fail(id, "本体が \(Int(timeout)) 秒で答えなかった") }
            }
        }
    }

    private func fail(_ id: UInt64, _ msg: String) {
        pending.removeValue(forKey: id)?.resume(throwing: ScreenError.message(msg))
    }

    nonisolated private static func writeAll(_ fd: Int32, _ data: Data) -> Bool {
        data.withUnsafeBytes { raw in
            var off = 0
            while off < raw.count {
                let n = Darwin.write(fd, raw.baseAddress! + off, raw.count - off)
                if n < 0 {
                    if errno == EINTR { continue }
                    return false
                }
                off += n
            }
            return true
        }
    }

    /// つなぐ:CLI で本体を(止まっていれば立てて)口の場所を聞き、つないで版を伝え、一覧を流してもらう
    private func link() async {
        guard !connecting, fd < 0 else { return }
        connecting = true
        defer { connecting = false }
        do {
            let out = try await GarenneCLI.run(["screen-socket"], timeout: 15)
            let path = String(decoding: out, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            try open(path)
            try await ask(.hello(ScreenRequestHello(revision: screenRevision)))
            try await ask(.subscribe)
            linked = true
            backoff = 1
            onLink(nil)
        } catch {
            drop(error.localizedDescription)
        }
    }

    private func open(_ path: String) throws {
        let s = socket(AF_UNIX, SOCK_STREAM, 0)
        guard s >= 0 else { throw ScreenError.message("ソケットを作れない") }
        var one: Int32 = 1
        setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8) + [0]
        guard bytes.count <= MemoryLayout.size(ofValue: addr.sun_path) else {
            Darwin.close(s)
            throw ScreenError.message("画面用の口の場所が長すぎる: \(path)")
        }
        withUnsafeMutableBytes(of: &addr.sun_path) { $0.copyBytes(from: bytes) }
        addr.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        let r = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(s, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard r == 0 else {
            let e = String(cString: strerror(errno))
            Darwin.close(s)
            throw ScreenError.message("画面用の口につなげない(\(e)): \(path)")
        }
        // 相手が自分と同じユーザーの本体かを確かめる(頼みには環境変数も入るので)
        var uid: uid_t = 0, gid: gid_t = 0
        guard getpeereid(s, &uid, &gid) == 0, uid == getuid() else {
            Darwin.close(s)
            throw ScreenError.message("画面用の口の相手が自分でない: \(path)")
        }
        fd = s
        buffer = Data()
        let src = DispatchSource.makeReadSource(fileDescriptor: s, queue: .main)
        src.setEventHandler { [weak self] in MainActor.assumeIsolated { self?.readable() } }
        let q = writeQueue
        src.setCancelHandler { q.async { Darwin.close(s) } }
        src.resume()
        source = src
    }

    /// 読めない行の、種類と番号だけ
    private struct Head: Decodable {
        let t: String?
        let id: UInt64?
    }

    private func readable() {
        guard fd >= 0 else { return }
        var chunk = [UInt8](repeating: 0, count: 64 * 1024)
        let n = Darwin.read(fd, &chunk, chunk.count)
        if n <= 0 {
            if n < 0 && errno == EINTR { return }
            drop("本体との口が切れた")
            return
        }
        buffer.append(contentsOf: chunk[0..<n])
        while let nl = buffer.firstIndex(of: 0x0A) {
            let line = Data(buffer[buffer.startIndex..<nl])
            buffer.removeSubrange(buffer.startIndex...nl)
            let m: ScreenMessage
            do {
                m = try JSONDecoder().decode(ScreenMessage.self, from: line)
            } catch {
                // 答えなら、その頼みを失敗にする。一覧が読めなければ、版が合わないものとして切る(黙って古い一覧を出し続けない)
                let head = try? JSONDecoder().decode(Head.self, from: line)
                if head?.t == "reply", let id = head?.id {
                    fail(id, "本体の答えが読めない(版が合わないかもしれない): \(error.localizedDescription)")
                    continue
                }
                drop("本体の一覧が読めない(版が合わないかもしれない): \(error.localizedDescription)")
                return
            }
            switch m {
            case .reply(let r): pending.removeValue(forKey: r.id)?.resume(returning: r)
            case .snapshot(let s): onSnapshot(s.sessions)
            }
        }
    }

    /// 切れたものとして片付け、間を置いてつなぎ直す
    private func drop(_ reason: String) {
        source?.cancel()
        source = nil
        fd = -1
        for (_, c) in pending { c.resume(throwing: ScreenError.message(reason)) }
        pending = [:]
        onLink(reason)
        linked = false
        guard !retryScheduled else { return }
        retryScheduled = true
        let wait = backoff
        backoff = min(backoff * 2, 10)
        DispatchQueue.main.asyncAfter(deadline: .now() + wait) { [weak self] in
            MainActor.assumeIsolated {
                self?.retryScheduled = false
                self?.start()
            }
        }
    }
}
