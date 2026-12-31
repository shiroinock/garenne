import SwiftUI

/// 1枚だけの画像を出す大きさ。横幅いっぱいに広げ、高さは画像の縦横比で決める
public enum PictureFit {
    /// `pixels` は画像の画素の数、`width` は使える横幅、`cap` は高さの上限。
    /// 上限を超えるときだけ、縦横比のまま縮める。画素の数より大きくは広げない(小さいアイコンがぼやけるので)
    public static func size(pixels: CGSize, width: CGFloat, cap: CGFloat) -> CGSize {
        guard pixels.width > 0, pixels.height > 0, width > 0, cap > 0 else { return .zero }
        let scale = min(1, width / pixels.width, cap / pixels.height)
        return CGSize(width: pixels.width * scale, height: pixels.height * scale)
    }
}

/// 中の1枚を、`PictureFit.size` の大きさで置く
public struct FittedPicture: Layout {
    let pixels: CGSize, cap: CGFloat

    public init(pixels: CGSize, cap: CGFloat) {
        (self.pixels, self.cap) = (pixels, cap)
    }

    public func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        PictureFit.size(pixels: pixels, width: proposal.width ?? pixels.width, cap: cap)
    }

    public func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for s in subviews { s.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size)) }
    }
}
