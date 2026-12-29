import AppKit
import os
import Quartz
import UniformTypeIdentifiers

// ファイルのビューワー:フォルダのツリーと、選んだファイルの中身を1つのペインに出す(設計の文書(非公開)の「5. 画面」の「ペイン」)。
// 中身の表示は FileDisplay の形で、種類ごとに差し替える(文字は TextDisplay、画像は ImageDisplay、PDF・動画などは QuickLookDisplay)。
// 種類を足すときは、FileContent に場合を足し、ViewerView.makeDisplay で表示を作る。

/// ビューワーが見ているところ(並べ方と一緒に保つ)
struct ViewerPlace: Codable, Hashable {
    /// ツリーの根のフォルダ
    var root: String
    /// 中身を出しているファイル
    var file: String?

    /// `path` が、フォルダ `root` の中か(`root` そのものも)
    static func contains(_ root: String, _ path: String) -> Bool {
        path == root || path.hasPrefix(root == "/" ? "/" : root + "/")
    }
}

// MARK: - 中身を読む

/// 読んだファイルの中身。何で表示するかを決める
enum FileContent {
    case text(TextFile)
    case image(ImageFile)
    /// SVG。描くのは主スレッドの WebKit なので、ViewerView が ImageFile にしてから出す
    case svg(SVGSource)
    case quickLook
    /// 中身を出さずに、わけだけを出す
    case note(String)

    /// 文字として出す量の上限(これより大きいファイルは、頭だけを出す)
    static let textLimit = 5 << 20
    /// 1行の長さの上限(バイト)。1行がとても長いファイル(詰めた JSON など)は、行の折り返しの計算で固まるので切る
    static let lineLimit = 20_000

    /// 読んで、種類を決める(主スレッドの外で呼ぶ)。拡張子より中身で決める(.ts は動画の拡張子でもある、など)
    /// `wanted` が偽なら(もう別のファイルを選んだ)、途中でやめる。そのとき返すものに意味は無い
    static func load(_ path: String, wanted: () -> Bool) -> FileContent {
        // 名前付きパイプなどを開いて待ち続けないように、待たずに開いてから、ふつうのファイルかを確かめる
        let fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { return .note("開けない: \(String(cString: strerror(errno)))") }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var st = stat()
        guard fstat(fd, &st) == 0, st.st_mode & S_IFMT == S_IFREG else { return .note("ふつうのファイルではないので、出さない") }
        if let type = UTType(filenameExtension: (path as NSString).pathExtension) {
            if type.conforms(to: .svg) { return (try? file.read(upToCount: SVGSource.limit + 1)).flatMap(SVGSource.init).map { .svg($0) } ?? .quickLook }
            if type.conforms(to: .image) { 
                guard st.st_size <= ImageFile.byteLimit else { return .quickLook }
                return ImageFile.load(path, wanted: wanted).map { .image($0) } ?? .quickLook
            }
            // 文字でもあるが、整えた形で見たいもの(RTF など)は Quick Look に任せる
            if [UTType.pdf, .rtf].contains(where: type.conforms(to:)) { return .quickLook }
        }
        do {
            let head = try file.read(upToCount: 8192) ?? Data()
            let utf16 = head.starts(with: [0xFF, 0xFE]) || head.starts(with: [0xFE, 0xFF])
            if !utf16, head.contains(0) { return .quickLook }
            var data = head + (try file.read(upToCount: textLimit - head.count) ?? Data())
            let cut = Int(st.st_size) > data.count
            // 途中で切るときは、字の途中で切らないように、近くにある行の終わりで切る。最後の行がとても長ければ、行ごと捨てずに
            // UTF-8 の字の境で切る(そのあと cutLongLines が短くする)
            if cut, !utf16 {
                if let end = data.lastIndex(of: 0x0A), data.endIndex - end < lineLimit {
                    data = data.prefix(through: end)
                } else if let lead = data.suffix(4).lastIndex(where: { $0 & 0xC0 != 0x80 }), data[lead] >= 0xC0 {
                    data = data.prefix(upTo: lead)
                }
            }
            guard let (text, encoding) = decode(data, utf16: utf16) else { return .quickLook }
            return .text(TextFile(text, encoding: encoding, size: Int(st.st_size), cut: cut))
        } catch {
            return .note("読めない: \(error.localizedDescription)")
        }
    }

    /// 文字にする。文字と思えなければ nil。UTF-8 以外で読んだときは、その名前も返す
    private static func decode(_ data: Data, utf16: Bool) -> (String, String?)? {
        if utf16 { return String(data: data, encoding: .utf16).map { ($0, "UTF-16") } }
        if data.contains(0) { return nil }
        if let s = String(data: data, encoding: .utf8) { return (s, nil) }
        // 少しだけ壊れた UTF-8(ログなど)は、壊れた字を置き換えて出す。ASCII でない字の多くが壊れていれば、日本語の古い符号を
        // 試す(ファイル全体の大きさと比べると、ほとんどが英数字の Shift_JIS を取り違えるので)
        let lossy = String(decoding: data, as: UTF8.self)
        let bad = lossy.unicodeScalars.reduce(0) { $1 == "\u{FFFD}" ? $0 + 1 : $0 }
        let wide = data.reduce(0) { $1 >= 0x80 ? $0 + 1 : $0 }
        if bad * 20 < wide { return (lossy, "壊れた字のある UTF-8") }
        if let s = String(data: data, encoding: .japaneseEUC) { return (s, "EUC-JP") }
        if let s = String(data: data, encoding: .shiftJIS) { return (s, "Shift_JIS") }
        return bad * 10 < data.count ? (lossy, "壊れた字のある UTF-8") : nil
    }
}

struct TextFile {
    let text: String
    /// 行の始まりの位置(UTF-16)。行番号を出すのに使う
    let lineStarts: [Int]
    /// 全部は出していない、などの断り
    let notice: String?

