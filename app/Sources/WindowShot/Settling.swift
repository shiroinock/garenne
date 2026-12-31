#if DEBUG
/// 撮ったコマの並びから、動きがいつ終わったかと、そのあと変わらなかったかを見る。ウィンドウには触らない
public struct Settling: Equatable {
    /// 終わりの絵との差が、はじめて 1 より小さくなった時刻(ミリ秒)
    public let landed: Int
    /// そこから後の、いちばん大きい差
    public let left: Double
    /// 重なる前に、終わりと違う絵のまま止まっていた、いちばん長い時間(ミリ秒)。ずれた所で止まり、あとで終わりの絵に替わると長くなる
    public let stuck: Int

    /// 重なったら、もう変わらない。違う絵で止まってから、替わってもいない
    public var isClean: Bool { left < 1 && stuck < Self.longestPause }

    /// 動いている途中でも、コマの間は空く。GitHub の Mac で撮れた 20 本では、長くて 56 ミリ秒だった(2026-12-31)
    public static let longestPause = 100
    /// 差がこれより変わらなければ、同じ絵のまま(流れ続ける出力の分は、変わったとみなさない)
    static let sameWithin = 1.0

    /// `frames` は、動かし始めてからのコマの、時刻と、終わりの絵との差。`before` は、動かす前の絵の差(無ければ、はじめのコマを
    /// 動かす前とみなす)。一度も重ならなければ nil。
    ///
    /// 決まった時刻に終わっているかでは見ない。遅い Mac では、同じ動きでも終わりが延びる(0.32 秒が 0.44 秒になった)。
    /// 重なる前の揺れは、動きの途中なので数えない
    public init?(_ frames: [(ms: Int, diff: Double)], before: Double? = nil) {
        guard let end = frames.firstIndex(where: { $0.diff < 1 }) else { return nil }
        landed = frames[end].ms
        left = frames[end...].map(\.diff).max() ?? 0
        // 動き出したコマから、重なる前まで。絵が変わらないあいだはコマが届かないことがあるので、次に変わったコマまでを数える
        let first = before ?? frames[0].diff
        var pause = 0
        if let start = frames[..<end].firstIndex(where: { abs($0.diff - first) >= max(1, first * 0.05) }) {
            for i in start..<end {
                let next = frames[i...end].first { abs($0.diff - frames[i].diff) >= Self.sameWithin } ?? frames[end]
                pause = max(pause, next.ms - frames[i].ms)
            }
        }
        stuck = pause
    }
}
#endif
