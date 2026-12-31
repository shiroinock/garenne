import AppKit
import CoreImage
import GarenneLogic
import GhosttyKit
import IOSurface
import SwiftUI
#if DEBUG
import WindowShot
#endif

// ワークスペースの一覧:開いているワークスペースを、窓いっぱいのタイルで出して切り替える。タイルには、ペインの並びのままの縮小した絵
// (隠れているものは、最後に見えていたとき)を出す。

/// 一覧を出しているか。メニューの命令からも触るので、共有の1つを使う
@MainActor
final class OverviewState: ObservableObject {
    static let shared = OverviewState()
    @Published private(set) var isOpen = false
    /// 選んでいるワークスペース。nil は、最後の「新しいワークスペース」(番号で持つと、開いているあいだに裏のワークスペースが
    /// 閉じたとき、別のタイルを指す)
    @Published var selected: UUID?
    /// 開いたときのワークスペース(「いまここ」と出す)
    private(set) var here: UUID?
    /// 横に並べている数(↑↓ で動く幅。並べたときに決まる)
    var columns = 1

    // ズーム。タイルの並び全体を、カメラのように拡大・縮小する(動かすのは絵だけで、下のペインの大きさには触らない)。

    /// 拡大した並びの、倍率と左上の位置
    struct Camera: Equatable {
        var scale: CGFloat = 1
        var offset = CGSize.zero
    }

    /// 描いているか(閉じたあとも、広がり終えるまで残す)
    @Published private(set) var mounted = false
    @Published private(set) var camera = Camera()
    /// 選んだタイルのほかのもの(ほかのタイル・文・後ろの幕)の濃さ
    @Published private(set) var reveal = 1.0
    /// 全体の濃さ(始めの位置が決まるまで見せない)
    @Published private(set) var solid = 1.0
    /// ペインの場所をふさぐ幕の濃さ。絵が本物に重なるところでは消しておく(ペインのすき間の色が、替わる瞬間に変わらないように)
    @Published private(set) var cover = 1.0
    /// 広がる・縮むタイル
    @Published private(set) var hero: UUID?
    /// 動いているあいだ、そのタイルの絵を、並びの外の1枚(本物と同じ大きさ)で見せる。並びの中の縮めた絵を広げると、画面の点への
    /// 丸めが残り、等倍になっても本物とわずかにずれる
    @Published private(set) var flying = false
    /// 広がるタイルを決めた(この変化が描かれてから、広げ始める)
    @Published private(set) var launch = 0
    /// 閉じているあいだに見せる並び(新しいワークスペースを作っても、広がっているタイルが動かないように)
    @Published private(set) var frozen: [WorkspaceLayout]?
    /// ペインの並ぶ場所(窓の中の位置)と、一覧の左上
    var area = CGRect.zero
    var origin = CGPoint.zero
    /// タイルの絵の位置(等倍のとき。一覧の左上から)
    private var tiles: [UUID?: CGRect] = [:]
    /// 始めの位置が決まるのを待っている
    private var pending = false
    /// 始めの位置に重ねて描いた(この変化が描かれてから、縮め始める)
    @Published private(set) var aligned = 0
    /// 動きを付けるときに増える(この変化と一緒に変わった値だけが動く)
    @Published private(set) var goal = 0
    /// 描き始めるたびに増える(前の並びを使い回さず、位置を必ず知らせ直すように)
    @Published private(set) var mount = 0
    /// 開くたびに増える(キーの受け手を作り直すため)
    @Published private(set) var opened = 0
    /// 開け閉めのたびに増える(途中で押し直したら、前の動きの終わりを見ない)
    private var turn = 0
    static var duration = 0.25
    static var move: Animation { .timingCurve(0.2, 0.8, 0.2, 1, duration: duration) }
    /// 幕は、開くときは絵が縮み始めたらすぐ出し、閉じるときは絵がほとんど広がってから消す
    static var coverIn: Animation { .linear(duration: duration * 0.1) }
    static var coverOut: Animation { .linear(duration: duration * 0.3).delay(duration * 0.6) }
    /// タイルの絵の、枠の内側の余白
    static let inset: CGFloat = 3

    /// 上に重ねたもの(ショートカットの一覧など)だけが残らないように、先に閉じる
    func toggle() {
        SwitcherState.closeSearch()
        isOpen ? close() : open()
    }

    func open() {
        guard !isOpen else { return }
        SwitcherState.closeSearch()
        Overlays.yield()
        let ws = Workspace.shared
        PaneSnapshots.shared.take(ws.panes)
        (selected, here) = (ws.current, ws.current)
        isOpen = true
        turn += 1
        opened += 1
        frozen = nil
        SwitcherState.releaseKeys()
        if mounted {
            // 広がっている途中:いまの見た目から縮める
            settle()
            goal += 1
            land()
        } else {
            mount += 1
            if still {
                settle()
            } else {
                // 並べてみて、自分のタイルの位置が決まってから始める(placed)
                (hero, flying, pending, reveal, solid, cover) = (ws.current, true, true, 0, 0, 0)
            }
            mounted = true
        }
    }

    /// タイルの絵の位置が決まった
    func placed(_ id: UUID?, _ rect: CGRect) {
        tiles[id] = rect
        guard pending, id == hero else { return }
        pending = false
        let now = turn
        DispatchQueue.main.async { [self] in
            guard now == turn else { return }
            // 本物にぴったり重ねて描いてから、縮める(begin)
            (camera, solid) = (fit(hero) ?? Camera(), 1)
            aligned += 1
        }
    }

