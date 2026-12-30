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
        s.terminal.terminalDelegate = context.coordinator
        // 絵文字などを、Mac の側と同じく、まとめて1つの幅で数える
        s.terminal.feed(text: "\u{1b}[?2027h")
        let mouth = context.coordinator
        s.fits = { mouth.fits(cols: $0, rows: $1) }
        remote.show(on: s) { [weak s] in
            switch $0 {
            case .size(let cols, let rows): s?.show(cols: cols, rows: rows)
            case .bytes(let d): s?.terminal.feed(byteArray: ArraySlice(d))
            }
        }
        return s
    }

    func updateUIView(_: Stage, context _: Context) {}

    static func dismantleUIView(_ s: Stage, coordinator: Mouth) {
        coordinator.remote.hide(from: s)
        s.terminal.terminalDelegate = nil
        _ = s.terminal.resignFirstResponder()
    }

    /// 部品が知らせてくること
    @MainActor
    final class Mouth: NSObject, TerminalViewDelegate {
        let remote: Remote
        let session: String
        /// 開くよう頼んだ。頼むのは、人が選んだこの1回だけ(閉じたあとや断られたあとに、大きさが変わっただけで開き直さない)
        private var asked = false

        init(remote: Remote, session: String) {
            self.remote = remote
            self.session = session
        }

        /// この端末で見せられる大きさが決まったか、変わった
        func fits(cols: Int, rows: Int) {
            if !asked {
                asked = true
                remote.open(session, cols: cols, rows: rows)
            } else if remote.screen?.session == session || remote.opening == session {
                remote.resize(cols: cols, rows: rows)
            }
        }

        /// 部品の大きさは `Stage` が決める。中身の指示(132 桁にする、など)で替わったら、戻す
        func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
            (source.superview?.superview as? Stage)?.changed(cols: newCols, rows: newRows)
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

/// ターミナルを置く所。ターミナルの大きさは、いつも Mac の言ったとおりにする(この端末に合わせるときも、頼んだ大きさが Mac から
/// 返ってきてから替える)。はみ出す分は、動かして見る
final class Stage: UIView {
    let terminal: Glass
    /// この端末で見せられる行と桁を伝える
    var fits: ((Int, Int) -> Void)?
    private let scroll = UIScrollView()
    /// 1字の大きさ
    private var cell: CGSize?
    private var told: (cols: Int, rows: Int)?
    /// Mac の言った大きさ
    private var said: (cols: Int, rows: Int)?

    init(remote: Remote) {
        terminal = Glass(remote: remote)
        super.init(frame: .zero)
        backgroundColor = .black
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.isDirectionalLockEnabled = true
        scroll.addSubview(terminal)
        addSubview(scroll)
        addGestureRecognizer(Touch { [weak remote] in remote?.touched() })
    }

    @available(*, unavailable) required init?(coder _: NSCoder) { fatalError() }

    /// Mac の言った大きさに、その場で替える。続けて届く中身は、もうこの大きさ向けに書かれている
    func show(cols: Int, rows: Int) {
        guard let cell else { return }
        said = (cols, rows)
        // 端数で1桁減らないように、少し広げる
        let size = CGSize(width: cell.width * (CGFloat(cols) + 0.5), height: cell.height * (CGFloat(rows) + 0.5))
        terminal.frame = CGRect(origin: .zero, size: size)
        terminal.layoutIfNeeded()
        scroll.contentSize = size
        // 開くまでは打てない(打っても届かず、途中からの文になる)
        if !terminal.isFirstResponder { _ = terminal.becomeFirstResponder() }
    }

    func changed(cols: Int, rows: Int) {
        guard let said, said != (cols, rows) else { return }
        // 部品が替えている途中に呼ばれるので、終わってから戻す
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let self, let said = self.said else { return }
                self.terminal.resize(cols: said.cols, rows: said.rows)
            }
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.width > 0, bounds.height > 0 else { return }
        scroll.frame = bounds
        let cell = cell ?? measure()
        self.cell = cell
        guard cell.width > 0, cell.height > 0 else { return }
        let now = (cols: Int(bounds.width / cell.width), rows: Int(bounds.height / cell.height))
        if let told, told == now { return }
        told = now
        // 画面を組んでいる途中で、画面の様子を替えない
        DispatchQueue.main.async { [weak self] in MainActor.assumeIsolated { self?.fits?(now.cols, now.rows) } }
    }

    /// 1字の大きさを、部品の言う「いまの行と桁にちょうどよい大きさ」から求める
    private func measure() -> CGSize {
        let all = terminal.getOptimalFrameSize().size
        return CGSize(width: all.width / CGFloat(Glass.cols), height: all.height / CGFloat(Glass.rows))
    }
}

final class Glass: TerminalView {
    private weak var remote: Remote?
    /// 置く前の大きさ(1字の大きさを測るのに使う)
    static let cols = 10, rows = 10

    init(remote: Remote) {
        self.remote = remote
        // リンクの印・クリップボードの口・埋め込みの画像は使わない。画像の口は、もともと端末の中のファイルを読まない
        super.init(
            frame: .zero, font: UIFontMetrics(forTextStyle: .footnote).scaledFont(for: .monospacedSystemFont(ofSize: 12, weight: .regular)),
            options: TerminalOptions(
                cols: Glass.cols, rows: Glass.rows, scrollback: 5000, enableSixelReported: false, inlineImages: InlineImageConfiguration(maximumPixelDimension: 0),
                kittyClipboardPolicy: [], enableOsc8Hyperlinks: false))
        linkReporting = .none
        copyOnSelect = .off
        quiet()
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
