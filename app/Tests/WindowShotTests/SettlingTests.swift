#if DEBUG
import Testing
import WindowShot

struct SettlingTests {
    /// 2026-12-31 に、速い Mac と遅い Mac で撮った、同じ動き
    @Test func aSlowerMacOnlyLandsLater() throws {
        let fast = try #require(Settling.look([(8, 94.9), (156, 60), (221, 11.79), (272, 6.03), (311, 0.5), (321, 0.07), (503, 0), (1149, 0)]))
        #expect(fast.landed == 311 && fast.left < 1)
        let slow = try #require(Settling.look([(17, 94.92), (223, 80.96), (279, 47.58), (328, 17.01), (362, 7.65), (424, 2.6), (444, 0.07), (661, 0), (1133, 0)]))
        #expect(slow.landed == 444 && slow.left < 1)
    }

    /// 重なる前に差が戻るのは、動きの途中
    @Test func aWobbleOnTheWayIsNotCounted() throws {
        let f = try #require(Settling.look([(20, 60), (150, 40), (200, 53), (268, 0.4), (900, 0)]))
        #expect(f.landed == 268 && f.left < 1)
    }

    /// 重なったあとに、もう一度変わる(ちらつき)
    @Test func aFlickerAfterItLandedIsSeen() throws {
        let f = try #require(Settling.look([(20, 90), (200, 5), (300, 0.1), (380, 9), (420, 0.1), (900, 0)]))
        #expect(f.landed == 300 && f.left == 9)
    }

    @Test func neverLandingIsNil() {
        #expect(Settling.look([(20, 90), (900, 3)]) == nil)
        #expect(Settling.look([]) == nil)
    }
}
#endif
