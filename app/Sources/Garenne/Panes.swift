import AppKit
import GhosttyKit
import SwiftUI
import UniformTypeIdentifiers

// ペイン:作業の窓を分割の木で区切り、葉(ペイン)ごとに中身を1つ置く(設計の文書(非公開)の「5. 画面」の「ペイン」)。
// 並べ方の組はワークスペースとして名前を付けて持ち、切り替える(タブは持たない)。
// 中身の種類は、ターミナル(画面のシェルと、本体が立てたセッション)と、ファイルのビューワー(Viewer.swift)。ブラウザなどは、
// ここに種類を足す(PaneContent に場合を足し、TerminalStore.view(for:) で中身の NSView を作る)。

/// ペインの中身
enum PaneContent: Codable, Hashable {
    /// 画面のシェル。キーは、持ち手のセッションの ID を覚えるファイルの名前(`Launch.idFile(shell:)`)
    case shell(String)
    /// 本体が立てたセッション(`garenne attach` でつなぐ)
    case session(String)
    /// ファイルのビューワー
    case viewer(ViewerPlace)
    /// 人への質問(質問の ID)
    case ask(String)

    @MainActor var title: String {
        switch self {
        case .shell: "シェル"
        case .session(let id): SessionsModel.shared.name(of: id)
        case .viewer(let p): ((p.file ?? p.root) as NSString).lastPathComponent
        case .ask(let id): SessionsModel.shared.asks.first { $0.id == id }?.question ?? "質問"
        }
    }

    var symbol: String {
        switch self {
        case .shell: "terminal"
        case .session(let id): id.hasPrefix("codex-") ? "chevron.left.forwardslash.chevron.right" : "sparkle"
        case .viewer: "doc.text"
        case .ask: "questionmark.bubble"
        }
    }

    /// その受け手が、ターミナルでない中身(ビューワーか質問)のペインか、ペインの中の検索の欄にあるか
    @MainActor static func holds(_ r: NSResponder?) -> Bool { ViewerView.contains(r) || AskPaneView.contains(r) || SearchBarHost.holding(r) != nil }

    var isTerminal: Bool {
        switch self {
        case .shell, .session: true
        case .viewer, .ask: false
        }
    }
}

struct Pane: Codable, Identifiable, Hashable {
    var id = UUID()
    var content: PaneContent
}

/// 分ける向き。horizontal は左右に、vertical は上下に並べる
enum SplitAxis: String, Codable { case horizontal, vertical }

/// 分割の木。葉がペイン
indirect enum PaneNode: Codable {
    case leaf(Pane)
    case split(id: UUID, axis: SplitAxis, ratio: Double, first: PaneNode, second: PaneNode)

    var panes: [Pane] {
        switch self {
        case .leaf(let p): [p]
        case .split(_, _, _, let a, let b): a.panes + b.panes
        }
    }

    /// 葉を書き換える(nil を返すと、その葉を木から外し、親の分割を残った側に縮める)
    func mapLeaf(_ id: UUID, _ f: (Pane) -> PaneNode?) -> PaneNode? {
        switch self {
        case .leaf(let p):
            return p.id == id ? f(p) : self
        case .split(let sid, let axis, let ratio, let a, let b):
            let na = a.mapLeaf(id, f), nb = b.mapLeaf(id, f)
            guard let na else { return nb }
            guard let nb else { return na }
            return .split(id: sid, axis: axis, ratio: ratio, first: na, second: nb)
        }
    }

    /// 葉と対になっている側の、いちばん近いペイン(閉じたあとに手前にする)
    func sibling(of id: UUID) -> UUID? {
        guard case .split(_, _, _, let a, let b) = self else { return nil }
        if case .leaf(let p) = a, p.id == id { return b.panes.first?.id }
        if case .leaf(let p) = b, p.id == id { return a.panes.last?.id }
        return a.sibling(of: id) ?? b.sibling(of: id)
    }

    func setRatio(_ id: UUID, _ r: Double) -> PaneNode {
        switch self {
        case .leaf: return self
        case .split(let sid, let axis, let ratio, let a, let b):
            return .split(id: sid, axis: axis, ratio: sid == id ? r : ratio,
                          first: a.setRatio(id, r), second: b.setRatio(id, r))
        }
    }
}

/// ワークスペース:名前の付いた、ペインの並べ方の1組
struct WorkspaceLayout: Codable, Identifiable {
    var id = UUID()
    var name: String
    var root: PaneNode
    var focused: UUID
}

/// 作業の窓のワークスペースとペイン。窓は1枚だけなので、共有の1つを使う(メニューの命令からも触る)
@MainActor
final class Workspace: ObservableObject {
    static let shared = Workspace()

    @Published private(set) var spaces: [WorkspaceLayout] { didSet { save() } }
    @Published private(set) var current: UUID {
        willSet {
            // 隠れる前に、一覧のタイルに出す絵を撮る
            if newValue != current, let old = spaces.first(where: { $0.id == current }) { PaneSnapshots.shared.take(old.root.panes) }
        }
        didSet { save() }
    }
    /// デタッチしたシェルのキー(ペインは無いが、持ち手の中で動き続けている)。並べ方と一緒に保つ。ここに無く、ペインにも
    /// 無いシェルは、次に立ち上げたときに片付ける(Launch.finishClosing)
    @Published private(set) var detached: [String] { didSet { save() } }
    /// 人の操作(開く・分ける・閉じる・移る)で手前のペインが変わった回数。ターミナルは、この数が変わったときだけ
    /// キーの受け手を取る(一覧が届いて描き直すたびに、切り替えの画面からキーを奪わないように)
    @Published private(set) var focusMoves = 0

    private init() {
        let saved = Self.load()
        // 並べ方があるのに読めなければ(前の版に戻した・壊れた、など)、立っているシェルを全部、離しておいたものとして残す。
        // 並べ方に無いシェルとして片付けると、中で動いているエージェントごと止まる(Launch.finishClosing)
        let unread = saved == nil && FileManager.default.fileExists(atPath: Self.file.path)
        if unread {
            let kept = Self.file.deletingLastPathComponent().appendingPathComponent("layout.unread.json")
            try? FileManager.default.removeItem(at: kept)
            try? FileManager.default.copyItem(at: Self.file, to: kept)
        }
        let away = (unread ? Launch.shellKeys() : saved?.detached ?? []).filter { !Launch.Closing.contains($0) }
        detached = away
        if let saved, !Self.restorable(saved).isEmpty {
            // 片付け中のシェルのペインは戻さない(閉じたあと、並べ方を書き出す前に終わったとき)。
            // 手前のペインが木に無ければ(手で書き換えた、など)、最初のペインにする
            let closing = Set(Launch.Closing.all())
            let kept: [WorkspaceLayout] = saved.spaces.compactMap { s in
                var s = s
                for p in s.root.panes {
                    if case .shell(let k) = p.content, closing.contains(k) {
                        guard let next = s.root.mapLeaf(p.id, { _ in nil }) else { return nil }
                        s.root = next
                    }
                }
                if !s.root.panes.contains(where: { $0.id == s.focused }) { s.focused = s.root.panes[0].id }
                return s
            }
            spaces = kept
            current = kept.contains { $0.id == saved.current } ? saved.current : kept[0].id
        } else {
            // 前の main が片付け中か、デタッチしてあれば、別のキーで立てる
            let key = Launch.Closing.contains(Launch.mainShell) || away.contains(Launch.mainShell)
                ? "shell-" + UUID().uuidString.prefix(8).lowercased() : Launch.mainShell
            let first = Self.fresh(name: "ワークスペース 1", shell: key)
            spaces = [first]
            current = first.id
        }
    }

    private static func fresh(name: String, shell: String) -> WorkspaceLayout {
        let p = Pane(content: .shell(shell))
        return WorkspaceLayout(name: name, root: .leaf(p), focused: p.id)
    }

    var space: WorkspaceLayout { spaces.first { $0.id == current } ?? spaces[0] }
    var root: PaneNode { space.root }
    var focused: UUID { space.focused }
    var panes: [Pane] { root.panes }
    var focusedPane: Pane? { panes.first { $0.id == focused } }
    private var allPanes: [(space: UUID, pane: Pane)] {
        spaces.flatMap { s in s.root.panes.map { (s.id, $0) } }
    }

    /// 見えているワークスペースのペインに開いているセッション
    var visibleSessions: Set<String> {
        Set(panes.compactMap { if case .session(let id) = $0.content { id } else { nil } })
    }

    /// そのセッションが、見えているワークスペースのペインに出ているか(シェルのペインで立てたエージェントは、
    /// そのシェルのペインがあるか)
    func isShown(_ s: SessionView) -> Bool {
        if s.isPane {
            return panes.contains { if case .shell(let k) = $0.content { Launch.shellPty(k) == s.pty } else { false } }
        }
        return visibleSessions.contains(s.id)
    }

    /// そのセッションのターミナルが出ているペイン(どのワークスペースのものでも)
    func pane(showing s: SessionView) -> Pane? {
        allPanes.first { hit in
            switch hit.pane.content {
            case .session(let id): id == s.id && SessionsModel.shared.attached.contains(id)
            case .shell(let k): s.isPane && Launch.shellPty(k) == s.pty
            case .viewer, .ask: false
            }
        }?.pane
    }

    /// どれかのワークスペースのペインに開いているセッション(知らせを読む先)
    var openSessions: Set<String> {
        Set(allPanes.compactMap { if case .session(let id) = $0.pane.content { id } else { nil } })
    }

    // MARK: - ワークスペース

    func switchTo(_ id: UUID) {
        guard spaces.contains(where: { $0.id == id }), current != id else { return }
        current = id
        focusMoves += 1
    }

    func switchTo(index: Int) {
        if spaces.indices.contains(index) { switchTo(spaces[index].id) }
    }

    func newSpace() {
        // 名前の番号は、使っていないいちばん小さいもの(閉じたあとに同じ名前が重ならないように)
        let names = Set(spaces.map(\.name))
        let n = (1...).first { !names.contains("ワークスペース \($0)") } ?? spaces.count + 1
        let s = Self.fresh(name: "ワークスペース \(n)", shell: newShellKey())
        spaces.append(s)
        current = s.id
        focusMoves += 1
    }

    func rename(_ id: UUID, _ name: String) {
        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !n.isEmpty, let i = spaces.firstIndex(where: { $0.id == id }) else { return }
        spaces[i].name = n
    }

    /// ワークスペースを閉じて、中のものを手放す(デタッチしていないシェルは止まる。人が閉じるのは `closeSpaceKeeping` と `stopSpace`)。
    /// 最後の1つは閉じない
    func closeSpace(_ id: UUID) {
        guard spaces.count > 1, let i = spaces.firstIndex(where: { $0.id == id }) else { return }
        spaces[i].root.panes.forEach(release)
        spaces.remove(at: i)
        // 見えていないワークスペースを閉じたときは、キーの受け手を動かさない
        if current == id {
            current = spaces[min(i, spaces.count - 1)].id
            focusMoves += 1
        }
    }

    // MARK: - ペイン

    /// 開く。どこかのペインにもう開いていれば、そのワークスペースとペインへ移る(同じセッションを2枚の
    /// ターミナルでつながないように。片方の大きさがもう片方を描き直させるので)。手前がセッションのペインなら
    /// 中身を入れ替え、シェルやビューワーのペインなら、それを残して右に分けて開く(動いているものを止めないように)
    /// `later` は、頼んでからしばらくして開くもの(そのあいだに開いた答えるモードは閉じず、後ろで開く)
    func open(_ content: PaneContent, later: Bool = false) {
        if !later { AnswerState.shared.close() }
        if let hit = allPanes.first(where: { $0.pane.content == content }) {
            focus(space: hit.space, pane: hit.pane.id)
            return
        }
        guard let old = focusedPane else { return }
        let fresh = Pane(content: content)
        if case .session = old.content {
            release(old)
            replace(old.id) { _ in .leaf(fresh) }
        } else {
            replace(old.id) { p in .split(id: UUID(), axis: .horizontal, ratio: 0.5, first: .leaf(p), second: .leaf(fresh)) }
        }
        setFocused(fresh.id)
        focusMoves += 1
    }

    /// シェルを選ぶ:手前のペインがシェルならそのまま、このワークスペースにシェルがあればそこへ、無ければ手前で開く
    func showShell() {
        if case .shell = focusedPane?.content { return }
        if let p = panes.first(where: { if case .shell = $0.content { true } else { false } }) {
            focus(space: current, pane: p.id)
        } else if focusedPane?.content.isTerminal == false {
            split(.horizontal)
        } else if let old = focusedPane {
            // 手前のセッションのペインを、シェルに入れ替える
            release(old)
            let fresh = Pane(content: .shell(newShellKey()))
            replace(old.id) { _ in .leaf(fresh) }
            setFocused(fresh.id)
            focusMoves += 1
        }
    }

    /// 持ち手のセッション `pty` のシェルのペインに移る(シェルのペインで立てたエージェントの行を選んだとき)。
    /// 見つからなければ false
    @discardableResult
    func showShell(pty: String) -> Bool {
        for (space, pane) in allPanes {
            guard case .shell(let key) = pane.content, Launch.shellPty(key) == pty else { continue }
            focus(space: space, pane: pane.id)
            return true
        }
        if let key = detached.first(where: { Launch.shellPty($0) == pty }) {
            attach(key)
            return true
        }
        return false
    }

    // MARK: - デタッチ

    /// 閉じたものが裏で動いていることの断り(少しのあいだ出して消す)
    @Published private(set) var notice: String?
    private var noticed = 0

    /// 手前のペインだけを、中のものを動かしたまま閉じる(⌘W)。シェルは持ち手の中で動き続け、切り替えの画面から戻せる
    /// (セッションのペインは、閉じるだけでもともと動き続ける)。最後のペインでも同じ
    func closeFocused() {
        guard let p = focusedPane else { return }
        keep([p])
        close(pane: p.id)
        // すぐに書き出す(この直後にアプリが落ちても、次に立ち上げたときに片付けて止めてしまわないように)
        flush()
    }

    /// 閉じるペインの中のものを、裏で動かし続けるように覚え、いくつ残るかを出す
    private func keep(_ list: [Pane]) {
        var kept = 0
        for p in list {
            switch p.content {
            // まだ立ち上がっていない・立てられなかったシェル(持ち手の ID が無い)は、残すものが無いので、ふつうに閉じる
            case .shell(let key) where Launch.shellPty(key)?.isEmpty == false:
                if !detached.contains(key) { detached.append(key) }
                kept += 1
            case .session(let id) where SessionsModel.shared.sessions.contains { $0.id == id && !$0.isEnded }: kept += 1
            default: break
            }
        }
        if kept > 0 { tell(kept == 1 ? "裏で動いている。⌘P から戻せる" : "\(kept) 個が裏で動いている。⌘P から戻せる") }
    }

    /// ワークスペースを、中のものを動かしたまま閉じる。最後の1つは閉じない
    func closeSpaceKeeping(_ id: UUID) {
        guard spaces.count > 1, let s = spaces.first(where: { $0.id == id }) else { return }
        keep(s.root.panes)
        closeSpace(id)
        flush()
    }

