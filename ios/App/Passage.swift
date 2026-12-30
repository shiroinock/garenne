import SwiftUI
import UIKit

/// 文を選んでいるか。選んでいるあいだは、払う動きを始めない
@MainActor @Observable
final class Picking {
    private(set) var on = false
    @ObservationIgnored private weak var view: UITextView?

    fileprivate func changed(_ v: UITextView) {
        if v.selectedRange.length > 0 {
            view = v
            on = true
        } else if view === v {
            view = nil
            on = false
        }
    }

    func clear() {
        let v = view
        view = nil
        on = false
        v?.selectedRange = NSRange(location: 0, length: 0)
        v?.resignFirstResponder()
    }
}

/// 続いている題・見出し・行・箇条書きを、またいで選べる1つの文として出す(SwiftUI の Text は、1つずつしか選べない)。コードの
/// 囲みは、それだけで1つにし、折り返さない
struct Passage: UIViewRepresentable {
    let blocks: [Block]
    let picking: Picking
    /// 選んだ文を答えに引用する(できなければ、メニューに出さない)
    var quote: ((String) -> Void)?

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> UITextView {
        let v = PassageView()
        v.delegate = context.coordinator
        v.isEditable = false
        v.isScrollEnabled = false
        v.backgroundColor = .clear
        v.textContainerInset = .zero
        v.textContainer.lineFragmentPadding = 0
        v.textDragInteraction?.isEnabled = false
        return v
    }

    func updateUIView(_ v: UITextView, context: Context) {
        let c = context.coordinator
        c.parent = self
        let env = context.environment
        let look = Look(blocks: blocks, size: env.dynamicTypeSize, weight: env.legibilityWeight)
        // 一覧は数秒ごとに読み直すので、変わっていないのに入れ直すと、選んだところが消える
        guard c.look != look else { return }
        c.look = look
        v.attributedText = Self.compose(
            blocks,
            traits: v.traitCollection.modifyingTraits {
                $0.preferredContentSizeCategory = UIContentSizeCategory(env.dynamicTypeSize)
                $0.legibilityWeight = env.legibilityWeight == .bold ? .bold : .regular
            })
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UITextView, context _: Context) -> CGSize? {
        if case .code? = blocks.first {
            // 折り返さない幅は、部品には聞かずに字から測る(広い枠を渡すと、枠の幅が返ることがある)
            let wide = CGSize(width: 1_000_000, height: 1_000_000)
            let s = uiView.attributedText.boundingRect(with: wide, options: [.usesLineFragmentOrigin, .usesFontLeading], context: nil).size
            let w = ceil(s.width) + 1
            return CGSize(width: w, height: ceil(uiView.sizeThatFits(CGSize(width: w, height: wide.height)).height))
        }
        guard let w = proposal.width, w > 0, w.isFinite else { return nil }
        return CGSize(width: w, height: ceil(uiView.sizeThatFits(CGSize(width: w, height: .greatestFiniteMagnitude)).height))
    }

    static func dismantleUIView(_ v: UITextView, coordinator c: Coordinator) {
        v.delegate = nil
        v.selectedRange = NSRange(location: 0, length: 0)
        // 画面を片付けている途中に、画面の様子を替えない
        let picking = c.parent.picking
        Task { picking.changed(v) }
    }

    struct Look: Equatable {
        let blocks: [Block]
        let size: DynamicTypeSize
        let weight: LegibilityWeight?
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: Passage
        var look: Look?

        init(_ p: Passage) { parent = p }

        func textViewDidChangeSelection(_ v: UITextView) { parent.picking.changed(v) }

        func textView(_ v: UITextView, editMenuForTextIn range: NSRange, suggestedActions: [UIMenuElement]) -> UIMenu? {
            guard range.length > 0, let quote = parent.quote else { return nil }
            let text = (v.text as NSString).substring(with: range)
            let act = UIAction(title: "答えに引用", image: UIImage(systemName: "text.quote")) { [picking = parent.picking] _ in
                picking.clear()
                quote(text)
            }
            return UIMenu(children: [act] + suggestedActions)
        }
    }

