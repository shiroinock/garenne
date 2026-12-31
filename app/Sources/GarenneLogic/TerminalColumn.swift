/// 答える画面の、右のターミナルを出しているか。答えるときは質問に集中できるように、聞き直すときだけ出す
public struct TerminalColumn: Equatable, Sendable {
    public private(set) var isOpen = false
    /// ターミナルで承認などを待っているものを選んだので、自分で出したか
    private var byItself = false

    public init() {}

    /// 人が出す。閉じていたのを出したときだけ true(聞き直した回数に数える)
    public mutating func ask() -> Bool {
        guard !isOpen else { return false }
        isOpen = true
        return true
    }

    public mutating func close() { self = TerminalColumn() }

    /// ほかのものを選んだ。`waits` は、それがターミナルで承認などを待っているものか、`wide` は、3つが並ぶ幅か。
    /// 待っているものは、見るものがターミナルなので、広ければ出す。自分で出したものは、質問に移ったら閉じる。
    /// 選んだときだけ決めるので、承認が済んだり幅が変わったりしても、選び直すまでは変わらない
    public mutating func pick(waits: Bool, wide: Bool) {
        if waits, wide {
            if !isOpen { (isOpen, byItself) = (true, true) }
        } else if byItself {
            close()
        }
    }
}
