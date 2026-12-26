import AppKit

// ターミナルに出たファイルへのリンク(⌘クリック)を、ビューワーで開く場所に直す。Ghostty が見つけた文字の並び(`パス:行` など)か、
// OSC 8 の file:// を受ける。

/// ブラウザやメールで開くリンク
enum WebLink {
    /// 既定のアプリで開いてよい URL か。ターミナルの中身は信用しないので、http・https・mailto だけ(ほかの scheme は、アプリを
    /// 立ち上げて操作できるものがある)
    static func url(_ s: String) -> URL? {
        guard let url = URL(string: encoded(s)), let scheme = url.scheme?.lowercased() else { return nil }
        // 改行などの制御文字と、ゼロ幅・向きを変える文字は、見た目と行き先を違えられるので断る
        guard !s.unicodeScalars.contains(where: { [.control, .format, .lineSeparator, .paragraphSeparator].contains($0.properties.generalCategory) })
        else { return nil }
        switch scheme {
        case "http", "https": return url.host?.isEmpty == false ? url : nil
        case "mailto": return url
        default: return nil
        }
    }

    /// 日本語などの URL に書けない文字だけを `%XX` に直す。`URL(string:)` に任せると、同じ部分にもとからある `%20` まで `%2520` に
    /// 直され、別のページになる。ホストは、`URL(string:)` が国際化ドメイン名として直すので触らない
    private static func encoded(_ s: String) -> String {
        guard let head = s.range(of: "^[A-Za-z][A-Za-z0-9+.-]*:(//[^/?#]*)?", options: .regularExpression) else { return s }
        let rest = Array(s[head.upperBound...].utf8)
        var out = String(s[head]), hash = false
        for (i, b) in rest.enumerated() {
            let c = Character(UnicodeScalar(b))
            let keep = switch c {
            case "%": i + 2 < rest.count && rest[i + 1...i + 2].allSatisfy { Character(UnicodeScalar($0)).isHexDigit && $0 < 0x80 }
            case "#": !hash
            default: b < 0x80 && (c.isLetter || c.isNumber || "-._~:/?@!$&'()*+,;=".contains(c))
            }
            if c == "#" { hash = true }
            out += keep ? String(c) : String(format: "%%%02X", b)
        }
        return out
    }

    /// 開き方(試しの手順では、実際には開かずに記録する)
    @MainActor static var open: (URL) -> Void = { NSWorkspace.shared.open($0) }
}

struct FileLink: Equatable {
    var path: String
    /// 1 から数えた行
    var line: Int?

    /// ファイルへのリンクとして扱うか(http などの URL は扱わない)。`osc8` は、OSC 8 のリンクか(そこには URL しか書けないので、
    /// `scheme:` の形はどれも URL とみる。文字から拾ったものは `パス:12` と見分けるため、決まった scheme だけ)
    static func isFile(_ s: String, osc8: Bool = false) -> Bool {
        if s.lowercased().hasPrefix("file:") { return true }
        // `パス:12` を URL の scheme と取り違えないように、Ghostty が拾う scheme だけを外す
        let schemes = ["http://", "https://", "mailto:", "ftp://", "ssh:", "git://", "tel:", "magnet:", "ipfs://", "ipns://",
                       "gemini://", "gopher://", "news:"]
        let lower = s.lowercased()
        if schemes.contains(where: lower.hasPrefix) { return false }
        if osc8, s.range(of: "^[A-Za-z][A-Za-z0-9+.-]*:(?![0-9])", options: .regularExpression) != nil { return false }
        return s.range(of: "^[A-Za-z][A-Za-z0-9+.-]*://", options: .regularExpression) == nil
    }

    /// あるファイルかフォルダを探す。`folder` は、リンクの出ていたペインの作業フォルダ。見つからなければ nil
    /// (ファイルの様子を見るので、主スレッドの外で呼ぶ)
    static func resolve(_ link: String, in folder: String) -> FileLink? {
        var text = link, anchor: Int?
        if link.lowercased().hasPrefix("file:") {
            guard let url = URL(string: link), url.isFileURL, !url.path.isEmpty, isHere(url.host) else { return nil }
            text = url.path
            anchor = url.fragment.flatMap(line(ofAnchor:))
        }
        // そのままの名前のものがあれば、それを先に(名前に `:` や空白を含むファイルもあるので)。無ければ、後ろの行を外し、
        // それでも無ければ、空白のところまで縮めていく(Ghostty は、後ろに続く文まで拾うことがある)
        var rest = text
        while !rest.isEmpty {
            // 縮めたものは、ファイルだけを受ける(名前に空白のあるファイルが無くなっていたとき、頭の同じフォルダを開かないように)
            let ok = { (p: String) in rest == text || !isFolder(p) }
            if let p = find(rest, in: folder), ok(p) { return FileLink(path: p, line: anchor) }
            let (name, n) = splitLine(rest)
            if name != rest, let p = find(name, in: folder), ok(p) { return FileLink(path: p, line: n ?? anchor) }
            // file:// は場所がはっきりしているので、縮めない
            guard text == link, let space = rest.lastIndex(of: " ") else { break }
            rest = String(rest[..<space])
        }
        // `grep -n` の `パス:行:本文` は、本文の頭まで拾われるので、最初の `:行:` で分ける
        if let r = text.range(of: ":[0-9]+:", options: .regularExpression), let p = find(String(text[..<r.lowerBound]), in: folder) {
            return FileLink(path: p, line: line(ofAnchor: String(text[r])))
        }
        return nil
    }

