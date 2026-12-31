import AppKit
import GarenneLogic
import SwiftUI

// ショートカットの一覧(⌘/):使えるキーを1枚に並べて、窓に重ねて出す。中身は、メニューの操作の一覧(`Commands.all`)と、画面ごとのキー
// (GarenneLogic の `ViewerKey` など)から作る。並べ方は `CheatSheet` が決める

@MainActor
final class SheetState: ObservableObject {
    static let shared = SheetState()
    @Published private(set) var isOpen = false
    /// 開いたときにいた所
    private(set) var here = AppSpot.terminal
    /// 一覧の枠(窓の左上から)。この外を押したら閉じる
    var frame = CGRect.zero
    private let keys = KeyReturn()
    /// 見えなくしている、吹き出しのウィンドウ(看板の「TODO を書き足す」)。一覧より手前に出るので
    private var hidden: [NSWindow] = []

    func toggle() { isOpen ? close() : open() }

    /// 後ろの画面は閉じずに、上に重ねる(その画面で使えるキーを見るものなので)
    func open() {
        guard !isOpen else { return }
        let from = PaletteState.shared.isOpen
        SwitcherState.closeSearch()
        here = Self.spot
        keys.hold(from: from)
        hidden = (KeyReturn.window?.childWindows ?? []).filter { $0.isVisible && String(describing: type(of: $0)).contains("Popover") }
        hidden.forEach { ($0.alphaValue, $0.ignoresMouseEvents) = (0, true) }
        isOpen = true
        SwitcherState.releaseKeys()
        // 読んでいない出来事を、いつ開いていたかは残さない
        if here != .slides { ViewerLog.write("open", to: "shortcuts.jsonl", ["spot": here.rawValue]) }
    }

    func close() {
        guard isOpen else { return }
        isOpen = false
        hidden.forEach { ($0.alphaValue, $0.ignoresMouseEvents) = (1, false) }
        hidden = []
        // 引用(⌘⇧C)は、閉じたその場で動く
        keys.giveBack(keep: 0)
    }

    private static var spot: AppSpot {
        if AnswerState.shared.isOpen { return .answer }
        if SlidesState.shared.isOpen { return .slides }
        if KanbanState.shared.isOpen { return .kanban }
        if OverviewState.shared.isOpen { return .overview }
        return switch Workspace.shared.focusedPane?.content {
        case .viewer: .viewer
        case .ask: .ask
        case .shell, .session, nil: .terminal
        }
    }

    /// 一覧に出す中身
    var sections: [SheetSection] {
        CheatSheet.sections(at: here, commands: Commands.all.compactMap { c in
            c.key.map { SheetCommand(title: here == .answer ? c.inAnswer() ?? c.title : c.title, keys: $0.label, group: c.group.rawValue, spots: c.spots, isReady: c.isReady() && !c.isMissing(), series: c.series) }
        })
    }
}

struct SheetOverlay: View {
    @ObservedObject private var state = SheetState.shared
    // 開いているあいだに、キーの名前や、使えるかが変わったら、描き直す(見ている質問に、スマホから答えたときなど)
    @ObservedObject private var answer = AnswerState.shared
    @ObservedObject private var model = SessionsModel.shared
    @ObservedObject private var ws = Workspace.shared
    private static let padding: CGFloat = 20, margin: CGFloat = 16, footer: CGFloat = 36

