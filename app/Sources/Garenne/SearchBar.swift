import AppKit
import GarenneLogic
import SwiftUI

// ペインの中の検索の欄(cmd+F)。探すのと強調するのは GhosttyKit で、ここは欄だけ。打った言葉は、メモリーの中だけに置く

@MainActor
final class SearchModel: ObservableObject {
    @Published var state = PaneSearch()
    var onText: (String) -> Void = { _ in }
    var onMove: (PaneSearch.Move) -> Void = { _ in }
    var onClose: () -> Void = {}

    func type(_ text: String) {
        guard text != state.text else { return }
        state = state.typing(text)
        onText(text)
    }
}

struct SearchBar: View {
    @ObservedObject var model: SearchModel

    /// いま受けているのが、shift を押した return か(ほかのイベントの shift と取り違えない)
    private static func shiftReturn(_ e: NSEvent?) -> Bool {
        guard let e, e.type == .keyDown, [36, 76].contains(e.keyCode) else { return false }
        return e.modifierFlags.contains(.shift)
    }

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
            SearchField(text: Binding(get: { model.state.text }, set: { model.type($0) }), placeholder: model.state.scope.placeholder,
                        onMove: { model.onMove($0 < 0 ? .older : .newer) },
                        onSubmit: { model.onMove(Self.shiftReturn(NSApp.currentEvent) ? .newer : .older) },
                        onCancel: model.onClose,
                        // tab で、後ろのターミナルにキーを移さない(続きの言葉と return が、中のプログラムに届いてしまう)
                        onSide: { _ in },
                        font: .systemFont(ofSize: NSFont.systemFontSize), takes: false)
                .frame(minWidth: 60, idealWidth: 200, maxWidth: 200)
            // 数が変わっても、欄の幅と左の端が動かないように、いちばん長い文の幅を取っておく
            Text(model.state.scope.nothing).hidden()
                .overlay(alignment: .trailing) { Text(model.state.label).monospacedDigit().foregroundStyle(.secondary).fixedSize() }
                .lineLimit(1).fixedSize()
            Group {
                Button("次の一致(上へ)", systemImage: "chevron.up") { model.onMove(.older) }
                    .help("次の一致(上へ) \(TerminalKey.findNext.key.label)")
                Button("前の一致(下へ)", systemImage: "chevron.down") { model.onMove(.newer) }
                    .help("前の一致(下へ) \(TerminalKey.findPrevious.key.label)")
            }
            .disabled(!model.state.canMove)
            Button("検索をやめる", systemImage: "xmark") { model.onClose() }.help("検索をやめる esc")
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.borderless)
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
        .overlay { RoundedRectangle(cornerRadius: 8).strokeBorder(Color(nsColor: .separatorColor)) }
    }
}

/// 欄にキーがあるあいだの cmd+F・cmd+G も受ける
final class SearchBarHost: NSHostingView<SearchBar> {
    var onKey: (TerminalKey) -> Bool = { _ in false }
    /// どのターミナルの欄か
    weak var terminal: TerminalNSView?
    /// 押されたとき(このペインを手前にする)
    var onPress: () -> Void = {}

    /// キーを受けている検索の欄
    static func holding(_ r: NSResponder?) -> SearchBarHost? {
        sequence(first: r as? NSView, next: { $0?.superview }).lazy.compactMap { $0 as? SearchBarHost }.first
    }

    private var field: SearchField.Field? {
        func find(_ v: NSView) -> SearchField.Field? { v as? SearchField.Field ?? v.subviews.lazy.compactMap(find).first }
        return find(self)
    }

    /// 欄にキーを移す。続けて打った字が中のプログラムに届かないように、その場で移す。`all` なら字を全部選び、でなければ終わりから続ける
    func takeKeys(all: Bool) {
        guard let window else { return }
        terminal?.searchHasKeys = true
        layoutSubtreeIfNeeded()
        guard let field else {
            // まだ作られていない。できるまで、だれにもキーを渡さない
            window.makeFirstResponder(nil)
            DispatchQueue.main.async { [weak self] in self?.takeKeys(all: all) }
            return
        }
        if Self.holding(window.firstResponder) !== self { window.makeFirstResponder(field) }
        guard let editor = field.currentEditor() else { return }
        if all { editor.selectAll(nil) } else { editor.selectedRange = NSRange(location: (editor.string as NSString).length, length: 0) }
    }

    override func viewWillMove(toWindow new: NSWindow?) {
        // キーを受けたまま、ペインごと外れる(並べ方が変わった、など)
        if new !== window, Self.holding(window?.firstResponder) === self { terminal?.searchHasKeys = true }
        super.viewWillMove(toWindow: new)
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        if hit != nil, let e = NSApp.currentEvent, e.type == .leftMouseDown, e.window === window { DispatchQueue.main.async { [weak self] in self?.onPress() } }
        return hit
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if event.type == .keyDown, Self.holding(window?.firstResponder) === self,
           let k = TerminalKey(chars: event.charactersIgnoringModifiers, modifiers: event.modifierFlags), onKey(k) { return true }
        return super.performKeyEquivalent(with: event)
    }
}
