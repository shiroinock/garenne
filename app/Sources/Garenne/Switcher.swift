import AppKit
import SwiftUI

// 切り替えの画面(設計の文書(非公開)の「5. 画面」の「普段は窓口だけ」)。作業の窓には普段ペインだけを出し、
// ほかのセッションは、ここで役から選んで呼び出す(Rex のセッションの切り替えの見た目)。

/// 切り替えの画面を出しているか。メニューの命令からも触るので、共有の1つを使う
@MainActor
final class SwitcherState: ObservableObject {
    static let shared = SwitcherState()
    @Published var isOpen = false
    /// 絞り込みの言葉と、選んでいる行(試しの手順からも読むので、ここに持つ)
    @Published var query = ""
    @Published var selected: String?

    func toggle() { isOpen ? close() : open() }

    func open() {
        guard !isOpen else { return }
        isOpen = true
        // 検索欄に受け手が移るまでの合間に打った字が、下のターミナルに入らないよう、先にターミナルから外す
        // (アプリが手前に無いあいだは keyWindow が空なので、ターミナルが受け手の窓を探す)
        for w in NSApp.windows where w.firstResponder is TerminalNSView || w.firstResponder is FocusSink.SinkView {
            w.makeFirstResponder(nil)
        }
    }

    /// 手前のペインを動かす命令(メニュー・ツールバー)。切り替えの画面を閉じてから動く(開いたままだと、キーが
    /// 下のターミナルに移ったのに画面が残るので)。画面の外で起きたこと(裏のシェルが終わった、など)では閉じない
    static func command(_ f: () -> Void) {
        shared.close()
        f()
    }

    func close() {
        guard isOpen else { return }
        isOpen = false
        // 次に開いたとき、前の絞り込みが残らないように
        query = ""
        // 手前のペインのターミナルに、キーを戻す
        Workspace.shared.refocus()
    }
}

/// 切り替えの画面の1行
enum SwitchItem: Identifiable, Equatable {
    /// このワークスペースのシェル
    case shell
    case session(SessionView)
    /// デタッチした、エージェントのいないシェル(エージェントがいるものは、その行から戻す)
    case detached(String)

    var id: String {
        switch self {
        case .shell: "#shell"
        case .session(let s): s.id
        case .detached(let key): "#detached-\(key)"
        }
    }

    static func == (a: SwitchItem, b: SwitchItem) -> Bool { a.id == b.id }
}

/// 役ごとの組。窓口・リード・実装・レビュー・役なしの順に並べる
struct SwitchGroup: Identifiable {
    let role: Role?
    let items: [SwitchItem]
    var id: String { role?.rawValue ?? "#none" }
    var title: String { role.map(RoleName.label) ?? "役なし" }

    static let order: [Role?] = [.desk, .lead, .implement, .review, nil]

    /// 絞り込みの言葉(空白で区切った語をすべて含むもの)で、組を作る。シェルは役なしの組の頭に置く
    @MainActor static func make(_ sessions: [SessionView], detached: [String], query: String) -> [SwitchGroup] {
        let ws = Workspace.shared
        let words = query.lowercased().split(whereSeparator: \.isWhitespace).map(String.init)
        func hits(_ text: String) -> Bool { words.allSatisfy { text.lowercased().contains($0) } }
        return order.compactMap { role in
            var items = sessions.filter { $0.role == role }
                .filter { s in hits([ws.detachedShell(of: s) == nil ? "" : "デタッチ中 detached",
                                          s.id, s.agent.rawValue, s.cwd, s.role?.rawValue ?? "none", s.role.map(RoleName.label) ?? "役なし"].joined(separator: " ")) }
                .map(SwitchItem.session)
            if role == nil {
                let agents = Set(sessions.filter(\.isPane).map(\.pty))
                let shells = detached.filter { k in !(Launch.shellPty(k).map(agents.contains) ?? false) }
                items.insert(contentsOf: shells.filter { hits("シェル shell デタッチ中 detached \($0)") }.map(SwitchItem.detached), at: 0)
                if hits("シェル shell") { items.insert(.shell, at: 0) }
            }
            return items.isEmpty ? nil : SwitchGroup(role: role, items: items)
        }
    }
}

