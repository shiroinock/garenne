import CoreGraphics
import Testing

@testable import GarenneKit

@Suite struct PictureSizeTests {
    @Test func a_picture_fills_the_width() {
        let s = PictureSize.fit(CGSize(width: 2384, height: 1464), width: 370)
        #expect(abs(s.width - 370) < 0.01 && abs(s.height - 370 * 1464 / 2384) < 0.01)
        #expect(PictureSize.fit(CGSize(width: 64, height: 32), width: 370) == CGSize(width: 64, height: 32))
    }

    @Test func only_a_tall_picture_is_capped() {
        let s = PictureSize.fit(CGSize(width: 562, height: 1500), width: 370)
        #expect(abs(s.height - 480) < 0.01 && abs(s.width - 480 * 562 / 1500) < 0.01)
        #expect(PictureSize.fit(CGSize(width: 562, height: 600), width: 370).width == 370)
    }

    @Test func an_unbounded_or_empty_size_does_not_break() {
        #expect(PictureSize.fit(CGSize(width: 100, height: 100), width: .infinity) == CGSize(width: 100, height: 100))
        #expect(PictureSize.fit(.zero, width: 370) == .zero)
        #expect(PictureSize.fit(CGSize(width: 100, height: 100), width: 0) == .zero)
    }
}