    /// 始めの絵が描かれた
    func begin() {
        guard isOpen else { return }
        settle()
        goal += 1
        land()
    }

    func forget(_ id: UUID?) { tiles[id] = nil }

    /// 閉じて、手前のペインにキーを戻す
    func close() { leave {} }

    /// 閉じて `f` を行い、そのあと手前になったワークスペースのタイルを広げる
    func leave(_ f: () -> Void) {
        guard isOpen else { return f() }
        // 先に閉じたことにする(`f` の中でペインがキーを受けられるように)。見せる並びは、閉じる前のもの
        isOpen = false
        let before = Workspace.shared.spaces
        f()
        let to = Workspace.shared.current
        zoomIn(before.contains { $0.id == to } ? to : nil, before)
        Workspace.shared.refocus()
    }

    private var still: Bool { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }

    private func settle() { (camera, reveal, solid, cover) = (Camera(), 1, 1, 1) }

    /// そのタイルの絵を、ペインの場所にぴったり重ねるカメラ
    private func fit(_ id: UUID?) -> Camera? {
        guard let r = tiles[id]?.insetBy(dx: Self.inset, dy: Self.inset), r.width > 1, area.width > 1 else { return nil }
        let k = area.width / r.width
        return Camera(scale: k, offset: CGSize(width: area.minX - origin.x - r.minX * k, height: area.minY - origin.y - r.minY * k))
    }

    /// `id` のタイルを、ペインの場所まで広げて消す。`spaces` は、そのあいだ見せる並び
    private func zoomIn(_ id: UUID?, _ spaces: [WorkspaceLayout]) {
        turn += 1
        let now = turn, waiting = pending
        pending = false
        // まだ何も見せていないうちに閉じたら、動かさない
        guard !still, !waiting else { return end() }
        (frozen, hero, selected, flying) = (spaces, id, id, id != nil)
        launch += 1
    }

    /// 広がるタイルが、いまの場所に描かれた
    func rise() {
        guard mounted, !isOpen else { return }
        if let c = fit(hero) { camera = c }
        (reveal, cover) = (0, 0)
        goal += 1
        land()
    }

    /// ふだんは、動き終えたコマで片付ける(arrived)。動きの終わりが届かなかったときのために、時間でも片付ける
    private func land() {
        let now = turn
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.duration * 1.15 + 0.1) { [self] in if now == turn { settled() } }
    }

    /// 倍率が、終わりの値まで描かれた
    func arrived(_ scale: CGFloat) {
        guard mounted, !pending, scale == camera.scale else { return }
        // そのコマが画面に出てから片付ける
        let now = turn
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.03) { [self] in if now == turn { settled() } }
    }

    private func settled() {
        if isOpen { if flying { flying = false } } else if mounted { end() }
    }

    /// 並びの外の1枚の、倍率と位置
    var flight: Camera? {
        guard let r = tiles[hero]?.insetBy(dx: Self.inset, dy: Self.inset), r.width > 1, area.width > 1 else { return nil }
        return Camera(scale: camera.scale * r.width / area.width,
                      offset: CGSize(width: camera.offset.width + r.minX * camera.scale, height: camera.offset.height + r.minY * camera.scale))
    }

    private func end() {
        (mounted, frozen, flying) = (false, nil, false)
        tiles = [:]
        settle()
    }

    func move(_ step: Int) {
        let ids: [UUID?] = Workspace.shared.spaces.map(\.id) + [nil]
        // 選んでいたものが閉じていたら、いまのワークスペースから動く
        let at = ids.firstIndex(of: selected) ?? ids.firstIndex(of: Workspace.shared.current) ?? 0
        let next = at + step
        // 左右は端で折り返し、上下は端で止まる(1列のときは、上下も左右と同じに動く)
        if abs(step) == 1 { selected = ids[(next + ids.count) % ids.count] } else if ids.indices.contains(next) { selected = ids[next] }
    }

    /// そのタイルに切り替えて閉じる
    func pick(_ id: UUID?) {
        let ws = Workspace.shared
        // 選んでいたものが閉じていたら、何もしない(別のものへ移らないように)
        guard isOpen, id == nil || ws.spaces.contains(where: { $0.id == id }) else { return }
        // 本物を先に替えて、キーもすぐ渡す(その上で、絵が広がる)
        leave { if let id { ws.switchTo(id) } else { ws.newSpace() } }
    }
}

/// ペインの、最後に見えていたときの絵。ワークスペースを替えるときと、一覧を開くときに撮る
@MainActor
final class PaneSnapshots {
    static let shared = PaneSnapshots()
    private var images: [UUID: NSImage] = [:]
    private let context = CIContext()
    /// 縮めた絵の長い辺(ピクセル)
    private static let side: CGFloat = 900

    subscript(_ pane: UUID) -> NSImage? { images[pane] }

    func drop(_ pane: UUID) { images.removeValue(forKey: pane) }

    func take(_ panes: [Pane]) {
        for p in panes {
            // 窓に出ていないものは、前に撮ったものを残す
            guard let v = TerminalStore.shared.existing(p.id), v.window != nil, v.bounds.width > 1, v.bounds.height > 1,
                  let image = v is TerminalNSView ? terminal(v) : view(v) else { continue }
            images[p.id] = image
        }
    }