/// 窓の上に重ねる、切り替えの画面
struct SwitcherOverlay: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = SwitcherState.shared
    @ObservedObject private var ws = Workspace.shared
    /// 開いたときと、キーで選んだときのポインタの位置(そこから動いていなければ、ポインタで選び直さない)
    @State private var pointerAtKey: NSPoint?

    var body: some View { overlay }

    @ViewBuilder private var overlay: some View {
        if state.isOpen {
            let groups = SwitchGroup.make(model.sessions, detached: ws.detached, query: state.query)
            let flat = groups.flatMap(\.items)
            GeometryReader { geo in
                ZStack(alignment: .top) {
                    // 外をクリックすると閉じる
                    Color.black.opacity(0.15)
                        .contentShape(Rectangle())
                        .onTapGesture { state.close() }
                    // 一覧の高さは、低い窓でも末尾が窓の外に切れないよう、窓の高さから検索欄などの分を引いて抑える
                    panel(groups, flat, listHeight: max(80, min(420, geo.size.height - 48 - 24 - 110)))
                        .padding(.top, 48)
                }
            }
            .transition(.opacity)
            .onAppear {
                // 選びは、絞り込みの無い一覧から決める(この回の描き方は、前の絞り込みのまま作られていることがある)
                state.query = ""
                ws.pruneDetached()
                pointerAtKey = NSEvent.mouseLocation
                state.selected = initialSelection(SwitchGroup.make(model.sessions, detached: ws.detached, query: "").flatMap(\.items))
            }
            // 絞り込みが変わったときと、選んでいた行が一覧から消えたとき(外した、など)は、残りの頭を選ぶ
            // (行が並び替わって、止まったままのポインタの下に別の行が来ても、選びを奪わないよう、ポインタの位置も覚え直す)
            .onChange(of: flat.map(\.id)) { _, ids in
                pointerAtKey = NSEvent.mouseLocation
                if !ids.contains(where: { $0 == state.selected }) { state.selected = ids.first }
            }
        }
    }

    private func panel(_ groups: [SwitchGroup], _ flat: [SwitchItem], listHeight: CGFloat) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                SearchField(text: $state.query, placeholder: "セッションを探す(ID・役・エージェント・場所)",
                            onMove: { move(flat, $0) },
                            onSubmit: { pick(flat.first { $0.id == state.selected }) },
                            onCancel: { state.close() })
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            Divider()
            if flat.isEmpty {
                Text("当てはまるセッションが無い").foregroundStyle(.secondary).padding(24)
            } else {
                // 少ないときは中身の高さだけ、多いときは高さを止めてスクロールする
                ScrollViewReader { proxy in
                    ScrollView { rows(groups) }
                        .scrollBounceBehavior(.basedOnSize)
                        .frame(maxHeight: listHeight)
                        .fixedSize(horizontal: false, vertical: true)
                        .onChange(of: state.selected) { _, id in
                            if let id { proxy.scrollTo(id) }
                        }
                }
            }
            Divider()
            Text("↑↓ で選ぶ · ⏎ で出す · esc で閉じる · 右クリックで役を付ける · ⌘0 で窓口に戻る")
                .font(.caption2).foregroundStyle(.secondary)
                .padding(.vertical, 6)
        }
        .frame(width: 560)
        .glassEffect(.regular, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .shadow(color: .black.opacity(0.25), radius: 24, y: 8)
    }

    private func rows(_ groups: [SwitchGroup]) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(groups) { g in
                Text(g.title).font(.caption.bold()).foregroundStyle(.secondary)
                    .padding(.horizontal, 10).padding(.top, 8).padding(.bottom, 2)
                ForEach(g.items) { item in
                    row(item).id(item.id)
                }
            }
        }
        .padding(8)
    }

    private func row(_ item: SwitchItem) -> some View {
        let isSelected = item.id == state.selected
        return Group {
            switch item {
            case .shell:
                HStack {
                    Image(systemName: "terminal").frame(width: 16)
                    Text("シェル")
                    Spacer()
                    if isCurrent(item) { Text("出ている").font(.caption).foregroundStyle(.secondary) }
                }
                .padding(.vertical, 4)
            case .session(let s):
                HStack {
                    SessionRow(session: s)
                    if isCurrent(item) { Text("出ている").font(.caption).foregroundStyle(.secondary) }
                    if ws.detachedShell(of: s) != nil {
                        Text("デタッチ中").font(.caption).foregroundStyle(.secondary)
                    }
                }
                .contextMenu { SessionMenu(model: model, session: s) }
            case .detached(let key):
                HStack {
                    Image(systemName: "terminal").frame(width: 16)
                    Text("シェル")
                    Text(key).font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    Text("デタッチ中").font(.caption).foregroundStyle(.secondary)
                }
                .padding(.vertical, 4)
                .contextMenu { Button("シェルを止める") { ws.stopDetached(key) } }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 2)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous)
            .fill(isSelected ? Color.accentColor.opacity(0.25) : .clear))
        .contentShape(Rectangle())
        .onTapGesture { pick(item) }
        // ポインタを動かしたときだけ、ポインタの下の行を選ぶ(キーで選んで一覧がスクロールしたときや、開いたときに
        // たまたまポインタの下に来た行が、選びを奪わないように)
        .onHover { inside in
            if inside, NSEvent.mouseLocation != pointerAtKey { state.selected = item.id }
        }
    }

    /// 手前のペインに出ているか
    private func isCurrent(_ item: SwitchItem) -> Bool {
        switch (item, ws.focusedPane?.content) {
        case (.shell, .shell): true
        case (.session(let s), .session(let id)): s.id == id
        // シェルのペインで立てたエージェントは、そのシェルのペインが手前なら出ている
        case (.session(let s), .shell(let key)): s.isPane && Launch.shellPty(key) == s.pty
        default: false
        }
    }

    /// 開いたときに選んでおく行:手前に出ていない、いちばん上のもの(すぐ ⏎ で行き来できるように)
    private func initialSelection(_ flat: [SwitchItem]) -> String? {
        (flat.first { !isCurrent($0) } ?? flat.first)?.id
    }

    private func move(_ flat: [SwitchItem], _ step: Int) {
        guard !flat.isEmpty else { return }
        pointerAtKey = NSEvent.mouseLocation
        let i = flat.firstIndex { $0.id == state.selected } ?? (step > 0 ? -1 : 0)
        state.selected = flat[(i + step + flat.count) % flat.count].id
    }

    private func pick(_ item: SwitchItem?) {
        guard let item else { return }
        state.close()
        switch item {
        case .shell: ws.showShell()
        case .session(let s): model.show(s)
        case .detached(let key): ws.attach(key)
        }
    }
}

