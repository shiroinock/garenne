/// ツールバーの幅の割り当て。入りきらないと macOS は項目ごと隠すので、先に決める。
/// 優先するのは、スマホから操作していることの印・タスクの進み具合・skill のボタンの文、の順
public struct ToolbarRoom: Equatable, Sendable {
    public enum Skill: Sendable { case none, icon, text }

    /// タスクの進み具合を、ツールバーの空きに置けるウィンドウの幅(これより狭ければ、ペインの上に1行取る)
    public static let wide = 1020.0
    /// 左右のもの(ウィンドウのボタンとワークスペース・右の印)に残す幅
    static let others = 710.0
    public static let operating = 260.0
    static let skillIcon = 44.0, skillText = 210.0

    /// タスクの進み具合を、ツールバーに置くか(行を取るかを決めるので、ほかのものが出ても変えない)
    public let taskInBar: Bool
    public let taskWidth: Double
    /// 操作中の印をツールバーに置くか。置けなければ、ペインの上に重ねる
    public let operatingInBar: Bool
    public let skill: Skill

    /// `task` はタスクのペインを見ているか、`operating` はスマホから操作しているか、`skill` は skill のボタンを出すか
    public init(width: Double, task: Bool, operating: Bool, skill: Bool) {
        taskInBar = width >= Self.wide
        let middle = task && taskInBar ? Self.wide - Self.others : 0
        let icon = skill ? Self.skillIcon : 0
        // 進み具合は、アイコンの分だけ縮めてよい
        operatingInBar = width >= Self.others + Self.operating + max(middle, icon)
        let mark = operating && operatingInBar ? Self.operating : 0
        self.skill = !skill ? .none : width >= Self.others + mark + middle + Self.skillText ? .text : .icon
        taskWidth = width - Self.others - mark - (self.skill == .text ? Self.skillText : icon)
    }
}