    /// ワークスペースを、中のものを止めて閉じる
    func stopSpace(_ id: UUID) {
        guard spaces.count > 1, let s = spaces.first(where: { $0.id == id }) else { return }
        for p in s.root.panes { if case .session(let id) = p.content { SessionsModel.shared.stop(id) } }
        closeSpace(id)
        flush()
    }

    /// ペインを、中のものを止めて閉じる(シェルは中で動いているものごと。本体が立てたセッションは、本体に頼んで止める)。
    /// 確かめるのは `StopAsk`
    func stopPane(_ id: UUID) {
        guard let p = allPanes.first(where: { $0.pane.id == id })?.pane else { return }
        if case .session(let id) = p.content { SessionsModel.shared.stop(id) }
        close(pane: p.id)
        flush()
    }

    /// 持ち手のセッション `pty` のシェルのペイン
    func pane(ofShell pty: String) -> UUID? {
        allPanes.first { if case .shell(let key) = $0.pane.content { Launch.shellPty(key) == pty } else { false } }?.pane.id
    }

    private func tell(_ s: String) {
        notice = s
        noticed += 1
        let n = noticed
        DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
            MainActor.assumeIsolated { if self.noticed == n { self.notice = nil } }
        }
    }

    /// そのエージェントがいる、デタッチしたシェルのキー
    func detachedShell(of s: SessionView) -> String? {
        s.isPane ? detached.first { Launch.shellPty($0) == s.pty } : nil
    }

    /// デタッチしたシェルを、ペインに戻す。もう終わっていれば、戻さずに一覧から外す(そのままつなぐと、
    /// `garenne-pty open` が別の新しいシェルを立てるので)
    /// `place` があれば、開く代わりに、戻したペインを渡す(戻せなければ nil)。置かなければ false を返す(離したままにする)
    func attach(_ key: String, place: ((Pane?) -> Bool)? = nil) {
        guard detached.contains(key) else { _ = place?(nil); return }
        Launch.shellState(key) { [self] state in
            // 確かめているあいだに、もう戻した・止めた
            guard detached.contains(key) else { _ = place?(nil); return }
            switch state {
            case .running:
                SessionsModel.shared.error = nil
                if let place {
                    guard place(Pane(content: .shell(key))) else { return }
                } else { open(.shell(key), later: true) }
                detached.removeAll { $0 == key }
            case .ended:
                stopDetached(key)
                SessionsModel.shared.error = "デタッチしたシェルは、もう終わっていた"
                _ = place?(nil)
            case .unknown:
                // 動いているかもしれないので、覚えたままにする(つなぐと新しいシェルが立つか、案内だけのペインになり、
                // それを閉じたときに、残したはずのシェルを止めてしまう)
                SessionsModel.shared.error = "シェルの持ち手(garenne-pty)に確かめられないので、デタッチしたシェルを戻せない"
                _ = place?(nil)
            }
        }
    }

    /// デタッチしたシェルを、中のものごと止める
    func stopDetached(_ key: String) {
        guard detached.contains(key) else { return }
        detached.removeAll { $0 == key }
        Launch.killShell(key)
    }

    /// 持ち手の中で終わっていたものを、デタッチの一覧から外して片付ける
    func pruneDetached() {
        for key in detached {
            // ID のファイルが無くなっていれば、つなぎ直しようが無い
            guard Launch.shellPty(key)?.isEmpty == false else {
                stopDetached(key)
                continue
            }
            Launch.shellEnded(key) { if $0 { Workspace.shared.stopDetached(key) } }
        }
    }

    /// 手前のペインを分け、新しい側にシェルを開く
    func split(_ axis: SplitAxis) {
        let fresh = Pane(content: .shell(newShellKey()))
        replace(focused) { p in .split(id: UUID(), axis: axis, ratio: 0.5, first: .leaf(p), second: .leaf(fresh)) }
        setFocused(fresh.id)
        focusMoves += 1
    }

    /// ファイルのビューワーを、手前のペインの右に分けて開く。ツリーの根は、手前のペインの作業フォルダ(分からなければ、
    /// ワークスペースのほかのペインの、それも無ければホーム)。同じフォルダのビューワーがこのワークスペースにあれば、そこへ移る。
    /// 手前がビューワーなら、同じフォルダでもう1枚開く(2つのファイルを並べて見られるように)
    func openViewer() {
        guard let from = focusedPane else { return }
        if case .viewer(let p) = from.content {
            addRight(of: from.id, .viewer(ViewerPlace(root: p.root)))
            return
        }
        let space = current
        Launch.folder(of: [from] + panes.filter { $0.id != from.id }) { [self] root in
            // 調べているあいだに、閉じた・ほかへ移った
            guard current == space, focused == from.id else { return }
            if let p = panes.first(where: { if case .viewer(let v) = $0.content { v.root == root } else { false } }) {
                focus(space: current, pane: p.id)
            } else {
                addRight(of: from.id, .viewer(ViewerPlace(root: root)))
            }
        }
    }

    /// ターミナルのリンクのファイルを、ビューワーで開く。このワークスペースにビューワーがあればそれを使い(根がそのファイルを含むものを
    /// 先に)、無ければリンクのあったペインの右に開く
    func openLink(_ link: String, from id: UUID) {
        // 答えるモードに出ているものは、ここのペインに無くても、手前のペインの右に出す
        let here = panes.first { $0.id == id }, state = AnswerState.shared
        guard let from = here ?? (state.isOpen ? state.ownPane(id) ?? allPanes.first { $0.pane.id == id }?.pane : nil) else { return }
        Launch.folder(of: [from]) { [self] in openLink(link, in: $0, nextTo: here?.id ?? focused) }
    }

    /// 知らせの本文のリンクを、手前のペインの右のビューワーで開く。`folder` は、知らせの送り手の作業フォルダ
    func openLink(_ link: String, in folder: String) { openLink(link, in: folder, nextTo: focused) }

    private func openLink(_ link: String, in folder: String, nextTo id: UUID) {
        let space = current
        DispatchQueue.global(qos: .userInitiated).async {
            let found = FileLink.resolve(link, in: folder)
            var d: ObjCBool = false
            let isFolder = found.map { FileManager.default.fileExists(atPath: $0.path, isDirectory: &d) && d.boolValue } ?? false
            DispatchQueue.main.async { [self] in
                guard current == space, panes.contains(where: { $0.id == id }) else { return }
                guard let found else {
                    SessionsModel.shared.error = "ファイルが見つからない: \(link)"
                    return
                }
                SessionsModel.shared.error = nil
                // 重ねたままだと、開いたファイルが隠れる
                AnswerState.shared.close()
                let place = isFolder ? ViewerPlace(root: found.path)
                    : ViewerPlace(root: ViewerPlace.contains(folder, found.path) ? folder
                        : (found.path as NSString).deletingLastPathComponent, file: found.path)
                show(place, line: found.line, nextTo: id)
            }
        }
    }

    private func show(_ place: ViewerPlace, line: Int?, nextTo id: UUID) {
        let viewers = panes.compactMap { p -> (Pane, String)? in if case .viewer(let v) = p.content { (p, v.root) } else { nil } }
        if let (p, _) = viewers.first(where: { ViewerPlace.contains($0.1, place.file ?? place.root) }) ?? viewers.first {
            TerminalStore.shared.viewer(in: p)?.open(place, line: line)
            focus(space: current, pane: p.id)
        } else {
            addRight(of: id, .viewer(place))
            // 作ったばかりのビューワーは、もう読み始めている。行だけを伝える
            if let line, let p = focusedPane { TerminalStore.shared.viewer(in: p)?.go(to: line) }
        }
    }

    private func addRight(of pane: UUID, _ content: PaneContent) {
        let fresh = Pane(content: content)
        replace(pane) { p in .split(id: UUID(), axis: .horizontal, ratio: 0.5, first: .leaf(p), second: .leaf(fresh)) }
        setFocused(fresh.id)
        focusMoves += 1
    }

    /// 質問 `ask` のペインと、それを書いたリードのターミナル `talk` を並べる。`wide` なら左右に、そうでなければ上下に。
    /// `newSpace` なら新しいワークスペースに、そうでなければ手前のペインの右に出す。もう出ているターミナルは、2つ目を作らずに使う
    /// (新しいワークスペースへは、つないだまま移す)
    func openAsk(_ ask: String, name: String, talk: Pane?, newSpace: Bool, wide: Bool) {
        // まだ開いていないワークスペースに、同じターミナルのペインが残っていれば(アプリを立ち上げ直したあとなど)、つないだほうに
        // 替える(同じセッションに2つつながないように)
        if let talk, let was = allPanes.first(where: { $0.pane.content == talk.content && $0.pane.id != talk.id }),
           let i = spaces.firstIndex(where: { $0.id == was.space }), let next = spaces[i].root.mapLeaf(was.pane.id, { _ in .leaf(talk) }) {
            spaces[i].root = next
            if spaces[i].focused == was.pane.id { spaces[i].focused = talk.id }
            TerminalStore.shared.drop(was.pane.id)
        }
        let fresh = Pane(content: .ask(ask))
        // もう出ているこの質問は、新しいほうに移す(同じ質問のペインを2つにしない)
        let old = allPanes.filter { $0.pane.content == .ask(ask) }.map(\.pane.id)
        let home = talk.flatMap { t in spaces.first { $0.root.panes.contains { $0.id == t.id } } }
        /// そのワークスペースに、質問とこのターミナルしか無いか
        let alone = home.map { h in h.root.panes.allSatisfy { $0.id == talk?.id || old.contains($0.id) } } ?? false
        func pair(_ p: Pane, _ axis: SplitAxis) -> PaneNode { .split(id: UUID(), axis: axis, ratio: 0.45, first: .leaf(fresh), second: .leaf(p)) }
        if let talk, let home, !newSpace || alone {
            current = home.id
            replace(talk.id) { pair($0, newSpace && wide ? .horizontal : .vertical) }
        } else if newSpace {
            if let talk, let home, let i = spaces.firstIndex(where: { $0.id == home.id }), let rest = spaces[i].root.mapLeaf(talk.id, { _ in nil }) {
                let next = spaces[i].root.sibling(of: talk.id)
                spaces[i].root = rest
                if spaces[i].focused == talk.id { spaces[i].focused = next ?? rest.panes[0].id }
            }
            let root = talk.map { pair($0, wide ? .horizontal : .vertical) } ?? .leaf(fresh)
            let s = WorkspaceLayout(name: name, root: root, focused: fresh.id)
            spaces.append(s)
            current = s.id
        } else {
            replace(focused) { p in
                .split(id: UUID(), axis: .horizontal, ratio: 0.5, first: .leaf(p), second: talk.map { pair($0, .vertical) } ?? .leaf(fresh))
            }
        }
        setFocused(fresh.id)
        focusMoves += 1
        old.forEach { close(pane: $0) }
    }

    /// 質問のペインを閉じる(ターミナルは残す)
    func closeAsk(_ ask: String) {
        while let hit = allPanes.first(where: { $0.pane.content == .ask(ask) }) { close(pane: hit.pane.id) }
    }

    /// ビューワーが見ているところを、並べ方に写す
    func noteViewer(pane id: UUID, _ place: ViewerPlace) {
        guard let i = spaces.firstIndex(where: { $0.root.panes.contains { $0.id == id } }),
              let next = spaces[i].root.mapLeaf(id, { .leaf(Pane(id: $0.id, content: .viewer(place))) }) else { return }
        spaces[i].root = next
    }

    /// ペインを閉じて、中のものを手放す(人が ⌘W で閉じるのは `closeFocused`)。シェルなら持ち手のセッションも止める。ワークスペースの最後のペインなら、ワークスペースごと
    /// 閉じる(最後のワークスペースなら、新しいシェルを開く)
    func close(pane id: UUID) {
        guard let hit = allPanes.first(where: { $0.pane.id == id }),
              let si = spaces.firstIndex(where: { $0.id == hit.space }) else { return }
        if spaces[si].root.panes.count == 1, spaces.count > 1 {
            closeSpace(hit.space)
            return
        }
        release(hit.pane)
        let neighbor = spaces[si].root.sibling(of: id)
        if let next = spaces[si].root.mapLeaf(id, { _ in nil }) {
            spaces[si].root = next
            // 手前を閉じたら、隣(閉じたペインの場所を引き継ぐ側)を手前にする
            if spaces[si].focused == id { spaces[si].focused = neighbor ?? next.panes[0].id }
        } else {
            let p = Pane(content: .shell(newShellKey()))
            spaces[si].root = .leaf(p)
            spaces[si].focused = p.id
        }
        // 見えていないワークスペースのペインを閉じたときは、キーの受け手を動かさない
        if hit.space == current { focusMoves += 1 }
    }

    /// セッションを開いているペインを閉じる(一覧から外したとき)
    func closeSession(_ id: String) {
        while let hit = allPanes.first(where: { $0.pane.content == .session(id) }) { close(pane: hit.pane.id) }
    }

    /// 終わったセッションを開いたままのペインを、始め直したものにつなぎ直す(場所と手前のペインは変えない)
    func reattach(_ id: String) {
        for hit in allPanes where hit.pane.content == .session(id) {
            let fresh = Pane(content: .session(id))
            guard let i = spaces.firstIndex(where: { $0.id == hit.space }),
                  let next = spaces[i].root.mapLeaf(hit.pane.id, { _ in .leaf(fresh) }) else { continue }
            TerminalStore.shared.drop(hit.pane.id)
            spaces[i].root = next
            if spaces[i].focused == hit.pane.id { spaces[i].focused = fresh.id }
        }
    }

    func focus(space: UUID, pane: UUID) {
        current = space
        setFocused(pane)
        focusMoves += 1
    }

    /// ターミナルがキーの受け手になった(クリックされた)。手前のペインを合わせるだけで、受け手は動かさない
    func noteFocus(pane id: UUID) {
        // 答えるモードが借りているあいだは、元のペインを手前のままにする(閉じたら、そこに戻るように)
        if focused != id, !AnswerState.shared.isOpen, panes.contains(where: { $0.id == id }) { setFocused(id) }
    }

    /// 前後のペインへ移る(木の左から右、上から下の順)
    /// 手前のペインのターミナルに、キーの受け手を戻す(切り替えの画面を閉じたとき)
    func refocus() { focusMoves += 1 }

    func moveFocus(_ step: Int) {
        let ps = panes
        guard let i = ps.firstIndex(where: { $0.id == focused }), ps.count > 1 else { return }
        setFocused(ps[(i + step + ps.count) % ps.count].id)
        focusMoves += 1
    }

    func setRatio(_ split: UUID, _ r: Double) {
        guard let i = spaces.firstIndex(where: { $0.id == current }) else { return }
        spaces[i].root = spaces[i].root.setRatio(split, min(max(r, 0.1), 0.9))
    }

    // MARK: - 下回り

    private func setFocused(_ id: UUID) {
        guard let i = spaces.firstIndex(where: { $0.id == current }) else { return }
        spaces[i].focused = id
    }

    private func replace(_ pane: UUID, _ f: (Pane) -> PaneNode) {
        guard let i = spaces.firstIndex(where: { $0.id == current }),
              let next = spaces[i].root.mapLeaf(pane, f) else { return }
        spaces[i].root = next
    }

    /// ペインの中身を手放す:ターミナルを外し、シェルなら(デタッチしたのでなければ)持ち手のセッションを止める
    private func release(_ p: Pane) {
        #if DEBUG
        SelfTest.log("SELFTEST release \(p.content)")
        #endif
        TerminalStore.shared.drop(p.id)
        if case .shell(let key) = p.content, !detached.contains(key) { Launch.killShell(key) }
    }

    /// 開いていないシェルのキー。前からある画面のシェル(main)が閉じていれば、それを使い直す
    private func newShellKey() -> String {
        let used = Set(allPanes.compactMap { if case .shell(let k) = $0.pane.content { k } else { nil } } + detached)
        // 片付け中のキーは使い直さない(Launch.killShell)
        if !used.contains(Launch.mainShell), !Launch.Closing.contains(Launch.mainShell) { return Launch.mainShell }
        return "shell-" + UUID().uuidString.prefix(8).lowercased()
    }

    // MARK: - 保つ

    private struct Saved: Codable {
        var spaces: [WorkspaceLayout]
        var current: UUID
        /// 前の版の並べ方には無い
        var detached: [String]?
        /// ビューワーのペインも含む全体(あるときだけ書く)。`spaces` にはターミナルのペインだけを書く。知らない種類のペインが
        /// あると、その版の画面は並べ方の全体を読めず、並べ方に無いシェルとして全部止めてしまうので(前の版に戻したときと、
        /// あとの版が種類を足したとき。どちらも、消えるのはターミナル以外のペインだけになる)
        var all: Lenient?
    }

    /// 読めなければ(知らない種類のペインがある、など)nil にする
    private struct Lenient: Codable {
        var spaces: [WorkspaceLayout]?

        init(_ s: [WorkspaceLayout]) { spaces = s }
        init(from d: any Decoder) throws { spaces = try? [WorkspaceLayout](from: d) }
        func encode(to e: any Encoder) throws { try (spaces ?? []).encode(to: e) }
    }

    /// ターミナルのペインだけにした並べ方
    private static func terminalsOnly(_ spaces: [WorkspaceLayout]) -> [WorkspaceLayout] {
        spaces.compactMap { s in
            var s = s
            for p in s.root.panes {
                guard !p.content.isTerminal else { continue }
                guard let next = s.root.mapLeaf(p.id, { _ in nil }) else { return nil }
                s.root = next
            }
            if !s.root.panes.contains(where: { $0.id == s.focused }) { s.focused = s.root.panes[0].id }
            return s
        }
    }

    private static var file: URL { URL(fileURLWithPath: Launch.stateDir() + "/layout.json") }

    /// 戻せるワークスペース(片付け中のシェルだけのものは除く)
    private static func restorable(_ saved: Saved) -> [WorkspaceLayout] {
        let closing = Set(Launch.Closing.all())
        return saved.spaces.filter { s in
            s.root.panes.contains { if case .shell(let k) = $0.content { !closing.contains(k) } else { true } }
        }
    }

    private static func load() -> Saved? {
        guard let data = try? Data(contentsOf: file) else { return nil }
        guard var saved = try? JSONDecoder().decode(Saved.self, from: data) else { return nil }
        if let all = saved.all?.spaces { saved.spaces = all }
        return saved
    }

    private var pendingSave: DispatchWorkItem?

    /// 書き出しは、変わり終えてから一度だけ(線を引いているあいだに何度も書かないように)
    private func save() {
        pendingSave?.cancel()
        let work = DispatchWorkItem { [weak self] in self?.write() }
        pendingSave = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5, execute: work)
    }

    /// すぐに書き出す(アプリを終えるとき)
    func flush() {
        pendingSave?.cancel()
        write()
    }

    private func write() {
        pendingSave = nil
        let others = allPanes.contains { !$0.pane.content.isTerminal }
        let saved = Saved(spaces: Self.terminalsOnly(spaces), current: current, detached: detached,
                          all: others ? Lenient(spaces) : nil)
        guard let data = try? JSONEncoder().encode(saved) else { return }
        try? Launch.privateDir(Self.file.deletingLastPathComponent().path)
        try? data.write(to: Self.file, options: .atomic)
    }
}

