import ImageIO
import SwiftUI

/// 質問の背景と、チケットの説明。見出し・箇条書き・コードの囲みだけを見分け、書かれた画像は、その行の下に出す
struct AskText: View {
    /// 文と一緒に選べるように、頭に出す題
    var title: String?
    let text: String
    let images: [ImageShown]
    let mac: Mac
    /// 横に長いコードや表を、横に送っているところか(払う動きと取り違えないように、外へ伝える)
    @Binding var sideways: Bool
    let picking: Picking
    /// 選んだ文を答えに引用する(できなければ nil)
    var quote: ((String) -> Void)?
    /// 画像を押すと、大きく開く
    var opens = true

    var body: some View {
        let parts = Block.parts((title.map { [.title($0)] } ?? []) + Block.split(text, images: images))
        VStack(alignment: .leading, spacing: 10) {
            ForEach(parts.indices, id: \.self) { i in
                switch parts[i][0] {
                case .code(let s):
                    ScrollView(.horizontal) {
                        Passage(blocks: parts[i], picking: picking, quote: quote)
                            .accessibilityRepresentation { Text(s) }
                            .padding(10)
                    }
                        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
                        .onScrollPhaseChange { _, new in sideways = new != .idle }
                        .background(.quaternary, in: .rect(cornerRadius: 10))
                case .image(let i): AskImage(image: i, mac: mac, opens: opens)
                case .title, .heading, .line, .item:
                    Passage(blocks: parts[i], picking: picking, quote: quote)
                        // 読み上げは、1つの長い文にせず、1行ずつ送れるようにする
                        .accessibilityRepresentation { Spoken(blocks: parts[i]) }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // 文の外を触ったら、選んだところを外す
        .background { Color.clear.contentShape(.rect).onTapGesture { picking.clear() } }
        // 開くのは https のページだけ
        .environment(\.openURL, OpenURLAction { $0.scheme == "https" ? .systemAction : .discarded })
    }
}

/// 読み上げに渡す形
private struct Spoken: View {
    let blocks: [Block]

    var body: some View {
        VStack(alignment: .leading) {
            ForEach(blocks.indices, id: \.self) { i in
                switch blocks[i] {
                case .title(let s): Text(s)
                case .heading(let s), .line(let s): Text(AttributedString(inline: s))
                case .item(let mark, let s):
                    HStack {
                        Text(mark)
                        Text(AttributedString(inline: s))
                    }
                case .code, .image: EmptyView()
                }
            }
        }
    }
}

/// 中の1枚を、`PictureSize.fit` の大きさで置く
private struct Fitted: Layout {
    let pixels: CGSize

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        PictureSize.fit(pixels, width: proposal.width ?? pixels.width)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for s in subviews { s.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size)) }
    }
}

/// 画像。読み込む前から、出す大きさの場所を取り、下の答えの位置を動かさない。大きさの分からない画像は、決まった高さに収める
private struct AskImage: View {
    let image: ImageShown
    let mac: Mac
    let opens: Bool
    @State private var shown: UIImage?
    @State private var failed: String?
    @State private var turn = 0
    @State private var large = false

    var body: some View {
        Button {
            if shown != nil { large = opens } else if failed != nil { turn += 1 }
        } label: {
            if let w = image.width, let h = image.height, w > 0, h > 0 {
                Fitted(pixels: CGSize(width: Double(w), height: Double(h))) { content }
                    .clipShape(.rect(cornerRadius: 12))
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                content.frame(height: 220)
            }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(image.name)
        .task(id: turn) {
            guard shown == nil else { return }
            failed = nil
            do throws(Trouble) {
                let data = try await mac.image(image.key)
                shown = await Self.decode(data)
                if shown == nil { failed = "画像を読めない" }
            } catch {
                if !Task.isCancelled { failed = error.title }
            }
        }
        .fullScreenCover(isPresented: $large) {
            if let shown { Large(image: shown, name: image.name).veiled() }
        }
    }

    private var content: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 12).fill(.quaternary)
            if let shown {
                Image(uiImage: shown).resizable().scaledToFit()
            } else if let failed {
                // 小さい画像では文が入らないので、アイコンだけにする
                let label = Label("\(failed)。押すと読み直す", systemImage: "photo.badge.exclamationmark").font(.footnote)
                ViewThatFits(in: .vertical) {
                    label.padding()
                    label.labelStyle(.iconOnly)
                }
            } else {
                ProgressView()
            }
        }
    }

    /// 大きな画像で、端末のメモリを使い切らないように、縮めて開く
    @concurrent private static func decode(_ data: Data) async -> UIImage? {
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 3000,
        ]
        guard let s = CGImageSourceCreateWithData(data as CFData, nil),
            let i = CGImageSourceCreateThumbnailAtIndex(s, 0, options as CFDictionary)
        else { return nil }
        return UIImage(cgImage: i)
    }
}

/// 画像を画面いっぱいに見る。2本の指か、2回押すと大きくなる
private struct Large: View {
    let image: UIImage
    let name: String
    @State private var scale = 1.0
    @GestureState private var pinch = 1.0
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            GeometryReader { g in
                let s = min(max(scale * pinch, 1), 6)
                ScrollView([.horizontal, .vertical]) {
                    Image(uiImage: image).resizable().scaledToFit()
                        .frame(width: g.size.width * s, height: g.size.height * s)
                }
                .gesture(MagnifyGesture().updating($pinch) { v, p, _ in p = v.magnification }.onEnded { scale = min(max(scale * $0.magnification, 1), 6) })
                .onTapGesture(count: 2) { withAnimation { scale = scale > 1 ? 1 : 3 } }
            }
            .navigationTitle(name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("閉じる", systemImage: "xmark") { dismiss() } }
        }
    }
}