    // MARK: 見た目

    private static func compose(_ blocks: [Block], traits: UITraitCollection) -> NSAttributedString {
        let out = NSMutableAttributedString()
        for (i, b) in blocks.enumerated() {
            let p = NSMutableParagraphStyle()
            p.paragraphSpacing = 10
            let body = UIFont.preferredFont(forTextStyle: .body, compatibleWith: traits)
            let s = NSMutableAttributedString()
            switch b {
            case .title(let t):
                s.append(NSAttributedString(string: t, attributes: [
                    .font: bold(.preferredFont(forTextStyle: .title2, compatibleWith: traits)), .foregroundColor: UIColor.label,
                ]))
            case .heading(let t):
                if i > 0 { p.paragraphSpacingBefore = 4 }
                s.append(inline(t, .preferredFont(forTextStyle: .headline, compatibleWith: traits)))
            case .line(let t): s.append(inline(t, body))
            case .item(let mark, let t):
                let at = ceil((mark as NSString).size(withAttributes: [.font: body]).width) + 8
                p.headIndent = at
                p.tabStops = [NSTextTab(textAlignment: .left, location: at)]
                s.append(NSAttributedString(string: mark + "\t", attributes: [.font: body, .foregroundColor: UIColor.secondaryLabel]))
                s.append(inline(t, body))
            case .code(let t):
                p.paragraphSpacing = 0
                let size = UIFont.preferredFont(forTextStyle: .footnote, compatibleWith: traits).pointSize
                s.append(NSAttributedString(string: t, attributes: [
                    .font: UIFont.monospacedSystemFont(ofSize: size, weight: .regular), .foregroundColor: UIColor.label,
                ]))
            case .image: continue
            }
            if i < blocks.count - 1 { s.append(NSAttributedString(string: "\n", attributes: [.font: body])) }
            s.addAttribute(.paragraphStyle, value: p, range: NSRange(location: 0, length: s.length))
            out.append(s)
        }
        return out
    }

    private static func inline(_ text: String, _ font: UIFont) -> NSAttributedString {
        let out = NSMutableAttributedString()
        let parsed = AttributedString(inline: text)
        for r in parsed.runs {
            let intent = r.inlinePresentationIntent ?? []
            var f = font
            if intent.contains(.code) {
                f = .monospacedSystemFont(ofSize: font.pointSize, weight: font.fontDescriptor.symbolicTraits.contains(.traitBold) ? .semibold : .regular)
            }
            if intent.contains(.stronglyEmphasized) { f = bold(f) }
            if intent.contains(.emphasized) { f = with(f, .traitItalic) }
            var a: [NSAttributedString.Key: Any] = [.font: f, .foregroundColor: UIColor.label]
            if intent.contains(.strikethrough) { a[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            // 開くのは https のページだけ
            if let u = r.link, u.scheme == "https" { a[.link] = u }
            out.append(NSAttributedString(string: String(parsed[r.range].characters), attributes: a))
        }
        return out
    }

    private static func bold(_ f: UIFont) -> UIFont { with(f, .traitBold) }

    private static func with(_ f: UIFont, _ t: UIFontDescriptor.SymbolicTraits) -> UIFont {
        f.fontDescriptor.withSymbolicTraits(f.fontDescriptor.symbolicTraits.union(t)).map { UIFont(descriptor: $0, size: 0) } ?? f
    }
}

/// ほかを触ったら(別の文を選んだ、答えを書き始めた)、選んだところを外す
private final class PassageView: UITextView {
    override func resignFirstResponder() -> Bool {
        let ok = super.resignFirstResponder()
        if ok, selectedRange.length > 0 { selectedRange = NSRange(location: 0, length: 0) }
        return ok
    }
}

extension AttributedString {
    /// 行の中の書き方(太字・コード・リンク)だけを読む
    init(inline s: String) {
        self = (try? AttributedString(markdown: s, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(s)
    }
}
