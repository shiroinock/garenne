import AppKit
import ImageIO
import UniformTypeIdentifiers
import WebKit

// 画像の表示(ビューワーの中身の1つ)。拡大・縮小と移動は NSScrollView の出来あいのもの(allowsMagnification)に任せ、
// ここでは絵の読み込みと、「全体」「等倍」の計算だけをする。

enum ZoomCommand { case zoomIn, zoomOut, actual, fit }

/// 拡大・縮小できる表示
@MainActor
protocol ZoomDisplay: FileDisplay {
    /// いまの倍率(1 が等倍)
    var zoom: CGFloat { get }
    /// 「全体」に合わせているか(幅が変わったら合わせ直す)
    var isFit: Bool { get }
    /// 倍率が変わった
    var onZoom: (() -> Void)? { get set }
    func zoom(_ command: ZoomCommand)
}

// MARK: - 読む

/// 読んだ画像。大きいものは、まず縮めたもの(preview)だけを持つ
struct ImageFile {
    /// 回転の印を当てたあとの、もとの画素の数(SVG は、絵の大きさ)
    let size: CGSize
    let preview: IOSurface
    /// 透けるところがありうるか
    var alpha = false
    /// 画素でなく点で大きさの決まる絵(SVG)
    var vector = false
    /// もとの大きさを、あとで読むためのもの
    var data: Data?
    var index = 0
    var animated = false

    /// これより長い辺は、先に縮めたものを出す
    static let previewSide = 4096
    /// もとの大きさで読む画素の数の上限(1画素4バイトで、1.6 GB まで)
    static let fullPixels: CGFloat = 400_000_000

    /// これより大きいファイルは、丸ごと抱えないように Quick Look に任せる
    static let byteLimit: Int64 = 500 << 20

    #if DEBUG
    /// 読んだ回数(試しで数える)
    nonisolated(unsafe) static var readsForTest = 0
    /// 読み始めたものを、読み終わらせない(試しで、読み終わる前に続けて選んだことにする。10 秒まで)
    nonisolated(unsafe) static var heldForTest = false
    #endif

    /// 読めないか、もう要らなければ nil(主スレッドの外で呼ぶ)
    static func load(_ path: String, wanted: () -> Bool) -> ImageFile? {
        guard wanted() else { return nil }
        #if DEBUG
        readsForTest += 1
        for _ in 0..<2000 where heldForTest { usleep(5000) }
        #endif
        // 読んでいる途中に書き換えられても落ちないように、割り付け(mmap)でなく読み込む
        guard let data = try? Data(contentsOf: URL(fileURLWithPath: path)),
              wanted(), let src = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let count = CGImageSourceGetCount(src)
        let type = (CGImageSourceGetType(src) as String?).flatMap { UTType($0) }
        // 何ページもある TIFF(スキャンなど)は、ページをめくれる Quick Look に任せる
        if type == .tiff, count > 1 { return nil }
        var index = CGImageSourceGetPrimaryImageIndex(src)
        // アイコンは、大きさの違う絵の組なので、いちばん大きいものを出す
        if type == .icns || type == .ico {
            index = (0..<count).max { (pixels(src, $0)?.width ?? 0) < (pixels(src, $1)?.width ?? 0) } ?? index
        }
        guard let size = pixels(src, index), let image = decode(src, index, side: min(CGFloat(previewSide), max(size.width, size.height))),
              wanted(), let preview = surface(image) else { return nil }
        let alpha = ![.none, .noneSkipFirst, .noneSkipLast].contains(image.alphaInfo)
        let animated = count > 1 && (type == .gif || type == .png || type == .webP)
        return ImageFile(size: size, preview: preview, alpha: alpha, data: data, index: index, animated: animated)
    }

    /// 先に出すのと同じ大きさ(長い辺が 4096 まで)の絵(主スレッドの外で呼ぶ)
    var shrunk: CGImage? {
        guard let data, let src = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        return Self.decode(src, index, side: min(CGFloat(Self.previewSide), max(size.width, size.height)))
    }

    /// もとの大きさで読む(主スレッドの外で呼ぶ)
    func full() -> CGImage? {
        guard let data, let src = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let shrink = min(1, sqrt(Self.fullPixels / (size.width * size.height)))
        return Self.decode(src, index, side: (max(size.width, size.height) * shrink).rounded(.down))
    }

