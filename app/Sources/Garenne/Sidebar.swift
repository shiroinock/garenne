import AppKit
import GhosttyKit
import SwiftUI

// 右のサイドバー(設計の文書(非公開)の「5. 画面」):チケットと routine を出す。ペインの横に並べ、
// 開いたままペインで打てる。キーは、サイドバーを押すまで取らない。

@MainActor
final class SidebarState: ObservableObject {
    static let shared = SidebarState()
    enum Tab: String, Codable, CaseIterable { case board }

    @Published private(set) var isOpen: Bool
    /// 右の端から出てきているか(動きを付けて変える)
    @Published private(set) var shown: Bool
    /// ペインを縮めて、場所を空けているか
    @Published private(set) var settled: Bool
    /// 滑っている途中か
    @Published private(set) var moving = false
    /// 閉じ終わるたびに増える。見えないうちに中身を作り直し、次に開くときは一覧の先頭から見せる
    @Published private(set) var round = 0
    /// 中身を組み立ててあるタブ。閉じているあいだに、どちらも窓の外で組み立てておく(チケットが何十件もあると、組み立てに数百ミリ秒
    /// かかり、滑り出しに重なると止まって見える)。開いて着いたら、出しているものだけにする
    @Published private(set) var built: Set<Tab> = []
    private var openedAt = 0.0
    /// サイドバーの外で、最後にキーを受けていたもの
    private weak var outside: NSView?
    /// 開け閉めのたびに増える(途中で押し直したら、前の動きの終わりを見ない)
    private var turn = 0
    static var duration = 0.16
    /// 組み立てを遅らせる秒数(間に合わないときの見え方の試し用)
    static var lag = 0.0
    /// 滑る動き(「視差効果を減らす」がオンなら無し)
    static var motion: Animation? {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion ? nil : .timingCurve(0.2, 0.8, 0.3, 1, duration: duration)
    }
    @Published private(set) var tab: Tab
    /// 幅。境目を引いているあいだは変えず、離したときに1度だけ変える(ターミナルの大きさを、何度も変えないように)
    @Published private(set) var width: CGFloat
    /// 窓の幅(まだ分からなければ 0)
    @Published var windowWidth: CGFloat = 0
    /// サイドバーの広がり(押されたか・受け手が中にあるかを見る)
    private(set) weak var area: SidebarArea.AreaView?
    /// サイドバーの中がキーを受けている。取り違えると ⌘W が後ろのシェルを止めるので、受け手が移るたびに決め直す
    private(set) var hasKeys = false {
        // 受け手は描き直しの途中でも移るので、見た目には少しあとで伝える
        didSet { if hasKeys != oldValue { DispatchQueue.main.async { [self] in if typing != hasKeys { typing = hasKeys } } } }
    }
    /// hasKeys と同じ(見た目を変えるため)
    @Published private(set) var typing = false
    private var responder: NSKeyValueObservation?

    static let minWidth: CGFloat = 300, maxWidth: CGFloat = 800
    /// 横に並べるときに、ペインに残す幅(窓の最小の幅と同じ)
    static let minPanes: CGFloat = 420

    private struct Saved: Codable {
        var open = false
        var tab = Tab.board
        var width = 420.0

        init() {}

        /// 前の版だけにあったタブで閉じていても、幅は引き継ぐ
        init(from d: Decoder) throws {
            let c = try d.container(keyedBy: CodingKeys.self)
            let known = try? c.decode(Tab.self, forKey: .tab)
            (open, tab, width) = (try c.decode(Bool.self, forKey: .open) && known != nil, known ?? .board, try c.decode(Double.self, forKey: .width))
        }

        init(open: Bool, tab: Tab, width: Double) { (self.open, self.tab, self.width) = (open, tab, width) }
    }

    private static var file: String { Launch.stateDir() + "/sidebar.json" }

    private init() {
        let s = FileManager.default.contents(atPath: Self.file).flatMap { try? JSONDecoder().decode(Saved.self, from: $0) } ?? Saved()
        let w = min(max(s.width, Self.minWidth), Self.maxWidth)
        (isOpen, tab, width) = (s.open, s.tab, w)
        (shown, settled) = (s.open, s.open)
        built = s.open ? [s.tab] : []
        tell()
        // 立ち上げたばかりの混み合いが済んでから
        if !s.open { prepare(after: 0.5) }
    }

    /// 横に並べるときに、サイドバーに使える幅
    private var room: CGFloat { windowWidth - 3 * PaneFrame.gap - Self.minPanes }
    /// 並べるとペインが狭くなりすぎるので、重ねて出すか
    var overlaid: Bool { windowWidth > 0 && room < Self.minWidth }
    /// 横に並べるときの、いちばん広い幅と、いまの幅(覚えている幅が窓に対して広すぎれば、縮めて並べる)
    var widest: CGFloat { windowWidth > 0 ? max(Self.minWidth, min(Self.maxWidth, room)) : Self.maxWidth }
    var docked: CGFloat { min(width, widest) }
    /// 出しているサイドバーの幅。重ねて出すときは、覚えている幅のまま(窓には収める)
    var panel: CGFloat { overlaid ? min(width, windowWidth - 2 * PaneFrame.gap) : docked }

