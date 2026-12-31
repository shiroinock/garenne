import CoreGraphics

/// 質問に付いた画像を出す大きさ。横幅いっぱいに広げ、高さは画像の縦横比で決める
enum PictureSize {
    /// 高さの上限。縦に長い画像でも、選ぶところまで少し送れば着くくらい
    static let cap: CGFloat = 480

    /// `cap` を超えるときだけ、縦横比のまま縮める。画素の数より大きくは広げない
    static func fit(_ pixels: CGSize, width: CGFloat, cap: CGFloat = cap) -> CGSize {
        guard pixels.width > 0, pixels.height > 0, width > 0 else { return .zero }
        let scale = min(1, width / pixels.width, cap / pixels.height)
        return CGSize(width: pixels.width * scale, height: pixels.height * scale)
    }
}
