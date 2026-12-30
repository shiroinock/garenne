import Foundation

/// 操作のつなぎの1通。文字は頼みと答え、バイナリはターミナルの中身
enum Frame: Equatable, Sendable {
    case text(String)
    case bytes(Data)
}

/// 流し続けるつなぎ(`/api/operate`)
protocol Line: Sendable {
    func send(_ f: Frame) async throws(Trouble)
    /// 次の1通。待つものがいないと、OS は Mac の生存確認に返事をしない(30 秒で切られる)ので、受け取ったらすぐ、また呼ぶ
    func next() async throws(Trouble) -> Frame
    func close()
}

extension Door {
    /// 操作をつなぐ。つながったかは、はじめの1通で分かる
    func operate(token: String) throws(Trouble) -> any Line {
        WebLine(try operating(token: token))
    }
}

private struct WebLine: Line {
    let task: URLSessionWebSocketTask

    init(_ task: URLSessionWebSocketTask) {
        self.task = task
        task.resume()
    }

    func send(_ f: Frame) async throws(Trouble) {
        do {
            switch f {
            case .text(let s): try await task.send(.string(s))
            case .bytes(let d): try await task.send(.data(d))
            }
        } catch { throw why(error) }
    }

    func next() async throws(Trouble) -> Frame {
        do {
            switch try await task.receive() {
            case .string(let s): return .text(s)
            case .data(let d): return .bytes(d)
            @unknown default: throw Trouble.mismatch
            }
        } catch { throw why(error) }
    }

    func close() { task.cancel(with: .goingAway, reason: nil) }

    private func why(_ e: Error) -> Trouble {
        if let t = e as? Trouble { return t }
        // Mac が、わけを付けて切った
        if let r = task.closeReason.map({ String(decoding: $0, as: UTF8.self) }), !r.isEmpty { return .refused(r) }
        switch (task.response as? HTTPURLResponse)?.statusCode {
        case 401: return .unregistered
        // わけの文は、つなぎかけの答えからは読めない
        case 403: return .refused("この iPhone からの操作を、まだ許していないか、Mac が相手を確かめられなかった。Mac の「スマホ」の窓に「操作も許す…」が出ていれば押し、出ていなければ、少し待ってもう一度つなぐ。")
        case 503: return .refused("Mac の garenne が入れ替わっているところか、スマホの口が切れている。少し待って、もう一度つなぐ。")
        case 404: return .mismatch
        default: return Door.trouble(e)
        }
    }
}
