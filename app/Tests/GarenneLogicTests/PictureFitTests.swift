import AppKit
import GarenneLogic
import SwiftUI
import Testing

/// 質問の画面の画像を、読める大きさで出す
@MainActor
struct PictureFitTests {
    /// 横幅 `width` のところに置いたときの、実際の大きさ
    private func laid(_ pixels: CGSize, width: CGFloat, cap: CGFloat) -> CGSize {
        let view = FittedPicture(pixels: pixels, cap: cap) { Color.red }
        return NSHostingController(rootView: view).sizeThatFits(in: CGSize(width: width, height: 10_000))
    }

    /// ウィンドウ全体を撮った画像(2384x1464)が、横幅いっぱいに、縦横比のまま出る
    @Test func a_single_picture_fills_the_width() {
        let s = laid(CGSize(width: 2384, height: 1464), width: 800, cap: 600)
        #expect(abs(s.width - 800) < 1)
        #expect(abs(s.height - 800 * 1464 / 2384) < 1)
        // 小さい画像は、画素の数より大きくしない
        #expect(laid(CGSize(width: 64, height: 32), width: 800, cap: 600) == CGSize(width: 64, height: 32))
    }

    /// 横幅に合わせた高さが上限を超える画像だけを縮める
    @Test func a_tall_picture_is_capped_not_the_wide_one() {
        let tall = laid(CGSize(width: 1200, height: 2600), width: 800, cap: 500)
        #expect(abs(tall.height - 500) < 1)
        #expect(abs(tall.width - 500 * 1200 / 2600) < 1)
        let wide = laid(CGSize(width: 2400, height: 600), width: 800, cap: 500)
        #expect(abs(wide.width - 800) < 1 && abs(wide.height - 200) < 1)
    }
}