    func attach(_ v: SidebarArea.AreaView, _ w: NSWindow) {
        area = v
        responder = w.observe(\.firstResponder) { _, _ in
            MainActor.assumeIsolated { SidebarState.shared.responderMoved() }
        }
        // 重ねて出すのと並べるのが替わって作り直されたときも、キーを持っていたなら持ち続ける
        if hasKeys { w.makeFirstResponder(v) }
    }

    private func responderMoved() {
        guard let area, let w = area.window else { return hasKeys = false }
        let r = w.firstResponder
        guard isOpen else {
            hasKeys = false
            // Tab などで、窓の外に置いてある欄に移ったら、元に戻す(見えない欄に書き込まないように)
            if beside(area, r) {
                DispatchQueue.main.async { [self] in
                    guard !isOpen, beside(area, w.firstResponder) else { return }
                    if let outside, outside.window === w { w.makeFirstResponder(outside) } else { Workspace.shared.refocus() }
                }
            } else if let v = (r as? NSText)?.delegate as? NSView ?? r as? NSView {
                outside = v
            }
            return
        }
        // 受けていた欄が消えた(窓そのものが受け手になった)か、Tab で外に出たら、サイドバーが受け直す
        let lost = r == nil || r === w
        let tabbed = NSApp.currentEvent.map { $0.type == .keyDown && $0.keyCode == 48 } ?? false
        if hasKeys, !SwitcherState.takesKeys, lost || (tabbed && !inside(r)) {
            DispatchQueue.main.async { [self] in
                guard isOpen, hasKeys, let area = self.area, let w = area.window, w.firstResponder === w || !inside(w.firstResponder) else { return }
                w.makeFirstResponder(area)
            }
        } else {
            hasKeys = inside(r)
        }
    }

    private func inside(_ r: NSResponder?) -> Bool {
        // 切り替えの画面などが覆っているあいだの受け手は、その画面のもの
        guard !SwitcherState.takesKeys, let area else { return false }
        return beside(area, r)
    }

    /// `r` がサイドバーの中のものか。滑っているあいだも、中のものとサイドバーは一緒に動くので、互いの位置で見る
    private func beside(_ area: NSView, _ r: NSResponder?) -> Bool {
        guard let v = r as? NSView, !(v is TerminalNSView), !(v is FocusSink.SinkView), !ViewerView.contains(v) else { return false }
        // 縦は見ない(欄は、スクロールで隠れていても受け手のまま)
        let column = area.convert(area.bounds, to: nil), x = v.convert(NSPoint(x: v.bounds.midX, y: 0), to: nil).x
        return v === area || (column.minX...column.maxX).contains(x)
    }

    /// 窓の中の横の位置が、いま見えているサイドバーの中か。着いたあとは窓の幅から決める(view の場所は、動く前のまま残ることがある)
    func column(_ x: CGFloat) -> Bool {
        let right = windowWidth - PaneFrame.gap
        guard moving, let area else { return (right - panel...right).contains(x) }
        let now = area.convert(area.bounds, to: nil)
        return x <= right && (now.minX...now.maxX).contains(x)
    }

    /// そのタブを出す。もう出ていれば閉じる
    func toggle(_ t: Tab) {
        // 重ねた画面に隠れているなら、閉じずに見せる
        isOpen && tab == t && !AnswerState.shared.isOpen && !KanbanState.shared.isOpen ? close() : open(t)
    }

    func open(_ t: Tab) {
        // 切り替えの画面とワークスペースの一覧は、窓を覆うので先に閉じる
        SwitcherState.shared.close()
        OverviewState.shared.close()
        KanbanState.shared.close()
        AnswerState.shared.close()
        guard !isOpen || tab != t else { return }
        let was = isOpen
        (isOpen, tab) = (true, t)
        if !was { slide() } else if !moving { built = [t] }
        changed("open")
    }

    func close() {
        guard isOpen else { return }
        let had = hasKeys
        (isOpen, hasKeys) = (false, false)
        slide()
        changed("close")
        // ペインで打っている途中なら、受け手はそのまま
        if had { Workspace.shared.refocus() }
    }

    /// ペインを見せるとき:看板・答えるモードと、重ねて出しているサイドバーは、隠さないように閉じる
    /// `link` は、ファイルを開くとき(答えるモードは、ファイルが見つかってから Workspace.openLink が閉じる)
    func yield(link: Bool = false) {
        KanbanState.shared.close()
        if !link { AnswerState.shared.close() }
        if overlaid { close() }
    }

    func resize(_ w: CGFloat) {
        width = w
        changed("resize")
    }

    /// ペインの右に空ける幅
    var reserved: CGFloat { settled && !overlaid ? docked + PaneFrame.gap : 0 }

    /// 引いているあいだに見せる幅
    func clamp(_ w: CGFloat) -> CGFloat { min(max(w, Self.minWidth), widest).rounded() }

