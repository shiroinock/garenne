import SwiftUI

/// 窓の幅(まだ分からなければ 0)
@MainActor
final class WindowWidth: ObservableObject {
    static let shared = WindowWidth()
    @Published var value: CGFloat = 0
}

/// 窓に重ねる画面
@MainActor
enum Overlays {
    /// ペインを見せるとき:看板と答えるモードは、隠さないように閉じる
    /// `link` は、ファイルを開くとき(答えるモードは、ファイルが見つかってから Workspace.openLink が閉じる)
    static func yield(link: Bool = false) {
        KanbanState.shared.close()
        SlidesState.shared.close()
        if !link { AnswerState.shared.close() }
    }
}
