import SwiftTerm
import SwiftUI
import UIKit

/// Mac のターミナルを描き、打ったものを渡す。部品(SwiftTerm)に触るのは、このファイルだけ。
///
/// 届く中身は信用しない:リンクは開かず、クリップボードは読ませも書かせもせず、題・通知・音・ファイルの指示は聞かない。写すのも貼るのも、
/// 人が部品のメニューから選んだときだけ。
struct TerminalScreen: UIViewRepresentable {
    let remote: Remote
    let session: String

    func makeCoordinator() -> Mouth { Mouth(remote: remote, session: session) }

    func makeUIView(context: Context) -> Stage {
        let s = Stage(remote: remote)
        // 絵文字などを、Mac の側と同じく、まとめて1つの幅で数える
        s.terminal.feed(text: "\u{1b}[?2027h")
        s.terminal.terminalDelegate = context.coordinator
        remote.output = { [weak s] d in s?.terminal.feed(byteArray: ArraySlice(d)) }
        return s
    }

    func updateUIView(_ s: Stage, context _: Context) {
        // Mac が大きさを決めているあいだは、その大きさのまま見せる
        let fixed = remote.screen.flatMap { $0.mine ? nil : (cols: Int($0.cols), rows: Int($0.rows)) }
        s.fix(fixed.map { Stage.Size(cols: $0.cols, rows: $0.rows) })
    }

    static func dismantleUIView(_ s: Stage, coordinator: Mouth) {
        coordinator.remote.output = nil
        s.terminal.terminalDelegate = nil
        _ = s.terminal.resignFirstResponder()
    }

    /// 部品が知らせてくること
    @MainActor
    final class Mouth: NSObject, TerminalViewDelegate {
        let remote: Remote
        let session: String

        init(remote: Remote, session: String) {
            self.remote = remote
            self.session = session
        }

        /// 大きさが決まったら開く。開いたあとは、変わるたびに伝える
        func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
            guard let g = source as? Glass, newCols > 0, newRows > 0 else { return }
            let all = g.getOptimalFrameSize().size
            g.cell = CGSize(width: all.width / CGFloat(newCols), height: all.height / CGFloat(newRows))
            guard g.follows else { return }
            if remote.screen?.session == session || remote.opening == session {
                remote.resize(cols: newCols, rows: newRows)
            } else {
                remote.open(session, cols: newCols, rows: newRows)
            }
        }

        /// 人が打ったもの(部品が自分で返すものは `Glass.send` に行く)
        func send(source _: TerminalView, data: ArraySlice<UInt8>) { remote.type(Data(data)) }

        func setTerminalTitle(source _: TerminalView, title _: String) {}
        func hostCurrentDirectoryUpdate(source _: TerminalView, directory _: String?) {}
        func scrolled(source _: TerminalView, position _: Double) {}
        func requestOpenLink(source _: TerminalView, request _: TerminalLinkRequest) {}
        func requestOpenLink(source _: TerminalView, link _: String, params _: [String: String]) {}
        func bell(source _: TerminalView) {}
        func bell(source _: TerminalView, style _: BellStyle) {}
        func clipboardCopy(source _: TerminalView, content _: Data) {}
        func clipboardRead(source _: TerminalView) -> Data? { nil }
        func iTermContent(source _: TerminalView, content _: ArraySlice<UInt8>) {}
        func rangeChanged(source _: TerminalView, startY _: Int, endY _: Int) {}
        func notification(source _: TerminalView, title _: String, body _: String) {}
    }
}

/// ターミナルを置く所。ふだんは画面いっぱいに広げ、大きさを Mac が決めているときは、はみ出す分を動かして見る
final class Stage: UIView {
    struct Size: Equatable {
        let cols: Int
        let rows: Int
    }

    let terminal: Glass
    private let frameView = UIScrollView()
    private var fixed: Size?

    init(remote: Remote) {
        terminal = Glass(remote: remote)
        super.init(frame: .zero)
        backgroundColor = .black
        frameView.contentInsetAdjustmentBehavior = .never
        frameView.isDirectionalLockEnabled = true
        frameView.addSubview(terminal)
        addSubview(frameView)
        let touch = Touch { [weak remote] in remote?.touched() }
        addGestureRecognizer(touch)
    }

    @available(*, unavailable) required init?(coder _: NSCoder) { fatalError() }

    func fix(_ s: Size?) {
        guard s != fixed else { return }
        fixed = s
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.width > 0, bounds.height > 0 else { return }
        frameView.frame = bounds
        terminal.follows = fixed == nil
        var size = bounds.size
        if let fixed, let cell = terminal.cell {
            // 端数で1桁減らないように、少し広げる
            size = CGSize(width: cell.width * CGFloat(fixed.cols) + 1, height: cell.height * CGFloat(fixed.rows) + 1)
        }
        if terminal.frame.size != size { terminal.frame = CGRect(origin: .zero, size: size) }
        frameView.contentSize = size
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window != nil { _ = terminal.becomeFirstResponder() }
    }
}

final class Glass: TerminalView {
    private weak var remote: Remote?
    /// 画面の大きさに合わせている(Mac の大きさで見せているあいだの変わりめは、伝えない)
    var follows = true
    /// 1字の大きさ(大きさが決まるまでは無い)
    var cell: CGSize?

    init(remote: Remote) {
        self.remote = remote
        // リンクの印・クリップボードの口・埋め込みの画像は使わない。画像の口は、もともと端末の中のファイルを読まない
        super.init(
            frame: .zero, font: UIFontMetrics(forTextStyle: .footnote).scaledFont(for: .monospacedSystemFont(ofSize: 12, weight: .regular)),
            // はじめの大きさは、本物とは重ならないものにする(同じだと、大きさが決まった知らせが来ない)
            options: TerminalOptions(
                cols: 2, rows: 1, scrollback: 5000, enableSixelReported: false, inlineImages: InlineImageConfiguration(maximumPixelDimension: 0),
                kittyClipboardPolicy: [], enableOsc8Hyperlinks: false))
        linkReporting = .none
        copyOnSelect = .off
        accessibilityLabel = "Mac のターミナル"
    }

    @available(*, unavailable) required init?(coder _: NSCoder) { fatalError() }

    /// 部品が自分で返すもの(中のプログラムからの問い合わせへの返事など)。人が打ったものとは分ける
    nonisolated override func send(source _: Terminal, data: ArraySlice<UInt8>) {
        let d = Data(data)
        // 届いたものを描いている途中に呼ばれるので、順を変えずに、あとで送る
        DispatchQueue.main.async { [weak self] in MainActor.assumeIsolated { self?.remote?.reply(d) } }
    }
}

/// 指が触れたことだけを見る。ほかの動き(選ぶ・送る)は邪魔しない
private final class Touch: UIGestureRecognizer {
    private let act: () -> Void

    init(_ act: @escaping () -> Void) {
        self.act = act
        super.init(target: nil, action: nil)
        cancelsTouchesInView = false
        delaysTouchesEnded = false
    }

    override func touchesBegan(_: Set<UITouch>, with _: UIEvent) {
        act()
        state = .failed
    }
}