/// ペインごとの中身の NSView(ターミナルか、ビューワー)。並べ方が変わって SwiftUI が view を作り直しても、ワークスペースを切り替えても、
/// ターミナル(と持ち手へのつなぎ)は作り直さずに載せ替える
@MainActor
final class TerminalStore {
    static let shared = TerminalStore()
    /// キーの受け手を取ったときの Workspace.focusMoves。器ごとでなく1つにまとめて持つ(並べ方が変わって器が
    /// 作り直されただけで、人が動かしていないのに受け手を奪わないように)
    var focusHandled = -1
    private var views: [UUID: NSView] = [:]

    func view(for pane: Pane) -> NSView {
        if let v = views[pane.id] { return v }
        let id = pane.id
        let v: NSView = switch pane.content {
        case .viewer(let place): viewer(id, place)
        case .ask(let ask): AskPaneView(ask: ask, pane: id)
        case .shell, .session: terminal(for: pane)
        }
        views[pane.id] = v
        return v
    }

    /// もう作ってあるもの(無ければ作らない)
    func existing(_ pane: UUID) -> NSView? { views[pane] }

    private func viewer(_ id: UUID, _ place: ViewerPlace) -> ViewerView {
        let v = ViewerView(place: place)
        v.onChange = { Workspace.shared.noteViewer(pane: id, $0) }
        v.onFocus = { Workspace.shared.noteFocus(pane: id) }
        return v
    }

    /// そのペインのビューワー(ビューワーでなければ nil)
    func viewer(in pane: Pane) -> ViewerView? { view(for: pane) as? ViewerView }

    private func terminal(for pane: Pane) -> TerminalNSView {
        let v = TerminalNSView(command: Launch.command(for: pane.content),
                               workingDirectory: Launch.surfaceDir())
        // シェルは、持ち手の中で終わったと確かめられたら、すぐペインごと閉じる(Ctrl+D で一度に閉じる)。
        // 持ち手とやりとりできないとき(止まった、つなげない)は、案内を読めるよう、キーを待つ。
        // セッションは、終わったあとの出力を読めるよう、キーを待つ
        v.isAgent = { Quote.agent(in: pane) != nil }
        if case .shell(let key) = pane.content {
            v.onChildExited = { [weak v] ms in
                // 立ててすぐ(1 秒より前に)終わったもの(シェルを立てられなかった、など)は、案内を読めるよう閉じない
                // (ID のファイルに残った前のシェルの終わりを、取り違えないように)。ただし Ctrl+D が押されていれば、
                // 人が閉じたので閉じる(終了コードは届かないので、Ctrl+D で見分ける)
                let eof = v?.sentEOF == true
                guard ms >= 1000 || eof else { return }
                // 持ち手が終わりをまだ記録していないことがあるので、Ctrl+D で閉じたときは、間を延ばしながら
                // 4 回まで確かめ直す(0.25・0.5・1・2 秒)
                func check(_ retries: [Double]) {
                    Launch.shellEnded(key) { ended in
                        if ended {
                            Workspace.shared.close(pane: pane.id)
                        } else if eof, let wait = retries.first {
                            DispatchQueue.main.asyncAfter(deadline: .now() + wait) { check(Array(retries.dropFirst())) }
                        }
                    }
                }
                check([0.25, 0.5, 1, 2])
            }
        }
        let id = pane.id
        // 中のプログラムが終わったあとのキーでは、そのペインを閉じる
        v.onClose = { if !AnswerState.shared.ended(id) { Workspace.shared.close(pane: id) } }
        v.onOpenFile = { Workspace.shared.openLink($0, from: id) }
        v.onFocus = { Workspace.shared.noteFocus(pane: id) }
        return v
    }

    func drop(_ pane: UUID) {
        containers.removeValue(forKey: pane)
        PaneSnapshots.shared.drop(pane)
        guard let v = views.removeValue(forKey: pane) else { return }
        // ⌘W のように、そのターミナル自身がキーを扱っている最中に呼ばれることがあるので、手放すのは次の回にする
        DispatchQueue.main.async {
            v.removeFromSuperview()
            (v as? ViewerView)?.close()
        }
    }

    /// ペインごとの器(弱く持つ)。並べ方が変わる途中は、古い器と新しい器が両方ある
    private var containers: [UUID: NSHashTable<TerminalContainer>] = [:]

    func register(_ c: TerminalContainer, pane: UUID) {
        // 辞書の既定値の添字は、参照の型では書き戻されないので、先に入れてから足す
        let set = containers[pane] ?? .weakObjects()
        set.add(c)
        containers[pane] = set
    }

    /// 重ねた画面が借りていたターミナルを、すぐに元のペインに戻す(このあとワークスペースの一覧が、ペインの絵を撮ることがある)
    func giveBack() {
        for (id, set) in containers {
            let all = set.allObjects, fronts = all.filter(\.front)
            guard !fronts.isEmpty else { continue }
            fronts.forEach { $0.front = false }
            guard let v = views[id], fronts.contains(where: { $0 === v.superview }),
                  let home = all.last(where: { c in c.window != nil && !fronts.contains { $0 === c } }) else { continue }
            home.adopt(v)
        }
    }

    /// ターミナルを、窓に載っている器に載せる(SwiftUI は古い器を更新してから外すことがあり、そのままだと
    /// ターミナルが古い器ごと窓から外れて、描かれなくなる)
    func place(_ pane: UUID) {
        guard let v = views[pane] else { return }
        let all = containers[pane]?.allObjects.filter { $0.window != nil } ?? [], now = v.superview as? TerminalContainer
        // 重ねた画面が借りているあいだは、そちらに載せる(閉じて器が窓から外れたら、元のペインに戻る)
        if let front = all.last(where: \.front) {
            if now !== front { front.adopt(v) }
            return
        }
        if now?.window != nil { return }
        all.last?.adopt(v)
    }
}

// MARK: - 描く

struct PaneNodeView: View {
    let node: PaneNode
    @ObservedObject var model: SessionsModel
    /// この区画が面している、窓の縁(窓の角に面したペインの角を、窓と同心に丸めるため)
    var edges = PaneEdges.all

    var body: some View {
        switch node {
        case .leaf(let p):
            PaneView(pane: p, model: model, edges: edges)
        case .split(let id, let axis, let ratio, let a, let b):
            let (ea, eb) = edges.split(axis)
            SplitView(id: id, axis: axis, ratio: ratio,
                      first: AnyView(PaneNodeView(node: a, model: model, edges: ea)),
                      second: AnyView(PaneNodeView(node: b, model: model, edges: eb)))
        }
    }
}

/// 区画が面している、窓の縁
struct PaneEdges: Equatable {
    var leading: Bool
    var trailing: Bool
    var bottom: Bool

    static let all = PaneEdges(leading: true, trailing: true, bottom: true)

    /// 分けたときの、前と後ろの区画の縁
    func split(_ axis: SplitAxis) -> (PaneEdges, PaneEdges) {
        switch axis {
        case .horizontal:
            (PaneEdges(leading: leading, trailing: false, bottom: bottom),
             PaneEdges(leading: false, trailing: trailing, bottom: bottom))
        case .vertical:
            (PaneEdges(leading: leading, trailing: trailing, bottom: false),
             PaneEdges(leading: leading, trailing: trailing, bottom: bottom))
        }
    }
}

/// 2つに分けて並べ、間の線を引いて比率を変える
struct SplitView: View {
    let id: UUID
    let axis: SplitAxis
    let ratio: Double
    let first: AnyView
    let second: AnyView
    /// ペインの間のすき間(Rex のように、ペインを枠で囲んで離して並べる)
    private let line: CGFloat = PaneFrame.gap
    /// カーソルを積んでいるか(線が消えたときに戻すため)
    @State private var pushed = false

    var body: some View {
        GeometryReader { g in
            let total = axis == .horizontal ? g.size.width : g.size.height
            let a = max(0, (total - line) * ratio)
            let b = max(0, total - line - a)
            let layout = axis == .horizontal ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
            layout {
                first.frame(width: axis == .horizontal ? a : nil, height: axis == .vertical ? a : nil)
                Color.clear
                    .frame(width: axis == .horizontal ? line : nil, height: axis == .vertical ? line : nil)
                    // つかめる幅は、線より広くとる
                    .overlay(
                        Color.clear.contentShape(Rectangle())
                            .frame(width: axis == .horizontal ? 8 : nil, height: axis == .vertical ? 8 : nil)
                            .onHover { inside in
                                if inside, !pushed {
                                    (axis == .horizontal ? NSCursor.resizeLeftRight : NSCursor.resizeUpDown).push()
                                    pushed = true
                                } else if !inside, pushed {
                                    NSCursor.pop()
                                    pushed = false
                                }
                            }
                            // 指したまま線が消えた(ペインを閉じた、切り替えた)ときも戻す
                            .onDisappear {
                                if pushed {
                                    NSCursor.pop()
                                    pushed = false
                                }
                            }
                            .gesture(DragGesture(coordinateSpace: .named(id)).onChanged { v in
                                let pos = axis == .horizontal ? v.location.x : v.location.y
                                Workspace.shared.setRatio(id, Double(pos / max(total - line, 1)))
                            })
                    )
                second.frame(width: axis == .horizontal ? b : nil, height: axis == .vertical ? b : nil)
            }
            .coordinateSpace(name: id)
        }
    }
}

/// ペイン1枚:中身だけ(見出しは出さない)
struct PaneView: View {
    let pane: Pane
    @ObservedObject var model: SessionsModel
    let edges: PaneEdges
    @ObservedObject private var ws = Workspace.shared

    var body: some View {
        let isFocused = ws.focused == pane.id, shape = PaneFrame.shape(edges)
        VStack(spacing: 0) {
            switch pane.content {
            case .shell:
                TerminalHost(pane: pane, wantsFocus: isFocused, focusMoves: ws.focusMoves)
                    .padding(PaneFrame.inset)
                    .background(Color(nsColor: GhosttyRuntime.shared.background))
            case .viewer, .ask:
                TerminalHost(pane: pane, wantsFocus: isFocused, focusMoves: ws.focusMoves)
            case .session(let id):
                NoticeBanner(session: id, model: model).id(id)
                if model.attached.contains(id) {
                    TerminalHost(pane: pane, wantsFocus: isFocused, focusMoves: ws.focusMoves)
                        .padding(PaneFrame.inset)
                        .background(Color(nsColor: GhosttyRuntime.shared.background))
                } else {
                    // 動いていないセッションにはつながない(知らせだけ見せる)
                    let s = model.sessions.first { $0.id == id }
                    VStack(spacing: 6) {
                        // 一覧に載るまでは、つながずに待つ(立てた直後に終わったものに、つないでしまわないように)
                        Text(s == nil ? "\(model.fullName(of: id)) が立つのを待っている" : "\(model.fullName(of: id)) は動いていない(\(s?.state ?? "-"))").font(.headline)
                            .help(id)
                        Text(s == nil
                            ? "一覧に現れなければ、もう無いセッション。⌘W でペインを閉じる"
                            : "済んでいない通知は上に出る。止めたものは、右クリックで一覧から外せる")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    // ターミナルの無いペインにも、キーの受け手を置く(手前に移ったのに、前のターミナルに
                    // キーが届き続けないように)
                    .background(FocusSink(wantsFocus: isFocused, focusMoves: ws.focusMoves))
                    .contentShape(Rectangle())
                    .onTapGesture { ws.focus(space: ws.current, pane: pane.id) }
                }
            }
        }
        // 見出しは出さない。ペインは角の丸い枠で囲む。ペインが2枚以上あるときは、手前のペインを枠の色で示す
        .clipShape(shape)
        .overlay {
            shape
                .strokeBorder(PaneFrame.border(isFocused && ws.panes.count > 1), lineWidth: 1)
                .allowsHitTesting(false)
        }
    }
}

/// ペインの中身(ターミナルか、ビューワー)を載せる。中身そのものは TerminalStore が持ち、ここは載せ替えるだけ
struct TerminalHost: NSViewRepresentable {
    let pane: Pane
    let wantsFocus: Bool
    let focusMoves: Int
    /// 重ねた画面(答えるモード)が借りて出しているか
    var front = false