    /// 滑らせる。中身はいつも窓の右の外に置いてあるので、押したその場で動き出せる
    private func slide() {
        turn += 1
        let now = turn, open = isOpen
        // 開くときは、先に場所を空ける(ターミナルの上を滑ると、着くまでガラスに窓の後ろの色が透けず、着いてから見た目が変わる)
        if open { (settled, openedAt) = (true, CACurrentMediaTime()) }
        shown = open
        guard Self.motion != nil else {
            (settled, moving) = (open, false)
            landed()
            return
        }
        moving = true
        // 着いたら必ず描き直す(何も変えないと、中の AppKit の欄や押す先の場所が、動く前のまま残ることがある)
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.duration + 0.05) { [self] in
            guard turn == now else { return }
            moving = false
            landed()
        }
        guard !open else { return }
        // 閉じるときは、ほとんど出たところで広げる(出きるのを待つと、もう1段の動きに見える)
        // 開いてすぐ(まだ描かれないうちに)閉じたら、待たずに戻す
        if CACurrentMediaTime() - openedAt < 0.03 { settled = false }
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.duration * 0.75) { [self] in
            if turn == now { settled = false }
        }
    }

    /// 開ききった・閉じきった
    private func landed() {
        if isOpen {
            // 用意が間に合わなかったタブは、ここで組み立てる(滑っているあいだは、骨組みを出している)
            built = [tab]
        } else {
            round += 1
            built = []
            prepare(after: 0)
        }
    }

    /// 滑り終わるまで待つ(滑っている途中に、一覧を組み立て直さないように)
    func rest() async {
        while moving { try? await Task.sleep(for: .milliseconds(20)) }
    }

    /// 閉じているあいだに、タブを1つずつ組み立てる(続けて主スレッドをふさがないように、間を空ける)
    private func prepare(after wait: Double) {
        let now = turn, wait = wait + Self.lag
        for (i, t) in ([tab] + Tab.allCases.filter { $0 != tab }).enumerated() {
            DispatchQueue.main.asyncAfter(deadline: .now() + wait + Double(i) * 0.15) { [self] in
                if turn == now, !isOpen { built.insert(t) }
            }
        }
    }

    private func changed(_ what: String) {
        tell()
        try? Launch.privateDir(Launch.stateDir())
        if let d = try? JSONEncoder().encode(Saved(open: isOpen, tab: tab, width: width)) {
            try? d.write(to: URL(fileURLWithPath: Self.file), options: .atomic)
        }
        Self.record(what, tab, width, overlaid)
    }

    private func tell() {
        BoardState.shared.setOpen(isOpen && tab == .board)
    }

    /// 開け閉めと幅を変えたことを、時刻つきで残す(使われ方を、あとで数えられるように)
    private static func record(_ what: String, _ tab: Tab, _ width: CGFloat, _ overlaid: Bool) {
        struct Line: Encodable { let at_ms: UInt64, what: String, tab: Tab, width: Int, overlaid: Bool }
        guard var d = try? JSONEncoder().encode(Line(at_ms: UInt64(Date().timeIntervalSince1970 * 1000), what: what, tab: tab, width: Int(width), overlaid: overlaid)) else { return }
        d.append(0x0A)
        let fd = Darwin.open(Launch.stateDir() + "/sidebar.jsonl", O_WRONLY | O_APPEND | O_CREAT, 0o600)
        guard fd >= 0 else { return }
        _ = d.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
        Darwin.close(fd)
    }
}

/// 右への滑り。`away` は、隠れている度合い(0 で出ている、1 で窓の外)。動きを付けるのは度合いだけで、幅が変わっても滑らない
struct Slide: ViewModifier, Animatable {
    var away: CGFloat
    let width: CGFloat
    #if DEBUG
    /// 試しで、動いた時刻を測る
    nonisolated(unsafe) static var seen: ((CGFloat) -> Void)?
    #endif
    var animatableData: CGFloat {
        get { away }
        set {
            away = newValue
            #if DEBUG
            Self.seen?(newValue * width)
            #endif
        }
    }

    func body(content: Content) -> some View { content.offset(x: away * width) }
}

/// ペインの並びと、その右のサイドバー。ツールバーの下の、ペインの場所の中だけに置く
struct PanesWithSidebar<Panes: View>: View {
    @ObservedObject var model: SessionsModel
    /// 下の縁が、窓の下の縁か(ステータスバーがあれば、違う)
    var bottom = true
    @ViewBuilder let panes: Panes
    @ObservedObject private var state = SidebarState.shared
    /// 引いているあいだの、離したときの幅
    @State private var dragged: CGFloat?
    @State private var pushed = false

    var body: some View {
        let width = state.panel
        ZStack(alignment: .topTrailing) {
            panes.padding(.trailing, state.reserved)
                // ペインの幅には動きを付けない(ターミナルの大きさは、1度だけ変える)
                .transaction(value: state.settled) { $0.animation = nil }
                // 閉じているあいだも、窓の右の外に置いておく(開くたびに中身を組み立てると、押してから動き出すまでが遅れる)。
                // 重ねて置くのは、窓の小ささの限りに数えさせないため
                .overlay(alignment: .topTrailing) {
                    SidebarPanel(model: model, bottom: bottom)
                        .id(state.round)
                        .frame(width: width)
                        .overlay(alignment: .leading) { if state.isOpen, !state.moving, !state.overlaid { handle } }
                        // 動きは、場所の値に付ける(withAnimation だと、同じときに変わるほかの値と一緒に扱われて、滑らずに消えることがある)
                        .animation(SidebarState.motion) { $0.modifier(Slide(away: state.shown ? 0 : 1, width: width + 2 * PaneFrame.gap)) }
                        // 滑り出しているあいだは押せない(キーの受け手だけが移って、行き場が無くならないように)
                        .allowsHitTesting(state.isOpen)
                        .accessibilityHidden(!state.isOpen)
                }
            // 引いているあいだは、離したときの境目の線だけを見せる(ターミナルの大きさは、離したときに1度だけ変える)
            if let w = dragged {
                Capsule().fill(.tint).frame(width: 3).padding(.trailing, w + PaneFrame.gap / 2 - 1.5).allowsHitTesting(false)
            }
        }
    }