    /// ターミナル:libghostty は、描いた絵を IOSurface で layer の中身に置く
    private func terminal(_ v: NSView) -> NSImage? {
        guard let contents = v.layer?.contents, CFGetTypeID(contents as CFTypeRef) == IOSurfaceGetTypeID() else { return nil }
        let surface = unsafeDowncast(contents as AnyObject, to: IOSurface.self)
        let full = CIImage(ioSurface: surface)
        let scale = min(1, Self.side / max(full.extent.width, full.extent.height))
        let small = full.transformed(by: CGAffineTransform(scaleX: scale, y: scale), highQualityDownsample: true)
        // ここで描き終える(IOSurface は、次の絵に使い回される)
        return context.createCGImage(small, from: small.extent).map { NSImage(cgImage: $0, size: v.bounds.size) }
    }

    /// ビューワー(Quick Look の中身など、ほかのプロセスが描くものは写らない)
    private func view(_ v: NSView) -> NSImage? {
        guard let rep = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { return nil }
        v.cacheDisplay(in: v.bounds, to: rep)
        let image = NSImage(size: v.bounds.size)
        image.addRepresentation(rep)
        return image
    }
}

/// 窓に重ねる、ワークスペースの一覧
struct OverviewOverlay: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = OverviewState.shared
    @ObservedObject private var ws = Workspace.shared
    @AppStorage(StatusBarState.key) private var bar = true

    private static let gap: CGFloat = 20
    fileprivate static let space = "overview"
    /// タイルの、絵の下の文の高さ
    private static let caption: CGFloat = 62

    var body: some View {
        if state.mounted {
            GeometryReader { geo in
                let spaces = state.frozen ?? ws.spaces
                // 絵の縦横の比は、ペインの場所にそろえる(広げたときに、本物とぴったり重なるように)
                let area = state.area.width > 1 ? state.area.size : geo.size
                let ratio = area.height / max(area.width, 1), edge = 2 * OverviewState.inset
                // 大きさも位置も半端な数にしない(画面の点に丸められ、そのずれが、広げたときに本物とのずれになるので)
                let (columns, raw) = Self.fit(spaces.count + 1, in: geo.size, ratio: ratio)
                let width = raw.rounded(.down)
                let picture = CGSize(width: width, height: ((width - edge) * ratio + edge).rounded(.up))
                let edges = PaneEdges(leading: true, trailing: true, bottom: !bar)
                let margin = Self.margin(columns, width, in: geo.size.width)
                ZStack {
                    // 動いているあいだ、下の本物と絵が二重に見えないように、ペインの場所をふさぐ
                    // (新しく作ったものへは、広がる絵が無く、幕が消えると本物の地が出る。先に地と同じ色にしておき、間で暗くならないようにする)
                    Color(nsColor: .windowBackgroundColor)
                        .overlay { Color(nsColor: GhosttyRuntime.shared.background).opacity(!state.isOpen && state.hero == nil ? 1 - state.reveal : 0)
                            .animation(OverviewState.move, value: state.reveal) }
                        .frame(width: state.area.width, height: state.area.height)
                        .position(x: state.area.midX - geo.frame(in: .global).minX, y: state.area.midY - geo.frame(in: .global).minY)
                        .opacity(state.cover)
                        .animation(state.isOpen ? OverviewState.coverIn : OverviewState.coverOut, value: state.cover)
                    Rectangle().fill(.regularMaterial).opacity(state.reveal)
                    ScrollViewReader { scroll in
                        ScrollView {
                            TileGrid(columns: columns, tile: CGSize(width: width, height: picture.height + Self.caption), gap: Self.gap) {
                                ForEach(Array(spaces.enumerated()), id: \.element.id) { i, s in
                                    tile(s.id) { WorkspaceTile(space: s, number: i + 1, isCurrent: s.id == state.here, picture: picture,
                                                                     caption: Self.caption, area: area,
                                                                     edges: edges,
                                                                     reveal: state.reveal, flying: state.flying && state.hero == s.id, model: model) }
                                }
                                // 新しく作るときは絵が無いので、幕と一緒に消す(広がった印が、本物の上に残って急に消えないように)
                                tile(nil) { newTile(picture) }
                                    .opacity(state.isOpen ? 1 : state.cover).animation(state.isOpen ? nil : OverviewState.coverOut, value: state.cover)
                            }
                            .padding(.vertical, Self.gap)
                            .padding(.leading, margin)
                            .frame(maxWidth: .infinity, minHeight: geo.size.height, alignment: .leading)
                            // 余白のクリックは ScrollView が受けるので、中身の側で閉じる
                            .contentShape(Rectangle())
                            .onTapGesture { state.close() }
                        }
                        .onAppear { scroll.scrollTo(state.selected.map(\.uuidString) ?? "new") }
                        .scrollBounceBehavior(.basedOnSize)
                        // 外れているタイルへも広げられるように、切り取るのは外側(clipped)だけにする
                        .scrollClipDisabled()
                        // 閉じるときは動かさない(広げる先の位置が変わらないように)
                        .onChange(of: state.selected) { _, id in if state.isOpen { scroll.scrollTo(id.map(\.uuidString) ?? "new") } }
                    }
                    .coordinateSpace(.named(Self.space))
                    .scaleEffect(state.camera.scale, anchor: .topLeading)
                    .offset(state.camera.offset)
                    .modifier(Arrival(scale: state.camera.scale) { state.arrived($0) })
                    if state.flying, let s = spaces.first(where: { $0.id == state.hero }), let f = state.flight {
                        MiniPanes(node: s.root, scale: 1, edges: edges, focused: s.root.panes.count > 1 ? s.focused : nil, live: true, cover: state.cover, model: model)
                            .frame(width: area.width, height: area.height)
                            .scaleEffect(f.scale, anchor: .topLeading)
                            .offset(f.offset)
                            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                            .allowsHitTesting(false)
                            // 広がるタイルが替わったら、そのタイルの場所から始める
                            .id(s.id)
                    }
                    // 閉じ始めたら、キーは本物のペインが受ける
                    if state.isOpen { OverviewKeys().id(state.opened).frame(width: 0, height: 0).transition(.identity) }
                }
                .clipped()
                // 動きは値の変化に付ける(withAnimation だと、同じときに変わるほかの値と一緒に扱われて、動かずに終わることがある)
                .animation(OverviewState.move, value: state.goal)
                .opacity(state.solid)
                .onChange(of: state.aligned) { state.begin() }
                .onChange(of: state.launch) { state.rise() }
                .allowsHitTesting(state.isOpen)
                .onGeometryChange(for: CGPoint.self, of: { $0.frame(in: .global).origin }) { state.origin = $0 }
                .onChange(of: columns, initial: true) { _, c in state.columns = c }
            }
            .id(state.mount)
        }
    }

    /// スクロールせずに全部が入る、いちばん大きいタイル。小さくなりすぎるなら、スクロールさせる
    private static func fit(_ n: Int, in size: CGSize, ratio: CGFloat) -> (Int, CGFloat) {
        func width(_ c: Int) -> CGFloat {
            let rows = CGFloat((n + c - 1) / c)
            let byWidth = (size.width - gap * CGFloat(c + 1)) / CGFloat(c)
            let edge = 2 * OverviewState.inset
            let byHeight = ((size.height - gap * (rows + 1)) / rows - caption - edge) / max(ratio, 0.1) + edge
            return min(byWidth, byHeight)
        }
        let best = (1...n).max { width($0) < width($1) } ?? 1
        // 1枚だけのときに、窓とほとんど同じ大きさにならないように
        if width(best) >= 200 { return (best, min(width(best), size.width * 0.45)) }
        let c = max(1, Int((size.width - gap) / (200 + gap)))
        return (c, max(120, (size.width - gap * CGFloat(c + 1)) / CGFloat(c)))
    }

    /// 並びを真ん中に置く、左の余白(整数)
    private static func margin(_ columns: Int, _ width: CGFloat, in total: CGFloat) -> CGFloat {
        let used: CGFloat = CGFloat(columns) * (width + gap) - gap
        return max(gap, ((total - used) / 2).rounded(.down))
    }

    private func tile(_ i: UUID?, @ViewBuilder _ content: () -> some View) -> some View {
        content()
            .padding(6)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(state.selected == i ? Color.accentColor.opacity(0.22 * state.reveal) : .clear))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(state.selected == i ? Color.accentColor.opacity(state.reveal) : .clear, lineWidth: 3))
            .padding(-6)
            // 広がる・縮むタイルだけは、いつも見せる(中の文は、タイルの側で薄くする)
            .opacity(state.hero == i ? 1 : state.reveal)
            .zIndex(state.hero == i ? 1 : 0)
            .contentShape(Rectangle())
            .onTapGesture { state.pick(i) }
            .id(i.map(\.uuidString) ?? "new")
    }

    private func newTile(_ picture: CGSize) -> some View {
        VStack(spacing: 6) {
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(.secondary.opacity(0.5), style: StrokeStyle(lineWidth: 1.5, dash: [6, 5]))
                .overlay { Image(systemName: "plus").font(.system(size: 28)).foregroundStyle(.secondary) }
                .frame(width: picture.width, height: picture.height)
                .modifier(TilePlace(id: nil))
            Text("新しいワークスペース").font(.callout).foregroundStyle(.secondary)
                .frame(width: picture.width, height: Self.caption - 6, alignment: .topLeading)
        }
    }
}