    init(_ source: String, encoding: String?, size: Int, cut: Bool) {
        let (text, long) = Self.cutLongLines(source)
        self.text = text
        var starts = [0]
        var at = 0
        for u in text.utf16 {
            at += 1
            if u == 0x0A { starts.append(at) }
        }
        lineStarts = starts
        var notes: [String] = []
        if let encoding { notes.append(encoding) }
        if size == 0 { notes.append("空のファイル") }
        if cut {
            let total = ByteCountFormatter.string(fromByteCount: Int64(size), countStyle: .file)
            notes.append("大きいので(\(total))、頭の \(FileContent.textLimit >> 20) MB だけ")
        }
        if long > 0 { notes.append("長い行を \(long) 行、途中で切った") }
        notice = notes.isEmpty ? nil : notes.joined(separator: "・")
    }

    /// 長すぎる行を切る。切った行の数も返す
    private static func cutLongLines(_ s: String) -> (String, Int) {
        let limit = FileContent.lineLimit
        let bytes = Array(s.utf8)
        var out: [UInt8] = [], count = 0, start = 0
        func line(_ end: Int) {
            guard end - start > limit else { return out.append(contentsOf: bytes[start..<end]) }
            var stop = start + limit
            // 字の途中で切らない
            while stop > start, bytes[stop] & 0xC0 == 0x80 { stop -= 1 }
            out.append(contentsOf: bytes[start..<stop])
            out.append(contentsOf: Array(" …(長いので切った)".utf8))
            count += 1
        }
        for i in bytes.indices where bytes[i] == 0x0A {
            line(i)
            out.append(0x0A)
            start = i + 1
        }
        line(bytes.count)
        return count == 0 ? (s, 0) : (String(decoding: out, as: UTF8.self), count)
    }
}

// MARK: - 表示の種類

/// ファイルの中身の表示。種類ごとに、この形で作る
@MainActor
protocol FileDisplay: AnyObject {
    var view: NSView { get }
    /// 中身を出したときの断り(頭だけ、など)
    var notice: String? { get }
    /// 中身がキーの受け手になるときの受け手
    var focusTarget: NSView? { get }
    /// 検索(⌘F・⌘G)
    func find(_ action: NSTextFinder.Action)
    /// その行を見せる(1 から数える)。行の無い種類は何もしない
    func go(to line: Int)
    /// 同じファイルの新しい中身に差し替える。できなければ false(作り直す)
    func update(_ content: FileContent) -> Bool
    /// 使い終わった
    func close()
}

extension FileDisplay {
    var notice: String? { nil }
    var focusTarget: NSView? { nil }
    func find(_ action: NSTextFinder.Action) {}
    func go(to line: Int) {}
    func update(_ content: FileContent) -> Bool { false }
    func close() {}
}

/// 案内だけ
final class NoteDisplay: FileDisplay {
    let view: NSView

    init(_ text: String) {
        let label = NSTextField(wrappingLabelWithString: text)
        label.textColor = .secondaryLabelColor
        label.alignment = .center
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        label.translatesAutoresizingMaskIntoConstraints = false
        view = NSView()
        view.addSubview(label)
        NSLayoutConstraint.activate([
            label.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            label.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            label.widthAnchor.constraint(lessThanOrEqualTo: view.widthAnchor, constant: -24),
        ])
    }
}

/// PDF・動画・読めない画像など(Quick Look に任せる)
final class QuickLookDisplay: FileDisplay {
    private let preview: QLPreviewView
    var view: NSView { preview }

    init?(_ path: String) {
        guard let p = QLPreviewView(frame: .zero, style: .normal) else { return nil }
        // ワークスペースの切り替えで窓から外れても使い続けるので、閉じるのは自分でする
        p.shouldCloseWithWindow = false
        p.autostarts = false
        p.previewItem = NSURL(fileURLWithPath: path)
        preview = p
    }

    func update(_ content: FileContent) -> Bool {
        guard case .quickLook = content else { return false }
        preview.refreshPreviewItem()
        return true
    }

    func close() { preview.close() }
}

/// 文字のファイル(読むだけ。選択・コピー・検索・行番号)
final class TextDisplay: FileDisplay {
    private let scroll = NSScrollView()
    private let text: NSTextView
    private let ruler: LineNumberRuler
    private(set) var notice: String?
    var view: NSView { scroll }
    var focusTarget: NSView? { text }