    func makeNSView(context: Context) -> TerminalContainer {
        let c = TerminalContainer()
        c.front = front
        return c
    }

    func updateNSView(_ c: TerminalContainer, context: Context) {
        // 載せ替え(show → adopt)の中でも受け手を取るかを確かめるので、手前かどうかを先に入れる
        c.wantsFocus = wantsFocus
        c.focusMoves = focusMoves
        // 重ねた画面が消えていくあいだの描き直しでは、ターミナルにもキーにも触らない
        if front, !AnswerState.shared.isOpen { return }
        // 閉じていく途中で開き直すと、同じ器が使い回されることがある
        c.front = front
        c.show(TerminalStore.shared.view(for: pane), pane: pane.id)
        c.focusIfAsked()
    }
}

/// ペインの枠の形
enum PaneFrame {
    /// 角の丸み(窓の角に面していない角)
    static let radius: CGFloat = 8
    /// ペインの間と、窓の縁のすき間
    static let gap: CGFloat = 6
    /// 枠の内側の余白(ターミナルと同じ色で埋める)。窓の角に面した大きな丸みでも、いちばん下の行の字が欠けないように
    static let inset: CGFloat = 4
    /// 窓の角の丸み(macOS 26 のツールバー付きの窓。撮った窓の角の曲がりの長さから見積もった値。窓の角に面した
    /// ペインの角は、これからすき間を引いた丸みにする)
    static let windowRadius: CGFloat = 28

    /// 枠の形。窓の下の角に面した角は、窓の角と同心に丸める(一覧の絵も同じ形にする)
    static func shape(_ edges: PaneEdges) -> UnevenRoundedRectangle {
        let r = radius, outer = windowRadius - gap
        return UnevenRoundedRectangle(
            topLeadingRadius: r,
            bottomLeadingRadius: edges.bottom && edges.leading ? outer : r,
            bottomTrailingRadius: edges.bottom && edges.trailing ? outer : r,
            topTrailingRadius: r,
            style: .continuous)
    }

    /// 枠の色。ペインが2枚以上あるときの、手前のペインは色を変える
    static func border(_ focused: Bool) -> Color {
        focused ? Color.accentColor.opacity(0.7) : Color(nsColor: .separatorColor)
    }
}

final class TerminalContainer: NSView {
    private(set) var terminal: NSView?

    var wantsFocus = false
    var focusMoves = 0
    /// 重ねた画面の器(同じペインの器の中で、先に載せる)
    var front = false

    private var pane: UUID?

    func show(_ v: NSView, pane id: UUID) {
        if pane != id {
            pane = id
            TerminalStore.shared.register(self, pane: id)
        }
        terminal = v
        TerminalStore.shared.place(id)
    }

    /// ターミナルを自分に載せる
    func adopt(_ v: NSView) {
        subviews.filter { $0 !== v && !($0 is SearchBarHost && v.superview === self) }.forEach { $0.removeFromSuperview() }
        v.frame = bounds
        v.autoresizingMask = [.width, .height]
        if v.superview !== self { addSubview(v) }
        terminal = v
        // 載せ替えたあとにも、受け手を取るかを確かめる(分割が1枚にまとまると、残ったペインの器は作り直され、
        // ターミナルは古い器が窓から外れたときに載せ替わる。そのとき、ほかに受け手を取りに行くものが無い。
        // 載せ替えで前の受け手が窓から外れ、受け手が窓そのものになったときも取り戻す)
        focusIfAsked(afterAdopt: true)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        // 窓に載ったとき・外れたときに、ターミナルを窓に載っている器へ載せ直す
        if let pane { TerminalStore.shared.place(pane) }
        focusIfAsked()
    }

    /// 重ねた画面の中で、人がターミナルに移ったあとなら、キーの受け手を取る
    private func focusInFront() {
        let state = AnswerState.shared
        guard state.isOpen, state.moved != focusMoves, window != nil, terminal?.superview === self else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self, state.isOpen, state.moved != state.moves, let window, let terminal, terminal.superview === self else { return }
            state.moved = state.moves
            window.makeFirstResponder(terminal)
        }
    }

    /// 手前のペインで、人の操作で手前が変わったあとなら、キーの受け手を取る
    func focusIfAsked(afterAdopt: Bool = false) {
        if front { return focusInFront() }
        let store = TerminalStore.shared
        // 切り替えの画面が開いているあいだは取らない(あとからつながったターミナルが、検索欄からキーを奪わないように。
        // 閉じるときに手前のペインへ受け手を戻す)
        guard wantsFocus, !SwitcherState.takesKeys, let window, let terminal, terminal.superview === self else { return }
        // 人の操作で手前が変わったあとか、このペインがターミナルの無いあいだに受け手を持っていた(あとから
        // ターミナルが出た)とき
        // 載せ替えたときに限り、受け手が窓そのものになった(前の受け手が窓から外れた)ときも取り戻す(ふだんの描き直しで、
        // 人がよそへ移した受け手を取り返さないように)
        guard store.focusHandled != focusMoves || window.firstResponder is FocusSink.SinkView
            || (afterAdopt && window.firstResponder === window) else { return }
        store.focusHandled = focusMoves
        // 並べ方が変わる途中は、この器が捨てられて、中身が新しい器に移っていることがあるので、器でなく中身とペインで見る
        let pane = pane
        DispatchQueue.main.async {
            // 待つあいだに、手前がほかのペインに移った(受け手を奪い返すと、手前まで戻ってしまう)
            guard Workspace.shared.focused == pane, !SwitcherState.takesKeys else { return }
            // 器の間を移っている途中なら、次に窓に載ったときに取り直す
            guard let window = terminal.window else {
                store.focusHandled = -1
                return
            }
            if let t = terminal as? TerminalNSView { return t.takeKeys() }
            window.makeFirstResponder((terminal as? ViewerView)?.focusTarget ?? terminal)
        }
    }
}

/// キーの受け手だけを務める view(何も描かない。キーは扱わず、次の受け手に回す)
struct FocusSink: NSViewRepresentable {
    let wantsFocus: Bool
    let focusMoves: Int

    func makeNSView(context: Context) -> SinkView { SinkView() }

    func updateNSView(_ v: SinkView, context: Context) {
        let store = TerminalStore.shared
        guard wantsFocus, !SwitcherState.takesKeys, store.focusHandled != focusMoves else { return }
        store.focusHandled = focusMoves
        DispatchQueue.main.async {
            guard !SwitcherState.takesKeys else { return }
            // 待つあいだにターミナルへ替わっていたら、そちらに取り直させる(どこにも受け手が無いままにならないように)
            guard let window = v.window else { return Workspace.shared.refocus() }
            window.makeFirstResponder(v)
        }
    }

    final class SinkView: NSView {
        override var acceptsFirstResponder: Bool { true }
    }
}

#if DEBUG
/// 試しの手順(GARENNE_SELFTEST=1 のときだけ、デバッグのビルドで動く)。分けて、新しいシェルを終わらせて閉じ、
/// 残ったターミナルが描かれるかを、窓の番号で撮って確かめる
@MainActor
enum SelfTest {
    nonisolated static func log(_ s: String) {
        if hold(s) { return }
        FileHandle.standardError.write((s + "\n").data(using: .utf8)!)
    }

    private static var awake: NSObjectProtocol?