/// 倍率の動きが、終わりの値まで描かれたら知らせる
private struct Arrival: ViewModifier, Animatable {
    var scale: CGFloat
    let done: (CGFloat) -> Void
    private let goal: CGFloat

    init(scale: CGFloat, done: @escaping (CGFloat) -> Void) {
        (self.scale, goal, self.done) = (scale, scale, done)
    }

    nonisolated var animatableData: CGFloat {
        get { scale }
        set { scale = newValue }
    }

    func body(content: Content) -> some View {
        content.onChange(of: scale == goal) { _, there in if there { done(goal) } }
    }
}

/// 同じ大きさのタイルを、左上から並べる。スクロールで外れているタイルも作る(LazyVGrid は作らないので、そこへ広げられない)
private struct TileGrid: Layout {
    let columns: Int
    let tile: CGSize
    let gap: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = (subviews.count + columns - 1) / columns
        return CGSize(width: CGFloat(columns) * (tile.width + gap) - gap, height: max(0, CGFloat(rows) * (tile.height + gap) - gap))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (i, v) in subviews.enumerated() {
            let at = CGPoint(x: bounds.minX + CGFloat(i % columns) * (tile.width + gap), y: bounds.minY + CGFloat(i / columns) * (tile.height + gap))
            v.place(at: at, proposal: ProposedViewSize(tile))
        }
    }
}

/// ワークスペース1つのタイル
struct WorkspaceTile: View {
    let space: WorkspaceLayout
    let number: Int
    let isCurrent: Bool
    let picture: CGSize
    let caption: CGFloat
    /// 本物のペインの場所の大きさと、窓の縁
    let area: CGSize
    let edges: PaneEdges
    /// 絵のほかのものの濃さ
    let reveal: Double
    /// 絵は、並びの外の1枚が見せている
    let flying: Bool
    @ObservedObject var model: SessionsModel