    init(_ file: TextFile) {
        // 行番号と、大きなファイルで見えているところだけを組む(non-contiguous layout)ために、TextKit 1 で組み立てる
        let storage = NSTextStorage(), layout = NSLayoutManager()
        layout.allowsNonContiguousLayout = true
        storage.addLayoutManager(layout)
        let container = NSTextContainer(size: NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude))
        container.widthTracksTextView = true
        layout.addTextContainer(container)
        text = NSTextView(frame: .zero, textContainer: container)
        text.isEditable = false
        text.isSelectable = true
        text.isRichText = false
        text.usesFindBar = true
        text.isIncrementalSearchingEnabled = true
        text.isVerticallyResizable = true
        text.isHorizontallyResizable = false
        text.autoresizingMask = [.width]
        text.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        text.textContainerInset = NSSize(width: 2, height: 6)
        text.backgroundColor = .textBackgroundColor
        scroll.documentView = text
        scroll.hasVerticalScroller = true
        ruler = LineNumberRuler(text: text, scroll: scroll)
        scroll.verticalRulerView = ruler
        scroll.hasVerticalRuler = true
        scroll.rulersVisible = true
        set(file)
    }

    private func set(_ file: TextFile) {
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedSystemFont(ofSize: 12, weight: .regular), .foregroundColor: NSColor.textColor,
        ]
        text.textStorage?.setAttributedString(NSAttributedString(string: file.text, attributes: attrs))
        ruler.lineStarts = file.lineStarts
        notice = file.notice
    }

    func update(_ content: FileContent) -> Bool {
        guard case .text(let file) = content else { return false }
        let at = scroll.contentView.bounds.origin, selected = text.selectedRange()
        set(file)
        // 見ていたところと、選んでいたところに戻す(短くなっていれば、入る分だけ)
        let length = (file.text as NSString).length
        text.setSelectedRange(NSRange(location: min(selected.location, length),
                                      length: min(selected.length, max(0, length - selected.location))))
        text.layoutManager?.ensureLayout(forBoundingRect: NSRect(origin: at, size: scroll.contentSize), in: text.textContainer!)
        text.scroll(at)
        return true
    }

    func go(to line: Int) {
        guard let layout = text.layoutManager else { return }
        let starts = ruler.lineStarts, length = text.textStorage?.length ?? 0
        let i = min(max(line, 1), starts.count) - 1
        let end = i + 1 < starts.count ? starts[i + 1] - 1 : length
        let range = NSRange(location: starts[i], length: max(0, end - starts[i]))
        // 前の行の高さが決まらないと位置がずれるので、そこまでを組んでから動かす
        layout.ensureLayout(forCharacterRange: NSRange(location: 0, length: end))
        // 空の行にも高さがあるように、行の断片で見る(最後の、改行のあとの空の行だけは別に持っている)
        let rect = starts[i] < length
            ? layout.lineFragmentRect(forGlyphAt: layout.glyphIndexForCharacter(at: starts[i]), effectiveRange: nil)
            : layout.extraLineFragmentRect
        text.setSelectedRange(range)
        // 上から3分の1あたりに置く
        text.scroll(NSPoint(x: 0, y: max(0, rect.minY + text.textContainerOrigin.y - scroll.contentSize.height / 3)))
        text.showFindIndicator(for: range)
    }

    func find(_ action: NSTextFinder.Action) {
        // NSTextView は、どの操作かを送り手の tag で見る
        let item = NSMenuItem()
        item.tag = action.rawValue
        text.performTextFinderAction(item)
    }
}

/// 行番号。折り返した行は、頭にだけ番号を出す
final class LineNumberRuler: NSRulerView {
    private weak var text: NSTextView?
    var lineStarts: [Int] = [0] {
        didSet {
            let digits = max(3, String(lineStarts.count).count)
            ruleThickness = ceil(CGFloat(digits) * ("0" as NSString).size(withAttributes: attrs).width) + 14
            needsDisplay = true
        }
    }
    private let attrs: [NSAttributedString.Key: Any] = [
        .font: NSFont.monospacedDigitSystemFont(ofSize: 10, weight: .regular), .foregroundColor: NSColor.tertiaryLabelColor,
    ]

    init(text: NSTextView, scroll: NSScrollView) {
        self.text = text
        super.init(scrollView: scroll, orientation: .verticalRuler)
        clientView = text
        // macOS 14 からは、外にはみ出して描けるので、本文の上に塗らないように切り取る
        clipsToBounds = true
        scroll.contentView.postsBoundsChangedNotifications = true
        text.postsFrameChangedNotifications = true
        for (name, object) in [(NSView.boundsDidChangeNotification, scroll.contentView as NSView), (NSView.frameDidChangeNotification, text)] {
            NotificationCenter.default.addObserver(self, selector: #selector(redraw), name: name, object: object)
        }
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("使わない") }

    @objc private func redraw() { needsDisplay = true }

    override func draw(_ dirtyRect: NSRect) {
        NSColor.textBackgroundColor.setFill()
        bounds.fill()
        guard let text, let layout = text.layoutManager, let container = text.textContainer else { return }
        let origin = text.textContainerOrigin
        let visible = text.visibleRect.offsetBy(dx: -origin.x, dy: -origin.y)
        let glyphs = layout.glyphRange(forBoundingRect: visible, in: container)
        let chars = layout.characterRange(forGlyphRange: glyphs, actualGlyphRange: nil)
        // 見えているところの最初の行(二分探索)
        var lo = 0, hi = lineStarts.count
        while lo + 1 < hi {
            let mid = (lo + hi) / 2
            if lineStarts[mid] <= chars.location { lo = mid } else { hi = mid }
        }
        let length = text.textStorage?.length ?? 0
        for i in lo..<lineStarts.count {
            let start = lineStarts[i]
            if start > NSMaxRange(chars) { break }
            let rect: NSRect
            if start < length {
                rect = layout.lineFragmentRect(forGlyphAt: layout.glyphIndexForCharacter(at: start), effectiveRange: nil)
            } else {
                // 改行で終わるファイルの、最後の空の行
                rect = layout.extraLineFragmentRect
                if rect.height == 0 { break }
            }
            let label = "\(i + 1)" as NSString
            let size = label.size(withAttributes: attrs)
            let y = convert(NSPoint(x: 0, y: rect.minY + origin.y), from: text).y
            label.draw(at: NSPoint(x: bounds.width - size.width - 6, y: y + (rect.height - size.height) / 2), withAttributes: attrs)
        }
    }
}

// MARK: - ツリー

/// ツリーの1行。フォルダの中は、開いたときに読む
final class FileNode: NSObject {
    let path: String
    let isFolder: Bool
    var name: String { (path as NSString).lastPathComponent }
    private(set) var children: [FileNode]?

    /// 1つのフォルダに出す数の上限(とても多いフォルダで固まらないように)
    static let limit = 5000
    /// 出さないもの
    static let hidden: Set<String> = [".git", ".DS_Store"]

    init(path: String, isFolder: Bool) {
        self.path = path
        self.isFolder = isFolder
    }

    func loaded() -> [FileNode] {
        if children == nil { apply(Self.list(path)) }
        return children ?? []
    }

    struct Entry {
        let path: String
        let isFolder: Bool
    }

