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

/// 箱の大きさ。窓に合わせて決め、開いているあいだ、件数や絞り込みでは変えない
struct PickerSize {
    /// 窓に対する割合
    var width: CGFloat = 0.6, height: CGFloat = 0.7
    static let least: CGFloat = 560, most: CGFloat = 860
    /// 箱の上と、左右・下に空けるすき間
    static let top: CGFloat = 48, margin: CGFloat = 16

    func fit(_ window: CGSize) -> CGSize {
        CGSize(width: min(min(max(window.width * width, Self.least), Self.most), window.width - Self.margin * 2),
               height: max(160, min(window.height * height, window.height - Self.top - Self.margin)))
    }

    #if DEBUG
    /// 見本を撮るときに、試しの手順が替える
    @MainActor static var current = PickerSize()
    #else
    static let current = PickerSize()
    #endif
}

struct PickerOverlay<Header: View, Footer: View, Rows: View>: View {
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
    /// 絞り込んだときに選んでおく行(無ければ頭)
    var best: () -> String? = { nil }
    let onSubmit: (String) -> Void
    let onCancel: () -> Void
    /// tab(⇧tab は逆向き)で見出しを移る。無ければ、tab は検索欄のもの
    var onSide: ((Int) -> Void)?
    /// 検索欄の下に置くもの(見出しの切り替えなど)
    @ViewBuilder let header: () -> Header
    /// 案内の行の右端に置くもの(出し入れしても、一覧の位置は変わらない)
    @ViewBuilder let footer: () -> Footer
    @ViewBuilder let rows: (PickerPointer) -> Rows
    @State private var pointer = PickerPointer()

    var body: some View {
        GeometryReader { geo in
            ZStack(alignment: .top) {
                // 外をクリックすると閉じる
                Color.black.opacity(0.15)
                    .contentShape(Rectangle())
                    .onTapGesture { onCancel() }
                panel(PickerSize.current.fit(geo.size)).padding(.top, PickerSize.top)
            }
        }
        .transition(.opacity)
        .onAppear {
            pointer.hold()
            selected = initial() ?? ids.first
        }
        // 絞り込みが変わったら、いつも、いちばんよく合う行(決めていなければ頭)を選び直す(前の絞り込みで選ばれていた下の行が残ると、⏎ で思わぬものが動くので)
        .onChange(of: query) {
            pointer.hold()
            selected = best() ?? ids.first
        }
        // 選んでいた行が一覧から消えたとき(外した、など)は、残りの頭を選ぶ
        // (行が並び替わって、止まったままのポインタの下に別の行が来ても、選びを奪わないよう、ポインタの位置も覚え直す)
        .onChange(of: ids) { _, ids in
            pointer.hold()
            if !ids.contains(where: { $0 == selected }) { selected = best() ?? ids.first }
        }
        .onChange(of: layout) { pointer.hold() }
    }

    private func panel(_ size: CGSize) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                SearchField(text: $query, placeholder: placeholder, onMove: move,
                            onSubmit: { if let id = selected, ids.contains(id) { onSubmit(id) } },
                            onCancel: onCancel, onSide: onSide)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            header()
            Divider()
            if isEmpty {
                Text(query.isEmpty ? "無い" : "当てはまるものが無い").foregroundStyle(.secondary).padding(24)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            } else {
                ScrollViewReader { proxy in
                    ScrollView { rows(pointer) }
                        .scrollBounceBehavior(.basedOnSize)
                        .onChange(of: selected) { _, id in
                            if let id { proxy.scrollTo(id) }
                        }
                        // 選ぶ行が同じままでも、絞り込みで行の場所が動く
                        .onChange(of: query) { if let selected { proxy.scrollTo(selected) } }
                }
            }
            Divider()
            HStack(spacing: 12) {
                Text(hint).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 0)
                footer().fixedSize()
            }
            .padding(.horizontal, 16).frame(height: 40)
        }
        .frame(width: size.width, height: size.height)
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
