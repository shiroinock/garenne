import AppKit
import CoreImage
import IOSurface
import SwiftUI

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
    /// 横に並べている数(↑↓ で動く幅。並べたときに決まる)
    var columns = 1

    func toggle() { isOpen ? close() : open() }

    func open() {
        guard !isOpen else { return }
        SwitcherState.shared.close()
        InboxState.shared.close()
        BoardState.shared.close()
        WaitingState.shared.isOpen = false
        let ws = Workspace.shared
        PaneSnapshots.shared.take(ws.panes)
        selected = ws.current
        isOpen = true
        SwitcherState.releaseKeys()
    }

    /// 閉じて、手前のペインにキーを戻す
    func close() {
        guard isOpen else { return }
        isOpen = false
        Workspace.shared.refocus()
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
        isOpen = false
        if let id { ws.switchTo(id) } else { ws.newSpace() }
        ws.refocus()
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

    private static let gap: CGFloat = 20
    /// タイルの、絵の下の文の高さ
    private static let caption: CGFloat = 62

    var body: some View {
        if state.isOpen {
            GeometryReader { geo in
                let n = ws.spaces.count + 1
                let (columns, width) = Self.fit(n, in: geo.size)
                let picture = CGSize(width: width, height: width * geo.size.height / max(geo.size.width, 1))
                ZStack {
                    Rectangle().fill(.regularMaterial)
                    ScrollViewReader { scroll in
                        ScrollView {
                            LazyVGrid(columns: Array(repeating: GridItem(.fixed(width), spacing: Self.gap), count: columns), spacing: Self.gap) {
                                ForEach(Array(ws.spaces.enumerated()), id: \.element.id) { i, s in
                                    tile(s.id) { WorkspaceTile(space: s, number: i + 1, isCurrent: s.id == ws.current, picture: picture,
                                                                     caption: Self.caption, model: model) }
                                }
                                tile(nil) { newTile(picture) }
                            }
                            .padding(Self.gap)
                            .frame(maxWidth: .infinity, minHeight: geo.size.height)
                            // 余白のクリックは ScrollView が受けるので、中身の側で閉じる
                            .contentShape(Rectangle())
                            .onTapGesture { state.close() }
                        }
                        .onAppear { scroll.scrollTo(state.selected.map(\.uuidString) ?? "new") }
                        .scrollBounceBehavior(.basedOnSize)
                        .onChange(of: state.selected) { _, id in scroll.scrollTo(id.map(\.uuidString) ?? "new") }
                    }
                    OverviewKeys().frame(width: 0, height: 0)
                }
                .onAppear { state.columns = columns }
                .onChange(of: columns) { _, c in state.columns = c }
            }
        }
    }

    /// スクロールせずに全部が入る、いちばん大きいタイル。小さくなりすぎるなら、スクロールさせる
    private static func fit(_ n: Int, in size: CGSize) -> (Int, CGFloat) {
        let ratio = size.height / max(size.width, 1)
        func width(_ c: Int) -> CGFloat {
            let rows = CGFloat((n + c - 1) / c)
            let byWidth = (size.width - gap * CGFloat(c + 1)) / CGFloat(c)
            let byHeight = ((size.height - gap * (rows + 1)) / rows - caption) / max(ratio, 0.1)
            return min(byWidth, byHeight)
        }
        let best = (1...n).max { width($0) < width($1) } ?? 1
        // 1枚だけのときに、窓とほとんど同じ大きさにならないように
        if width(best) >= 200 { return (best, min(width(best), size.width * 0.45)) }
        let c = max(1, Int((size.width - gap) / (200 + gap)))
        return (c, max(120, (size.width - gap * CGFloat(c + 1)) / CGFloat(c)))
    }

    private func tile(_ i: UUID?, @ViewBuilder _ content: () -> some View) -> some View {
        content()
            .padding(6)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(state.selected == i ? Color.accentColor.opacity(0.22) : .clear))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(state.selected == i ? Color.accentColor : .clear, lineWidth: 3))
            .padding(-6)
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
            Text("新しいワークスペース").font(.callout).foregroundStyle(.secondary)
                .frame(width: picture.width, height: Self.caption - 6, alignment: .topLeading)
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
            MiniPanes(node: space.root, model: model)
                .padding(3)
                .frame(width: picture.width, height: picture.height)
                .background(Color(nsColor: .windowBackgroundColor))
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(waits ? Color.orange : Color(nsColor: .separatorColor), lineWidth: waits ? 2 : 1))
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
        }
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

/// ペインの並びのままの、縮小した絵。撮れていないペインは、枠と名前で出す
private struct MiniPanes: View {
    let node: PaneNode
    @ObservedObject var model: SessionsModel

    var body: some View {
        switch node {
        case .leaf(let p):
            GeometryReader { g in
                if let image = PaneSnapshots.shared[p.id] {
                    Image(nsImage: image).resizable().interpolation(.high).aspectRatio(contentMode: .fit)
                        .frame(width: g.size.width, height: g.size.height, alignment: .topLeading)
                } else {
                    VStack(spacing: 4) {
                        Image(systemName: p.content.symbol)
                        Text(p.content.title).font(.caption).lineLimit(2).multilineTextAlignment(.center)
                    }
                    .foregroundStyle(.secondary)
                    .frame(width: g.size.width, height: g.size.height)
                }
            }
            .background(p.content.isTerminal ? Color(nsColor: GhosttyRuntime.shared.background) : Color(nsColor: .textBackgroundColor))
            .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
        case .split(_, let axis, let ratio, let a, let b):
            GeometryReader { g in
                let total = (axis == .horizontal ? g.size.width : g.size.height) - 3
                let first = max(0, total * ratio), second = max(0, total - first)
                let layout = axis == .horizontal ? AnyLayout(HStackLayout(spacing: 3)) : AnyLayout(VStackLayout(spacing: 3))
                layout {
                    AnyView(MiniPanes(node: a, model: model))
                        .frame(width: axis == .horizontal ? first : nil, height: axis == .vertical ? first : nil)
                    AnyView(MiniPanes(node: b, model: model))
                        .frame(width: axis == .horizontal ? second : nil, height: axis == .vertical ? second : nil)
                }
            }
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
            switch event.keyCode {
            case 123: state.move(-1)
            case 124: state.move(1)
            case 125: state.move(state.columns)
            case 126: state.move(-state.columns)
            case 36, 76: state.pick(state.selected)
            case 53: state.close()
            default:
                // 数字は、そのワークスペースへ(⌘1〜⌘9 と同じ番号)
                if event.modifierFlags.isDisjoint(with: [.command, .control, .option]),
                   let n = Int(event.charactersIgnoringModifiers ?? ""), n >= 1, n <= Workspace.shared.spaces.count { state.pick(Workspace.shared.spaces[n - 1].id) }
            }
        }
    }
}
