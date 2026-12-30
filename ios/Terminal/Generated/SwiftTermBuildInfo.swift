// SwiftTerm の build plugin(Sources/SwiftTermBuildInfoGenerator)が、組み立てのたびに git から書き出すものの代わり。
// 元:https://github.com/migueldeicaza/SwiftTerm の 2ac12e98beadedc67cd56e622285a38f369075b8(v1.99.6)。
// 作り方:同じ名前と型を、手で書いた。版を上げるとき(scripts/swiftterm.sh)に、合わせて替える。

public enum SwiftTermBuildInfo {
    public static let branch: String? = nil
    public static let tag: String? = "v1.99.6"
    public static let commit: String? = "2ac12e98beadedc67cd56e622285a38f369075b8"
    public static let hasUncommittedChanges: Bool? = false
    public static let version = "v1.99.6"
}