    private var handle: some View {
        Color.clear.contentShape(Rectangle()).frame(width: 10).offset(x: -PaneFrame.gap / 2 - 5)
            .onHover { inside in
                if inside != pushed {
                    if inside { NSCursor.resizeLeftRight.push() } else { NSCursor.pop() }
                    pushed = inside
                }
            }
            .onDisappear {
                if pushed { NSCursor.pop() }
                pushed = false
                // 引いている途中で閉じると、終わりが届かない
                dragged = nil
            }
            .gesture(DragGesture(coordinateSpace: .global)
                .onChanged { dragged = state.clamp(state.docked - $0.translation.width) }
                .onEnded { _ in
                    if let w = dragged { state.resize(w) }
                    dragged = nil
                })
    }
}

struct SidebarPanel: View {
    @ObservedObject var model: SessionsModel
    var bottom = true
    @ObservedObject private var state = SidebarState.shared
    @ObservedObject private var board = BoardState.shared
    @ObservedObject private var ws = Workspace.shared

    var body: some View {
        // ペインの1枚に見えるように、角を同じ形にする(窓の角に面した角は、窓と同心)
        let r = PaneFrame.radius
        let shape = UnevenRoundedRectangle(topLeadingRadius: r, bottomLeadingRadius: r, bottomTrailingRadius: bottom ? PaneFrame.windowRadius - PaneFrame.gap : r, topTrailingRadius: r, style: .continuous)
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(title("チケットと routine", Int(board.candidates))).font(.headline)
                Spacer(minLength: 0)
                Button("サイドバーを閉じる", systemImage: "xmark") { state.close() }.labelStyle(.iconOnly).help("サイドバーを閉じる")
            }
            .padding(10)
            Divider()
            ZStack(alignment: .top) {
                if !state.built.contains(state.tab) { SidebarSkeleton().transition(.opacity) }
                ForEach(SidebarState.Tab.allCases, id: \.self) { t in
                    if state.built.contains(t) {
                        content(t).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                            .opacity(t == state.tab ? 1 : 0).allowsHitTesting(t == state.tab).accessibilityHidden(t != state.tab)
                            .transition(.opacity)
                    }
                }
            }
            // 骨組みから中身へは、短く溶かす
            .animation(state.isOpen ? .easeOut(duration: 0.12) : nil, value: state.built.contains(state.tab))
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(SidebarArea())
        .clipShape(shape)
        // 標準のガラス。いちばん透けるもの(.clear)は、重ねて出したときに下のターミナルの字が混ざって読めない
        .glassEffect(.regular, in: shape)
        // 重ねて出したとき、隙間を押しても、後ろのペインに届かないように
        .contentShape(Rectangle())
        .onTapGesture {}
        // 欄に書いている途中の esc
        .onExitCommand { state.close() }
        .environment(\.openURL, OpenURLAction { url in
            NoticeText.open(url)
            return .handled
        })
    }

    @ViewBuilder private func content(_ t: SidebarState.Tab) -> some View {
        switch t {
        case .board: BoardPanel(model: model)
        }
    }

    private func title(_ s: String, _ n: Int) -> String { n > 0 ? "\(s) \(n)" : s }
}

/// 中身が用意できるまでの、札の形の骨組み
struct SidebarSkeleton: View {
    var body: some View {
        VStack(spacing: 10) {
            ForEach(0..<4, id: \.self) { _ in
                VStack(alignment: .leading, spacing: 6) {
                    Text("種類 送り手の名前").font(.callout)
                    Text("題と同じくらいの長さの仮の文字").font(.headline)
                    Text("本文と同じくらいの長さの仮の文字を、2行分だけ置いておく。本文と同じくらいの長さの仮の文字を置いておく。").lineLimit(2)
                }
                .card()
            }
        }
        .padding(12)
        .redacted(reason: .placeholder)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("読んでいる")
    }
}

/// サイドバーの広がりと、キーの受け手。押されたらキーを受け、esc で閉じる(押されるまでは、ペインのキーを奪わない)
struct SidebarArea: NSViewRepresentable {
    func makeNSView(context: Context) -> AreaView { AreaView() }
    func updateNSView(_ v: AreaView, context: Context) {}

    final class AreaView: NSView {
        private var monitor: Any?

        override var acceptsFirstResponder: Bool { true }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            guard let window else { return }
            SidebarState.shared.attach(self, window)
            // 押した先(ボタンや選べる文)がどれでも、先に受け手になる。欄なら、このあと欄が受け直す
            monitor = NSEvent.addLocalMonitorForEvents(matching: .leftMouseDown) { [weak self] e in
                MainActor.assumeIsolated {
                    if let self, let w = self.window, e.window === w, SidebarState.shared.isOpen, !SwitcherState.takesKeys, !SidebarState.shared.hasKeys,
                       SidebarState.shared.column(e.locationInWindow.x), (0...self.bounds.height).contains(self.convert(e.locationInWindow, from: nil).y) { w.makeFirstResponder(self) }
                }
                return e
            }
        }