/// セッションの右クリックのメニュー
struct SessionMenu: View {
    @ObservedObject var model: SessionsModel
    let session: SessionView

    var body: some View {
        let s = session
        // 動いているものにだけ付ける(本体も、持ち手で動いていないものは断る)
        if !s.isStopped && s.state == "running" {
            Menu("役") {
                ForEach(RoleName.assignable, id: \.self) { r in
                    Button(RoleName.label(r)) { model.setRole(s.id, r) }.disabled(s.role == r)
                }
                // レビューは読むだけの設定で立て直してから付けるので、画面からはまだ付けられない(CLI の --relaunch で頼む)
                Button(RoleName.label(.review)) {}.disabled(true)
                if s.role != nil {
                    Divider()
                    Button("外す") { model.setRole(s.id, nil) }
                }
            }
        }
        // シェルのペインのエージェントは、本体からは止めない(ペインで止める)
        if !s.isPane { Button("止める") { model.stop(s.id) } }
        // デタッチしたものは、止めるペインが無いので、ここからシェルごと止める
        if let key = Workspace.shared.detachedShell(of: s) {
            Button("シェルごと止める") { Workspace.shared.stopDetached(key) }
        }
        // シェルのペインのエージェントは、終わりを本体に知らせられなかったとき止まった印が付かないので、
        // 持ち手で動いていなければ外せるようにする
        // (シェルが動いていれば running と出るので、様子によらず外せるようにする)
        if (s.isStopped && s.state != "running") || s.isPane {
            // 済ませるエージェントがもういないので、人が画面の一覧から外す(記録は残る)
            Button("一覧から外す") { model.hide(s.id) }
        }
    }
}