    private static func pixels(_ src: CGImageSource, _ i: Int) -> CGSize? {
        guard let p = CGImageSourceCopyPropertiesAtIndex(src, i, nil) as? [CFString: Any],
              let w = p[kCGImagePropertyPixelWidth] as? CGFloat, let h = p[kCGImagePropertyPixelHeight] as? CGFloat, w > 0, h > 0 else { return nil }
        // 5〜8 は、縦と横が入れ替わる向き
        return (p[kCGImagePropertyOrientation] as? Int ?? 1) >= 5 ? CGSize(width: h, height: w) : CGSize(width: w, height: h)
    }

    /// 向きを当てて、その場で画素にする(描くときに主スレッドで解かせない)
    private static func decode(_ src: CGImageSource, _ i: Int, side: CGFloat) -> CGImage? {
        CGImageSourceCreateThumbnailAtIndex(src, i, [
            kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true, kCGImageSourceThumbnailMaxPixelSize: side,
        ] as CFDictionary)
    }

    /// 画面にそのまま貼れる形(IOSurface)に描く(主スレッドの外で呼ぶ)。CGImage のまま貼ると、貼るたびに主スレッドで写されて
    /// 止まる(1024 四方で 10ms ほど)
    static func surface(_ image: CGImage) -> IOSurface? {
        let w = image.width, h = image.height
        guard let s = IOSurface(properties: [.width: w, .height: h, .bytesPerElement: 4, .pixelFormat: kCVPixelFormatType_32BGRA]) else { return nil }
        let space = image.colorSpace.flatMap { $0.model == .rgb && $0.supportsOutput ? $0 : nil } ?? CGColorSpace(name: CGColorSpace.sRGB)!
        s.lock(options: [], seed: nil)
        defer { s.unlock(options: [], seed: nil) }
        guard let c = CGContext(data: s.baseAddress, width: w, height: h, bitsPerComponent: 8, bytesPerRow: s.bytesPerRow, space: space,
                                bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue) else { return nil }
        c.setBlendMode(.copy)
        c.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        if let p = space.copyPropertyList() { IOSurfaceSetValue(s, kIOSurfaceColorSpace, p) }
        return s
    }
}

/// 描く前の SVG(裏で用意する)
struct SVGSource {
    let html: String
    /// 根に viewBox だけがあるときの、その大きさ。無ければ、WebKit の大きさを使う
    let viewBox: CGSize?

    /// これより大きいものは、WebKit に渡すまでに時間がかかるので Quick Look に任せる
    static let limit = 10 << 20

    init?(_ svg: Data) {
        guard svg.count <= Self.limit else { return nil }
        let root = Root()
        let parser = XMLParser(data: svg)
        parser.delegate = root
        parser.parse()
        // 割合の大きさは、置いた場所で決まるので、書いていないのと同じ
        let sized = ["width", "height"].map { root.attributes[$0].map { !$0.contains("%") && $0 != "auto" } ?? false }
        let box = (root.attributes["viewBox"] ?? "").split(whereSeparator: { $0 == "," || $0.isWhitespace }).compactMap { Double($0) }
        let hasBox = box.count == 4 && box[2] > 0 && box[3] > 0
        // 大きさも viewBox も無い絵は、WebKit では 300x150 に切れるので、Quick Look に任せる
        guard hasBox || sized == [true, true] else { return nil }
        // viewBox だけの絵は、WebKit では置いた場所の幅に広がる
        viewBox = hasBox && sized == [false, false] ? CGSize(width: box[2], height: box[3]) : nil
        html = """
            <meta charset=utf-8><style>html,body{margin:0;overflow:hidden}img{display:block}.on{width:100vw;height:100vh}</style>
            <img src="data:image/svg+xml;base64,\(svg.base64EncodedString())">
            """
    }

    /// 根に書いてあるものだけを読む
    private final class Root: NSObject, XMLParserDelegate {
        var attributes: [String: String] = [:]

        func parser(_ parser: XMLParser, didStartElement name: String, namespaceURI: String?, qualifiedName: String?, attributes a: [String: String]) {
            attributes = a
            parser.abortParsing()
        }
    }
}

/// SVG を WebKit で描いて、絵にする(NSImage は、矢印の頭・書体・中の HTML を落とす)。`img` として読むので、中のスクリプトは
/// 動かず、外のものも取りに行かない
@MainActor
final class SVGRaster: NSObject, WKNavigationDelegate {
    private static var running: Set<SVGRaster> = []
    private let web: WKWebView
    private var done: ((ImageFile?) -> Void)?
    private let viewBox: CGSize?

