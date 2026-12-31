import AppKit
import GarenneLogic
import SwiftUI

// ペインの中の検索の欄(cmd+F)。探すのと強調するのは GhosttyKit で、ここは欄だけ。打った言葉は、メモリーの中だけに置く

@MainActor
final class SearchModel: ObservableObject {
    @Published var state = PaneSearch()
    /// 増えたら、欄にキーを移して、字を全部選ぶ
    @Published var focus = 0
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
    /// 出たら、欄にキーを移すか(人が開いたとき)
    let takes: Bool

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
            SearchField(text: Binding(get: { model.state.text }, set: { model.type($0) }), placeholder: model.state.scope.placeholder,
                        onMove: { model.onMove($0 < 0 ? .older : .newer) },
                        onSubmit: { model.onMove(NSApp.currentEvent?.modifierFlags.contains(.shift) == true ? .newer : .older) },
                        onCancel: model.onClose, font: .systemFont(ofSize: NSFont.systemFontSize), focus: model.focus, takes: takes)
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