    var body: some View {
        let panes = space.root.panes
        let sessions = panes.compactMap { model.session(in: $0.content) }
        // 手前のペインのタスクを先に
        let tasks = ([space.focused] + panes.map(\.id)).compactMap { id in panes.first { $0.id == id } }
            .compactMap { model.task(of: $0.content) }
            .reduce(into: [TaskView]()) { all, t in if !all.contains(where: { $0.id == t.id }) { all.append(t) } }
        let waits = sessions.contains { s in model.waiting.contains { $0.id == s.id } }
            || model.asks.contains { a in a.onlyHuman && (tasks.contains { $0.id == a.task } || sessions.contains { $0.id == a.from }) }
        let works = sessions.contains { $0.activity?.state == "working" && !$0.isEnded }
        VStack(alignment: .leading, spacing: 6) {
            // 本物と同じ大きさで並べてから縮める(ズームで等倍になったとき、本物とぴったり同じに見えるように)
            let scale = (picture.width - 2 * OverviewState.inset) / max(area.width, 1)
            MiniPanes(node: space.root, scale: scale, edges: edges, focused: panes.count > 1 ? space.focused : nil, live: false, model: model)
                .opacity(flying ? 0 : 1)
                .frame(width: area.width, height: area.height)
                .scaleEffect(scale, anchor: .topLeading)
                .frame(width: area.width * scale, height: area.height * scale, alignment: .topLeading)
                .padding(OverviewState.inset)
                .frame(width: picture.width, height: picture.height, alignment: .topLeading)
                .background(Color(nsColor: .windowBackgroundColor).opacity(reveal))
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(waits ? Color.orange : Color(nsColor: .separatorColor), lineWidth: waits ? 2 : 1).opacity(reveal))
                .modifier(TilePlace(id: space.id))
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text("\(number)").font(.caption.monospacedDigit().bold()).foregroundStyle(.secondary)
                    Text(space.name).font(.callout.weight(isCurrent ? .bold : .medium)).lineLimit(1)
                    if isCurrent { Text("いまここ").font(.caption2).foregroundStyle(.secondary).fixedSize() }
                    Spacer(minLength: 0)
                    if waits {
                        Label("待っている", systemImage: "hand.raised.fill").font(.caption).foregroundStyle(.orange).fixedSize()
                            .help("人の答えを待っているものがある")
                    }
                    if works {
                        // 待っているものもあれば、印だけにする
                        Label("動いている", systemImage: "circle.dotted").labelStyle(TileMark(short: waits)).font(.caption).foregroundStyle(.green).fixedSize()
                            .help("エージェントが動いている")
                    }
                }
                if let t = tasks.first {
                    HStack(spacing: 6) {
                        Text(t.title).font(.caption.weight(.semibold)).lineLimit(1)
                        if tasks.count > 1 { Text("ほか \(tasks.count - 1)").font(.caption2).foregroundStyle(.secondary).fixedSize() }
                    }
                    TaskProgress(task: t, asks: model.asks.filter { $0.task == t.id }, leadRuns: model.leadRuns(t))
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .frame(width: picture.width, height: caption - 6, alignment: .topLeading)
            .opacity(reveal)
        }
    }
}

/// タイルの絵の位置を、ズームのために知らせる
private struct TilePlace: ViewModifier {
    let id: UUID?

    func body(content: Content) -> some View {
        content
            .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .named(OverviewOverlay.space)) }) { OverviewState.shared.placed(id, $0) }
            .onDisappear { OverviewState.shared.forget(id) }
    }
}

/// 印と文。`short` なら印だけ
private struct TileMark: LabelStyle {
    let short: Bool
    func makeBody(configuration c: Configuration) -> some View {
        HStack(spacing: 4) {
            c.icon
            if !short { c.title }
        }
    }
}

/// ペインの並びのままの絵(本物と同じ大きさ)。撮れていないペインは、枠と名前で出す
private struct MiniPanes: View {
    let node: PaneNode
    /// このあと縮められる割合(名前は、縮んでも読めるように、その分大きく出す)
    let scale: CGFloat
    let edges: PaneEdges
    /// 枠の色で示す、手前のペイン
    let focused: UUID?
    /// 撮った絵でなく、ターミナルのいまの絵を映す
    let live: Bool
    /// 下の本物を隠している濃さ(知らせの帯の地だけに使う)
    var cover = 1.0
    @ObservedObject var model: SessionsModel