    var body: some View {
        if state.isOpen {
            GeometryReader { geo in
                let plan = CheatSheet.plan(state.sections, in: CGSize(width: geo.size.width - (Self.margin + Self.padding) * 2,
                                                                      height: geo.size.height - Self.margin * 2 - Self.padding - Self.footer))
                ZStack {
                    // 外をクリックすると閉じる(`SheetKeys` が受ける)
                    Color.black.opacity(0.15).contentShape(Rectangle())
                    SheetKeys().frame(width: 0, height: 0)
                    panel(plan)
                        .glassEffect(.regular, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                        .shadow(color: .black.opacity(0.25), radius: 24, y: 8)
                        .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .global) }) { state.frame = $0 }
                        .padding(Self.margin)
                }
                .frame(width: geo.size.width, height: geo.size.height)
            }
            .transition(.opacity)
        }
    }

    private func panel(_ plan: SheetPlan) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if plan.fits { columns(plan) } else { ScrollView { columns(plan) } }
            Text("esc か \(CommandKey("/").label) で閉じる").font(.callout).foregroundStyle(.secondary)
                .frame(height: Self.footer)
        }
        .padding(.horizontal, Self.padding).padding(.top, Self.padding)
    }

    private func columns(_ plan: SheetPlan) -> some View {
        HStack(alignment: .top, spacing: CheatSheet.columnGap) {
            ForEach(Array(plan.columns.enumerated()), id: \.offset) { _, sections in
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(sections, id: \.title) { section($0) }
                }
                .frame(maxWidth: CheatSheet.widest)
            }
        }
    }

    private func section(_ s: SheetSection) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(s.title).font(.headline).foregroundStyle(s.kind == .here ? Color.accentColor : s.kind == .common ? .primary : .secondary)
                .lineLimit(1).frame(height: CheatSheet.headerHeight)
            ForEach(Array(s.rows.enumerated()), id: \.offset) { _, r in
                HStack(spacing: 8) {
                    Text(r.title).lineLimit(1)
                    Spacer(minLength: 0)
                    Text(r.keys).foregroundStyle(.secondary).lineLimit(1).fixedSize()
                }
                .frame(height: CheatSheet.rowHeight)
                .opacity(r.isDim ? 0.4 : 1)
                .help(r.isDim ? "いまは使えない" : r.title)
            }
        }
        .foregroundStyle(s.kind == .elsewhere ? .secondary : .primary)
        .padding(.bottom, CheatSheet.sectionGap)
    }
}

/// 開いているあいだの、キーの受け手。esc で閉じ、メニューのキーは効かせ、ほかのキーは、後ろの画面に渡さない
private struct SheetKeys: NSViewRepresentable {
    func makeNSView(context: Context) -> KeyView { KeyView() }
    func updateNSView(_ v: KeyView, context: Context) {}

    final class KeyView: NSView {
        private var watch: Any?
        override var acceptsFirstResponder: Bool { true }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            watch.map(NSEvent.removeMonitor)
            watch = nil
            guard let window, SheetState.shared.isOpen else { return }
            window.makeFirstResponder(self)
            // 後ろの画面のボタンに付いたキー(「答える」の ⌘↩ など)は、受け手に関わらず効くので、窓に届く前に受ける。
            // 外のクリックも、吹き出しがあると窓に届かないので、ここで受ける
            watch = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .leftMouseDown]) { [weak self] e in
                MainActor.assumeIsolated { e.type == .keyDown ? self?.takes(e) : self?.closes(e) } ?? false ? nil : e
            }
        }

        private func closes(_ e: NSEvent) -> Bool {
            // ツールバーのボタンは、そのまま効かせる
            guard SheetState.shared.isOpen, let window, e.window === window, window.contentLayoutRect.contains(e.locationInWindow), let view = window.contentView else { return false }
            let at = CGPoint(x: e.locationInWindow.x, y: view.bounds.height - e.locationInWindow.y)
            guard !SheetState.shared.frame.contains(at) else { return false }
            SheetState.shared.close()
            return true
        }

        private func takes(_ e: NSEvent) -> Bool {
            guard SheetState.shared.isOpen, let window, KeyReturn.covers(e.window), window.attachedSheet == nil else { return false }
            if NSApp.mainMenu?.performKeyEquivalent(with: e) != true { keyDown(with: e) }
            return true
        }

        override func keyDown(with event: NSEvent) {
            guard event.keyCode == 53, !event.isARepeat else { return }
            // 押したままの続きを、キーを戻した先(動いているエージェントなど)に渡さない
            HeldKey.hold(event.keyCode)
            SheetState.shared.close()
        }
    }
}