    /// `done` は、必ず1回呼ぶ(描けなければ nil)。途中でやめたら呼ばない
    static func render(_ svg: SVGSource, done: @escaping (ImageFile?) -> Void) -> SVGRaster {
        let r = SVGRaster(svg.viewBox, done)
        running.insert(r)
        r.web.loadHTMLString(svg.html, baseURL: nil)
        DispatchQueue.main.asyncAfter(deadline: .now() + 10) { [weak r] in r?.finish(nil) }
        return r
    }

    func cancel() {
        done = nil
        web.stopLoading()
        finish(nil)
    }

    private init(_ viewBox: CGSize?, _ done: @escaping (ImageFile?) -> Void) {
        let c = WKWebViewConfiguration()
        c.websiteDataStore = .nonPersistent()
        c.defaultWebpagePreferences.allowsContentJavaScript = false
        web = WKWebView(frame: NSRect(x: 0, y: 0, width: 800, height: 600), configuration: c)
        web.appearance = NSAppearance(named: .aqua)
        self.viewBox = viewBox
        self.done = done
        super.init()
        web.navigationDelegate = self
    }

    private func finish(_ f: ImageFile?) {
        done?(f)
        done = nil
        web.navigationDelegate = nil
        Self.running.remove(self)
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        web.evaluateJavaScript("(i=>[i.naturalWidth,i.naturalHeight])(document.images[0])") { [weak self] r, _ in
            guard let self, let n = r as? [Double], n.count == 2, n[0] > 0, n[1] > 0 else { self?.finish(nil); return }
            self.draw(self.viewBox ?? CGSize(width: n[0], height: n[1]))
        }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { finish(nil) }
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) { finish(nil) }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { finish(nil) }

    /// 拡大しても粗くならないように、長い辺を 4096〜8192 画素で描く
    private func draw(_ size: CGSize) {
        let scale = NSScreen.screens.map(\.backingScaleFactor).max() ?? 2
        let long = max(size.width, size.height)
        let k = min(max(4096, long * scale), 8192) / long / scale
        web.setFrameSize(NSSize(width: max(1, size.width * k), height: max(1, size.height * k)))
        web.evaluateJavaScript("document.images[0].className='on'") { [weak self] _, _ in
            guard let self else { return }
            self.web.takeSnapshot(with: nil) { [weak self] image, _ in
                guard let cg = image?.cgImage(forProposedRect: nil, context: nil, hints: nil) else { self?.finish(nil); return }
                DispatchQueue.global(qos: .userInitiated).async {
                    let s = ImageFile.surface(cg)
                    DispatchQueue.main.async { self?.finish(s.map { ImageFile(size: size, preview: $0, vector: true) }) }
                }
            }
        }
    }
}

// MARK: - 出す

/// 絵を貼る面。縮めた絵を1枚で敷き、拡大して足りなくなったら、もとの大きさの絵を、見えているところだけタイルで重ねる
private final class ImageCanvas: NSView {
    private let base = CALayer()
    /// 描き終わるまでは、中身の無いタイル
    private var tiles: [Int: CALayer] = [:]
    private var alpha = false
    /// 透ける絵で、タイルに入れ替えたあとか
    private var swapped = false
    private static let tile = 1024
    private static let queue = DispatchQueue(label: "garenne.viewer.tiles", qos: .userInitiated, attributes: .concurrent)

    override var isFlipped: Bool { true }

    init() {
        super.init(frame: .zero)
        wantsLayer = true
        layer?.addSublayer(base)
        Self.prepare(base)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("使わない") }

    private static func prepare(_ l: CALayer) {
        l.contentsGravity = .resize
        l.minificationFilter = .trilinear
        l.actions = Dictionary(uniqueKeysWithValues: ["contents", "bounds", "position", "hidden", "onOrderIn", "onOrderOut"].map { ($0, NSNull()) })
        // タイルの境目に、薄い線を出さない
        l.edgeAntialiasingMask = []
    }

    func set(_ file: ImageFile) {
        dropTiles()
        alpha = file.alpha
        base.contents = file.preview
        base.backgroundColor = file.vector ? .white : nil
    }

    /// 動く絵の1コマ
    func frame(_ image: CGImage) { base.contents = image }

    override func layout() {
        super.layout()
        base.frame = bounds
    }

