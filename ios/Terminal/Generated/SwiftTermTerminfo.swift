// SwiftTerm の build plugin(Sources/SwiftTermBuildInfoGenerator)が、swifterm-terminfo から書き出す表の代わり。
// 元:https://github.com/migueldeicaza/SwiftTerm の 2ac12e98beadedc67cd56e622285a38f369075b8(v1.99.6)。
// 作り方:同じ名前と型で、空にした(ソースの EmbeddedSupport.swift と同じ)。中のプログラムは Mac の端末に合わせて立っているので、
// 端末の機能の問い合わせ(XTGETTCAP)に、この部品の値では答えない。

enum SwiftTermTerminfo {
    static let xtgettcapReplies: [String: String] = [:]
}
