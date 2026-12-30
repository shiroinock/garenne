import CoreGraphics

/// カードを左に払っている長さ。動かしてよいかは、画面の状態だけで決める(指の速さや、触っていた長さでは決めない)
struct Swipe: Equatable {
    /// 画面の状態
    struct Now: Equatable {
        /// 文を選んでいる(選んだ範囲がある)
        var picking = false
        /// 文で答える欄が開いている
        var writing = false
        /// 横に長いコードを送っている
        var sideways = false
        /// 質問が入れ替わっている途中
        var moving = false
    }

    /// 左が負
    var pull = 0.0
    /// 文を選んでいるあいだに動いた指の、触り始めた場所
    private var held: CGPoint?

    /// 指が動いた。カードを払っているところか
    mutating func moved(from start: CGPoint, by d: CGSize, _ now: Now) -> Bool {
        // 選ぶのを始めた指と、つまみを動かしている指では、選んだところが途中で外れても、離すまで動かさない
        if now.picking {
            held = start
            pull = 0
        }
        if now != Now() || held == start { return false }
        guard pull < 0 || (d.width < 0 && abs(d.width) > abs(d.height) * 2) else { return false }
        pull = min(0, d.width)
        return true
    }

    mutating func lifted() { held = nil }
}