    func dropTiles() {
        for t in tiles.values { t.removeFromSuperlayer() }
        tiles = [:]
        swapped = false
        base.isHidden = false
    }

    /// `full` のうち、`visible` に掛かるところを貼る
    func show(_ full: CGImage, in visible: NSRect) {
        let r = visible.intersection(bounds)
        guard let layer, !r.isEmpty else { return }
        let k = CGFloat(full.width) / bounds.width, side = Self.tile
        let columns = (full.width + side - 1) / side
        let xs = min(Int(r.minX * k), full.width - 1) / side...min(Int(r.maxX * k), full.width - 1) / side
        let ys = min(Int(r.minY * k), full.height - 1) / side...min(Int(r.maxY * k), full.height - 1) / side
        var wanted: Set<Int> = []
        for y in ys {
            for x in xs {
                let key = y * columns + x
                wanted.insert(key)
                guard tiles[key] == nil else { continue }
                let px = CGRect(x: x * side, y: y * side, width: min(side, full.width - x * side), height: min(side, full.height - y * side))
                let t = CALayer()
                Self.prepare(t)
                t.frame = CGRect(x: px.minX / k, y: px.minY / k, width: px.width / k, height: px.height / k)
                t.isHidden = alpha && !swapped
                layer.addSublayer(t)
                tiles[key] = t
                Self.queue.async { [weak self] in
                    let s = full.cropping(to: px).flatMap(ImageFile.surface)
                    DispatchQueue.main.async {
                        t.contents = s
                        self?.arrange()
                    }
                }
            }
        }
        for (key, t) in tiles where !wanted.contains(key) {
            t.removeFromSuperlayer()
            tiles[key] = nil
        }
        arrange()
    }

    /// 透ける絵は、二重に重なって濃くならないように、タイルがそろったら下の絵と入れ替える(透けない絵は、重ねたままでよい)。
    /// そのあとに見えてきたところは、描けたものから出す(下の絵に戻すと、動かすたびに全体がぼけてちらつく)
    private func arrange() {
        guard alpha, !swapped, !tiles.isEmpty, tiles.values.allSatisfy({ $0.contents != nil }) else { return }
        swapped = true
        base.isHidden = true
        for t in tiles.values { t.isHidden = false }
    }

    var tileCount: Int { tiles.values.count { $0.contents != nil } }
    var hasTiles: Bool { !tiles.isEmpty }
}

/// 窓より小さい絵を、真ん中に置く
private final class CenteringClipView: NSClipView {
    override func constrainBoundsRect(_ proposed: NSRect) -> NSRect {
        var r = super.constrainBoundsRect(proposed)
        guard let doc = documentView?.frame, r.width > 0 else { return r }
        // 等倍でにじまないように、画面の画素の境に合わせる
        let k = frame.width / r.width * (window?.backingScaleFactor ?? 2)
        if doc.width < r.width { r.origin.x = ((doc.width - r.width) / 2 * k).rounded() / k }
        if doc.height < r.height { r.origin.y = ((doc.height - r.height) / 2 * k).rounded() / k }
        return r
    }
}

private final class ZoomScrollView: NSScrollView {
    var onResize: (() -> Void)?
    var onScreen: (() -> Void)?
    /// ダブルクリックとスマートズーム(2本指のダブルタップ)
    var onToggle: ((NSPoint) -> Void)?

    override func setFrameSize(_ newSize: NSSize) {
        let old = frame.size
        super.setFrameSize(newSize)
        if old != newSize { onResize?() }
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        onScreen?()
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        onScreen?()
    }

    override func smartMagnify(with event: NSEvent) { onToggle?(contentView.convert(event.locationInWindow, from: nil)) }

    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 { onToggle?(contentView.convert(event.locationInWindow, from: nil)) } else { super.mouseDown(with: event) }
    }
}

/// 画像。等倍は、画像の1画素が画面の1画素(プレビュー.app の既定と同じ。Retina で撮った画面が、もとの大きさに見える)。
/// SVG は、絵の1が画面の1点
final class ImageDisplay: ZoomDisplay {
    private let scroll = ZoomScrollView()
    private let canvas = ImageCanvas()
    private var file: ImageFile
    var view: NSView { scroll }
    var onZoom: (() -> Void)?
    private(set) var isFit = true
    private var pinching = false
    private var watches: [NSObjectProtocol] = []

    private var full: CGImage?
    /// もとの大きさを読んでいる途中の印(中身が替わったら、前のものは捨てる)
    private var fullLoad: UUID?
    private var animation: AnimationStop?

