import AppKit
import SwiftUI
import UniformTypeIdentifiers

// 画像を選んで、引用と同じキー(⌘⇧C)でエージェントの入力欄に入れる。質問の説明・知らせ・看板に並ぶ画像で使う(ビューワーで開いて
// いる画像は、選ばなくても、そのまま入る)。渡すのはファイルの場所で、Claude Code も Codex も、貼られた場所を画像として読む
// (2026-12-30 に、本物の両方で、空白と日本語の入った場所を2枚続けて貼って確かめた)。

/// 画像について見せる言葉
enum PickText {
    static let put = "プロンプトに入れる", open = "ビューワーで開く"
    static let help = "押すと選び、⌘⇧C でプロンプトに入れる。⌘ を押しながら押すと、続けて選べる。ダブルクリックで、ビューワーで開く"
    static func unreadable(_ name: String) -> String { "画像を読めない(\(name))" }
}

/// 選んでいる画像
@MainActor
final class PicturePick: ObservableObject {
    static let shared = PicturePick()

    struct Item: Equatable {
        /// 並べているところ(同じ画像が、ほかのところにもあることがある)
        let group: UUID
        let path: String
    }

    /// 選んだ順
    @Published private(set) var items: [Item] = []
    /// 画像を選んだときに、もう選んであった文(そのあとに選んだ文だけを、画像と一緒に入れる)
    private(set) var before: String?
    /// 画像を選んだときに、キーを受けていたビューワーが出していた画像
    private(set) var viewed: String?

    /// 押した。⌘ か ⇧ を押していれば、足すか外す
    func press(_ i: Item, adding: Bool = !NSEvent.modifierFlags.isDisjoint(with: [.command, .shift])) {
        (before, viewed) = (Quote.shared.selectedText, Quote.shared.viewedImage)
        if !adding { items = [i] } else if let at = items.firstIndex(of: i) { items.remove(at: at) } else { items.append(i) }
    }

    /// 並べていたところが消えた(見えないものを入れないように)
    func forget(_ group: UUID) { if items.contains(where: { $0.group == group }) { items.removeAll { $0.group == group } } }

    /// 入れ終えたものを外す。残りがあれば、一緒に入れた文は、もう一度は入れない
    func used(_ path: String) {
        items.removeAll { $0.path == path }
        before = Quote.shared.selectedText
    }

    func clear() { if !items.isEmpty { items = [] } }
}

/// 選べる画像。`path` が無ければ(まだ読めていないか、動画)、押すと開く
struct Pickable: ViewModifier {
    let group: UUID
    let path: String?
    let open: () -> Void
    @ObservedObject private var pick = PicturePick.shared

    func body(content: Content) -> some View {
        let item = path.map { PicturePick.Item(group: group, path: $0) }, on = item.map(pick.items.contains) ?? false
        // ボタンにする(窓が手前に無くても、1回のクリックで効くように)
        Button {
            if let item, NSApp.currentEvent.map({ $0.type == .leftMouseUp && $0.clickCount == 2 }) != true { pick.press(item) } else {
                // 開くために押した分は、選んだことにしない
                pick.clear()
                open()
            }
        } label: {
            content
                .contentShape(Rectangle())
                .overlay { if on { RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(.tint, lineWidth: 3).padding(-3).allowsHitTesting(false) } }
        }
            .buttonStyle(.plain)
            .contextMenu {
                if let item {
                    // 選んでいるものの上で押したら、選んでいる全部
                    Button(PickText.put) { Quote.shared.run(images: on ? pick.items.map(\.path) : [item.path]) }
                }
                Button(PickText.open, action: open)
            }
            .accessibilityAddTraits(on ? .isSelected : [])
            .accessibilityAction(named: PickText.open, open)
    }
}

/// 画像を、エージェントが読める形のファイルにする
enum PictureFile {
    /// Claude Code と Codex が、そのまま画像として読むもの
    private static let known: Set<String> = ["png", "jpg", "jpeg", "gif", "webp"]

    /// 渡すファイルの場所。そのまま読めない形(HEIC・TIFF など)は PNG にし、名前に制御文字などがあるものは写して、一時の置き場に
    /// 書く。SVG は文字なので、場所のまま渡す。読めなければ nil(主スレッドの外で呼ぶ)
    static func ready(_ path: String) -> String? {
        let from = URL(fileURLWithPath: path).resolvingSymlinksInPath(), kind = from.pathExtension.lowercased()
        guard (try? from.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile ?? false,
              FileManager.default.isReadableFile(atPath: from.path) else { return nil }
        let asIs = known.contains(kind) || kind == "svg"
        if asIs, !TerminalNSView.hasControl(from.path) { return from.path }
        guard let dir = TerminalNSView.dropDir() else { return nil }
        if asIs {
            let to = dir.appendingPathComponent("image.\(kind)")
            return (try? FileManager.default.copyItem(at: from, to: to)) != nil ? to.path : nil
        }
        let to = dir.appendingPathComponent("image.png")
        guard let image = Picture.thumbnail(from.path, side: 4096),
              let out = CGImageDestinationCreateWithURL(to as CFURL, UTType.png.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(out, image, nil)
        return CGImageDestinationFinalize(out) ? to.path : nil
    }
}