    static func run() {
        let mode = ProcessInfo.processInfo.environment["GARENNE_SELFTEST"]
        if mode != nil {
            log("SELFTEST 画面収録の許可=\(CGPreflightScreenCaptureAccess()) 前に出す=\(!isQuiet)")
            shootOnSignal()
            // 隠れたまま十数秒たつと、macOS がアプリを遅く動かし(App Nap)、測った時間も手順の間合いも狂うので、断る
            awake = ProcessInfo.processInfo.beginActivity(options: [.userInitiatedAllowingIdleSystemSleep, .latencyCritical], reason: "selftest")
        }
        // window:立てたままにする(開き直したときの様子などを、合図で撮るため)
        if mode == "window" {
            DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
                MainActor.assumeIsolated {
                    log("SELFTEST window \(NSApp.windows.first { $0.isVisible }?.windowNumber ?? -1)")
                }
            }
        }
        if mode == "switcher" {
            switcher()
            return
        }
        if mode == "palette" {
            PaletteTest.run()
            return
        }
        if mode == "shortcuts" {
            SheetTest.run()
            return
        }
        if mode == "views" {
            PaletteTest.views()
            return
        }
        if mode == "pause" {
            PauseTest.run()
            return
        }
        if mode == "detach" {
            detach()
            return
        }
        if mode == "asks" {
            asks()
            return
        }
        if mode == "pictures" {
            PicturesTest.run()
            return
        }
        if mode == "phone" {
            Task { await phone() }
            return
        }
        if mode == "notify" {
            Notifier.shared.selfTest()
            return
        }
        if mode == "desk" {
            Task { await desk() }
            return
        }
        if mode == "slides" {
            Task { await slides() }
            return
        }
        if mode == "slides-answer" {
            Task { await slidesAnswer() }
            return
        }
        if mode == "monitor" {
            Task { await monitor() }
            return
        }
        if mode == "kanban-speed" || mode == "kanban-loop" {
            Task { await kanbanSpeed(loop: mode == "kanban-loop") }
            return
        }
        if mode == "kanban" {
            Task { await kanban() }
            return
        }
        if mode == "answer" {
            Task { await answer() }
            return
        }
        if mode == "skills" {
            Task { await skills() }
            return
        }
        if mode == "phone-operate" {
            Task { await phoneOperate() }
            return
        }
        if mode == "answer-list" {
            Task { await answerList() }
            return
        }
        if mode == "answer-out" {
            Task { await answerOut() }
            return
        }
        if mode == "status" {
            statusBar()
            return
        }
        if mode == "prompt" {
            Task { await prompt() }
            return
        }
        if mode == "handed" {
            Task { await handed() }
            return
        }
        if mode == "quote" {
            Task { await quote() }
            return
        }
        if mode == "zoomback" {
            Task { await zoomBack() }
            return
        }
        if mode == "zoom" {
            zoom()
            return
        }
        if mode == "tiles" {
            tiles()
            return
        }
        if mode == "flow" {
            flow()
            return
        }
        if mode == "viewer" {
            viewer()
            return
        }
        if mode == "image" {
            Task { await image() }
            return
        }
        if mode == "links" {
            links()
            return
        }
        if mode == "search" {
            Task { await SearchTest.run() }
            return
        }
        if mode == "keys" {
            keys()
            return
        }
        guard mode == "1" else {
            if let mode, mode != "window" { log("SELFTEST BAD 知らない試し: \(mode)") }
            return
        }
        let ws = Workspace.shared
        func type(_ s: String) {
            guard let p = ws.focusedPane, let surface = (TerminalStore.shared.view(for: p) as? TerminalNSView)?.surface else { return }
            s.withCString { ghostty_surface_text(surface, $0, UInt(strlen($0))) }
        }
        /// 手前のシェルを終わらせる(Ctrl+D の代わり。試しは SHELL=/bin/sh で流すので、貼った exit がそのまま動く)
        func ctrlD() {
            log("SELFTEST exit")
            type("exit\n")
        }
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            DispatchQueue.main.asyncAfter(deadline: .now() + t) { MainActor.assumeIsolated { f() } }
        }
        /// キーの受け手が、手前のペインのターミナルか
        func responder() -> String {
            let r = NSApp.windows.first { $0.isVisible }?.firstResponder
            let mine = ws.focusedPane.map { TerminalStore.shared.view(for: $0) === r } ?? false
            return "responder=\(r.map { String(describing: Swift.type(of: $0)) } ?? "-") focused-terminal=\(mine)"
        }
        step(3) {
            log("SELFTEST window \(NSApp.windows.first { $0.isVisible }?.windowNumber ?? -1)")
            type("echo LEFT-ALIVE")
            ws.split(.horizontal)
        }
        step(6) {
            log("SELFTEST split \(ws.panes.count)")
            ctrlD()
        }
        step(8) {
            log("SELFTEST closed \(ws.panes.map(\.content)) \(responder())")
            ws.newSpace()
            ws.split(.vertical)
            log("SELFTEST space2 spaces=\(ws.spaces.count) panes=\(ws.panes.count)")
        }
        step(11) {
            ctrlD()
        }
        step(13) {
            log("SELFTEST space2-one spaces=\(ws.spaces.count) panes=\(ws.panes.count) \(responder())")
            ctrlD()
        }
        step(15) {
            log("SELFTEST space2-gone spaces=\(ws.spaces.count) current=\(ws.space.name) panes=\(ws.panes.map(\.content)) \(responder())")
            type(" BACK-IN-1")
        }
    }
}
extension SelfTest {
    /// デタッチの試し(GARENNE_SELFTEST=detach)。もうデタッチしたものがあれば(立ち上げ直したあと)、戻して中身が
    /// 残っているかを見る。無ければ、変数に印を入れてからデタッチする
    static func detach() {
        let ws = Workspace.shared
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            DispatchQueue.main.asyncAfter(deadline: .now() + t) { MainActor.assumeIsolated { f() } }
        }
        func type(_ s: String) {
            guard let p = ws.focusedPane, let surface = (TerminalStore.shared.view(for: p) as? TerminalNSView)?.surface else { return }
            s.withCString { ghostty_surface_text(surface, $0, UInt(strlen($0))) }
        }
        func report(_ what: String) {
            log("SELFTEST \(what) panes=\(ws.panes.map(\.content)) detached=\(ws.detached) "
                + "pty=\(ws.detached.map { Launch.shellPty($0) ?? "-" })")
        }
        let out = Launch.stateDir() + "/selftest"
        if let key = ws.detached.first {
            // 持ち手に確かめられないときは、覚えたままにする
            step(1.5) {
                let pty = ProcessInfo.processInfo.environment["GARENNE_PTY"] ?? ""
                setenv("GARENNE_PTY", "/usr/bin/false", 1)
                ws.attach(key)
                step(0.7) { report("unknown"); setenv("GARENNE_PTY", pty, 1) }
            }
            step(3) { report("restarted"); ws.attach(key) }
            step(6) { report("attached"); type("echo \"mark=$MARK\" > '\(out)'\n") }
            step(8) {
                log("SELFTEST kept \((try? String(contentsOfFile: out, encoding: .utf8)) ?? "-")")
                ws.closeFocused()
            }
            step(9) { ws.stopDetached(key); report("stopped") }
            step(14) { log("SELFTEST done") }
        } else {
            step(3) { type("MARK=still-here\n") }
            step(5) { ws.closeFocused(); report("detached") }
            step(8) { ws.pruneDetached() }
            // 立ち上がる前のシェルは、デタッチしても残らない
            step(9) { ws.split(.horizontal); ws.closeFocused(); report("too-early") }
            // デタッチしたあとに終わったシェルは、選んでも戻らず、一覧から外れる
            step(9.5) { ws.split(.horizontal) }
            step(12) { type("sleep 3; exit\n") }
            step(13) { ws.closeFocused(); report("will-end") }
            step(17) { if let k = ws.detached.last { ws.attach(k) } }
            step(18) { report("ended"); log("SELFTEST done") }
        }
    }

    /// ワークスペースの一覧の試し(GARENNE_SELFTEST=tiles)。中身の違うワークスペースを作り、一覧を開いてキーで選び、窓を
    /// GARENNE_SELFTEST_SHOTS に撮る。セッションとタスクは、画面の写しにだけ入れた見本
    static func tiles() {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let model = SessionsModel.shared, ws = Workspace.shared, st = OverviewState.shared
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            // asyncAfter は、長い待ちを1割までずらすことがあり、手順どうしが固まるので使わない
            Timer.scheduledTimer(withTimeInterval: t, repeats: false) { _ in MainActor.assumeIsolated { f() } }.tolerance = 0
        }
        func window() -> NSWindow? { NSApp.windows.first(where: \.isVisible) }
        func shot(_ name: String) {
            guard let w = window() else { return log("SELFTEST BAD shot \(name) 窓が出ていない") }
            log("SELFTEST \(name) open=\(st.isOpen) selected=\(ws.spaces.first { $0.id == st.selected }?.name ?? "新") space=\(ws.space.name) spaces=\(ws.spaces.count) "
                + "responder=\(w.firstResponder.map { "\(Swift.type(of: $0))" } ?? "-")")
            SelfTest.shoot(w, "\(shots)/\(name).png")
        }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            guard let w = window() else { return }
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                if let e = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                            context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) {
                    if type == .keyDown, flags.contains(.command), w.performKeyEquivalent(with: e) || NSApp.mainMenu?.performKeyEquivalent(with: e) == true { continue }
                    w.sendEvent(e)
                }
            }
        }
        func type(_ s: String) {
            guard let p = ws.focusedPane, let surface = (TerminalStore.shared.view(for: p) as? TerminalNSView)?.surface else { return }
            s.withCString { ghostty_surface_text(surface, $0, UInt(strlen($0))) }
        }
        let names = ["実装", "テスト", "実機チェック", "レビュー", "PR を出す", "関門", "マージ"]
        func flow(_ now: Int, _ state: FlowState) -> FlowView {
            FlowView(name: "change", state: state, step: "s\(now)", steps: names.enumerated().map { i, n in
                StepView(id: "s\(i)", name: n, state: i == now ? .current : i > now ? .later : .passed)
            }, visit: 1)
        }
        step(2.5) {
            SelfTest.front()
            window()?.setFrame(NSRect(x: 60, y: 120, width: 1200, height: 720), display: true)
            model.sessions = ["work", "ask"].map {
                SessionView(activity: $0 == "work" ? AgentStatus(state: "working") : nil, agent: .claude, cwd: "/", id: "claude-\($0)", pty: "-", ptySock: "-",
                            role: .lead, startedMs: 0, state: "running")
            }
            model.tasks = [TaskView(flow: flow(2, .command), id: "t-work", lead: "claude-work", prs: nil, sessions: ["claude-work"], title: "ファイルのビューワー"),
                           TaskView(flow: flow(3, .asking), id: "t-ask", lead: "claude-ask", prs: nil, sessions: ["claude-ask"], title: "答え待ちの画面を直す")]
            model.asks = [Ask(choices: [], human: true, id: "q-1", question: "上限に達した", task: "t-ask", title: "答え待ちの画面を直す")]
            type("ls -la /usr/share | head -30\n")
            key("o", 31, .command)
        }
        step(4) { ws.newSpace(); ws.rename(ws.current, "タスクリードの作業") }
        step(5) { ws.open(.session("claude-work")) }
        step(6) { ws.newSpace(); ws.open(.session("claude-ask")) }
        step(7) { ws.newSpace(); ws.split(.vertical) }
        // 一度も絵の撮れていないワークスペース
        step(8) { ws.spaces[2].root.panes.forEach { PaneSnapshots.shared.drop($0.id) } }
        step(8.5) {
            let t0 = Date()
            key("e", 14, [.command, .shift])
            log("SELFTEST opened in \(Int(Date().timeIntervalSince(t0) * 1000))ms")
        }
        step(9.5) { shot("1-open"); key("\u{F702}", 123) }
        step(10) { shot("2-left"); key("\r", 36) }
        step(11) { shot("3-picked") }
        // 撮り終わってから次の鍵を送る
        step(11.5) { key("e", 14, [.command, .shift]) }
        step(12) { key("1", 18) }
        step(12.7) { shot("4-number") }
        step(13.2) { key("e", 14, [.command, .shift]) }
        step(13.5) { key("\u{1b}", 53) }
        step(14) { shot("5-escaped") }
        step(14.4) { window()?.setFrame(NSRect(x: 60, y: 120, width: 460, height: 460), display: true) }
        step(14.8) { key("e", 14, [.command, .shift]) }
        step(15.5) { shot("6-narrow"); key("\u{F702}", 123) }
        step(16) { key("\r", 36) }
        step(17) { shot("7-new"); key("e", 14, [.command, .shift]) }
        // 開いたままの ⌘W は、一覧だけを閉じる。余白のクリックでも閉じる。開いているあいだに裏のワークスペースが閉じても、選びはずれない
        step(17.5) { key("w", 13, .command); log("SELFTEST cmd-w open=\(st.isOpen) panes=\(ws.panes.count) spaces=\(ws.spaces.count)") }
        step(18) { key("e", 14, [.command, .shift]) }
        func click(_ x: CGFloat, _ y: CGFloat) {
            guard let w = window() else { return }
            // 裏で流しているとアプリが手前に無く、最初のクリックは窓を手前にするだけで終わる。人の画面の前面を奪わずに試すため、
            // 押す先の view に、最初のクリックも受けさせる
            if let hit = w.contentView?.superview?.hitTest(NSPoint(x: x, y: y)) {
                let yes: @convention(block) (AnyObject, NSEvent?) -> Bool = { _, _ in true }
                class_replaceMethod(Swift.type(of: hit), #selector(NSView.acceptsFirstMouse(for:)), imp_implementationWithBlock(yes), "B@:@")
            }
            func mouse(_ type: NSEvent.EventType) -> NSEvent? {
                NSEvent.mouseEvent(with: type, location: NSPoint(x: x, y: y), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                   windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)
            }
            // 押すほうは、離すのを中で待つことがあり、そのあいだタイマーは動かない。離すほうを先に列に積む
            guard let down = mouse(.leftMouseDown), let up = mouse(.leftMouseUp) else { return }
            NSApp.postEvent(up, atStart: false)
            w.sendEvent(down)
        }
        // 2列のタイルの間(余白)と、左のタイル
        step(18.4) { click(230, 200) }
        step(18.7) { log("SELFTEST margin-click open=\(st.isOpen)"); st.open() }
        step(19) { click(120, 200) }
        step(19.2) { log("SELFTEST tile-click open=\(st.isOpen) space=\(ws.space.name)"); st.open() }
        step(19.6) {
            st.selected = ws.spaces[3].id
            let want = ws.spaces[3].name
            ws.closeSpace(ws.spaces[1].id)
            key("\r", 36)
            log("SELFTEST closed-behind want=\(want) got=\(ws.space.name) open=\(st.isOpen)")
        }
        step(20) { log("SELFTEST done") }
    }

    /// 工程の並びの試し(GARENNE_SELFTEST=flow)。見本のタスクを画面の写しにだけ入れ(本体には作らない)、手前のペインを1つずつ
    /// 替えて、広い窓と狭い窓を GARENNE_SELFTEST_SHOTS に撮る。終わりに ⌘P の一覧も撮る
    static func flow() {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let model = SessionsModel.shared, ws = Workspace.shared
        let all = [("implement", "実装"), ("checks", "テスト"), ("verify", "実機チェック"), ("second-eye", "別の目のレビュー"),
                   ("review", "レビュー"), ("open-pr", "PR を出す"), ("gate", "関門"), ("merge", "マージ")]
        func flow(_ now: Int, _ state: FlowState, visit: UInt32 = 1, marks: [Int: StepState] = [:]) -> FlowView {
            FlowView(name: "change", state: state, step: all[now].0, steps: all.enumerated().map { i, s in
                StepView(id: s.0, name: s.1, state: i == now ? .current : i > now ? .later : marks[i] ?? .passed)
            }, visit: visit)
        }
        let samples: [(String, String, FlowView?, PrsView?)] = [
            ("middle", "ファイルのビューワー", flow(3, .command), nil),
            ("again", "レビューの段に、動かして確かめた結果と証拠を渡す", flow(0, .agent, visit: 2), nil),
            ("asking", "答え待ちの画面を直す", flow(4, .asking, visit: 3), nil),
            ("skipped", "依存の更新", flow(6, .command, marks: [2: .skipped, 4: .waived]), nil),
            ("prs", "段 3 の残りを片付ける", nil, PrsView(merged: 3, open: ["レビューの段に証拠を渡す", "手順を書く"], total: 7)),
            ("prs-asking", "とても長い題の付いた、ワークフローを使わないタスク", nil, PrsView(merged: 3, open: [], total: 7)),
        ]
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            // asyncAfter は、長い待ちを1割までずらすことがあり、手順どうしが固まるので使わない
            Timer.scheduledTimer(withTimeInterval: t, repeats: false) { _ in MainActor.assumeIsolated { f() } }.tolerance = 0
        }
        func shot(_ name: String) {
            SelfTest.shoot(NSApp.windows.first(where: \.isVisible), "\(shots)/\(name).png")
            log("SELFTEST shot \(name) \(NSApp.windows.first(where: \.isVisible)?.frame.size ?? .zero)")
        }
        func size(_ width: CGFloat) {
            guard let w = NSApp.windows.first(where: \.isVisible) else { return }
            w.setFrame(NSRect(x: 60, y: 120, width: width, height: 460), display: true)
        }
        step(3) {
            model.sessions = samples.map {
                SessionView(agent: .claude, cwd: "/", id: "claude-\($0.0)", pty: "-", ptySock: "-", role: .lead, startedMs: 0, state: "running")
            }
            // タスクの外に、同じ役・同じエージェントのもの(フォルダが違うもの・同じもの)と、役の無いもの
            model.sessions += [("/work/garenne", 0), ("/work/lievre", 0), ("/work/lievre", 3_600_000)].enumerated().map { i, s in
                SessionView(agent: .codex, cwd: s.0, id: "codex-out\(i)", pty: "-", ptySock: "-", role: .implement, startedMs: UInt64(s.1), state: "running")
            } + [SessionView(agent: .claude, cwd: "/work", id: "claude-desk", pty: "-", ptySock: "-", role: .desk, startedMs: 0, state: "running"),
                 SessionView(agent: .claude, cwd: "/work", id: "claude-none", pty: "-", ptySock: "-", startedMs: 0, state: "gone")]
            model.tasks = samples.map {
                TaskView(flow: $0.2, id: "t-\($0.0)", lead: "claude-\($0.0)", prs: $0.3, sessions: ["claude-\($0.0)"], title: $0.1)
            }
            model.tasks[0].sessions.append("codex-out2")
            for s in model.sessions { log("SELFTEST name \(s.id) = \(model.name(of: s.id))") }
            log("SELFTEST name \(["codex-zzz", "human", "garenne:task", "impl-a"].map { model.name(of: $0) })")
            model.asks = samples.filter { $0.0.hasSuffix("asking") }.map {
                Ask(choices: [], human: true, id: "q-\($0.0)", question: "レビューが上限に達した", task: "t-\($0.0)", title: "答え待ちの画面を直す")
            }
        }
        var t = 3.5
        for (width, label) in [(1500.0, "wide"), (1000.0, "mid"), (440.0, "narrow")] {
            step(t) { size(width); ws.rename(ws.space.id, "とても長い名前のワークスペース") }
            for s in samples {
                step(t + 0.2) { ws.open(.session("claude-\(s.0)")) }
                step(t + 1) { shot("\(label)-\(s.0)") }
                t += 1.1
            }
        }
        step(t) { size(1000); SwitcherState.shared.open() }
        step(t + 0.9) { shot("switcher"); SwitcherState.shared.query = "タスクの外 codex" ; SwitcherState.shared.query = "codex" }
        step(t + 1.5) { shot("switcher-codex"); SwitcherState.shared.close(); ws.showShell() }
        step(t + 1.8) { size(440) }
        step(t + 2.6) { shot("shell"); log("SELFTEST done") }
    }

    /// ビューワーの試し(GARENNE_SELFTEST=viewer)。見るファイルは GARENNE_SELFTEST_FILES のフォルダに先に置く。手前のシェルを
    /// そこへ移してからビューワーを開き、並んだファイルを1つずつ選んで、窓を GARENNE_SELFTEST_SHOTS に撮る
    static func viewer() {
        let env = ProcessInfo.processInfo.environment
        guard let files = env["GARENNE_SELFTEST_FILES"], let shots = env["GARENNE_SELFTEST_SHOTS"] else { return }
        let ws = Workspace.shared
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible } }
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            // asyncAfter は、長い待ちを1割までずらすことがあり、手順どうしが固まるので使わない
            Timer.scheduledTimer(withTimeInterval: t, repeats: false) { _ in MainActor.assumeIsolated { f() } }.tolerance = 0
        }
        func shot(_ name: String) {
            let r = window()?.firstResponder.map { "\(type(of: $0))" } ?? "-"
            log("SELFTEST \(name) panes=\(ws.panes.map(\.content.title)) focused=\(ws.focusedPane?.content.title ?? "-") responder=\(r)")
            SelfTest.shoot(window(), "\(shots)/\(name).png")
        }
        func current() -> ViewerView? { ws.focusedPane.flatMap { TerminalStore.shared.view(for: $0) as? ViewerView } }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            guard let w = window() else { return }
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                if let e = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                            context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) {
                    if type == .keyDown, flags.contains(.command), w.performKeyEquivalent(with: e) || NSApp.mainMenu?.performKeyEquivalent(with: e) == true { continue }
                    w.sendEvent(e)
                }
            }
        }
        // 開き直したとき(もうビューワーがある)は、戻った様子だけを撮る
        if ws.panes.contains(where: { if case .viewer = $0.content { true } else { false } }) {
            step(3) { shot("restored") }
            // 外で書き換えたものを、⌘R で読み直す(開いているところは保つ)
            step(3.5) {
                if case .viewer(let v)? = ws.focusedPane?.content, let f = v.file, f.hasPrefix(files) {
                    try? "// 書き換えた\n".write(toFile: f, atomically: true, encoding: .utf8)
                }
                key("r", 15, .command)
            }
            step(4.5) { shot("reloaded"); log("SELFTEST done") }
            return
        }
        let names = ((try? FileManager.default.contentsOfDirectory(atPath: files)) ?? []).filter { !$0.hasPrefix(".") }.sorted()
        step(2.5) {
            guard let p = ws.focusedPane, let s = (TerminalStore.shared.view(for: p) as? TerminalNSView)?.surface else { return log("SELFTEST no-shell") }
            let cd = "cd '\(files)'\n"
            cd.withCString { ghostty_surface_text(s, $0, UInt(strlen($0))) }
        }
        step(3.5) { SelfTest.front(); key("o", 31, .command) }
        step(4.5) { shot("0-open") }
        for (i, n) in names.enumerated() {
            let t = 5 + Double(i) * 1.5
            step(t) {
                let began = Date()
                current()?.selectForTest((files as NSString).appendingPathComponent(n))
                // 主スレッドが固まらないか(選んでから、次に主スレッドが動くまで)を測る
                var worst = 0.0, last = began
                for k in 1...50 {
                    step(Double(k) * 0.02) {
                        worst = max(worst, Date().timeIntervalSince(last))
                        last = Date()
                        if k == 50 { log("SELFTEST busy \(n) \(Int(worst * 1000))ms \(current()?.display.map { "\(type(of: $0)) \($0.notice ?? "")" } ?? "-")") }
                    }
                }
            }
            step(t + 1.2) { shot("1-\(n)") }
        }
        let end = 5 + Double(names.count) * 1.5
        step(end) { current()?.selectForTest((files as NSString).appendingPathComponent("a.swift")) }
        step(end + 0.5) { key("f", 3, .command) }
        step(end + 1) { for (c, k) in [("l", 37), ("e", 14), ("t", 17)] { key(c, UInt16(k)) } }
        step(end + 2) { shot("2-find") }
        // 分ける・フォーカスを移す・ワークスペースを替えて戻る・閉じる
        step(end + 2.5) { key("d", 2, [.command, .shift]) }
        step(end + 4) { shot("3-split"); key("[", 33, .command) }
        step(end + 4.5) { shot("4-back"); ws.newSpace() }
        step(end + 6) { ws.switchTo(index: 0) }
        step(end + 7) { shot("5-space"); key("o", 31, .command) }
        step(end + 8) { shot("6-second"); key("w", 13, .command) }
        step(end + 9) { shot("7-closed"); current()?.selectForTest((files as NSString).appendingPathComponent("z-link/x.md")) }
        step(end + 10) {
            shot("8-link")
            SwitcherState.shared.open()
            log("SELFTEST switcher in-viewer=\(ViewerView.contains(window()?.firstResponder))")
            SwitcherState.shared.close()
            ws.flush()
        }
        // ツリーと中身の境目:隠す・幅を変える・出し直す・引く、のどれでも、線が境目にあり、隠したら無い
        func width(_ w: CGFloat) {
            guard let win = window() else { return }
            win.setFrame(NSRect(x: win.frame.minX, y: win.frame.minY, width: w, height: win.frame.height), display: true)
        }
        let moves: [(String, @MainActor () -> Void)] = [
            ("9-tree", { width(1400); current()?.dragDividerForTest(to: 150) }), ("10-tree-hidden", { current()?.toggleTreeForTest() }), ("11-hidden-wide", { width(1500) }),
            ("12-tree-shown", { current()?.toggleTreeForTest() }), ("13-dragged", { current()?.dragDividerForTest(to: 260) }),
            ("14-dragged-narrow", { width(1200) }), ("15-hidden-again", { current()?.toggleTreeForTest() }),
            ("16-shown-again", { current()?.toggleTreeForTest() }), ("17-pane-split", { ws.split(.vertical); key("[", 33, .command) }),
        ]
        for (i, m) in moves.enumerated() {
            let t = end + 11 + Double(i) * 1.2
            step(t) { m.1() }
            step(t + 0.4) { log("SELFTEST divider \(m.0) \(current()?.dividerForTest ?? "-")"); shot(m.0) }
        }
        step(end + 11 + Double(moves.count) * 1.2) { log("SELFTEST done") }
    }

    /// 画像の拡大・縮小の試し(GARENNE_SELFTEST=image)。GARENNE_SELFTEST_FILES の下に見本を作って順に開き、キー・ダブルクリック・
    /// ピンチ(合成した出来事)・幅の変わり方を確かめて、窓を GARENNE_SELFTEST_SHOTS に撮る。大きい絵では、主スレッドが止まる長さも測る
    static func image() async {
        let env = ProcessInfo.processInfo.environment
        guard let dir = env["GARENNE_SELFTEST_FILES"], let shots = env["GARENNE_SELFTEST_SHOTS"] else { return }
        // ほかの試しのために置いたファイルを、見本で上書きしない
        let files = dir + "/image-samples"
        try? FileManager.default.createDirectory(atPath: files, withIntermediateDirectories: true)
        let ws = Workspace.shared
        func pause(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func until(_ what: String, _ ok: () -> Bool) async {
            for _ in 0..<500 {
                if ok() { return }
                await pause(0.02)
            }
            log("SELFTEST BAD 待っても変わらない: \(what)")
        }
        func check(_ what: String, _ ok: Bool) { log("SELFTEST \(ok ? "ok" : "BAD") \(what) \(shown()?.stateForTest ?? "-")") }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible } }
        func viewer() -> ViewerView? { ws.focusedPane.flatMap { TerminalStore.shared.view(for: $0) as? ViewerView } }
        func shown() -> ImageDisplay? { viewer()?.display as? ImageDisplay }
        func near(_ a: CGFloat, _ b: CGFloat) -> Bool { abs(a - b) < 0.01 * max(abs(b), 0.01) }
        func shot(_ name: String) async {
            // 描き終わってから撮る
            await pause(0.25)
            await SelfTest.shot(window(), "\(shots)/\(name).png")
        }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                                             context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) else { return }
            if !w.performKeyEquivalent(with: e) { _ = NSApp.mainMenu?.performKeyEquivalent(with: e) }
        }
        func doubleClick(_ at: NSPoint) {
            guard let w = window() else { return }
            for (n, type) in [(1, NSEvent.EventType.leftMouseDown), (1, .leftMouseUp), (2, .leftMouseDown), (2, .leftMouseUp)] {
                if let e = NSEvent.mouseEvent(with: type, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                              windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: n, pressure: 1) { w.sendEvent(e) }
            }
        }
        /// トラックパッドのピンチと同じ出来事(公開の作り方が無いので、CGEvent の番号で組む。作れなければ false)
        func pinch(_ amounts: [Double], at: NSPoint) async -> Bool {
            guard let w = window(), let scroll = shown()?.scrollForTest else { return false }
            // NSScrollView は、出来事の場所でなく、いまのマウスの場所を中心にする。人のマウスは動かさず、窓のほうを動かして合わせる
            /// 頼んだ所から、窓がどれだけずれたか
            func meet() -> CGFloat {
                let mouse = NSEvent.mouseLocation, want = NSPoint(x: mouse.x - at.x, y: mouse.y - at.y)
                w.setFrameOrigin(want)
                return hypot(w.frame.minX - want.x, w.frame.minY - want.y)
            }
            _ = meet()
            await pause(0.1)
            // 待つあいだに人のマウスが動いているかもしれないので、送る直前に合わせ直す
            log("SELFTEST pinch ずれ=\(Int(meet())) マウス=\(NSEvent.mouseLocation) 窓=\(w.frame)")
            for (phase, amount) in [(1, 0.0)] + amounts.map({ (2, $0) }) + [(4, 0.0)] {
                guard let e = CGEvent(source: nil) else { return false }
                e.type = CGEventType(rawValue: 29)!
                for (field, v) in [(110, 8), (132, phase), (51, w.windowNumber), (91, w.windowNumber), (92, w.windowNumber)] {
                    e.setIntegerValueField(CGEventField(rawValue: UInt32(field))!, value: Int64(v))
                }
                e.setDoubleValueField(CGEventField(rawValue: 113)!, value: amount)
                guard let ns = NSEvent(cgEvent: e), ns.type == .magnify else { return false }
                scroll.magnify(with: ns)
                await pause(0.016)
            }
            return true
        }
        /// `f` を1コマごとに呼び、主スレッドがいちばん長く止まった長さ(ミリ秒)を返す
        func worst(_ frames: Int, _ f: (Int) -> Void) async -> Int {
            var last = Date(), w = 0.0
            for i in 0..<frames {
                f(i)
                await pause(0.008)
                w = max(w, Date().timeIntervalSince(last) - 0.008)
                last = Date()
            }
            return Int(w * 1000)
        }
        func open(_ name: String) async {
            viewer()?.selectForTest("\(files)/\(name)")
            let before = shown().map(ObjectIdentifier.init), began = Date()
            await until("\(name) を出す") { viewer()?.place.file == "\(files)/\(name)" && viewer()?.isLoadedForTest == true }
            await pause(0.02)
            log("SELFTEST open \(name) \(Int(Date().timeIntervalSince(began) * 1000))ms new=\(shown().map(ObjectIdentifier.init) != before) \(shown()?.stateForTest ?? "\(viewer()?.display.map { "\(type(of: $0))" } ?? "-")")")
        }

        ImageSamples.write(to: files)
        await until("シェルが出る") { ws.focusedPane.flatMap { TerminalStore.shared.view(for: $0) as? TerminalNSView }?.surface != nil }
        window()?.setContentSize(NSSize(width: 1300, height: 800))
        ws.openLink("\(files)/shot.png", in: files)
        await until("ビューワーが出る") { shown() != nil && viewer()?.isLoadedForTest == true }
        await pause(0.3)
        let scale = window()?.backingScaleFactor ?? 1

        // 全体・キー・幅
        check("開いたら全体", shown()?.isFit == true && (shown()?.zoom ?? 9) < 1)
        await shot("1-fit")
        let narrow = shown()?.zoom ?? 0
        window()?.setContentSize(NSSize(width: 1500, height: 800))
        await pause(0.3)
        check("幅が変わったら合わせ直す", shown()?.isFit == true && (shown()?.zoom ?? 0) > narrow)
        key("0", 29, [.command, .option])
        check("⌥⌘0 で等倍", near(shown()?.zoom ?? 0, 1) && near(shown()?.scrollForTest.documentView?.frame.width ?? 0, 2940 / scale))
        await shot("2-actual")
        window()?.setContentSize(NSSize(width: 1300, height: 800))
        await pause(0.3)
        check("等倍のときは、幅が変わっても保つ", near(shown()?.zoom ?? 0, 1))
        key("+", 24, [.command, .shift])
        check("⌘+ で拡大", near(shown()?.zoom ?? 0, 1.25))
        key("-", 27, .command)
        key("-", 27, .command)
        check("⌘- で縮小", near(shown()?.zoom ?? 0, 0.75))
        key("9", 25, [.command, .option])
        check("⌥⌘9 で全体", shown()?.isFit == true)

        // ダブルクリック:押したところが動かない
        if let at = shown()?.placeForTest(0.5, 0.5) {
            doubleClick(at)
            // 後ろの窓では、クリックは次の番に届く
            await pause(0.1)
            let now = shown()?.placeForTest(0.5, 0.5) ?? .zero
            check("ダブルクリックで等倍(ずれ \(Int(hypot(now.x - at.x, now.y - at.y))))", near(shown()?.zoom ?? 0, 1) && hypot(now.x - at.x, now.y - at.y) < 3)
            doubleClick(at)
            await pause(0.1)
            check("もう一度で全体", shown()?.isFit == true)
        }
        // ピンチ:指の下が動かない
        if let at = shown()?.placeForTest(0.4, 0.6) {
            let from = shown()?.zoom ?? 0
            if await pinch(Array(repeating: 0.08, count: 20), at: at), (shown()?.zoom ?? 0) > from * 1.5 {
                let now = shown()?.placeForTest(0.4, 0.6) ?? .zero
                check("ピンチで拡大(ずれ \(Int(hypot(now.x - at.x, now.y - at.y))))", shown()?.isFit == false && hypot(now.x - at.x, now.y - at.y) < 6)
                await shot("3-pinch")
            } else {
                log("SELFTEST skip ピンチの合成が効かない \(shown()?.stateForTest ?? "-")")
            }
        }

        // 1万px:開く・拡大・動かす
        let opening = Task { await worst(120) { _ in } }
        await open("huge.jpg")
        log("SELFTEST stall 開く \(await opening.value)ms")
        await shot("4-huge-fit")
        let zooming = await worst(90) { i in
            guard let s = shown()?.scrollForTest else { return }
            s.setMagnification((shown()?.zoom ?? 1) * 1.03, centeredAt: NSPoint(x: s.contentView.bounds.midX, y: s.contentView.bounds.midY))
        }
        await until("もとの大きさを貼る") { !(shown()?.stateForTest.contains("tiles=0 ") ?? true) }
        key("0", 29, [.command, .option])
        let scrolling = await worst(90) { i in
            guard let s = shown()?.scrollForTest else { return }
            s.contentView.scroll(to: NSPoint(x: 200 + i * 40, y: 200 + i * 30))
            s.reflectScrolledClipView(s.contentView)
        }
        let idle = await worst(90) { _ in }
        log("SELFTEST stall 何もしない \(idle)ms 拡大 \(zooming)ms 動かす \(scrolling)ms \(shown()?.stateForTest ?? "-")")
        check("止まるのは 100ms まで", max(zooming, scrolling) <= 100)
        await shot("5-huge-actual")
        // 透ける大きい絵は、タイルがそろってから入れ替わる(二重に重なると濃くなる)
        await open("huge-alpha.png")
        key("0", 29, [.command, .option])
        await until("透ける絵のもとの大きさを貼る") { !(shown()?.stateForTest.contains("tiles=0 ") ?? true) }
        await shot("5-huge-alpha")

        // ほかの種類
        for (i, n) in ["small.png", "photo.jpg", "alpha.png", "anim.gif", "diagram.svg"].enumerated() {
            await open(n)
            check("\(n) は全体で出る", shown()?.isFit == true)
            if n == "small.png" {
                key("0", 29, [.command, .option])
                check("全体が等倍でも、選んだ等倍は等倍のまま", shown()?.isFit == false)
            }
            await shot("\(6 + i)-\(n)")
        }
        key("0", 29, [.command, .option])
        key("+", 24, [.command, .shift])
        key("+", 24, [.command, .shift])
        key("+", 24, [.command, .shift])
        await shot("11-svg-zoomed")
        // 4096 を少しだけ超える絵も、等倍ではもとの画素で出す
        await open("edge.png")
        key("0", 29, [.command, .option])
        await until("4200 の絵のもとの大きさを貼る") { !(shown()?.stateForTest.contains("tiles=0 ") ?? true) }
        // 幅と高さを em で書いたアイコンは、字の大きさ(16)で出す
        await open("em.svg")
        check("em のアイコンは 16x16", shown()?.scrollForTest.documentView?.frame.size == NSSize(width: 16, height: 16))
        // ↓ を押し続けたように、読み終わる前に続けて選ぶ。読むのは、始めのものと最後のものだけ
        let reads = ImageFile.readsForTest, passed = ["huge.jpg", "photo.jpg", "shot.png", "edge.png", "alpha.png", "huge-alpha.png"]
        // 遅い Mac では、選んでいるあいだに読み終わって次が始まるので、選び終わるまで、始めのものを読み終わらせない
        ImageFile.heldForTest = true
        viewer()?.selectForTest("\(files)/\(passed[0])")
        await until("始めの絵を読み始める") { ImageFile.readsForTest > reads }
        for n in passed.dropFirst() + ["small.png"] {
            viewer()?.selectForTest("\(files)/\(n)")
            await pause(0.02)
        }
        ImageFile.heldForTest = false
        await open("small.png")
        await pause(0.3)
        check("続けて \(passed.count + 1) 枚選んで、読んだのは \(ImageFile.readsForTest - reads) 枚",
              ImageFile.readsForTest - reads == 2 && viewer()?.place.file == "\(files)/small.png" && shown() != nil)
        let before = ImageFile.readsForTest
        await open("giant.png")
        log("SELFTEST \(viewer()?.display is QuickLookDisplay && ImageFile.readsForTest == before ? "ok" : "BAD") 500 MB を超える画像は、読まずに Quick Look で出す")
        for n in ["nosize.svg", "nosize-2to1.svg", "pages.tiff"] {
            await open(n)
            log("SELFTEST \(viewer()?.display is QuickLookDisplay ? "ok" : "BAD") \(n) は Quick Look で出す")
        }
        await open("broken.png")
        log("SELFTEST broken.png は \(viewer()?.display.map { "\(type(of: $0))" } ?? "-")")
        await open("doc.pdf")
        await pause(0.8)
        await shot("12-pdf")
        ws.flush()
        log("SELFTEST done")
    }

    /// 画像の試しの見本
    enum ImageSamples {
        static func write(to dir: String) {
            func draw(_ w: Int, _ h: Int, alpha: Bool = false, shift: Int = 0) -> CGImage? {
                guard let c = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                        bitmapInfo: (alpha ? CGImageAlphaInfo.premultipliedLast : .noneSkipLast).rawValue) else { return nil }
                if !alpha {
                    c.setFillColor(CGColor(srgbRed: 0.95, green: 0.95, blue: 0.9, alpha: 1))
                    c.fill(CGRect(x: 0, y: 0, width: w, height: h))
                }
                NSGraphicsContext.saveGraphicsState()
                defer { NSGraphicsContext.restoreGraphicsState() }
                NSGraphicsContext.current = NSGraphicsContext(cgContext: c, flipped: false)
                let s = max(20, max(w, h) / 20)
                for y in stride(from: 0, to: h, by: s) {
                    for x in stride(from: 0, to: w, by: s) {
                        if (x / s + y / s) % 2 == 0 {
                            c.setFillColor(CGColor(srgbRed: CGFloat(x) / CGFloat(w), green: CGFloat(y) / CGFloat(h), blue: 0.6, alpha: alpha ? 0.6 : 1))
                            c.fill(CGRect(x: x + shift, y: y, width: s, height: s))
                        }
                        ("\(x),\(h - y)" as NSString).draw(at: NSPoint(x: x + 2, y: y + 2), withAttributes: [.font: NSFont.systemFont(ofSize: CGFloat(s) / 5)])
                    }
                }
                // 端まで出ているかを見るための枠
                c.setStrokeColor(CGColor(srgbRed: 1, green: 0, blue: 0, alpha: 1))
                c.setLineWidth(CGFloat(max(2, w / 200)))
                c.stroke(CGRect(x: 0, y: 0, width: w, height: h))
                return c.makeImage()
            }
            func save(_ name: String, _ type: UTType, _ images: [CGImage?], _ p: [CFString: Any] = [:]) {
                guard let o = CGImageDestinationCreateWithURL(URL(fileURLWithPath: "\(dir)/\(name)") as CFURL, type.identifier as CFString, images.count, nil) else { return }
                for case let i? in images { CGImageDestinationAddImage(o, i, p as CFDictionary) }
                CGImageDestinationFinalize(o)
            }
            save("shot.png", .png, [draw(2940, 1912)])
            save("small.png", .png, [draw(300, 200)])
            // 縦に回す印の付いた写真
            save("photo.jpg", .jpeg, [draw(3000, 2000)], [kCGImagePropertyOrientation: 6])
            save("alpha.png", .png, [draw(800, 600, alpha: true)])
            save("huge-alpha.png", .png, [draw(6000, 4000, alpha: true)])
            save("edge.png", .png, [draw(4200, 2800)])
            save("pages.tiff", .tiff, [draw(300, 400), draw(300, 400)])
            try? #"<svg xmlns="http://www.w3.org/2000/svg"><rect width="500" height="50"/></svg>"#
                .write(toFile: "\(dir)/nosize.svg", atomically: true, encoding: .utf8)
            try? #"<svg xmlns="http://www.w3.org/2000/svg"><rect width="600" height="300"/></svg>"#
                .write(toFile: "\(dir)/nosize-2to1.svg", atomically: true, encoding: .utf8)
            try? #"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24"><path d="M4 4h16v16H4z"/></svg>"#
                .write(toFile: "\(dir)/em.svg", atomically: true, encoding: .utf8)
            // 中身の無い(ディスクを使わない)600 MB
            FileManager.default.createFile(atPath: "\(dir)/giant.png", contents: nil)
            truncate("\(dir)/giant.png", 600 << 20)
            save("anim.gif", .gif, (0..<8).map { draw(400, 300, shift: $0 * 5) }, [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFDelayTime: 0.1]])
            save("huge.jpg", .jpeg, [draw(10000, 10000)])
            try? "壊れた画像".write(toFile: "\(dir)/broken.png", atomically: true, encoding: .utf8)
            try? """
                <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 200"><style>.b{fill:#cde;stroke:#246;stroke-width:3} text{font:16px sans-serif}</style>\
                <defs><marker id="m" markerWidth="8" markerHeight="8" refX="6" refY="3" orient="auto"><path d="M0,0L6,3L0,6z"/></marker></defs>\
                <rect class="b" x="10" y="10" width="120" height="60" rx="8"/><foreignObject x="20" y="20" width="100" height="40">\
                <div xmlns="http://www.w3.org/1999/xhtml">HTML 文字</div></foreignObject><path d="M130 40H200" stroke="black" marker-end="url(#m)"/>\
                <text x="200" y="45">日本語 text</text></svg>
                """.write(toFile: "\(dir)/diagram.svg", atomically: true, encoding: .utf8)
            var page = CGRect(x: 0, y: 0, width: 595, height: 842)
            if let c = CGContext(URL(fileURLWithPath: "\(dir)/doc.pdf") as CFURL, mediaBox: &page, nil) {
                c.beginPDFPage(nil)
                if let i = draw(500, 700) { c.draw(i, in: CGRect(x: 48, y: 71, width: 500, height: 700)) }
                c.endPDFPage()
                c.closePDF()
            }
        }
    }

    /// ファイルへのリンクの試し(GARENNE_SELFTEST=links)。GARENNE_SELFTEST_FILES の下に見本を作り、リンクの読み方を確かめてから、
    /// ターミナルに出したパスと OSC 8 を ⌘クリックして、窓を GARENNE_SELFTEST_SHOTS に撮る
    static func links() {
        let env = ProcessInfo.processInfo.environment
        guard let files = env["GARENNE_SELFTEST_FILES"], let shots = env["GARENNE_SELFTEST_SHOTS"] else { return }
        let ws = Workspace.shared, fm = FileManager.default
        for d in ["repo/.git", "repo/src/deep", "out"] { try? fm.createDirectory(atPath: "\(files)/\(d)", withIntermediateDirectories: true) }
        let body = (1...3000).map { "line \($0)\n" }.joined()
        for f in ["repo/src/main.rs", "repo/src/with space.txt", "repo/src/a:3", "out/日本語.txt"] {
            try? body.write(toFile: "\(files)/\(f)", atomically: true, encoding: .utf8)
        }
        // `far/..` は、文字で畳んだ場所(files)でなく、リンク先の親(repo)を指す
        for f in ["repo/near.txt", "near.txt"] { try? body.write(toFile: "\(files)/\(f)", atomically: true, encoding: .utf8) }
        try? fm.createSymbolicLink(atPath: "\(files)/far", withDestinationPath: "repo/src")
        let gaps = (1...3000).map { $0 % 2 == 0 ? "\n" : "line \($0)\n" }.joined()
        try? gaps.write(toFile: "\(files)/repo/src/gaps.txt", atomically: true, encoding: .utf8)
        let long = (1...110_000).map { "\($0) some log line with text to fill the row\n" }.joined()
        try? long.write(toFile: "\(files)/repo/src/long.log", atomically: true, encoding: .utf8)
        let deep = "\(files)/repo/src/deep"
        let cases: [(String, String?, Int?)] = [
            ("src/main.rs", "repo/src/main.rs", nil), ("src/main.rs:12", "repo/src/main.rs", 12), ("src/main.rs:12:5", "repo/src/main.rs", 12),
            ("../main.rs:7-9", "repo/src/main.rs", 7), ("b/src/main.rs", "repo/src/main.rs", nil), ("src/main.rs#L20-L30", "repo/src/main.rs", 20),
            ("../a:3", "repo/src/a:3", nil), ("../with space.txt:4", "repo/src/with space.txt", 4), ("src/main.rs:5 and more.", "repo/src/main.rs", 5),
            ("src/main.rs:12:", "repo/src/main.rs", 12), ("\(files)/out", "out", nil), ("src/none.rs", nil, nil), ("out/日本語.txt", nil, nil),
            ("file://\(files)/out/%E6%97%A5%E6%9C%AC%E8%AA%9E.txt#L8", "out/日本語.txt", 8), ("file://\(files)/repo/src/main.rs:9", "repo/src/main.rs", 9),
            ("file://localhost\(files)/repo/src/main.rs", "repo/src/main.rs", nil), ("file://buildbox\(files)/repo/src/main.rs", nil, nil),
            ("src/main.rs:12:fn main", "repo/src/main.rs", 12), ("src/main.rs:12:5:let", "repo/src/main.rs", 12),
            ("file://\(files)/out%20gone/x.txt", nil, nil), ("\(files)/out gone/x.txt", nil, nil), ("../near.rs", nil, nil), ("../near.txt", nil, nil),
            ("\(files)/far/../near.txt:2", "repo/near.txt", 2),
        ]
        var bad = 0
        for (link, path, line) in cases {
            let got = FileLink.resolve(link, in: deep)
            if got != path.map({ FileLink(path: "\(files)/\($0)", line: line) }) { bad += 1; log("SELFTEST BAD \(link) → \(got.map { "\($0)" } ?? "nil")") }
        }
        for (link, want) in [("sms:123x", true), ("sms:x", true), ("https://a.b/c", false), ("vscode://file/x", false), ("mailto:a@b", false), ("src/a.rs:3", true), ("file:///x", true)]
            where FileLink.isFile(link) != want { bad += 1; log("SELFTEST BAD isFile \(link)") }
        for (link, want) in [("sms:x", false), ("vscode:x", false), ("file:///x", true), ("src/a.rs:3", true)]
            where FileLink.isFile(link, osc8: true) != want { bad += 1; log("SELFTEST BAD isFile osc8 \(link)") }
        log("SELFTEST resolved cases=\(cases.count) bad=\(bad)")

        for (link, want) in [("https://example.com/a?b=c#d", true), ("HTTP://example.com", true), ("mailto:a@example.com", true), ("https://例え.jp/日本", true),
                             ("https:", false), ("vscode://file/x", false), ("javascript:alert(1)", false), ("file:///x", false), ("src/a.rs:3", false)]
            where (WebLink.url(link) != nil) != want { bad += 1; log("SELFTEST BAD web \(link)") }
        // もとからある %XX を残し、書けない文字だけを直す
        for (link, want) in [("https://example.com/a%20b/日本", "https://example.com/a%20b/%E6%97%A5%E6%9C%AC"),
                             ("https://example.com/%E6%97%A5本?q=%20|x#a%20日#b", "https://example.com/%E6%97%A5%E6%9C%AC?q=%20%7Cx#a%20%E6%97%A5%23b"),
                             ("https://例え.jp/a%20日", "https://xn--r8jz45g.jp/a%20%E6%97%A5"), ("https://a.b/100%/x%2", "https://a.b/100%25/x%252"),
                             ("https://[::1]:80/a?b=[1]", "https://[::1]:80/a?b=%5B1%5D"), ("https://a.b?q='1'", "https://a.b?q='1'"),
                             ("mailto:a@b.c?subject=x%20日", "mailto:a@b.c?subject=x%20%E6%97%A5"), ("https://a.b/\u{200B}x", "nil"), ("https://a.b/\nx", "nil")] {
            let got = WebLink.url(link)?.absoluteString ?? "nil"
            if got != want { bad += 1; log("SELFTEST BAD web \(link) -> \(got)") }
        }
        log("SELFTEST web bad=\(bad)")
        WebLink.open = { log("SELFTEST open \($0.absoluteString)") }
        // 手前に無い窓では、⌘ の付かないクリックは窓を出すだけに使われ、ここまで来ないので、受けるようにする
        let yes: @convention(block) (AnyObject, NSEvent?) -> Bool = { _, _ in true }
        class_replaceMethod(TerminalNSView.self, #selector(NSView.acceptsFirstMouse(for:)), imp_implementationWithBlock(yes), "B@:@")

        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            Timer.scheduledTimer(withTimeInterval: t, repeats: false) { _ in MainActor.assumeIsolated { f() } }.tolerance = 0
        }
        func shot(_ name: String) {
            guard let w = NSApp.windows.first(where: \.isVisible) else { return log("SELFTEST BAD shot \(name) 窓が出ていない") }
            log("SELFTEST \(name) panes=\(ws.panes.map(\.content.title)) focused=\(ws.focusedPane?.content.title ?? "-") "
                + "responder=\(w.firstResponder.map { "\(Swift.type(of: $0))" } ?? "-") error=\(SessionsModel.shared.error ?? "-")")
            SelfTest.shoot(w, "\(shots)/\(name).png")
        }
        func terminal() -> TerminalNSView? { ws.panes.first.flatMap { TerminalStore.shared.view(for: $0) as? TerminalNSView } }
        func type(_ s: String) {
            guard let surface = terminal()?.surface else { return }
            s.withCString { ghostty_surface_text(surface, $0, UInt(strlen($0))) }
        }
        /// 上から数えた行の左のほうを ⌘クリック(か、`flags` のクリック)する
        func click(row: Int = 0, _ flags: NSEvent.ModifierFlags = .command, count: Int = 1) {
            guard let v = terminal(), let w = v.window else { return log("SELFTEST no-terminal") }
            let at = v.convert(NSPoint(x: 40, y: v.bounds.height - 8 - CGFloat(row) * 16), to: nil)
            // 手の動きと同じ順:何も押さずにマウスを置き、キーを押し、動かさずにクリックして、キーを離す
            func key(_ down: Bool) {
                let control = flags.contains(.control)
                let held = NSEvent.ModifierFlags(rawValue: flags.rawValue | UInt(control ? NX_DEVICELCTLKEYMASK : NX_DEVICELCMDKEYMASK))
                if let e = NSEvent.keyEvent(with: .flagsChanged, location: at, modifierFlags: down ? held : [], timestamp: 0, windowNumber: w.windowNumber, context: nil,
                                            characters: "", charactersIgnoringModifiers: "", isARepeat: false, keyCode: control ? 0x3B : 0x37) { v.flagsChanged(with: e) }
            }
            step(0.1) { key(true) }
            step(0.4) { key(false) }
            for (kind, wait) in [(NSEvent.EventType.mouseMoved, 0.0), (.leftMouseDown, 0.2), (.leftMouseUp, 0.3)] {
                step(wait) {
                    guard let e = NSEvent.mouseEvent(with: kind, location: at, modifierFlags: kind == .mouseMoved ? [] : flags, timestamp: 0, windowNumber: w.windowNumber,
                                                     context: nil, eventNumber: 0, clickCount: count, pressure: 1) else { return }
                    switch kind {
                    case .mouseMoved: v.mouseMoved(with: e)
                    // 本物のクリックと同じく、アプリの列から届ける
                    default: NSApp.postEvent(e, atStart: false)
                    }
                }
            }
        }
        step(3) { SelfTest.front(); type("cd '\(deep)'; clear; echo src/main.rs:1500\n") }
        step(4) { click() }
        step(6) { shot("1-path"); type("clear; printf '\\033]8;;file://\(files)/out/%%E6%%97%%A5%%E6%%9C%%AC%%E8%%AA%%9E.txt#L2999\\033\\\\LINK-LINK-LINK\\033]8;;\\033\\\\\\n'\n") }
        step(7) { click() }
        step(9) { shot("2-osc8"); type("clear; echo src/none.rs:3\n") }
        step(10) { click() }
        // 空の行と、ツリーを読んだあとに作られたファイル
        step(11.5) { shot("3-missing"); type("clear; echo src/gaps.txt:1500\n") }
        step(12.5) { click() }
        step(14) {
            shot("4-empty-line")
            try? body.write(toFile: "\(files)/repo/src/new.rs", atomically: true, encoding: .utf8)
            type("clear; echo src/new.rs:7\n")
        }
        step(15) { click() }
        step(16.5) { shot("5-new") }
        // 撮り終わるのを待ってから
        step(17.5) { try? fm.removeItem(atPath: "\(files)/repo/src/new.rs"); type("clear; pwd; echo $PWD; echo ./../long.log:90000\n") }
        step(18.5) { click(row: 2) }
        step(20.5) { shot("6-long") }
        // URL は、文字のものも OSC 8 のものも、開き方に渡る。開かない scheme は渡らない
        step(21) { type("clear; echo https://example.com/x?y=1\n") }
        step(22) { click(.control) }
        step(23) { type("clear; printf '\\033]8;;https://example.com/osc8\\033\\\\LINK-LINK-LINK\\033]8;;\\033\\\\\\n'\n") }
        step(24) { click() }
        step(25) { type("clear; printf '\\033]8;;vscode://file/x\\033\\\\LINK-LINK-LINK\\033]8;;\\033\\\\\\n'\n") }
        step(26) { click() }
        // マウスを自分で受けるプログラムの中でも、⌘クリックで開く。リンクの無いところの⌘クリックは、プログラムに届く
        let clicks = "\(files)/clicks"
        var opened = 0, before = 0
        step(27) { type("clear; printf '\\033[?1003h\\033[?1006h'; stty -icanon -echo; echo https://example.com/captured; printf '\\033]8;;vscode://file/x\\033\\\\LINK-LINK-LINK\\033]8;;\\033\\\\\\n'; cat > '\(clicks)'\n") }
        func pressed() -> Int { ((try? String(contentsOfFile: clicks, encoding: .utf8)) ?? "").components(separatedBy: "[<0;").count - 1 }
        step(28) { log("SELFTEST captured=\(terminal()?.surface.map(ghostty_surface_mouse_captured) ?? false)"); click() }
        step(28.8) { if pressed() != 0 { log("SELFTEST BAD link-click-reached-program") }; click(row: 6) }
        // 押したのと離したのの2つ。⌃クリックは、リンクなら開き、ほかは ⌃ の印(+16)を付けて届く
        step(29.6) { log(pressed() == 2 ? "SELFTEST click-reached-program" : "SELFTEST BAD click-lost \(pressed())") }
        step(30) { click(.control) }
        step(30.8) { click(row: 6, .control) }
        step(31.6) {
            let n = ((try? String(contentsOfFile: clicks, encoding: .utf8)) ?? "").components(separatedBy: "[<16;").count - 1
            log(n == 2 && pressed() == 2 ? "SELFTEST ctrl-click-reached-program" : "SELFTEST BAD ctrl-click \(n) \(pressed())")
        }
        // リンクを ⌘ダブルクリックしたあと(文字が選ばれうる)でも、時間をおいた⌘クリックで開く。⌥⌘ は、リンクを開かずにそのまま届く
        step(32) { WebLink.open = { _ in opened += 1 }; click(count: 1) }
        step(32.4) { click(count: 2) }
        step(33.6) { opened = 0; click() }
        step(34.4) { log(opened == 1 ? "SELFTEST open-after-double" : "SELFTEST BAD open-after-double \(opened)"); click(row: 0, [.command, .option]) }
        // 開けないリンクのクリックは、プログラムに届く
        step(35.4) { before = pressed(); click(row: 1) }
        step(36.2) { log(pressed() == before + 2 ? "SELFTEST refused-link-reached-program" : "SELFTEST BAD refused-link \(pressed() - before)") }
        step(35.2) { log(opened == 1 ? "SELFTEST option-passed" : "SELFTEST BAD option-opened"); }
        step(36.4) { log("SELFTEST done") }
    }

    /// キーの試し(GARENNE_SELFTEST=keys)。手前のターミナルに、4 秒後と 8 秒後に、Enter と Backspace を、Shift なしとありで送る(何が届いたかは、
    /// SHELL に置いた、読んだ文字を書き出すプログラムで見る)
    static func keys() {
        func press(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags) {
            guard let w = NSApp.windows.first(where: { $0.isVisible }) else { return log("SELFTEST no-window") }
            log("SELFTEST press \(code) \(flags.rawValue) responder=\(w.firstResponder.map { "\(type(of: $0))" } ?? "-")")
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                if let e = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                            context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) {
                    if type == .keyDown, w.performKeyEquivalent(with: e) { continue }
                    w.sendEvent(e)
                }
            }
        }
        for t in [4.0, 8.0] {
            for (i, (chars, code, flags)) in [("\r", 36, []), ("\r", 36, .shift), ("\u{7F}", 51, []), ("\u{7F}", 51, .shift)]
                .enumerated() as EnumeratedSequence<[(String, UInt16, NSEvent.ModifierFlags)]> {
                DispatchQueue.main.asyncAfter(deadline: .now() + t + Double(i) * 0.5) { MainActor.assumeIsolated { press(chars, code, flags) } }
            }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 11) { log("SELFTEST done") }
    }

    /// 答え待ちの画面の試し(GARENNE_SELFTEST=asks)。一覧を開き、人が決める質問に、ひとことを添えて「やり直す」と
    /// 答える(質問は、先に本体に作っておく)。一覧の窓を GARENNE_SELFTEST_SHOTS のフォルダに撮る
    static func asks() {
        let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"]
        let model = SessionsModel.shared
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            DispatchQueue.main.asyncAfter(deadline: .now() + t) { MainActor.assumeIsolated { f() } }
        }
        func shot(_ name: String) {
            guard let shots else { return }
            for (i, w) in NSApp.windows.filter(\.isVisible).enumerated() {
                log("SELFTEST shot \(name)-\(i) \(type(of: w)) \(w.frame) responder=\(w.firstResponder.map { String(describing: type(of: $0)) } ?? "-")")
                SelfTest.shoot(w, "\(shots)/\(name)-\(i).png")
            }
        }
        func report(_ what: String) {
            log("SELFTEST \(what) open=\(AnswerState.shared.isOpen) asks=\(model.asks.map { "\($0.id):\($0.onlyHuman)" }) "
                + "drafts=\(model.drafts.values.map { "\($0.sending) \($0.error ?? "-")" }) error=\(model.error ?? "-")")
        }
        step(4) {
            SelfTest.front()
            report("listed")
            // レビュー依頼のような長いものも、一度に写るように
            NSApp.windows.first(where: \.isVisible)?.setFrame(NSRect(x: 80, y: 60, width: 900, height: 960), display: true)
            AnswerState.shared.toggle()
        }
        step(5.5) {
            shot("1-open")
            // 欄で Tab を押しても、文字は入らず、次の欄へ移る
            @MainActor func tab() {
                // アプリが手前に無いことがあるので、keyWindow でなく見えている窓に、入力の列を通して送る
                guard let w = NSApp.windows.first(where: \.isVisible), AnswerState.shared.writing else { return log("SELFTEST BAD no-field") }
                let before = w.firstResponder
                for type in [NSEvent.EventType.keyDown, .keyUp] {
                    if let e = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: w.windowNumber,
                                                context: nil, characters: "\t", charactersIgnoringModifiers: "\t", isARepeat: false, keyCode: 48) { NSApp.postEvent(e, atStart: false) }
                }
                step(0.3) { log("SELFTEST tab window=\(type(of: w)) moved=\(before !== w.firstResponder) notes=\(model.drafts.values.map { $0.note }) to=\(w.firstResponder.map { "\(type(of: $0))" } ?? "-") one-line=\(AskField.oneLine("a\tb\r\nc👨‍👩‍👧"))") }
            }
            AnswerState.shared.go(.note)
            step(0.4) { tab() }
        }
        step(6.5) {
            guard let a = model.asks.first(where: \.onlyHuman) else { return log("SELFTEST done") }
            // 選べないものを送ると、断った理由が出て、答え直せる
            model.drafts[a.id] = AskDraft(choice: "retry", note: "長".padding(toLength: 501, withPad: "長", startingAt: 0))
            model.answer(a)
            step(1) {
                report("refused")
                if NSApp.windows.contains(where: { $0.isVisible && "\(type(of: $0))".contains("SPRounded") }) { log("SELFTEST BAD autofill-window") }
                // 選ばずに書くと、文だけで伝える。引っ込んで、答えた跡に残る
                model.drafts[a.id] = AskDraft()
                step(0.3) { shot("2-hint") }
                step(0.6) { model.drafts[a.id]?.write("そこは、別のやり方で直して", for: a) }
                step(1) {
                    shot("3-words")
                    if model.drafts[a.id]?.choice != AskDraft.other { log("SELFTEST BAD words") }
                    model.answer(a)
                }
                step(3) { if model.asks.contains(where: { $0.id == a.id }) || model.answered.first?.said == nil { log("SELFTEST BAD words-sent") }; shot("4-sent") }
            }
            step(4) {
                report("answered")
                // 聞き直された質問の書きかけは、わけとひとことを新しい質問に移す。開いたまま ⌘P を押しても、一覧は残る
                model.drafts[a.id] = AskDraft(choice: "retry", note: "書きかけ", error: "変わった")
                SwitcherState.shared.toggle()
                guard let now = model.asks.first(where: \.onlyHuman), let other = model.asks.first(where: { !$0.onlyHuman }) else { return }
                model.drafts[other.id] = AskDraft(choice: "cancel", note: String(repeating: "長", count: 501))
                model.answer(other)
                step(1) {
                    report("moved \(model.drafts[now.id]?.note ?? "-") / \(model.drafts[now.id]?.error ?? "-") switcher=\(SwitcherState.shared.isOpen)")
                    log("SELFTEST done")
                }
            }
        }
    }

    /// 切り替えの画面の試し(GARENNE_SELFTEST=switcher)。キーを窓に送って操作し、手順ごとに窓を撮る
    /// (GARENNE_SELFTEST_SHOTS のフォルダに、名前.png で置く)
    static func switcher() {
        let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"]
        let st = SwitcherState.shared, ws = Workspace.shared
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible } }
        func shot(_ name: String) {
            guard let shots else { return }
            SelfTest.shoot(window(), "\(shots)/\(name).png")
            log("SELFTEST shot \(name)")
        }
        /// キーを1つ、窓のキーの受け手に送る(押して離す)
        func key(_ chars: String, code: UInt16, flags: NSEvent.ModifierFlags = []) {
            guard let w = window() else { return }
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                if let e = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags, timestamp: 0,
                                            windowNumber: w.windowNumber, context: nil, characters: chars,
                                            charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) {
                    if flags.contains(.command), type == .keyDown { _ = NSApp.mainMenu?.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
                }
            }
        }
        func state(_ what: String) {
            log("SELFTEST \(what) open=\(st.isOpen) query=\(st.query) selected=\(st.selected ?? "-") "
                + "focused=\(ws.focusedPane?.content.title ?? "-") responder=\(window()?.firstResponder.map { String(describing: Swift.type(of: $0)) } ?? "-")")
        }
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            DispatchQueue.main.asyncAfter(deadline: .now() + t) { MainActor.assumeIsolated { f() } }
        }
        step(4) {
            SelfTest.front(window())
            shot("0-start")
            key("p", code: 35, flags: .command)
        }
        step(5.5) { state("opened"); shot("1-open") }
        step(6) { for (c, k) in [("i", 34), ("m", 46), ("p", 35)] { key(c, code: UInt16(k)) } }
        step(7) { state("typed"); shot("2-filter") }
        step(7.5) {
            for _ in 0..<3 { key("\u{8}", code: 51) }
        }
        step(8) { key(String(UnicodeScalar(NSDownArrowFunctionKey)!), code: 125) }
        step(8.5) { state("down"); shot("3-down") }
        step(9) { key("\r", code: 36) }
        step(10) { state("picked"); shot("4-picked") }
        step(11) { key("0", code: 29, flags: .command) }
        step(12) { state("desk"); shot("5-desk") }
        /// 検索欄が受け手になるのを待ってから動かす(主スレッドが詰まると、決まった時刻では順番が崩れるので)
        func whenField(_ tries: Int = 40, _ f: @escaping @MainActor () -> Void) {
            if window()?.firstResponder is NSTextView || tries == 0 { f(); return }
            step(0.05) { whenField(tries - 1, f) }
        }
        // 開いたまま絞り込み、⌘0 を押すと閉じる(キーは窓口のターミナルへ)
        step(12.5) {
            key("p", code: 35, flags: .command)
            whenField {
                for (c, k) in [("l", 37), ("e", 14), ("a", 0)] { key(c, code: UInt16(k)) }
                // 裏のペインが閉じても(シェルが終わった、など)、切り替えの画面は閉じず、キーも検索欄に残る
                if let other = ws.panes.first(where: { $0.id != ws.focused }) { ws.close(pane: other.id) }
                step(0.3) {
                    state("bg-closed")
                    key("d", code: 2)
                    state("lead-typed")
                    key("0", code: 29, flags: .command)
                }
            }
        }
        step(14.5) { state("desk-while-open") }
        // 開き直すと、絞り込みは空で、出ていないいちばん上の行を選ぶ
        step(15) {
            key("p", code: 35, flags: .command)
            whenField { step(0.3) { state("reopened"); key("\u{1b}", code: 53) } }
        }
        step(17) {
            state("escaped")
            // タスクの題でも探せる(片付いたタスクのセッションと、セッションのいないタスクも)
            let m = SessionsModel.shared
            for t in m.tasks {
                let rows = SwitchTree.make(m.sessions, tasks: m.tasks, query: t.title)
                log("SELFTEST find \(t.title) closed=\(t.closed ?? false) rows=\(rows.map(\.id))")
            }
            for s in m.sessions where SwitchTree.make(m.sessions, tasks: m.tasks, query: s.id).filter({ $0.id == s.id }).count != 1 {
                log("SELFTEST BAD \(s.id) は1度だけ出るはず")
            }
            log("SELFTEST done")
        }
    }
}

#endif