    /// 止めるまで動く絵を止める印(ImageIO の呼び返しから見る)
    private final class AnimationStop { var stopped = false }

    private static let steps: [CGFloat] = [0.01, 0.02, 0.03, 0.05, 0.07, 0.1, 0.15, 0.2, 0.25, 0.33, 0.5, 0.67, 0.75, 1, 1.25, 1.5, 2, 3, 4, 6, 8, 12, 16, 24, 32]

    init(_ file: ImageFile) {
        self.file = file
        scroll.contentView = CenteringClipView()
        scroll.documentView = canvas
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = true
        scroll.autohidesScrollers = true
        // 幅を取るスクローラーだと、「全体」に合わせたあとで出て、また合わなくなる
        scroll.scrollerStyle = .overlay
        scroll.allowsMagnification = true
        scroll.onResize = { [weak self] in self?.resized() }
        scroll.onScreen = { [weak self] in self?.screenChanged() }
        scroll.onToggle = { [weak self] p in
            guard let self else { return }
            self.count("toggle")
            if self.isFit { self.set(1, at: p) } else { self.fit() }
        }
        scroll.contentView.postsBoundsChangedNotifications = true
        func watch(_ name: Notification.Name, _ object: NSView, _ f: @escaping @MainActor (ImageDisplay) -> Void) {
            watches.append(NotificationCenter.default.addObserver(forName: name, object: object, queue: nil) { [weak self] _ in
                MainActor.assumeIsolated { if let self { f(self) } }
            })
        }
        watch(NSView.boundsDidChangeNotification, scroll.contentView) { $0.moved() }
        watch(NSScrollView.willStartLiveMagnifyNotification, scroll) {
            $0.pinching = true
            $0.isFit = false
            $0.count("pinch")
        }
        watch(NSScrollView.didEndLiveMagnifyNotification, scroll) {
            $0.pinching = false
            $0.settle()
        }
        show()
    }

    func update(_ content: FileContent) -> Bool {
        guard case .image(let new) = content else { return false }
        let same = new.size == file.size && new.vector == file.vector
        file = new
        show()
        // 同じ大きさなら、見ているところと倍率を保つ
        if !same {
            resize()
            fit()
        }
        moved()
        return true
    }

    func close() {
        animation?.stopped = true
        watches.forEach(NotificationCenter.default.removeObserver)
        watches = []
        fullLoad = nil
    }

    private func count(_ use: String) { ViewerLog.write("zoom", ["by": use]) }

    private func show() {
        full = nil
        fullLoad = nil
        canvas.set(file)
        animate()
    }

    // MARK: 大きさ

    private var screenScale: CGFloat { scroll.window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2 }

    private func resize() {
        let k = file.vector ? 1 : 1 / screenScale
        let s = NSSize(width: file.size.width * k, height: file.size.height * k)
        if canvas.frame.size != s {
            canvas.setFrameSize(s)
            canvas.dropTiles()
        }
    }

    private var fitScale: CGFloat {
        let v = scroll.bounds.size, d = canvas.frame.size
        guard v.width > 1, v.height > 1, d.width > 0, d.height > 0 else { return 1 }
        return min(1, v.width / d.width, v.height / d.height)
    }

    private func resized() {
        limit()
        if isFit { fit() } else { moved() }
    }

    /// 窓に入った・画面の細かさが変わった
    private func screenChanged() {
        resize()
        resized()
        animate()
    }

    private func limit() {
        // 小さくするほうは、全体の 1/4 まで
        scroll.minMagnification = fitScale / 4
        scroll.maxMagnification = 32
    }

    // MARK: 倍率

    var zoom: CGFloat { scroll.magnification }

    func zoom(_ command: ZoomCommand) {
        count("\(command)")
        let now = zoom
        switch command {
        case .zoomIn: set(Self.steps.first { $0 > now * 1.01 } ?? 32)
        case .zoomOut: set(Self.steps.last { $0 < now * 0.99 } ?? 0)
        case .actual:
            set(1)
            // 全体が等倍で収まっていても、選んだのは等倍なので、幅が変わっても保つ
            isFit = false
        case .fit: fit()
        }
    }

    private func fit() {
        limit()
        scroll.magnification = fitScale
        isFit = true
        moved()
    }

