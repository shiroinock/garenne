/// 背景の文を、出し方ごとに分けたもの
enum Block: Equatable {
    /// 質問の題(`split` は作らない)
    case title(String)
    case heading(String)
    case line(String)
    /// 箇条書き(印と中身)
    case item(String, String)
    /// コードの囲みと表(折り返さずに、等幅で出す)
    case code(String)
    case image(ImageShown)

    static func split(_ text: String, images: [ImageShown]) -> [Block] {
        var out: [Block] = [], code: [String] = [], fenced = false
        var left = images
        func close() {
            if !code.isEmpty { out.append(.code(code.joined(separator: "\n"))) }
            code = []
        }
        for raw in text.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = String(raw), t = line.trimmingPrefix { $0 == " " || $0 == "\t" }
            if t.hasPrefix("```") {
                close()
                fenced.toggle()
                continue
            }
            let row = t.hasPrefix("|")
            if fenced || row {
                // 表の見出しの下の線は、字としては要らない
                if fenced || !t.allSatisfy({ "|-: ".contains($0) }) { code.append(line) }
            } else {
                close()
                if t.hasPrefix("#"), let gap = t.firstIndex(where: { $0 != "#" }), t[gap] == " " {
                    out.append(.heading(String(t[gap...].dropFirst())))
                } else if t.hasPrefix("- ") || t.hasPrefix("* ") {
                    out.append(.item("•", String(t.dropFirst(2))))
                } else if !t.isEmpty, !isOnly(t, images) {
                    out.append(.line(line))
                }
            }
            // 書いてあった行の下に1回だけ出す
            let here = left.filter { line.contains($0.text) }
            if !here.isEmpty {
                if !fenced { close() }
                out += here.map(Block.image)
                left.removeAll { i in here.contains { $0.key == i.key } }
            }
        }
        close()
        return out + left.map(Block.image)
    }

    /// 続いている文を、またいで選べるようにまとめる。コードの囲みと画像は、1つずつ
    static func parts(_ blocks: [Block]) -> [[Block]] {
        var out: [[Block]] = []
        for b in blocks {
            if b.isText, let last = out.last, last[0].isText { out[out.count - 1].append(b) } else { out.append([b]) }
        }
        return out
    }

    private var isText: Bool {
        switch self {
        case .title, .heading, .line, .item: true
        case .code, .image: false
        }
    }

    /// 画像の場所だけの行(文としては出さない)
    private static func isOnly(_ t: Substring, _ images: [ImageShown]) -> Bool {
        images.contains { t == $0.text || (t.hasPrefix("![") && t.hasSuffix("](\($0.text))")) }
    }
}
