import AppKit
import SwiftUI

// 窓の上に重ねて、打って探し、選んで使う画面の部品。切り替えの画面(⌘P)とコマンドパレット(⌘⇧P)が使う

/// 開いたときと、キーで選んだときのポインタの位置(そこから動いていなければ、ポインタで選び直さない)
@MainActor
final class PickerPointer {
    private var at: NSPoint?
    func hold() { at = NSEvent.mouseLocation }
    var moved: Bool { NSEvent.mouseLocation != at }
}

struct PickerOverlay<Rows: View>: View {
    @Binding var query: String
    @Binding var selected: String?
    /// 選べる行(上から)
    let ids: [String]
    let isEmpty: Bool
    /// これが変わったときも、行が動くので、ポインタの位置を覚え直す
    var layout: [String] = []
    let placeholder: String
    let hint: String
    /// 開いたときに選んでおく行(無ければ頭)
    var initial: () -> String? = { nil }
    let onSubmit: (String) -> Void
    let onCancel: () -> Void
    @ViewBuilder let rows: (PickerPointer) -> Rows
    @State private var pointer = PickerPointer()

    var body: some View {
        GeometryReader { geo in
            ZStack(alignment: .top) {
                // 外をクリックすると閉じる
                Color.black.opacity(0.15)
                    .contentShape(Rectangle())
                    .onTapGesture { onCancel() }
                // 一覧の高さは、低い窓でも末尾が窓の外に切れないよう、窓の高さから検索欄などの分を引いて抑える
                panel(listHeight: max(80, min(420, geo.size.height - 48 - 24 - 110)))
                    .padding(.top, 48)
            }
        }
        .transition(.opacity)
        .onAppear {
            pointer.hold()
            selected = initial() ?? ids.first
        }
        // 絞り込みが変わったら、いつも頭を選ぶ(前の絞り込みで選ばれていた下の行が残ると、⏎ で思わぬものが動くので)
        .onChange(of: query) {
            pointer.hold()
            selected = ids.first
        }
        // 選んでいた行が一覧から消えたとき(外した、など)は、残りの頭を選ぶ
        // (行が並び替わって、止まったままのポインタの下に別の行が来ても、選びを奪わないよう、ポインタの位置も覚え直す)
        .onChange(of: ids) { _, ids in
            pointer.hold()
            if !ids.contains(where: { $0 == selected }) { selected = ids.first }
        }
        .onChange(of: layout) { pointer.hold() }
    }

    private func panel(listHeight: CGFloat) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                SearchField(text: $query, placeholder: placeholder, onMove: move,
                            onSubmit: { if let id = selected, ids.contains(id) { onSubmit(id) } },
                            onCancel: onCancel)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            Divider()
            if isEmpty {
                Text("当てはまるものが無い").foregroundStyle(.secondary).padding(24)
            } else {
                // 少ないときは中身の高さだけ、多いときは高さを止めてスクロールする
                ScrollViewReader { proxy in
                    ScrollView { rows(pointer) }
                        .scrollBounceBehavior(.basedOnSize)
                        .frame(maxHeight: listHeight)
                        .fixedSize(horizontal: false, vertical: true)
                        .onChange(of: selected) { _, id in
                            if let id { proxy.scrollTo(id) }
                        }
                }
            }
            Divider()
            Text(hint)
                .font(.caption2).foregroundStyle(.secondary)
                .padding(.vertical, 6)
        }
        .frame(width: 560)
        .glassEffect(.regular, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .shadow(color: .black.opacity(0.25), radius: 24, y: 8)
    }

    private func move(_ step: Int) {
        guard !ids.isEmpty else { return }
        pointer.hold()
        let i = ids.firstIndex { $0 == selected } ?? (step > 0 ? -1 : 0)
        selected = ids[(i + step + ids.count) % ids.count]
    }
}

extension View {
    /// 選べる行の見た目と、クリック・ポインタでの選び方
    func pickerRow(id: String, selected: Binding<String?>, pointer: PickerPointer, pick: @escaping () -> Void) -> some View {
        padding(.horizontal, 10)
            .padding(.vertical, 2)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(id == selected.wrappedValue ? Color.accentColor.opacity(0.25) : .clear))
            .contentShape(Rectangle())
            .onTapGesture(perform: pick)
            // ポインタを動かしたときだけ、ポインタの下の行を選ぶ(キーで選んで一覧がスクロールしたときや、開いたときに
            // たまたまポインタの下に来た行が、選びを奪わないように)
            .onHover { if $0, pointer.moved { selected.wrappedValue = id } }
            .id(id)
    }
}
