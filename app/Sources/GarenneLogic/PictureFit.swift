import SwiftUI

/// 画像を出す大きさ。横幅いっぱいに広げ、高さは画像の縦横比で決める
public enum PictureFit {
    /// `pixels` は画像の画素の数、`width` は使える横幅、`cap` は高さの上限。
    /// 上限を超えるときだけ、縦横比のまま縮める。画素の数より大きくは広げない(小さいアイコンがぼやけるので)
    public static func size(pixels: CGSize, width: CGFloat, cap: CGFloat) -> CGSize {
        guard pixels.width > 0, pixels.height > 0, width > 0, cap > 0 else { return .zero }
        let scale = min(1, width / pixels.width, cap / pixels.height)
        return CGSize(width: pixels.width * scale, height: pixels.height * scale)
    }

    /// 並べた画像の1枚の、いちばん狭い幅。文字を撮った画像が、開かなくても読めるくらい
    public static let narrowest: CGFloat = 320
    public static let gap: CGFloat = 8

    /// `count` 枚を、横に何枚ずつ並べるか
    public static func columns(_ count: Int, width: CGFloat) -> Int {
        // SwiftUI は、無限の幅でも聞く(整数に直せない)
        guard width.isFinite else { return max(1, count) }
        return max(1, min(count, Int((width + gap) / (narrowest + gap))))
    }

    /// 並べた画像の全部を囲む画素の数。これで縮める率を決めると、どの画像も同じ率になり、見比べられる
    public static func around(_ all: [CGSize]) -> CGSize {
        CGSize(width: all.map(\.width).max() ?? 0, height: all.map(\.height).max() ?? 0)
    }
}

/// 同じ幅の枠に、`PictureFit.columns` 枚ずつ並べる
public struct PictureGrid: Layout {
    public init() {}

    private func rows(_ width: CGFloat, _ subviews: Subviews) -> (cell: CGFloat, n: Int, heights: [CGFloat]) {
        let n = PictureFit.columns(subviews.count, width: width)
        let cell = (width - PictureFit.gap * CGFloat(n - 1)) / CGFloat(n)
        let all = subviews.map { $0.sizeThatFits(ProposedViewSize(width: cell, height: nil)).height }
        return (cell, n, stride(from: 0, to: all.count, by: n).map { all[$0..<min($0 + n, all.count)].max() ?? 0 })
    }

    public func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? PictureFit.narrowest
        let heights = rows(width, subviews).heights
        return CGSize(width: width, height: heights.reduce(0, +) + PictureFit.gap * CGFloat(max(0, heights.count - 1)))
    }

    public func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let (cell, n, heights) = rows(bounds.width, subviews)
        var y = bounds.minY
        for (r, h) in heights.enumerated() {
            for c in 0..<n where r * n + c < subviews.count {
                subviews[r * n + c].place(at: CGPoint(x: bounds.minX + CGFloat(c) * (cell + PictureFit.gap), y: y), proposal: ProposedViewSize(width: cell, height: nil))
            }
            y += h + PictureFit.gap
        }
    }
}

/// 中の1枚を、`PictureFit.size` の大きさで置く
public struct FittedPicture: Layout {
    let pixels: CGSize, cap: CGFloat, around: CGSize

    /// `around` は、一緒に並べる画像の全部を囲む画素の数(1枚だけなら、要らない)
    public init(pixels: CGSize, cap: CGFloat, around: CGSize? = nil) {
        (self.pixels, self.cap, self.around) = (pixels, cap, around ?? pixels)
    }

    public func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard around.width > 0 else { return .zero }
        let scale = PictureFit.size(pixels: around, width: proposal.width ?? around.width, cap: cap).width / around.width
        return CGSize(width: pixels.width * scale, height: pixels.height * scale)
    }

    public func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for s in subviews { s.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size)) }
    }
}