    /// file:// のホストが、この Mac か(ssh の先のプログラムが出したリンクで、手元の同じ場所のファイルを開かないように)
    private static func isHere(_ host: String?) -> Bool {
        guard let host = host?.lowercased(), !host.isEmpty, host != "localhost" else { return true }
        var buf = [CChar](repeating: 0, count: 256)
        guard gethostname(&buf, buf.count) == 0 else { return false }
        let mine = String(cString: buf).lowercased()
        return host == mine || host == mine.split(separator: ".").first.map(String.init) || host == ProcessInfo.processInfo.hostName.lowercased()
    }

    /// 後ろの `:行`・`:行:桁`・`:行-行`・`#L行` を分ける。文の終わりの記号も外す
    static func splitLine(_ s: String) -> (String, Int?) {
        let trimmed = s.replacingOccurrences(of: "[:.,;]+$", with: "", options: .regularExpression)
        guard let r = trimmed.range(of: "(:[0-9]+([:-][0-9]+)*|#L[0-9]+(-L?[0-9]+)?)$", options: .regularExpression) else {
            return (trimmed, nil)
        }
        return (String(trimmed[..<r.lowerBound]), line(ofAnchor: String(trimmed[r])))
    }

    /// `:12:3`・`#L12-L20`・`L12` の、最初の数
    private static func line(ofAnchor s: String) -> Int? {
        let digits = s.drop { ":#L".contains($0) }.prefix { $0.isASCII && $0.isNumber }
        return Int(digits).flatMap { $0 > 0 ? $0 : nil }
    }

    /// 相対の場所は、作業フォルダから、リポジトリの根(`.git` のあるところ)まで、上へたどって探す(サブフォルダにいるときに、
    /// 根からの場所で出ることが多いので)。`git diff` の頭の `a/`・`b/` は、外しても探す
    private static func find(_ name: String, in folder: String) -> String? {
        guard !name.isEmpty else { return nil }
        let fm = FileManager.default
        let name = (name as NSString).expandingTildeInPath
        if name.hasPrefix("/") { return fm.fileExists(atPath: name) ? folded(name) : nil }
        var names = [name]
        if name.hasPrefix("a/") || name.hasPrefix("b/") { names.append(String(name.dropFirst(2))) }
        for n in names where !n.isEmpty {
            var dir = folder
            while true {
                let full = (dir as NSString).appendingPathComponent(n)
                if fm.fileExists(atPath: full) { return folded(full) }
                // `../` は、作業フォルダから見たものなので、上へはたどらない
                if n.hasPrefix("../") { break }
                // リポジトリの外までは探さない(リポジトリでなければ、作業フォルダだけ)
                let parent = (dir as NSString).deletingLastPathComponent
                if fm.fileExists(atPath: (dir as NSString).appendingPathComponent(".git")) || parent == dir || !inRepository(folder) { break }
                dir = parent
            }
        }
        return nil
    }

    /// `.` と `..` を畳む(standardizingPath は `/private` も外すので、作業フォルダの中かを比べられなくなる)
    private static func folded(_ path: String) -> String {
        var out: [Substring] = []
        for c in path.split(separator: "/") where c != "." {
            if c == ".." { _ = out.popLast() } else { out.append(c) }
        }
        let short = "/" + out.joined(separator: "/")
        // フォルダへのリンクのあとの `..` は、文字で畳むと別の場所を指すことがある。そのときは畳まない
        func real(_ p: String) -> String? {
            guard let r = realpath(p, nil) else { return nil }
            defer { free(r) }
            return String(cString: r)
        }
        return real(short) == real(path) ? short : real(path) ?? path
    }

    private static func isFolder(_ path: String) -> Bool {
        var d: ObjCBool = false
        return FileManager.default.fileExists(atPath: path, isDirectory: &d) && d.boolValue
    }

    private static func inRepository(_ folder: String) -> Bool {
        var dir = folder
        while !FileManager.default.fileExists(atPath: (dir as NSString).appendingPathComponent(".git")) {
            let parent = (dir as NSString).deletingLastPathComponent
            if parent == dir { return false }
            dir = parent
        }
        return true
    }
}
