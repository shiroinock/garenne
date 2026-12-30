import AppKit
import SwiftUI

/// 隠しておく中身の入れ物(試しで、隠れているかを見る)
protocol TuckedHost: NSView {}

/// 捨てずに隠しておく中身。隠れているあいだは、AppKit の隠れた部品にする。透かすだけだと、下のターミナルへ引いてきたものを
/// 受けてしまい、Tab でも選べてしまう。環境(`@Environment`)は引き継がないので、要るものは中で付ける
struct Tucked<Content: View>: NSViewRepresentable {
    let shown: Bool
    /// 隠すまでの間(消えていく動きを見せきる)
    var linger = 0.0
    /// 中身を入れ替えない(同じ中身でも、入れると組み直しになるので)
    var frozen = false
    @ViewBuilder let content: Content

    func makeNSView(context: Context) -> Host {
        let v = Host(rootView: content)
        // 大きさは外が決める。中の並びから決め直させない
        v.sizingOptions = []
        v.safeAreaRegions = []
        v.isHidden = !shown
        return v
    }

    func updateNSView(_ v: Host, context: Context) {
        v.show(shown, linger)
        if !frozen { v.rootView = content }
    }

    final class Host: NSHostingView<Content>, TuckedHost {
        private var hiding: Task<Void, Never>?

        required init(rootView: Content) { super.init(rootView: rootView) }
        @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

        func show(_ on: Bool, _ linger: Double) {
            if on || linger == 0 {
                hiding?.cancel()
                hiding = nil
                if isHidden == on { isHidden = !on }
            } else if !isHidden, hiding == nil {
                hiding = Task { [weak self] in
                    try? await Task.sleep(for: .seconds(linger))
                    // 待つあいだに、また出していたら隠さない
                    guard !Task.isCancelled, let self else { return }
                    isHidden = true
                    hiding = nil
                }
            }
        }
    }
}
