import SwiftUI

// 報告や質問の本文と、その時刻の見せ方

enum ShortTime {
    /// 今日なら時刻だけ、ほかは日付も
    static func text(_ ms: UInt64) -> String {
        let d = Date(timeIntervalSince1970: Double(ms) / 1000)
        return Calendar.current.isDateInToday(d) ? d.formatted(date: .omitted, time: .shortened)
            : d.formatted(.dateTime.month().day().hour().minute())
    }
}

/// 本文。見やすく直すのは1度だけにする(一覧は、何かが届くたびに描き直すので)
struct NoticeBody: View {
    let text: String
    let cwd: String?
    /// たたんでいるときだけ渡す。押すと全部を出す
    var expand: (() -> Void)?
    /// たたんでいるときの行数
    var lines = 6
    @State private var made: AttributedString?
    /// 本文の画像(読めたものがあるときだけ)。たたんでいるあいだは出さない
    @State private var pictured: PicturedText?
    /// 画像を読み終えた
    @State private var looked = false

    var body: some View {
        let shown = Text(made ?? AttributedString(text))
        Group {
            // 選べる文字は、押すと行数の限りを無視して全部を描き、下のボタンに重なる。たたんでいるあいだは選べないようにする
            if let expand {
                shown.lineLimit(lines).contentShape(Rectangle()).onTapGesture(perform: expand).help("押すと全部を出す")
            } else if let pictured {
                PicturedBody(text: pictured, cwd: cwd)
            } else {
                shown.textSelection(.enabled)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .onAppear {
            if made == nil { made = NoticeText.make(text, cwd: cwd) }
            if expand == nil, pictured == nil { pictured = PicturedText.draft(text) }
        }
        // サイドバーが滑り込む動きに乗せない(前の文と重なって見えるので)
        .animation(nil, value: made)
        // 同じ質問のまま、文が書き直された
        .onChange(of: text) {
            made = NoticeText.make(text, cwd: cwd)
            (pictured, looked) = (expand == nil ? PicturedText.draft(text) : nil, false)
        }
        .task(id: [expand == nil ? "open" : "", text]) {
            guard expand == nil, !looked else { return }
            if pictured == nil { pictured = PicturedText.draft(text) }
            let t = text
            let got = await Task.detached(priority: .userInitiated) { PicturedText.make(t) }.value
            await SidebarState.shared.rest()
            if Task.isCancelled { return }
            (pictured, looked) = (got, true)
        }
    }
}

/// 知らせの本文を、読みやすい形にする。Markdown は、見出し・箇条書き・太字・コードだけを見る。`[文字](URL)` は、行き先が隠れない
/// ように、書いてあるまま出す
enum NoticeText {
    /// ファイルのリンクの scheme(この画面の中だけで使う)
    private static let scheme = "garenne-file"

    /// `names` は、場所の代わりに見せる名前(画像を並べて出したもの)
    static func make(_ body: String, cwd: String? = nil, links: Bool = true, names: [String: String] = [:]) -> AttributedString {
        var out = AttributedString()
        var code = false
        for (i, raw) in body.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).enumerated() {
            if i > 0 { out += AttributedString("\n") }
            var line = String(raw)
            if line.drop(while: \.isWhitespace).hasPrefix("```") {
                code.toggle()
                var a = AttributedString(line)
                a.foregroundColor = .secondary
                out += a
                continue
            }
            if code {
                out += mono(line)
                continue
            }
            var heading = false
            if let r = line.range(of: "^#{1,6} +", options: .regularExpression) {
                line.removeSubrange(r)
                heading = true
            } else if let r = line.range(of: "^\\s*[-*+] +", options: .regularExpression) {
                let indent = line[r].prefix { $0.isWhitespace }
                line.replaceSubrange(r, with: indent + "• ")
            }
            var a = inline(line)
            if heading { a.font = .body.bold() }
            out += a
        }
        if links { link(&out, cwd: cwd, names: names) }
        return out
    }

    private static func mono(_ s: String) -> AttributedString {
        var a = AttributedString(s)
        a.font = .body.monospaced()
        return a
    }

    private static let marks = try! NSRegularExpression(pattern: "\\*\\*([^*\n]+)\\*\\*|`([^`\n]+)`")

    private static func inline(_ line: String) -> AttributedString {
        let s = line as NSString
        var out = AttributedString(), at = 0
        for m in marks.matches(in: line, range: NSRange(location: 0, length: s.length)) {
            out += AttributedString(s.substring(with: NSRange(location: at, length: m.range.location - at)))
            if m.range(at: 1).location != NSNotFound {
                var b = AttributedString(s.substring(with: m.range(at: 1)))
                b.font = .body.bold()
                out += b
            } else {
                out += mono(s.substring(with: m.range(at: 2)))
            }
            at = m.range.upperBound
        }
        return out + AttributedString(s.substring(from: at))
    }

    /// URL か、ファイルの場所。場所は、絶対のもの・`~/`・`./`・`../` か、拡張子のある相対のもの(`owner/repo` や `/clear` を
    /// 場所と取り違えないように)。日本語の文に続けて書くことが多いので、URL も場所も ASCII の範囲だけを拾う
    private static let targets = try! NSRegularExpression(pattern:
        "https?://[A-Za-z0-9._~:/?#\\[\\]@!$&'()*+,;=%-]+"
            + "|(?<![A-Za-z0-9/._~@-])(?:(?:~|\\.{1,2})/[A-Za-z0-9_.@+%/-]+|/[A-Za-z0-9_.@+%-]+/[A-Za-z0-9_.@+%/-]+"
            + "|[A-Za-z0-9_.@+-]+/(?:[A-Za-z0-9_.@+%-]+/)*[A-Za-z0-9_.@+%-]*\\.[A-Za-z][A-Za-z0-9]{0,7}(?![A-Za-z0-9_@+%/-]|\\.[A-Za-z0-9]))"
            + "(?::[0-9]+(?::[0-9]+)?|#L[0-9]+(?:-L[0-9]+)?)?")

    /// 本文のリンク(試しの手順からも読む)
    static func found(_ text: String) -> [(NSRange, String)] {
        let s = text as NSString
        return targets.matches(in: text, range: NSRange(location: 0, length: s.length)).map { m in
            var t = s.substring(with: m.range)
            // `URL(説明)` と続けて書いたものは、括弧の前までにする(`A_(b)` のような URL は残す)
            if let r = t.range(of: "(?<!_)\\(", options: .regularExpression) { t = String(t[..<r.lowerBound]) }
            // 文の終わりの記号と、開きの無い閉じ括弧は外す
            while let c = t.last, ".,;:!?'".contains(c) || (c == ")" && t.count(where: { $0 == ")" }) > t.count(where: { $0 == "(" }))
                || (c == "]" && !t.contains("[")) { t.removeLast() }
            return (NSRange(location: m.range.location, length: (t as NSString).length), t)
        }
    }

    private static func link(_ a: inout AttributedString, cwd: String?, names: [String: String]) {
        // 名前に替えると後ろがずれるので、後ろから
        for (r, t) in found(String(a.characters)).reversed() {
            guard let range = Range(r, in: a) else { continue }
            if t.hasPrefix("http") {
                a[range].link = WebLink.url(t)
            } else {
                var c = URLComponents()
                c.scheme = scheme
                c.host = ""
                c.path = "/"
                c.queryItems = [URLQueryItem(name: "p", value: t), URLQueryItem(name: "in", value: cwd)]
                a[range].link = c.url
                // 打つためのコマンドの中の場所は、書いてあるまま残す(場所だけを ` で囲んだものは替える)
                if let name = names[t], !inCommand(a, range) { a.characters.replaceSubrange(range, with: name) }
            }
        }
    }

    /// コード(` か ```)の中で、ほかの文字と並んでいるか
    private static func inCommand(_ a: AttributedString, _ r: Range<AttributedString.Index>) -> Bool {
        guard let run = a.runs[\.font].first(where: { $0.1.contains(r.lowerBound) }), run.0 == .body.monospaced() else { return false }
        return run.1 != r
    }

    /// リンクを開く。ターミナルのリンクと同じく、ファイルはビューワーで、URL は既定のアプリで
    @MainActor static func open(_ url: URL) {
        guard url.scheme == scheme else {
            if let u = WebLink.url(url.absoluteString) { WebLink.open(u) }
            return
        }
        let q = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
        guard let path = q.first(where: { $0.name == "p" })?.value else { return }
        // ビューワーは手前のペインの右に開くので、一覧に隠れないように閉じる
        SidebarState.shared.yield(link: true)
        Workspace.shared.openLink(path, in: q.first { $0.name == "in" }?.value ?? NSHomeDirectory())
    }
}
