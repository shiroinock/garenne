import Foundation
import SwiftTerm
import Testing

private final class Nobody: TerminalDelegate {
    func send(source _: Terminal, data _: ArraySlice<UInt8>) {}
}

/// 文字の幅が、Mac の側(libghostty-vt)と同じか。違うと、折り返しと枠の線がずれる。
/// 表は `crates/garenne-vt/tests/widths.txt`(Mac の側の試験が、本物の解析器と合うことを見ている)
@Test func widthsAreTheSameAsOnTheMac() throws {
    let root = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../..").standardized
    let table = try String(contentsOf: root.appending(path: "crates/garenne-vt/tests/widths.txt"), encoding: .utf8)
    var wrong: [String] = [], seen = 0
    for l in table.split(separator: "\n") where !l.hasPrefix("#") {
        let parts = l.split(separator: "\t", maxSplits: 1)
        let want = try #require(Int(parts[0])), text = String(parts[1])
        let nobody = Nobody()
        let t = Terminal(delegate: nobody, options: TerminalOptions(cols: 60, rows: 3))
        // アプリと同じく、まとめて1つの幅で数える形にしてから流す
        t.feed(text: "\u{1b}[?2027h" + text)
        let got = t.getCursorLocation().x
        seen += 1
        if got != want { wrong.append("\(text)(\(text.unicodeScalars.map { String($0.value, radix: 16) }.joined(separator: " "))):Mac \(want)、iPhone \(got)") }
    }
    #expect(seen > 40 && wrong.isEmpty, "\(wrong.joined(separator: "\n"))")
}