    /// フォルダの中を読んで、出す順に並べる(主スレッドの外からも呼べる)
    static func list(_ path: String) -> [Entry] {
        // リンクのままだと読めないので、実体の場所で読む(`nix build` の result など。出す場所は、下でリンクのほうから作る)
        let urls = (try? FileManager.default.contentsOfDirectory(
            at: URL(fileURLWithPath: path, isDirectory: true).resolvingSymlinksInPath(), includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey])) ?? []
        let found = urls.prefix(limit).compactMap { url -> (name: String, entry: Entry)? in
            let name = url.lastPathComponent
            guard !hidden.contains(name) else { return nil }
            let v = try? url.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
            var folder = v?.isDirectory ?? false
            let full = (path as NSString).appendingPathComponent(name)
            if v?.isSymbolicLink == true {
                var d: ObjCBool = false
                folder = FileManager.default.fileExists(atPath: full, isDirectory: &d) && d.boolValue
            }
            return (name, Entry(path: full, isFolder: folder))
        }
        return found.sorted {
            $0.entry.isFolder != $1.entry.isFolder ? $0.entry.isFolder : $0.name.localizedStandardCompare($1.name) == .orderedAscending
        }.map(\.entry)
    }

    /// 読んだものに差し替える。残っているものは同じ物を使う(開いているフォルダが閉じないように)。変わったかを返す
    @discardableResult
    func apply(_ list: [Entry]) -> Bool {
        if let c = children, c.count == list.count,
           zip(c, list).allSatisfy({ $0.path == $1.path && $0.isFolder == $1.isFolder }) { return false }
        let old = Dictionary((children ?? []).map { ($0.path, $0) }, uniquingKeysWith: { a, _ in a })
        children = list.map { e in
            if let o = old[e.path], o.isFolder == e.isFolder { return o }
            return FileNode(path: e.path, isFolder: e.isFolder)
        }
        return true
    }

    func forget() { children = nil }
}

// MARK: - ペインの中身

/// 境目の線を描かない NSSplitView。自分の線は、中の並びが変わっただけでは描き直されず、ツリーを隠しても前の線が残る
private final class ClearSplitView: NSSplitView {
    override var dividerColor: NSColor { .clear }
}

/// ビューワーのペインの中身:上に場所、左にツリー、右にファイルの中身。ペインごとに1つ、TerminalStore が持つ
final class ViewerView: NSView, NSOutlineViewDataSource, NSOutlineViewDelegate, NSSplitViewDelegate {
    private(set) var place: ViewerPlace
    /// 見ているところが変わった(並べ方と一緒に保つ)
    var onChange: ((ViewerPlace) -> Void)?
    /// 中のどれかがキーの受け手になった
    var onFocus: (() -> Void)?

    private var root: FileNode
    private(set) var display: FileDisplay?
    private let outline = NSOutlineView()
    private let treeScroll = NSScrollView()
    private let content = NSView()
    private let split = ClearSplitView()
    /// ツリーと中身の境目の線。中身の左端に置き、ツリーと一緒に隠す
    private let divider = NSBox()
    private let pathLabel = NSTextField(labelWithString: "")
    private let noticeLabel = NSTextField(labelWithString: "")
    /// いまの倍率(拡大・縮小できる表示のときだけ出す)
    private let zoomButton = NSButton(title: "", target: nil, action: nil)

    init(place: ViewerPlace) {
        self.place = place
        root = FileNode(path: place.root, isFolder: true)
        super.init(frame: NSRect(x: 0, y: 0, width: 600, height: 400))
        build()
        outline.reloadData()
        if let f = place.file {
            reveal(f)
            load(f)
        } else {
            showHint()
        }
        updateHeader()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("使わない") }