    var body: some View {
        switch node {
        case .leaf(let p):
            let inset = p.content.isTerminal ? PaneFrame.inset : 0, shape = PaneFrame.shape(edges)
            VStack(spacing: 0) {
                // 上に知らせが出ているペインは、ターミナルがその下にある
                if case .session(let id) = p.content { NoticeBanner(session: id, model: model, cover: cover) }
                GeometryReader { g in
                    let room = CGSize(width: max(0, g.size.width - 2 * inset), height: max(0, g.size.height - 2 * inset))
                    if live, let v = TerminalStore.shared.existing(p.id) as? TerminalNSView, v.layer?.contents != nil {
                        TerminalMirror(terminal: v)
                            .frame(width: min(v.bounds.width, room.width), height: min(v.bounds.height, room.height))
                            .frame(width: room.width, height: room.height, alignment: .topLeading)
                            .padding(inset)
                    } else if let image = PaneSnapshots.shared[p.id] {
                        Image(nsImage: image).resizable().interpolation(.high).aspectRatio(contentMode: .fit)
                            .frame(width: room.width, height: room.height, alignment: .topLeading)
                            .padding(inset)
                    } else {
                        VStack(spacing: 4) {
                            Image(systemName: p.content.symbol)
                            Text(p.content.title).font(.caption).lineLimit(2).multilineTextAlignment(.center)
                        }
                        .foregroundStyle(.secondary)
                        .frame(width: g.size.width * scale, height: g.size.height * scale)
                        .scaleEffect(1 / max(scale, 0.01), anchor: .topLeading)
                    }
                }
                .background(p.content.isTerminal ? Color(nsColor: GhosttyRuntime.shared.background) : Color(nsColor: .textBackgroundColor))
            }
            .clipShape(shape)
            .overlay { shape.strokeBorder(PaneFrame.border(focused == p.id), lineWidth: 1) }
        case .split(_, let axis, let ratio, let a, let b):
            GeometryReader { g in
                let gap = PaneFrame.gap, (ea, eb) = edges.split(axis)
                let total = (axis == .horizontal ? g.size.width : g.size.height) - gap
                let first = max(0, total * ratio), second = max(0, total - first)
                let layout = axis == .horizontal ? AnyLayout(HStackLayout(spacing: gap)) : AnyLayout(VStackLayout(spacing: gap))
                layout {
                    AnyView(MiniPanes(node: a, scale: scale, edges: ea, focused: focused, live: live, cover: cover, model: model))
                        .frame(width: axis == .horizontal ? first : nil, height: axis == .vertical ? first : nil)
                    AnyView(MiniPanes(node: b, scale: scale, edges: eb, focused: focused, live: live, cover: cover, model: model))
                        .frame(width: axis == .horizontal ? second : nil, height: axis == .vertical ? second : nil)
                }
            }
        }
    }
}

/// ターミナルのいまの絵を、もう1か所に映す。libghostty が描いた面(IOSurface)をそのまま layer に置くので、写す手間が無く、色も
/// 中身も本物と同じになる(隠れているターミナルも、最後に描いた面を持っている)
private struct TerminalMirror: NSViewRepresentable {
    let terminal: TerminalNSView

    func makeNSView(context: Context) -> Mirror { Mirror(terminal) }
    func updateNSView(_ v: Mirror, context: Context) { v.follow() }

    final class Mirror: NSView {
        private weak var source: TerminalNSView?
        private var link: CADisplayLink?

        init(_ source: TerminalNSView) {
            self.source = source
            super.init(frame: .zero)
            wantsLayer = true
            layer?.contentsGravity = .topLeft
            layer?.minificationFilter = .trilinear
        }

        @available(*, unavailable) required init?(coder: NSCoder) { fatalError("使わない") }

        override func hitTest(_ p: NSPoint) -> NSView? { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            link?.invalidate()
            link = nil
            guard window != nil else { return }
            follow()
            link = displayLink(target: self, selector: #selector(follow))
            link?.add(to: .main, forMode: .common)
        }

        @objc func follow() {
            guard let from = source?.layer, let layer, layer.contents as AnyObject !== from.contents as AnyObject else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            layer.contentsScale = from.contentsScale
            layer.contents = from.contents
            CATransaction.commit()
        }
    }
}

/// 一覧を開いているあいだの、キーの受け手
private struct OverviewKeys: NSViewRepresentable {
    func makeNSView(context: Context) -> KeyView { KeyView() }
    func updateNSView(_ v: KeyView, context: Context) {}

    final class KeyView: NSView {
        override var acceptsFirstResponder: Bool { true }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            window?.makeFirstResponder(self)
        }

        override func keyDown(with event: NSEvent) {
            let state = OverviewState.shared
            let chars = event.charactersIgnoringModifiers
            switch OverviewKey(code: event.keyCode, chars: chars, plain: event.modifierFlags.isDisjoint(with: [.command, .control, .option])) {
            case .left: state.move(-1)
            case .right: state.move(1)
            case .down: state.move(state.columns)
            case .up: state.move(-state.columns)
            case .open: state.pick(state.selected)
            case .close: state.close()
            // 数字は、そのワークスペースへ(⌘1〜⌘9 と同じ番号)
            case .go: if let n = Int(chars ?? ""), n <= Workspace.shared.spaces.count { state.pick(Workspace.shared.spaces[n - 1].id) }
            case nil: break
            }
        }
    }
}

