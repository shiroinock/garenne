#if DEBUG
import Testing
import WindowShot

struct SettlingTests {
    /// 2026-12-31 に、速い Mac と遅い Mac で撮った、同じ動き
    @Test func aSlowerMacOnlyLandsLater() throws {
        let fast = try #require(Settling([(8, 94.9), (156, 94.9), (196, 40), (221, 11.79), (259, 6.13), (272, 6.03), (288, 3.2), (311, 0.5), (321, 0.07), (503, 0), (1149, 0)]))
        #expect(fast.landed == 311 && fast.isClean)
        let slow = try #require(Settling([(17, 94.92), (158, 94.89), (223, 80.96), (250, 68.5), (279, 47.58), (306, 17.01), (328, 17.01), (362, 7.65), (393, 6.13), (424, 2.6), (444, 0.07), (661, 0), (1133, 0)]))
        #expect(slow.landed == 444 && slow.stuck == 56 && slow.isClean)
    }

    /// 重なる前に差が戻るのは、動きの途中
    @Test func aWobbleOnTheWayIsNotCounted() throws {
        let f = try #require(Settling([(20, 60), (100, 40), (150, 53), (200, 20), (268, 0.4), (900, 0)]))
        #expect(f.landed == 268 && f.isClean)
    }

    /// 重なったあとに、もう一度変わって戻る(ちらつき)
    @Test func aFlickerAfterItLandedIsSeen() throws {
        let f = try #require(Settling([(20, 90), (200, 5), (260, 0.1), (380, 9), (420, 0.1), (900, 0)]))
        #expect(f.landed == 260 && f.left == 9 && !f.isClean)
    }

    /// ずれた所で止まり、あとで終わりの絵に替わる(止まっているあいだのコマは、届くことも、届かないこともある)
    @Test(arguments: [[(311, 6.0), (330, 6), (640, 6)], [(311, 6)]] as [[(ms: Int, diff: Double)]])
    func aLateSwapIsSeen(_ still: [(ms: Int, diff: Double)]) throws {
        let f = try #require(Settling([(8, 94), (200, 50), (250, 20)] + still + [(650, 0), (1100, 0)]))
        #expect(f.landed == 650 && f.stuck == 339 && !f.isClean)
    }

    /// 動かしたとたんに、ずれた絵になり、あとで替わる
    @Test func aWrongPictureFromTheStartIsSeen() throws {
        let f = try #require(Settling([(16, 6), (330, 6), (640, 6), (650, 0), (1100, 0)], before: 94))
        #expect(f.stuck == 634 && !f.isClean)
    }

    /// 出力が流れ続けていても、止まっているのは止まっていると数える
    @Test func outputThatKeepsFlowingDoesNotHideAPause() throws {
        let flowing = stride(from: 300, through: 630, by: 30).map { (ms: $0, diff: $0 % 60 == 0 ? 5.7 : 6.3) }
        let f = try #require(Settling([(8, 94), (200, 50)] + flowing + [(650, 0.3), (1100, 0.2)]))
        #expect(f.stuck == 350 && !f.isClean)
    }

    @Test func neverLandingIsNil() {
        #expect(Settling([(20, 90), (900, 3)]) == nil)
        #expect(Settling([]) == nil)
    }
}
#endif
