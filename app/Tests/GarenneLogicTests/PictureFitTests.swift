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

    /// 読める幅を保てる枚数だけ、横に並べる
    @Test func pictures_in_a_row_stay_readable() {
        #expect(PictureFit.columns(2, width: 1100) == 2)
        #expect(PictureFit.columns(5, width: 1100) == 3)
        #expect(PictureFit.columns(2, width: 648) == 2)
        #expect(PictureFit.columns(2, width: 647) == 1)
        #expect(PictureFit.columns(3, width: 200) == 1)
    }

    /// 見比べる画像は、大きさが違っても同じ率で縮める
    @Test func compared_pictures_are_scaled_alike() {
        let all = [CGSize(width: 1600, height: 1000), CGSize(width: 800, height: 1200)]
        let sizes = all.map { p in
            NSHostingController(rootView: FittedPicture(pixels: p, cap: 300, around: PictureFit.around(all)) { Color.red })
                .sizeThatFits(in: CGSize(width: 500, height: 10_000))
        }
        #expect(abs(sizes[0].width / 1600 - sizes[1].width / 800) < 0.002, "\(sizes)")
        #expect(sizes[1].height <= 301 && sizes[0].width <= 501)
    }

    /// 2枚は並び、入らなければ下に続く
    @Test func a_grid_wraps_when_it_is_narrow() {
        func height(_ width: CGFloat) -> CGFloat {
            let grid = PictureGrid { ForEach(0..<2, id: \.self) { _ in Color.red.frame(height: 100) } }
            return NSHostingController(rootView: grid).sizeThatFits(in: CGSize(width: width, height: 10_000)).height
        }
        #expect(height(800) == 100)
        #expect(height(400) == 208)
        // SwiftUI は、広げられる幅を知るために、無限の幅や 0 でも聞く
        #expect(height(.infinity) == 100)
        #expect(height(0) == 208)
    }
}