#if DEBUG
extension SelfTest {
    /// 一覧のズームの試し(GARENNE_SELFTEST=zoom)。遅くした動きを途中で撮り、ふつうの速さで続けて押したときの落ち着き先・キーの
    /// 受け手・ターミナルの大きさ・コマ落ちを見る
    static func zoom() {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let ws = Workspace.shared, st = OverviewState.shared
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            RunLoop.main.add(Timer(timeInterval: t, repeats: false) { _ in MainActor.assumeIsolated { f() } }, forMode: .common)
        }
        func main() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func shot(_ name: String) {
            SelfTest.shoot(main(), "\(shots)/\(name).png", wait: false)
        }
        func surface() -> TerminalNSView? { ws.focusedPane.flatMap { TerminalStore.shared.view(for: $0) as? TerminalNSView } }
        func fill(_ color: Int) {
            guard let s = surface()?.surface else { return }
            let t = "\nclear; for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18; do printf '\\033[3\(color)m%s garenne the quick brown fox jumps over the lazy dog 0123456789\\033[0m\\n' $i; done\n"
            t.withCString { ghostty_surface_text(s, $0, UInt(strlen($0))) }
        }
        func check(_ name: String, _ ok: Bool) {
            log("SELFTEST \(ok ? "ok" : "BAD") \(name) open=\(st.isOpen) mounted=\(st.mounted) scale=\(st.camera.scale) reveal=\(st.reveal) space=\(ws.space.name) "
                + "responder=\(main()?.firstResponder.map { "\(Swift.type(of: $0))" } ?? "-")")
        }
        /// `t` 秒から、`ok` になるのを `limit` 秒まで待って確かめる(遅い Mac では、決まった時刻にはまだ届いていないことがある)
        func soon(_ t: Double, _ limit: Double, _ name: String, _ ok: @escaping @MainActor () -> Bool) {
            step(t) {
                let end = Date().addingTimeInterval(limit)
                @MainActor func look() {
                    if ok() || Date() > end { return check(name, ok()) }
                    RunLoop.main.add(Timer(timeInterval: 0.02, repeats: false) { _ in MainActor.assumeIsolated { look() } }, forMode: .common)
                }
                look()
            }
        }
        let normal = OverviewState.duration, frames = FrameWatch()
        var ids: [UUID] = [], sizes: [NSSize] = []
        log("SELFTEST start")
        step(1.5) { main()?.setFrame(NSRect(x: 80, y: 140, width: 1200, height: 760), display: true) }
        step(2.5) { fill(2); ws.split(.horizontal) }
        step(3.5) { fill(3) }
        step(4) { ids.append(ws.current); ws.newSpace() }
        step(5) { fill(5); ids.append(ws.current) }
        step(5.6) { ws.newSpace() }
        step(6.4) { fill(6); ids.append(ws.current); ws.switchTo(ids[0]) }
        step(7.2) { shot("0-before"); sizes.append(surface()?.frame.size ?? .zero); OverviewState.duration = 900 }
        // 始まりの絵が、本物とぴったり重なっているか(ほとんど動かない速さで撮る)
        step(7.3) { st.open() }
        step(7.4) { shot("0-start") }
        step(7.5) { OverviewState.duration = 0.02; st.close() }
        step(7.58) { OverviewState.duration = 2 }
        step(7.6) { st.open() }
        for (i, t) in [7.75, 8.0, 8.3, 8.7].enumerated() { step(t) { shot("1-opening-\(i)") } }
        step(10.2) { shot("2-open"); check("open", st.isOpen && st.camera == .init()) }
        step(10.6) { st.pick(ids[1]) }
        // キーは、絵が広がり終わる(2秒)のを待たずに渡る
        soon(10.7, 1.2, "picked") { st.mounted && ws.current == ids[1] && surface() === main()?.firstResponder }
        for (i, t) in [10.9, 11.2, 11.6, 12.2].enumerated() { step(t) { shot("3-picking-\(i)") } }
        step(13.35) { shot("4-after"); check("settled", !st.mounted) }
        step(13.6) { OverviewState.duration = normal; ws.switchTo(ids[0]) }
        // esc は元のタイルから。途中で押し直しても、続けて押しても、最後に押したとおりになる
        step(14) { st.open() }
        step(14.1) { st.close() }
        step(14.2) { st.open() }
        step(14.8) { check("reopened", main()?.firstResponder.map { "\(Swift.type(of: $0))" } == "KeyView" && st.isOpen && st.mounted && st.camera == .init() && st.reveal == 1 && st.solid == 1) }
        step(14.9) { st.close(); st.open(); st.close() }
        step(15.6) { check("closed", !st.isOpen && !st.mounted && ws.current == ids[0] && surface() === main()?.firstResponder) }
        step(15.7) { st.open(); st.close() }
        step(15.9) { check("at-once", !st.isOpen && !st.mounted) }
        step(16) { st.open() }
        step(16.1) { st.pick(ids[2]) }
        step(16.7) { check("picked-midway", ws.current == ids[2] && !st.mounted && surface() === main()?.firstResponder) }
        // ⌘1〜⌘9 のように、一覧の外の命令で替えたときも、行き先のタイルが広がる
        step(16.75) { st.open() }
        step(17.15) { SwitcherState.command { ws.switchTo(ids[1]) }; check("command", st.mounted && st.hero == ids[1] && ws.current == ids[1]) }
        for i in 0..<6 {
            step(17.6 + Double(i) * 0.6) { frames.start(main()); if i % 2 == 0 { st.open() } else { st.pick(ids[i / 2 % 2]) } }
            step(18 + Double(i) * 0.6) { log("SELFTEST frames \(i % 2 == 0 ? "open" : "pick") \(frames.stop())") }
        }
        step(21.5) { ws.switchTo(ids[0]) }
        step(21.7) {
            sizes.append(surface()?.frame.size ?? .zero)
            check("size \(sizes)", sizes[0] == sizes[1])
            st.open()
        }
        step(22.1) { let n = ws.spaces.count; OverviewState.duration = 2; st.pick(nil); check("new", ws.spaces.count == n + 1) }
        step(22.7) { shot("5-new") }
        step(24.8) { OverviewState.duration = normal; check("new-settled", !st.mounted) }
        // スクロールする狭い窓で、見えていないタイルへ移る・見えていない元のタイルへ戻る
        step(25) { main()?.setFrame(NSRect(x: 80, y: 140, width: 480, height: 420), display: true); for _ in 0..<4 { ws.newSpace() } }
        step(26) { ws.switchTo(ids[0]); st.open() }
        step(26.5) { shot("6a-top"); log("SELFTEST narrow scale=\(st.camera.scale) solid=\(st.solid) reveal=\(st.reveal) area=\(st.area)") }
        step(26.7) { st.selected = nil }
        step(27) { shot("6-scrolled") }
        step(27.4) { OverviewState.duration = 2; st.close() }
        soon(27.5, 1.2, "far-back") { st.camera.offset.height > 0 && st.camera.scale > 1 }
        step(27.6) { shot("7-far-back") }
        step(30) { check("far-settled", !st.mounted && ws.current == ids[0]); OverviewState.duration = normal; log("SELFTEST done") }
    }

    /// 一覧から戻るところの試し(GARENNE_SELFTEST=zoomback)。ふつうの速さで閉じて、出たコマを全部書き出す(戻り方ごとのフォルダ。
    /// 名前は、番号と、閉じると押してからのミリ秒)
    static func zoomBack() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let ws = Workspace.shared, st = OverviewState.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func main() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func type(_ text: String) {
            guard let v = ws.focusedPane.flatMap({ TerminalStore.shared.view(for: $0) as? TerminalNSView }), let s = v.surface else { return }
            text.withCString { ghostty_surface_text(s, $0, UInt(strlen($0))) }
        }
        /// 色の付いた字で埋める。カーソルは点滅させない(コマの差に混ざらないように)
        func fill(_ color: Int) {
            type("clear; printf '\\033[2 q'; for i in $(seq 1 24); do printf '\\033[3\(color)m%s garenne the quick brown fox jumps over the lazy dog 0123456789\\033[0m\\n' $i; done\n")
        }
        /// `settles` は、重なったあとに変わらないはずか(新しいシェルは、立ってから字を出す)
        func record(_ name: String, settles: Bool = true, _ close: () -> Void) async {
            st.open()
            await rest(0.8)
            guard let w = main() else { return }
            let r = WindowRecorder()
            do { try await r.start(w) } catch { return log("SELFTEST BAD record \(name) \(error)") }
            await rest(0.25)
            let zero = CACurrentMediaTime()
            close()
            await rest(1.1)
            let k = w.backingScaleFactor, area = st.area.applying(CGAffineTransform(scaleX: k, y: k))
            let got = await r.stop(into: "\(shots)/\(name)", zero: zero, area: area)
            // 広がり終わりに、一度明るくなってから暗く沈まないか(終わりの明るさより明るい分は、数えない)
            let end = got.last?.light ?? 0
            var top = 0.0, dip = 0.0
            for f in got where f.ms >= 100 {
                top = max(top, min(f.light, end))
                if f.ms > 200 { dip = max(dip, top - f.light) }
            }
            // 重なったら、もう変わらないか(流れ続ける出力の分は残る)と、ずれた所で止まってから替わっていないか。遅い Mac でも、0.8 秒
            // までには重なる
            let look = Settling(got.filter { $0.ms >= 0 }.map { ($0.ms, $0.diff) }, before: got.last { $0.ms < 0 }?.diff)
            let settled = look.map { $0.isClean && $0.landed <= 800 } == true
            log("SELFTEST \(got.count > 9 && !st.mounted && dip < 2 && (settled || !settles) ? "ok" : "BAD") \(name) frames=\(got.count) dip=\(dip) landed=\(look.map { "\($0.landed)ms" } ?? "-") left=\(look?.left ?? 99) stuck=\(look?.stuck ?? 0)ms area=\(area)")
        }
        log("SELFTEST start")
        await rest(1.5)
        main()?.setFrame(NSRect(x: 80, y: 140, width: 1200, height: 760), display: true)
        await rest(1)
        fill(2); ws.split(.horizontal)
        await rest(1)
        fill(3)
        await rest(0.5)
        let first = ws.current
        ws.newSpace()
        await rest(1)
        fill(5)
        await rest(0.8)
        let second = ws.current
        ws.newSpace()
        await rest(1)
        type("i=100000; while :; do i=$((i+1)); printf '\\033[36m%s streaming the quick brown fox 0123456789\\033[0m\\n' $i; sleep 0.03; done\n")
        await rest(1)
        let busy = ws.current
        ws.switchTo(first)
        await rest(0.6)
        await record("same") { st.close() }
        await record("other") { st.pick(second) }
        await record("to-busy") { st.pick(busy) }
        await rest(0.5)
        await record("busy") { st.close() }
        ws.switchTo(first)
        await rest(0.5)
        // 上に知らせの出ているペイン(たたんだとき・開いたとき)。中身はペインに開いてから読まれるので、数で探す
        let model = SessionsModel.shared
        if let s = model.sessions.first(where: { $0.unread > 0 && !$0.isEnded }) {
            ws.newSpace()
            ws.open(.session(s.id))
            await rest(1.5)
            if (model.notices[s.id] ?? []).isEmpty { log("SELFTEST BAD banner-empty") }
            await record("banner") { st.close() }
            model.openNotices.insert(s.id)
            await rest(0.5)
            // 開いた中身は、本物に替わるときに 1〜2 ピクセルずれることがある(スクロールの中の位置の丸めの違い)ので、そこは見ない
            await record("banner-open", settles: false) { st.close() }
        } else {
            log("SELFTEST BAD no-banner")
        }
        await record("new", settles: false) { st.pick(nil) }
        log("SELFTEST done")
    }
}
#endif