    /// `at`(絵の上の場所)を動かさずに、倍率を変える。無ければ、見えているところの真ん中
    private func set(_ m: CGFloat, at: NSPoint? = nil) {
        let b = scroll.contentView.bounds
        scroll.setMagnification(m, centeredAt: at ?? NSPoint(x: b.midX, y: b.midY))
        settle()
    }

    /// 動かし終わった。全体の大きさに戻っていたら、「全体」とする
    private func settle() {
        isFit = abs(zoom / fitScale - 1) < 0.005
        moved()
    }

    /// 倍率か、見えているところが変わった
    private func moved() {
        onZoom?()
        let shown = CGFloat(file.preview.width)
        guard file.data != nil, !file.animated, shown < file.size.width, zoom * file.size.width > shown + 1 else {
            if canvas.hasTiles { canvas.dropTiles() }
            return
        }
        if let full { return canvas.show(full, in: scroll.contentView.bounds) }
        guard fullLoad == nil else { return }
        let id = UUID(), f = file, began = Date()
        fullLoad = id
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let image = f.full()
            DispatchQueue.main.async {
                ViewerLog.write("full", began: began, ["ok": image != nil, "w": Int(f.size.width), "h": Int(f.size.height)])
                // 読めなかったら、fullLoad を残して、動かすたびに読み直さない
                guard let self, self.fullLoad == id, let image else { return }
                self.full = image
                self.moved()
            }
        }
    }

    // MARK: 動く絵

    /// 窓に出ているあいだだけ動かす
    private func animate() {
        animation?.stopped = true
        animation = nil
        guard file.animated, let data = file.data, scroll.window != nil else { return }
        let stop = AnimationStop()
        animation = stop
        CGAnimateImageDataWithBlock(data as CFData, nil) { [weak self] _, image, end in
            guard let self, !stop.stopped else {
                end.pointee = true
                return
            }
            MainActor.assumeIsolated { self.canvas.frame(image) }
        }
    }

    #if DEBUG
    var scrollForTest: NSScrollView { scroll }
    /// 絵の上の割合の場所(左上が 0,0)が、窓のどこにあるか
    func placeForTest(_ x: CGFloat, _ y: CGFloat) -> NSPoint {
        canvas.convert(NSPoint(x: canvas.bounds.width * x, y: canvas.bounds.height * y), to: nil)
    }
    var stateForTest: String {
        "zoom=\(String(format: "%.3f", zoom)) fit=\(isFit) doc=\(Int(canvas.frame.width))x\(Int(canvas.frame.height)) "
            + "view=\(Int(scroll.bounds.width))x\(Int(scroll.bounds.height)) tiles=\(canvas.tileCount) preview=\(file.preview.width)x\(file.preview.height)"
    }
    #endif
}

// MARK: - 記録

/// ビューワーで開いた画像の記録(`$XDG_STATE_HOME/garenne/screen/viewer.jsonl`)。開くまでの長さと、拡大・縮小の使われ方を後から数える。
/// ファイルの名前は書かない。通知の記録(`notify.jsonl`)も、同じ形で書く
enum ViewerLog {
    private static let queue = DispatchQueue(label: "garenne.viewer.log", qos: .utility)

    static func write(_ t: String, to file: String = "viewer.jsonl", began: Date? = nil, _ fields: [String: Any]) {
        var f = fields
        let now = Date()
        if let began {
            f["began_ms"] = Int(began.timeIntervalSince1970 * 1000)
            f["ms"] = Int(now.timeIntervalSince(began) * 1000)
        }
        guard let line = line(t, now, f) else { return }
        queue.async { append(line, to: file) }
    }

    /// 書き終わるまで待つ(アプリが終わるときの記録に使う)
    static func append(_ t: String, to file: String, _ fields: [String: Any]) {
        if let line = line(t, Date(), fields) { append(line, to: file) }
    }

    private static func line(_ t: String, _ at: Date, _ fields: [String: Any]) -> Data? {
        let f = fields.merging(["t": t, "at_ms": Int(at.timeIntervalSince1970 * 1000)]) { $1 }
        return (try? JSONSerialization.data(withJSONObject: f, options: .sortedKeys)).map { $0 + [0x0A] }
    }

    private static func append(_ line: Data, to file: String) {
        let fd = open(Launch.stateDir() + "/" + file, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0o600)
        guard fd >= 0 else { return }
        line.withUnsafeBytes { _ = Darwin.write(fd, $0.baseAddress, $0.count) }
        Darwin.close(fd)
    }
}