        override func keyDown(with event: NSEvent) {
            if event.keyCode == 53 { SidebarState.shared.close() }
        }
    }
}

#if DEBUG
extension SelfTest {
    /// サイドバーの試し(GARENNE_SELFTEST=sidebar)。人が決める質問と候補は、先に用意しておく(docs/verify/app.md)
    static func sidebar() {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let st = SidebarState.shared, ws = Workspace.shared
        /// 手前のペインのターミナルの幅が変わった回数
        var resized = 0, last: CGFloat = 0, watch: NSObjectProtocol?
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            // 境目を引いているあいだ(event tracking)も動かす
            RunLoop.main.add(Timer(timeInterval: t, repeats: false) { _ in MainActor.assumeIsolated { f() } }, forMode: .common)
        }
        func window() -> NSWindow? { NSApp.windows.first(where: \.isVisible) }
        func terminal() -> NSView? { ws.focusedPane.map { TerminalStore.shared.view(for: $0) } }
        func check(_ name: String, _ ok: Bool) {
            log("SELFTEST \(ok ? "ok" : "BAD") \(name) open=\(st.isOpen) tab=\(st.tab) width=\(st.width) overlaid=\(st.overlaid) keys=\(st.hasKeys) resized=\(resized) "
                + "terminal=\(terminal()?.frame.width ?? -1) panes=\(ws.panes.count) responder=\(window()?.firstResponder.map { "\(type(of: $0))" } ?? "-")")
        }
        func shot(_ name: String) {
            SelfTest.shoot(window(), "\(shots)/\(name).png")
        }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                                             context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) else { return }
            if flags.contains(.command) { _ = NSApp.mainMenu?.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
        }
        func mouse(_ type: NSEvent.EventType, _ x: CGFloat, _ y: CGFloat) {
            guard let w = window(), let e = NSEvent.mouseEvent(with: type, location: NSPoint(x: x, y: y), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                                               windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1) else { return }
            NSApp.postEvent(e, atStart: false)
        }
        /// サイドバーの下のほうの、何も無いところを押す
        func press() {
            guard let w = window() else { return }
            mouse(.leftMouseDown, w.frame.width - 60, 80)
            mouse(.leftMouseUp, w.frame.width - 60, 80)
        }
        log("SELFTEST start")
        step(2) { st.close(); st.resize(420); window()?.setFrame(NSRect(x: 60, y: 120, width: 1200, height: 800), display: true) }
        step(3) {
            SelfTest.front()
            last = terminal()?.frame.width ?? 0
            terminal()?.postsFrameChangedNotifications = true
            watch = NotificationCenter.default.addObserver(forName: NSView.frameDidChangeNotification, object: terminal(), queue: nil) { _ in
                MainActor.assumeIsolated {
                    if let now = terminal()?.frame.width, now != last { (resized, last) = (resized + 1, now) }
                }
            }
            st.open(.board)
        }
        // 開いてもペインがキーを持ったままで、幅は1度だけ変わる
        step(4) { check("open", st.isOpen && !st.hasKeys && resized == 1 && window()?.firstResponder is TerminalNSView); shot("1-board")
            // サイドバーのところだけ(部品に view を渡すほう)
            SelfTest.shoot(view: st.area, "\(shots)/1-board-area.png")
        }
        // ペインがキーを持っているあいだの esc は、ペインに届く
        step(7) { key("\u{1b}", 53) }
        step(7.3) { check("esc-pane", st.isOpen); press() }
        step(7.8) { check("pressed", st.hasKeys); key("\u{1b}", 53) }
        step(8.2) { check("esc", !st.isOpen && resized == 2 && window()?.firstResponder is TerminalNSView); st.open(.board) }
        step(8.6) { press() }
        step(9) { key("w", 13, .command) }
        step(9.4) { check("cmd-w", !st.isOpen && ws.panes.count == 1); st.open(.board) }
        // 境目を引く:離すまで、ペインの幅は変わらない
        step(10) {
            resized = 0
            guard let area = st.area else { return }
            let x = area.convert(area.bounds, to: nil).minX - PaneFrame.gap / 2
            // アプリが手前に無くても、最初のクリックを受けさせる
            if let w = window(), let hit = w.contentView?.superview?.hitTest(NSPoint(x: x, y: 400)) {
                let yes: @convention(block) (AnyObject, NSEvent?) -> Bool = { _, _ in true }
                class_replaceMethod(Swift.type(of: hit), #selector(NSView.acceptsFirstMouse(for:)), imp_implementationWithBlock(yes), "B@:@")
            }
            mouse(.leftMouseDown, x, 400)
            for i in 1...8 { step(Double(i) * 0.05) { mouse(.leftMouseDragged, x - CGFloat(i) * 10, 400) } }
            step(0.5) { check("dragging", resized == 0); shot("4-dragging") }
            step(0.55) { mouse(.leftMouseUp, x - 80, 400) }
        }
        step(12) { check("dragged", resized == 1 && st.width == 500); shot("5-dragged") }
        step(11) { BoardState.shared.tab = .tickets; BoardState.shared.adding = true }
        // 書いていた欄が消えても、Tab で外に出ても、サイドバーがキーを持ち続ける(⌘W で後ろのシェルを止めない)。
        // 混んでいると描き直しに間があるので、なるまで待ち、かかった時間を書く
        @MainActor func until(_ name: String, _ ok: @MainActor () -> Bool) async {
            var t = 0.0
            while !ok(), t < 1.5 {
                try? await Task.sleep(for: .milliseconds(50))
                t += 0.05
            }
            check("\(name) \(String(format: "%.2f", t))s", ok())
        }
        step(12.1) {
            Task { @MainActor in
                func field(_ v: NSView) -> NSView? { (v as? NSTextField).flatMap { $0.isEditable ? $0 : nil } ?? v.subviews.lazy.compactMap(field).first }
                if let w = window(), let f = w.contentView.flatMap(field) { w.makeFirstResponder(f) } else { log("SELFTEST BAD no-field") }
                await until("field") { st.hasKeys }
                BoardState.shared.adding = false
                await until("field-gone") { st.hasKeys && window()?.firstResponder === st.area }
                ws.refocus()
                // 覆う画面を開いて閉じても、サイドバーは残る
                st.resize(690)
                SwitcherState.shared.open()
                await until("switcher") { st.isOpen && SwitcherState.shared.isOpen && !st.hasKeys }
                shot("6-switcher")
                SwitcherState.shared.close()
                await until("back") { st.isOpen && window()?.firstResponder is TerminalNSView }
                st.resize(500)
                ws.split(.horizontal)
            }
        }
        step(20.5) { shot("7-split") }
        step(20.8) { st.close() }
        step(21) { window()?.setFrame(NSRect(x: 60, y: 120, width: 700, height: 600), display: true); st.open(.board) }
        step(21.8) { check("narrow", st.overlaid); shot("8-narrow") }
        step(22.4) { key("t", 17, [.command, .shift]) }
        step(23.2) { check("toggled", !st.isOpen); st.open(.board) }
        step(23.8) { st.close(); press() }
        // 閉じているあいだ、窓の外の欄はキーを受けない。窓は小さくでき、広げても見えない
        step(24.2) { BoardState.shared.adding = true }
        step(24.8) {
            func field(_ v: NSView) -> NSView? { (v as? NSTextField).flatMap { $0.isEditable ? $0 : nil } ?? v.subviews.lazy.compactMap(field).first }
            // 組み立ては閉じたあとなので、できるまで少し待つ
            @MainActor func look(_ left: Int) {
                if let f = window()?.contentView.flatMap(field) { window()?.makeFirstResponder(f) }
                else if left > 0 { step(0.1) { look(left - 1) } }
                else { log("SELFTEST BAD no-hidden-field built=\(st.built.count) board=\(BoardState.shared.board != nil) adding=\(BoardState.shared.adding)") }
            }
            look(5)
        }
        step(25.4) { check("hidden-field", window()?.firstResponder is TerminalNSView); window()?.setFrame(NSRect(x: 60, y: 120, width: 300, height: 600), display: true) }
        step(25.8) { log("SELFTEST smallest \(window()?.frame.width ?? 0)"); check("smallest", (window()?.frame.width ?? 999) <= 425) }
        // 描かれる前に押し直したら、ペインの幅も動かさない
        step(26) { BoardState.shared.adding = false; window()?.setFrame(NSRect(x: 60, y: 120, width: 1200, height: 800), display: true) }
        step(26.6) { resized = 0; last = terminal()?.frame.width ?? 0; st.open(.board); st.close() }
        step(27.1) { check("at-once", !st.isOpen && resized == 0); if let watch { NotificationCenter.default.removeObserver(watch) }; log("SELFTEST done") }
        step(24.6) { check("pressed-while-closing", !st.isOpen && window()?.firstResponder is TerminalNSView) }
    }
}
#endif

