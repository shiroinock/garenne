#if DEBUG
/// 撮ったコマの並びから、動きがいつ終わったかと、そのあと変わらなかったかを見る。ウィンドウには触らない
public enum Settling {
    /// 終わりの絵との差(`diff`)が、はじめて 1 より小さくなったコマの時刻(`landed`)と、そこから後の、いちばん大きい差(`left`)。
    /// 一度も小さくならなければ nil。
    ///
    /// 決まった時刻に終わっているかでは見ない。遅い Mac では、同じ動きでも終わりが延びる(0.32 秒が 0.44 秒になった)。
    /// 重なる前の揺れは、動きの途中なので数えない
    public static func look(_ frames: [(ms: Int, diff: Double)]) -> (landed: Int, left: Double)? {
        guard let i = frames.firstIndex(where: { $0.diff < 1 }) else { return nil }
        return (frames[i].ms, frames[i...].map(\.diff).max() ?? 0)
    }
}
#endif