    private func build() {
        func button(_ symbol: String, _ label: String, _ action: Selector) -> NSButton {
            let b = NSButton(image: NSImage(systemSymbolName: symbol, accessibilityDescription: label)!, target: self, action: action)
            b.isBordered = false
            b.toolTip = label
            b.refusesFirstResponder = true
            return b
        }
        for l in [pathLabel, noticeLabel] {
            l.font = .systemFont(ofSize: 11)
            l.textColor = .secondaryLabelColor
            l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        }
        pathLabel.lineBreakMode = .byTruncatingMiddle
        noticeLabel.lineBreakMode = .byTruncatingTail
        noticeLabel.textColor = .systemOrange
        zoomButton.isBordered = false
        zoomButton.font = .monospacedDigitSystemFont(ofSize: 11, weight: .regular)
        zoomButton.contentTintColor = .secondaryLabelColor
        zoomButton.image = NSImage(systemSymbolName: "chevron.down", accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: 8, weight: .regular))
        zoomButton.imagePosition = .imageTrailing
        zoomButton.toolTip = "いまの倍率(押すと、全体・等倍を選べる)"
        zoomButton.refusesFirstResponder = true
        zoomButton.target = self
        zoomButton.action = #selector(showZoomMenu)
        zoomButton.isHidden = true
        pathLabel.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let header = NSStackView(views: [
            button("sidebar.left", "ツリーを出す・隠す", #selector(toggleTree)),
            button("arrow.up", "上のフォルダへ", #selector(goUp)),
            pathLabel, noticeLabel, zoomButton,
            button("arrow.clockwise", "読み直す(⌘R)", #selector(refreshClicked)),
        ])
        header.spacing = 8
        header.edgeInsets = NSEdgeInsets(top: 0, left: 10, bottom: 0, right: 10)

        let column = NSTableColumn(identifier: .init("name"))
        column.resizingMask = .autoresizingMask
        outline.addTableColumn(column)
        outline.outlineTableColumn = column
        outline.headerView = nil
        outline.rowHeight = 20
        outline.indentationPerLevel = 12
        outline.style = .fullWidth
        outline.columnAutoresizingStyle = .lastColumnOnlyAutoresizingStyle
        outline.dataSource = self
        outline.delegate = self
        outline.target = self
        outline.doubleAction = #selector(doubleClicked)
        treeScroll.documentView = outline
        treeScroll.hasVerticalScroller = true
        treeScroll.autohidesScrollers = true

        split.isVertical = true
        split.dividerStyle = .thin
        split.delegate = self
        split.addArrangedSubview(treeScroll)
        split.addArrangedSubview(content)
        // ペインの幅が変わったら、中身の側だけを伸び縮みさせる
        split.setHoldingPriority(.defaultLow + 1, forSubviewAt: 0)

        divider.boxType = .custom
        divider.borderWidth = 0
        divider.fillColor = .separatorColor
        divider.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(divider)

        for v in [header, split] {
            v.translatesAutoresizingMaskIntoConstraints = false
            addSubview(v)
        }
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: topAnchor),
            header.leadingAnchor.constraint(equalTo: leadingAnchor),
            header.trailingAnchor.constraint(equalTo: trailingAnchor),
            header.heightAnchor.constraint(equalToConstant: 26),
            split.topAnchor.constraint(equalTo: header.bottomAnchor),
            split.leadingAnchor.constraint(equalTo: leadingAnchor),
            split.trailingAnchor.constraint(equalTo: trailingAnchor),
            split.bottomAnchor.constraint(equalTo: bottomAnchor),
            divider.leadingAnchor.constraint(equalTo: content.leadingAnchor),
            divider.widthAnchor.constraint(equalToConstant: 1),
            divider.topAnchor.constraint(equalTo: content.topAnchor),
            divider.bottomAnchor.constraint(equalTo: content.bottomAnchor),
        ])
    }

    // MARK: 並べる

    private var placedDivider = false
    /// 隠す前の、ツリーの幅
    private var treeWidth: CGFloat?

    override func layout() {
        super.layout()
        // ツリーの幅は、最初に大きさが決まったときに一度だけ決める(あとは人が線を引く)
        if !placedDivider, window != nil, split.bounds.width > 100 {
            placedDivider = true
            split.setPosition(min(220, split.bounds.width * 0.35), ofDividerAt: 0)
        }
        // 並べ終わってから動かす(並べている途中に動かすと、幅が変わって位置がずれる)
        if wantedLine != nil { DispatchQueue.main.async { [weak self] in self?.goIfReady() } }
    }

    func splitView(_ splitView: NSSplitView, constrainMinCoordinate p: CGFloat, ofSubviewAt i: Int) -> CGFloat { 80 }
    func splitView(_ splitView: NSSplitView, constrainMaxCoordinate p: CGFloat, ofSubviewAt i: Int) -> CGFloat {
        max(80, splitView.bounds.width - 80)
    }

    override func draw(_ dirtyRect: NSRect) {
        NSColor.textBackgroundColor.setFill()
        dirtyRect.fill()
    }

    // MARK: キーの受け手

    private var responderWatch: NSKeyValueObservation?
    private weak var lastFocus: NSView?
    private var hadFocus = false

    /// 手前のペインになったときの、キーの受け手(前に受けていたところ、無ければツリー)
    var focusTarget: NSView {
        if let f = lastFocus, f.isDescendant(of: self), !f.isHiddenOrHasHiddenAncestor { return f }
        return treeScroll.isHidden ? (display?.focusTarget ?? self) : outline
    }

    override var acceptsFirstResponder: Bool { true }

    /// その受け手が、どれかのビューワーの中にあるか
    static func contains(_ r: NSResponder?) -> Bool { holding(r) != nil }

    /// それを含むビューワー
    static func holding(_ r: NSResponder?) -> ViewerView? {
        var v = r as? NSView
        while let at = v, !(at is ViewerView) { v = at.superview }
        return v as? ViewerView
    }

    /// 出している画像のファイル(何ページもある TIFF など、Quick Look で出しているものも)
    var shownImage: String? {
        // 読んでいる途中は、まだ前のファイルが出ている
        guard let shown, loading == nil, shown == place.file, !(display is NoteDisplay), UTType(filenameExtension: (shown as NSString).pathExtension)?.conforms(to: .image) == true else { return nil }
        return shown
    }

    @objc private func putImage() { if let p = shownImage { Quote.shared.run(images: [p]) } }

    private var hasFocus: Bool { (window?.firstResponder as? NSView)?.isDescendant(of: self) ?? false }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        NotificationCenter.default.removeObserver(self, name: NSWindow.didBecomeKeyNotification, object: nil)
        responderWatch = nil
        hadFocus = false
        guard let window else { return }
        // 窓の外(エディタなど)から戻ったときと、このペインに移ったときに、変わったものを読み直す
        NotificationCenter.default.addObserver(self, selector: #selector(refreshIfChanged), name: NSWindow.didBecomeKeyNotification, object: window)
        responderWatch = window.observe(\.firstResponder) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.responderChanged() }
        }
        refresh()
    }

    private func responderChanged() {
        let has = hasFocus
        defer { hadFocus = has }
        guard has else { return }
        if let v = window?.firstResponder as? NSView, v === outline || v === display?.focusTarget { lastFocus = v }
        if !hadFocus {
            onFocus?()
            refresh()
        }
    }

    /// 押したところが受け手にならないもの(画像・余白など)でも、このペインを手前にする
    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        if hit != nil, let e = NSApp.currentEvent, e.type == .leftMouseDown, e.window === window, !hasFocus {
            DispatchQueue.main.async { [weak self] in
                guard let self, !self.hasFocus else { return }
                self.window?.makeFirstResponder(self.focusTarget)
            }
        }
        return hit
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        // メニューに置くとターミナルの ⌘F などを奪うので、このペインが受け手のときだけ、ここで受ける
        guard event.type == .keyDown, hasFocus else { return super.performKeyEquivalent(with: event) }
        let mods = event.modifierFlags.intersection([.command, .shift, .control, .option])
        switch (mods, event.charactersIgnoringModifiers?.lowercased()) {
        case (.command, "f"): display?.find(.showFindInterface)
        case (.command, "g"): display?.find(.nextMatch)
        case ([.command, .shift], "g"): display?.find(.previousMatch)
        case (.command, "r"): refresh(force: true)
        // 「+」は、US の配列では ⌘=(⇧ を押しても)、JIS では ⌘; に当たる。⌘0 と ⌘9 は、メニューが使っている
        case (.command, "+"), (.command, "="), (.command, ";"), ([.command, .shift], "+"):
            guard zoom(.zoomIn) else { return super.performKeyEquivalent(with: event) }
        case (.command, "-"): guard zoom(.zoomOut) else { return super.performKeyEquivalent(with: event) }
        case ([.command, .option], "0"): guard zoom(.actual) else { return super.performKeyEquivalent(with: event) }
        case ([.command, .option], "9"): guard zoom(.fit) else { return super.performKeyEquivalent(with: event) }
        default: return super.performKeyEquivalent(with: event)
        }
        return true
    }

    // MARK: 拡大・縮小

    /// 拡大・縮小できる表示でなければ false
    private func zoom(_ c: ZoomCommand) -> Bool {
        guard let d = display as? ZoomDisplay else { return false }
        d.zoom(c)
        return true
    }

    private func updateZoom() {
        let d = display as? ZoomDisplay
        zoomButton.isHidden = d == nil
        guard let d else { return }
        let title = "\(d.zoom < 0.1 ? String(format: "%.1f", d.zoom * 100) : "\(Int((d.zoom * 100).rounded()))")%"
        if zoomButton.title != title { zoomButton.title = title }
    }

    /// メニューバーに置くと、ターミナルの ⌘+ などを奪うので、倍率のところから出す(鍵は performKeyEquivalent が受ける)
    @objc private func showZoomMenu() {
        guard let d = display as? ZoomDisplay else { return }
        let menu = NSMenu()
        func add(_ title: String, _ action: Selector, _ key: String, _ mods: NSEvent.ModifierFlags, on: Bool = false) {
            let i = menu.addItem(withTitle: title, action: action, keyEquivalent: key)
            i.keyEquivalentModifierMask = mods
            i.target = self
            i.state = on ? .on : .off
        }
        add("全体", #selector(zoomFit), "9", [.command, .option], on: d.isFit)
        add("等倍", #selector(zoomActual), "0", [.command, .option], on: abs(d.zoom - 1) < 0.005)
        menu.addItem(.separator())
        add("拡大", #selector(zoomIn), "+", .command)
        add("縮小", #selector(zoomOut), "-", .command)
        menu.popUp(positioning: nil, at: NSPoint(x: 0, y: zoomButton.bounds.maxY + 4), in: zoomButton)
    }

    @objc private func zoomFit() { _ = zoom(.fit) }
    @objc private func zoomActual() { _ = zoom(.actual) }
    @objc private func zoomIn() { _ = zoom(.zoomIn) }
    @objc private func zoomOut() { _ = zoom(.zoomOut) }

    // MARK: 場所

    /// 外から(ターミナルのリンクから)開く。そのファイルが今の根の外なら、根も替える
    func open(_ to: ViewerPlace, line: Int?) {
        let target = to.file ?? to.root
        if to.file == nil || !ViewerPlace.contains(place.root, target) {
            place.file = to.file ?? place.file
            setRoot(to.root)
        }
        guard let f = to.file else { return }
        wantedLine = line
        place.file = f
        reveal(f)
        // 開いているファイルでも、変わっているかもしれないので読み直す
        load(f)
        changed()
    }

    /// 読んでいるファイルの、その行へ(読み終わって、大きさが決まってから動く)
    func go(to line: Int) {
        wantedLine = line
        goIfReady()
    }

    /// これから見せる行
    private var wantedLine: Int?

    private func goIfReady() {
        guard let line = wantedLine, loading == nil, shown == place.file, window != nil, content.bounds.width > 1 else { return }
        wantedLine = nil
        display?.go(to: line)
        // 続けて矢印や Page Down で読めるように、受け手を本文に移す
        lastFocus = display?.focusTarget
        if hasFocus { window?.makeFirstResponder(focusTarget) }
    }

    private func changed() {
        updateHeader()
        onChange?(place)
    }

    private func updateHeader() {
        let path = place.file ?? place.root
        pathLabel.stringValue = (path as NSString).abbreviatingWithTildeInPath
        pathLabel.toolTip = path
        noticeLabel.stringValue = display?.notice ?? ""
        noticeLabel.toolTip = display?.notice
        updateZoom()
    }

    @objc private func toggleTree() {
        if !treeScroll.isHidden { treeWidth = treeScroll.frame.width }
        treeScroll.isHidden.toggle()
        divider.isHidden = treeScroll.isHidden
        split.adjustSubviews()
        // NSSplitView に任せると、中身と割り合って前より狭くなる
        if !treeScroll.isHidden, let treeWidth { split.setPosition(treeWidth, ofDividerAt: 0) }
        window?.makeFirstResponder(focusTarget)
    }

    @objc private func goUp() {
        let parent = (place.root as NSString).deletingLastPathComponent
        guard !parent.isEmpty, parent != place.root else { return }
        setRoot(parent)
    }

    private func setRoot(_ path: String) {
        let old = place.root
        place.root = path
        root = FileNode(path: path, isFolder: true)
        refreshes += 1
        outline.reloadData()
        reveal(place.file ?? old)
        if place.file == nil { showHint() }
        changed()
    }

    @objc private func refreshClicked() { refresh(force: true) }

    @objc private func refreshIfChanged() { refresh() }

    /// 読み直しの通し番号(続けて頼まれたら、最後のものだけを当てる)
    private var refreshes = 0

    /// ツリーと、変わっていればファイルの中身を読み直す(`force` なら、中身はいつも)
    func refresh(force: Bool = false) {
        if let f = place.file, loading == nil, force || Stamp(f) != stamp { load(f) }
        var open = [root]
        func walk(_ n: FileNode) {
            for c in n.children ?? [] where c.isFolder {
                if outline.isItemExpanded(c) {
                    open.append(c)
                    walk(c)
                } else {
                    c.forget()
                }
            }
        }
        walk(root)
        refreshes += 1
        let id = refreshes, folders = open
        // ペインに移るたびに読むので、多いフォルダや遅いボリュームで画面を止めないように、裏で読む
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let lists = folders.map { FileNode.list($0.path) }
            DispatchQueue.main.async { self?.apply(lists, to: folders, id: id) }
        }
    }

    private func apply(_ lists: [[FileNode.Entry]], to folders: [FileNode], id: Int) {
        guard id == refreshes else { return }
        // 押しているあいだは行を動かさない(このペインを押して手前にしたとき、押した行がずれて別のファイルを開かないように)
        guard NSEvent.pressedMouseButtons == 0 else {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { [weak self] in self?.apply(lists, to: folders, id: id) }
            return
        }
        var changed = false
        for (n, l) in zip(folders, lists) where n.apply(l) { changed = true }
        guard changed else { return }
        reloading = true
        let selected = (outline.item(atRow: outline.selectedRow) as? FileNode)?.path
        outline.reloadData()
        let row = (0..<outline.numberOfRows).first { (outline.item(atRow: $0) as? FileNode)?.path == selected }
        if let row { outline.selectRowIndexes([row], byExtendingSelection: false) } else { outline.deselectAll(nil) }
        reloading = false
    }

    // MARK: ツリー

    /// 自分で選び直しているあいだ(人が選んだのではないので、開かない)
    private var reloading = false

    /// ツリーの中でそのファイルまで開いて、選ぶ(根の外なら何もしない)
    private func reveal(_ path: String) {
        let base = root.path == "/" ? "/" : root.path + "/"
        guard path.hasPrefix(base) else { return }
        var node = root
        for name in path.dropFirst(base.count).split(separator: "/") {
            var next = node.loaded().first { $0.name == name }
            if next == nil, node.apply(FileNode.list(node.path)) {
                // 読んだあとに作られたファイルかもしれないので、そのフォルダだけ読み直す
                reloading = true
                // reloadItem だと、作り直した行の名前が描かれないことがあったので、refresh と同じく全体を並べ直す(開いているフォルダは残る)
                outline.reloadData()
                reloading = false
                next = node.loaded().first { $0.name == name }
            }
            guard let next else {
                // 隠しているもの(.git の中など)。前のファイルを選んだままにしない
                reloading = true
                outline.deselectAll(nil)
                reloading = false
                return
            }
            if node !== root { outline.expandItem(node) }
            node = next
        }
        let row = outline.row(forItem: node)
        guard row >= 0 else { return }
        reloading = true
        outline.selectRowIndexes([row], byExtendingSelection: false)
        reloading = false
        outline.scrollRowToVisible(row)
    }

    @objc private func doubleClicked() {
        guard let n = outline.item(atRow: outline.clickedRow) as? FileNode, n.isFolder else { return }
        if outline.isItemExpanded(n) { outline.collapseItem(n) } else { outline.expandItem(n) }
    }

    func outlineView(_ v: NSOutlineView, numberOfChildrenOfItem item: Any?) -> Int {
        ((item as? FileNode) ?? root).loaded().count
    }
    func outlineView(_ v: NSOutlineView, child index: Int, ofItem item: Any?) -> Any {
        ((item as? FileNode) ?? root).loaded()[index]
    }
    func outlineView(_ v: NSOutlineView, isItemExpandable item: Any) -> Bool { (item as? FileNode)?.isFolder ?? false }

    func outlineView(_ v: NSOutlineView, viewFor column: NSTableColumn?, item: Any) -> NSView? {
        guard let n = item as? FileNode else { return nil }
        let id = NSUserInterfaceItemIdentifier("file")
        let cell = v.makeView(withIdentifier: id, owner: nil) as? NSTableCellView ?? {
            let c = NSTableCellView()
            c.identifier = id
            let image = NSImageView(), label = NSTextField(labelWithString: "")
            label.lineBreakMode = .byTruncatingMiddle
            label.font = .systemFont(ofSize: 12)
            label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            image.contentTintColor = .secondaryLabelColor
            for s in [image, label] {
                s.translatesAutoresizingMaskIntoConstraints = false
                c.addSubview(s)
            }
            c.imageView = image
            c.textField = label
            NSLayoutConstraint.activate([
                image.leadingAnchor.constraint(equalTo: c.leadingAnchor),
                image.widthAnchor.constraint(equalToConstant: 16),
                image.centerYAnchor.constraint(equalTo: c.centerYAnchor),
                label.leadingAnchor.constraint(equalTo: image.trailingAnchor, constant: 4),
                label.trailingAnchor.constraint(equalTo: c.trailingAnchor),
                label.centerYAnchor.constraint(equalTo: c.centerYAnchor),
            ])
            return c
        }()
        cell.textField?.stringValue = n.name
        cell.imageView?.image = NSImage(systemSymbolName: n.isFolder ? "folder" : "doc", accessibilityDescription: nil)
        return cell
    }

    func outlineView(_ v: NSOutlineView, typeSelectStringFor column: NSTableColumn?, item: Any) -> String? { (item as? FileNode)?.name }

    func outlineViewSelectionDidChange(_ notification: Notification) {
        guard !reloading, let n = outline.item(atRow: outline.selectedRow) as? FileNode, !n.isFolder, n.path != place.file else { return }
        place.file = n.path
        wantedLine = nil
        load(n.path)
        changed()
    }

    // MARK: 中身

    /// 読んだときのファイルの様子(変わったかを見る)
    private struct Stamp: Equatable {
        var size: Int64 = -1
        var sec = 0
        var nsec = 0

        init(_ path: String) {
            var st = stat()
            guard stat(path, &st) == 0 else { return }
            size = st.st_size
            sec = st.st_mtimespec.tv_sec
            nsec = st.st_mtimespec.tv_nsec
        }
    }

    private var stamp: Stamp?
    /// 読んでいる途中のもの(続けて選んだら、最後のものだけを出す)
    private var loading: UUID?
    /// 今の表示が出しているファイル
    private var shown: String?

    /// 描いている途中の SVG
    private weak var raster: SVGRaster?

    /// 読むのは1つずつ(↓ を押し続けて通り過ぎたものまで、並んで読まないように)
    private let reading = DispatchQueue(label: "garenne.viewer.read", qos: .userInitiated, autoreleaseFrequency: .workItem)
    private var ticket: ReadTicket?

    /// まだ要るかの印(主スレッドで取り消し、読む側が見る)
    private final class ReadTicket: Sendable {
        private let live = OSAllocatedUnfairLock(initialState: true)
        var wanted: Bool { live.withLock { $0 } }
        func cancel() { live.withLock { $0 = false } }
    }

    private func load(_ path: String) {
        let id = UUID()
        loading = id
        raster?.cancel()
        ticket?.cancel()
        let ticket = ReadTicket()
        self.ticket = ticket
        // 時間がかかるときは、前のファイルの中身を、新しい名前の下に残さない(すぐ読めるものでちらつかないように、少し待つ)
        if shown != path {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { [weak self] in
                guard let self, self.loading == id else { return }
                self.shown = nil
                self.put(NoteDisplay("読んでいる…"))
                self.updateHeader()
            }
        }
        let began = Date()
        reading.async { [weak self] in
            guard ticket.wanted else { return }
            let s = Stamp(path)
            let c = FileContent.load(path, wanted: { ticket.wanted })
            DispatchQueue.main.async {
                guard let self, self.loading == id else { return }
                func finish(_ c: FileContent) {
                    guard self.loading == id else { return }
                    self.loading = nil
                    self.stamp = s
                    self.show(c, path: path)
                    guard UTType(filenameExtension: (path as NSString).pathExtension)?.conforms(to: .image) == true else { return }
                    var f: [String: Any] = ["ext": (path as NSString).pathExtension.lowercased(), "bytes": s.size, "result": "quicklook"]
                    if case .image(let i) = c { f.merge(["w": Int(i.size.width), "h": Int(i.size.height), "result": "ok"]) { $1 } }
                    ViewerLog.write("image", began: began, f)
                }
                if case .svg(let svg) = c {
                    self.raster = SVGRaster.render(svg) { finish($0.map { .image($0) } ?? .quickLook) }
                } else {
                    finish(c)
                }
            }
        }
    }

    private func show(_ c: FileContent, path: String) {
        if shown != path || display?.update(c) != true { put(makeDisplay(c, path: path)) }
        shown = path
        updateHeader()
        // 差し替えた表示が並んでから
        if wantedLine != nil { DispatchQueue.main.async { [weak self] in self?.goIfReady() } }
    }

    /// 中身の種類から、表示を作る(種類を足すところ)
    private func makeDisplay(_ c: FileContent, path: String) -> FileDisplay {
        switch c {
        case .text(let f): TextDisplay(f)
        case .image(let f): ImageDisplay(f)
        case .svg, .quickLook: QuickLookDisplay(path) ?? NoteDisplay("Quick Look で出せない")
        case .note(let s): NoteDisplay(s)
        }
    }

    private func showHint() {
        var d: ObjCBool = false
        let ok = FileManager.default.fileExists(atPath: place.root, isDirectory: &d) && d.boolValue
        put(NoteDisplay(ok ? "左のツリーからファイルを選ぶ" : "フォルダが無い: \(place.root)"))
    }

    private func put(_ d: FileDisplay) {
        // 前の中身(検索の欄も)が受け手だったら、受け手が窓そのものになって、キーがどこにも届かなくならないように移す
        let focused = display.map { d in (window?.firstResponder as? NSView)?.isDescendant(of: d.view) ?? false } ?? false
        display?.view.removeFromSuperview()
        display?.close()
        display = d
        d.view.frame = content.bounds
        d.view.autoresizingMask = [.width, .height]
        if d is ImageDisplay {
            let menu = NSMenu()
            menu.addItem(withTitle: PickText.put, action: #selector(putImage), keyEquivalent: "").target = self
            d.view.menu = menu
        }
        content.addSubview(d.view, positioned: .below, relativeTo: divider)
        (d as? ZoomDisplay)?.onZoom = { [weak self] in self?.updateZoom() }
        if focused { window?.makeFirstResponder(focusTarget) }
    }

    #if DEBUG
    /// 試しの手順から、ツリーで選んだのと同じにする
    func selectForTest(_ path: String) {
        reveal(path)
        outlineViewSelectionDidChange(Notification(name: NSOutlineView.selectionDidChangeNotification))
    }

    var isLoadedForTest: Bool { loading == nil && shown == place.file }

    /// 試しの手順から、ツリーを出す・隠す、境目を引く
    func toggleTreeForTest() { toggleTree() }
    func dragDividerForTest(to x: CGFloat) { split.setPosition(x, ofDividerAt: 0) }

    /// ツリーと中身の境目
    var dividerForTest: String {
        return "width=\(Int(split.bounds.width)) tree=\(treeScroll.isHidden ? "hidden" : "0-\(Int(treeScroll.frame.maxX))") line=\(divider.isHidden ? "hidden" : "\(Int(split.convert(divider.bounds, from: divider).minX))") content=\(Int(content.frame.minX))-\(Int(content.frame.maxX))"
    }
    #endif

    /// ペインを閉じた
    func close() {
        loading = nil
        raster?.cancel()
        ticket?.cancel()
        display?.close()
        display = nil
    }
}