/// ツールバーのワークスペースのメニュー:切り替え・新しく作る・名前を変える・閉じる
struct WorkspaceMenu: View {
    @ObservedObject private var ws = Workspace.shared
    @State private var renaming = false
    @State private var draft = ""

    var body: some View {
        Menu {
            ForEach(ws.spaces) { s in
                Button {
                    SwitcherState.command { ws.switchTo(s.id) }
                } label: {
                    if s.id == ws.current { Label(s.name, systemImage: "checkmark") } else { Text(s.name) }
                }
            }
            Divider()
            Button("新しいワークスペース") { SwitcherState.command { ws.newSpace() } }
            Button("名前を変える…") {
                SwitcherState.shared.close()
                draft = ws.space.name
                renaming = true
            }
            if ws.spaces.count > 1 {
                Button("閉じる(中のシェルは止まる)") { SwitcherState.command { ws.closeSpace(ws.current) } }
            }
        } label: {
            Label(ws.space.name, systemImage: "square.split.2x1")
                .labelStyle(.titleAndIcon)
        }
        .help("ワークスペース")
        .alert("ワークスペースの名前", isPresented: $renaming) {
            TextField("名前", text: $draft)
            Button("変える") { ws.rename(ws.current, draft) }
            Button("やめる", role: .cancel) {}
        }
    }
}

/// ツールバーの、人を待っているセッションの印。押すと切り替えの画面を出す
struct WaitingBadge: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var ws = Workspace.shared

    var body: some View {
        // いま窓に出ているもの(見ればわかる)は数えない
        let waiting = model.waiting.filter { !ws.isShown($0) }
        let n = waiting.count
        Button {
            SwitcherState.shared.toggle()
        } label: {
            Label(n > 0 ? "\(n) 件が人を待っている" : "切り替える",
                  systemImage: n > 0 ? "hand.raised.fill" : "rectangle.stack")
                .labelStyle(.titleAndIcon)
                .foregroundStyle(n > 0 ? .orange : .primary)
        }
        .help(n > 0 ? waiting.map(\.id).joined(separator: "、") + " が承認か答えを待っている(⌘P)" : "セッションを切り替える(⌘P)")
    }
}

/// 切り替えの画面の検索欄(AppKit の NSTextField)。窓に載ったらすぐ受け手を取る(SwiftUI のフォーカスは移る時機が
/// 定まらず、開いた直後に打った字が落ちるので)。↑↓・⏎・esc は欄の命令として受ける(IME で組み立て中のキーは、
/// AppKit が先に IME に回すので、候補を選ぶ・組み立てをやめるのに使える)
struct SearchField: NSViewRepresentable {
    @Binding var text: String
    let placeholder: String
    let onMove: (Int) -> Void
    let onSubmit: () -> Void
    let onCancel: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> Field {
        let f = Field()
        f.isBordered = false
        f.drawsBackground = false
        f.focusRingType = .none
        f.font = .preferredFont(forTextStyle: .title3)
        f.placeholderString = placeholder
        f.delegate = context.coordinator
        f.stringValue = text
        return f
    }

    func updateNSView(_ f: Field, context: Context) {
        context.coordinator.parent = self
        if f.stringValue != text { f.stringValue = text }
    }

    final class Field: NSTextField {
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard window != nil else { return }
            DispatchQueue.main.async { [weak self] in
                guard let self, let w = self.window else { return }
                w.makeFirstResponder(self)
            }
        }
    }

    final class Coordinator: NSObject, NSTextFieldDelegate {
        var parent: SearchField
        init(_ parent: SearchField) { self.parent = parent }

        func controlTextDidChange(_ n: Notification) {
            if let f = n.object as? NSTextField { parent.text = f.stringValue }
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
            switch sel {
            case #selector(NSResponder.moveDown(_:)): parent.onMove(1)
            case #selector(NSResponder.moveUp(_:)): parent.onMove(-1)
            case #selector(NSResponder.insertNewline(_:)): parent.onSubmit()
            case #selector(NSResponder.cancelOperation(_:)): parent.onCancel()
            default: return false
            }
            return true
        }
    }
}