#if DEBUG
extension SelfTest {
    /// サイドバーの滑り込みの絵(GARENNE_SELFTEST=slide)。遅くした動きを途中で撮り、ふつうの速さでのコマ落ちも数える。
    /// 後ろの透け方を見るため、窓の後ろに明るい絵と暗い絵の自分の窓を敷き、その中だけを撮る
    static func slide() {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let st = SidebarState.shared, ws = Workspace.shared
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            RunLoop.main.add(Timer(timeInterval: t, repeats: false) { _ in MainActor.assumeIsolated { f() } }, forMode: .common)
        }
        func main() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        let back = NSWindow(contentRect: .zero, styleMask: .borderless, backing: .buffered, defer: false)
        back.isReleasedWhenClosed = false
        func backdrop(_ bright: Bool) {
            guard let w = main() else { return }
            let v = NSHostingView(rootView: ZStack {
                LinearGradient(colors: bright ? [.white, .cyan, .yellow, .pink] : [.black, .indigo, .black], startPoint: .topLeading, endPoint: .bottomTrailing)
                VStack { ForEach(0..<14, id: \.self) { _ in Text("窓の後ろの絵 desktop picture 窓の後ろの絵 desktop picture").font(.title.bold()).foregroundStyle(bright ? .black : .white) } }
            })
            back.contentView = v
            back.setFrame(w.frame.insetBy(dx: -30, dy: -30), display: true)
            if !SelfTest.isQuiet { (back.level, w.level) = (.floating, .floating) }
            back.order(.below, relativeTo: w.windowNumber)
            SelfTest.front(w)
        }
        func shot(_ name: String) {
            guard let w = main() else { return log("SELFTEST BAD shot \(name) 窓が出ていない") }
            log("SELFTEST shot \(name) shown=\(st.shown) settled=\(st.settled) overlaid=\(st.overlaid) key=\(w.isKeyWindow)")
            SelfTest.shoot(w, "\(shots)/\(name).png", behind: back.isVisible ? [back] : [], wait: false)
        }
        let normal = SidebarState.duration
        let frames = FrameWatch()
        log("SELFTEST start")
        step(2) { st.close(); st.resize(420); main()?.setFrame(NSRect(x: 80, y: 140, width: 1200, height: 800), display: true) }
        step(2.5) {
            guard let p = ws.focusedPane, let surface = (TerminalStore.shared.view(for: p) as? TerminalNSView)?.surface else { return }
            let s = "\nclear; for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18; do printf '%s  \\033[3%dmgarenne the quick brown fox jumps over the lazy dog 0123456789 abcdefghijklmnopqrstuvwxyz garenne the quick brown fox\\033[0m\\n' $i $((i % 7 + 1)); done\n"
            s.withCString { ghostty_surface_text(surface, $0, UInt(strlen($0))) }
        }
        step(3.5) { shot("0-closed"); SidebarState.duration = 3 }
        step(3.8) { backdrop(true) }
        step(4) { st.open(.board) }
        step(4.8) { shot("1-opening") }
        step(8) { shot("2-open") }
        step(8.3) { if back.isVisible { backdrop(false) } }
        step(8.5) { if back.isVisible { shot("2-open-dark") } }
        step(8.9) { st.close() }
        step(9.4) { shot("3-closing") }
        // 途中で押し直す
        step(9.8) { st.open(.board) }
        step(13.6) { shot("4-reopened"); if !(st.isOpen && st.shown && st.settled) { log("SELFTEST BAD reopened") } }
        step(14.2) { SidebarState.duration = normal; st.close(); st.open(.board); st.close(); st.open(.board) }
        step(15) { if !(st.isOpen && st.shown && st.settled) { log("SELFTEST BAD quick") }; st.close() }
        // ふつうの速さで、押してから動き出すまで・着くまで・ターミナルの大きさが変わるまでと、コマ落ちを数える
        var t0 = 0.0, moves: [(Double, CGFloat)] = [], sizes: [Double] = []
        step(15.4) {
            back.orderOut(nil)
            let v = ws.focusedPane.map { TerminalStore.shared.view(for: $0) }
            v?.postsFrameChangedNotifications = true
            NotificationCenter.default.addObserver(forName: NSView.frameDidChangeNotification, object: v, queue: nil) { _ in
                MainActor.assumeIsolated { sizes.append((CACurrentMediaTime() - t0) * 1000) }
            }
            Slide.seen = { x in moves.append(((CACurrentMediaTime() - t0) * 1000, x)) }
        }
        for i in 0..<8 {
            step(15.6 + Double(i) * 0.42) {
                (t0, moves, sizes) = (CACurrentMediaTime(), [], [])
                frames.start(main())
                if i % 2 == 0 { st.open(.board) } else { st.close() }
            }
            step(15.98 + Double(i) * 0.42) {
                let start = moves.first?.1 ?? 0, end = moves.last?.1 ?? 0
                if SidebarState.motion != nil, Set(moves.map { Int($0.1) }).count < 5 { log("SELFTEST BAD jumped") }
                let first = moves.first { abs($0.1 - start) > 0.5 }?.0 ?? -1, last = moves.first { abs($0.1 - end) < 0.5 }?.0 ?? -1
                log("SELFTEST timing \(i % 2 == 0 ? "open" : "close") first=\(Int(first))ms arrived=\(Int(last))ms resized=\(sizes.map { Int($0) }) \(frames.stop())")
            }
        }
        step(19) { back.orderOut(nil); main()?.setFrame(NSRect(x: 80, y: 140, width: 700, height: 640), display: true) }
        step(19.2) { backdrop(true) }
        step(19.4) { SidebarState.duration = 3; st.open(.board) }
        step(20.2) { shot("5-narrow-opening") }
        step(23) { shot("6-narrow") }
        step(23.6) { back.orderOut(nil) }
        step(23.8) { log("SELFTEST done") }
    }

    /// サイドバーを立ち上げてから初めて開くときの試し(GARENNE_SELFTEST=first-board)。チケットを、先に数十件用意して
    /// おく。2回開き、動き出すまで・着くまで・滑っているあいだと着いたあとの、いちばん長いコマの間を測る
    static func firstOpen() async {
        let tab = SidebarState.Tab.board, st = SidebarState.shared, frames = FrameWatch()
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func main() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        st.close()
        await rest(1)
        main()?.setFrame(NSRect(x: 80, y: 140, width: 1200, height: 800), display: true)
        log("SELFTEST start")
        await rest(4)
        // 3回目は、用意が済む前に開く
        for i in 1...3 {
            var t0 = 0.0, moves: [Double] = []
            Slide.seen = { _ in moves.append(CACurrentMediaTime()) }
            frames.start(main())
            await rest(0.1)
            t0 = CACurrentMediaTime()
            let ready = st.built.contains(tab)
            if ready == (i == 3) { log("SELFTEST BAD ready \(i)") }
            st.open(tab)
            await rest(1)
            let end = moves.last ?? t0, first = moves.first ?? t0
            func ms(_ t: Double) -> Int { Int((t - t0) * 1000) }
            let slide = frames.longest(t0, end), after = frames.longest(end, .infinity)
            let busy = (frames.blocked(t0, end), frames.blocked(end, .infinity))
            _ = frames.stop()
            log("SELFTEST first \(tab) \(i == 3 ? "用意の前" : "\(i)回目") ready=\(ready) first=\(ms(first))ms arrived=\(ms(end))ms sliding=\(slide)ms after=\(after)ms blocked=\(busy.0)ms/\(busy.1)ms "
                + "tickets=\(BoardState.shared.board?.tickets.count ?? -1) asks=\(SessionsModel.shared.asks.count)")
            frames.start(main())
            let shut = CACurrentMediaTime()
            SidebarState.lag = i == 1 ? 0 : 3
            st.close()
            await rest(1)
            log("SELFTEST closing blocked=\(frames.blocked(shut, .infinity))ms built=\(st.built.count)")
            _ = frames.stop()
        }
        Slide.seen = nil
        // 用意が間に合わない開き方(骨組みが出る)を、1コマずつ書き出す。測るのとは別に流す(録ると重くなるので)
        if let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"], let w = main() {
            st.open(tab)
            await rest(1)
            let r = WindowRecorder()
            do {
                try await r.start(w)
                st.close()
                await rest(0.5)
                let ready = st.built.contains(tab), zero = CACurrentMediaTime()
                if ready { log("SELFTEST BAD ready-record") }
                st.open(tab)
                await rest(0.8)
                let got = await r.stop(into: "\(shots)/\(tab)", zero: zero, area: CGRect(origin: .zero, size: w.frame.size))
                log("SELFTEST skeleton \(tab) ready=\(ready) frames=\(got.count)")
                st.close()
                await rest(1)
            } catch { log("SELFTEST BAD record \(tab) \(error)") }
        }
        SidebarState.lag = 0
        log("SELFTEST done")
    }

    /// 画面の描き直しの間を測る
    @MainActor final class FrameWatch: NSObject {
        private var link: CADisplayLink?
        private var times: [CFTimeInterval] = []
        /// 主スレッドが続けてふさがったところ(始まりと長さ。画面がロックされていても分かる)
        private var blocks: [(at: CFTimeInterval, for: CFTimeInterval)] = []
        private var observer: CFRunLoopObserver?
        func start(_ w: NSWindow?) {
            (times, blocks) = ([], [])
            var woke = CACurrentMediaTime()
            let o = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity([.afterWaiting, .beforeWaiting]).rawValue, true, .max) { [weak self] _, a in
                let now = CACurrentMediaTime()
                if a == .afterWaiting { woke = now } else { MainActor.assumeIsolated { self?.blocks.append((woke, now - woke)) } }
            }
            CFRunLoopAddObserver(CFRunLoopGetMain(), o, .commonModes)
            observer = o
            link = w?.contentView?.displayLink(target: self, selector: #selector(tick))
            link?.add(to: .main, forMode: .common)
        }
        @objc private func tick(_ l: CADisplayLink) {
            times.append(CACurrentMediaTime())
            period = l.targetTimestamp - l.timestamp
        }
        /// 1コマの長さ
        private var period = 1.0 / 60
        /// その時刻から後ろで落ちたコマの数
        func late(_ from: CFTimeInterval) -> Int {
            zip(times.dropFirst(), times).filter { $0.0 > from }.reduce(0) { $0 + max(0, Int((($1.0 - $1.1) / period).rounded()) - 1) }
        }
        /// その時刻から後ろで始まり、`to` より前に始まった、いちばん長いコマの間(ミリ秒)
        func longest(_ from: CFTimeInterval, _ to: CFTimeInterval) -> Int {
            Int((zip(times.dropFirst(), times).filter { $0.0 > from && $0.1 < to }.map { $0 - $1 }.max() ?? 0) * 1000)
        }
        /// `from` から `to` までに終わらず続いた、いちばん長いふさがり(ミリ秒)
        func blocked(_ from: CFTimeInterval, _ to: CFTimeInterval) -> Int {
            Int((blocks.filter { $0.at + $0.for > from && $0.at < to }.map(\.for).max() ?? 0) * 1000)
        }
        func stop() -> String {
            link?.invalidate()
            if let observer { CFRunLoopObserverInvalidate(observer) }
            let gaps = zip(times.dropFirst(), times).map { ($0 - $1) * 1000 }
            return "n=\(gaps.count) max=\(Int(gaps.max() ?? 0))ms over25=\(gaps.count { $0 > 25 })"
        }
    }
}
#endif
