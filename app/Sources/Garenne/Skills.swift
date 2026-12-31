import AppKit
import GarenneLogic
import SwiftUI

// エージェントに入れるもののウィンドウ(メニューの「セッション」→「エージェントに入れるもの…」):skill のインストール・更新・外すことと、
// どこに何が入っているか。文とボタンは GarenneLogic の SkillPage が決める。

@MainActor
final class SkillsState: ObservableObject {
    static let shared = SkillsState()
    static let window = "skills"
    static let title = "エージェントに入れるもの"
    static let menuTitle = title + "…"

    @Published private(set) var view: SkillsView?
    /// 入れる・外すのに失敗した理由(次に押すか、様子が変わるか、ウィンドウを閉じるまで残す)
    @Published private(set) var error: String?
    /// 様子を読めない理由(読めたら消える)
    @Published private(set) var unread: String?
    /// 起動し直せなかった理由と、自分で続ける方法(次に押すか、ウィンドウを閉じるまで残す)
    @Published fileprivate(set) var stuck: String?
    @Published private(set) var busy = false

    /// サーバーに頼む方法(つながると渡される)
    private var ask: ((ScreenRequestOp, TimeInterval) async throws -> Reply)?

    /// つながったとき。更新があるかを、ツールバーに出す
    func sync(_ ask: @escaping (ScreenRequestOp, TimeInterval) async throws -> Reply) {
        self.ask = ask
        refresh()
    }

    func closed() { (error, stuck) = (nil, nil) }

    func refresh() {
        guard !busy else { return }
        busy = true
        Task {
            let before = view
            unread = await send(.skills)
            // 様子が変わったら、前の失敗の理由は、もう当たらない
            if view != before { error = nil }
            busy = false
        }
    }

    func act(_ a: SkillPage.Act) {
        guard !busy else { return }
        busy = true
        Task {
            error = await send(a == .install ? .skillsInstall : .skillsRemove)
            // 変えたあとに様子を読めなかっただけのこともあるので、読み直す
            unread = error == nil ? nil : await send(.skills)
            busy = false
        }
    }

    /// セッションを1つ、同じ会話のまま起動し直す
    func relaunch(_ id: String) {
        guard !busy, let ask else { return }
        (busy, stuck) = (true, nil)
        Task {
            do {
                // 前のプロセスが終わるのを待ち、動き始めるまで見るので、期限は長めにする
                stuck = try await ask(.relaunch(ScreenRequestRelaunch(cols: 80, env: GarenneCLI.env, rows: 24, session: id)), 90).hint
            } catch {
                stuck = error.localizedDescription
            }
            busy = false
        }
    }

    /// 頼んで、様子を受け取る。だめなら、そのわけを返す
    private func send(_ op: ScreenRequestOp) async -> String? {
        guard let ask else { return "サーバーにつながっていない" }
        do {
            guard let got = try await ask(op, 20).skills else { return "サーバーが前のバージョン。アプリを終了して、開き直す" }
            if view != got { view = got }
            return nil
        } catch {
            return error.localizedDescription
        }
    }
}

extension SkillsView {
    /// 今年のものは、年を省く
    private static func day(_ ms: UInt64) -> String {
        let at = Date(timeIntervalSince1970: Double(ms) / 1000)
        let this = Calendar.current.isDate(at, equalTo: .now, toGranularity: .year)
        return at.formatted((this ? Date.FormatStyle.dateTime : .dateTime.year()).month().day().locale(Locale(identifier: "ja_JP")))
    }

    var page: SkillPage {
        let s: SkillPage.State = switch state {
        case .absent: .absent
        case .outdated: .outdated
        case .latest: .latest
        case .broken: .broken
        }
        return SkillPage(s, count: skills.count, since: installedMs.map(Self.day), trouble: trouble)
    }

    var list: SkillList {
        SkillList(version: version, bundled: bundled, path: path,
                  skills: skills.map { .init(title: $0.title, about: $0.about, roles: $0.roles) },
                  always: always.map { .init(title: $0.title, about: $0.about, path: $0.path) })
    }
}

/// することがあるときだけ、ツールバーに出す
struct SkillsBadge: View {
    /// 文も出すか(狭ければ、アイコンだけ)
    let text: Bool
    @ObservedObject private var state = SkillsState.shared
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        if let badge = state.view?.page.badge {
            Button { openWindow(id: SkillsState.window) } label: {
                if text { Label(badge, systemImage: "shippingbox").labelStyle(.titleAndIcon) } else { Label(badge, systemImage: "shippingbox") }
            }
            .help("\(badge)。押すと、\(SkillsState.title)を開く")
        }
    }
}

struct SkillsWindow: View {
    @ObservedObject private var state = SkillsState.shared
    @ObservedObject private var model = SessionsModel.shared

    var body: some View {
        Form {
            if let v = state.view {
                let (page, list) = (v.page, v.list)
                Section {
                    LabeledContent {
                        Button(page.button) { state.act(page.act) }
                            .modifier(Prominent(on: page.act == .install))
                            .disabled(state.busy)
                    } label: {
                        Text(page.title).font(.title3.bold())
                        Text(page.detail).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    }
                    if let e = state.error ?? state.unread {
                        Text(e).foregroundStyle(.red).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    }
                }
                Section("skill") {
                    ForEach(list.skills) { RowView(row: $0) }
                }
                Section {
                    ForEach(list.always) { RowView(row: $0) }
                } header: {
                    Text("いつも入っているもの")
                } footer: {
                    Text("無いと garenne が動かないので、外せない。")
                }
                let old = model.oldSkills
                // 止まって一覧から外れても、起動し直せなかった理由は残す
                if !old.isEmpty || state.stuck != nil {
                    Section {
                        ForEach(old) { r in
                            LabeledContent {
                                Button(SkillRelaunch.button) { state.relaunch(r.id) }.disabled(!r.enabled || state.busy)
                            } label: {
                                Text(r.name)
                                Text(r.note)
                            }
                        }
                        if let e = state.stuck {
                            Text(e).foregroundStyle(.red).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        }
                    } header: {
                        Text(SkillRelaunch.header)
                    } footer: {
                        Text(SkillRelaunch.footer)
                    }
                }
            } else {
                Text(state.unread ?? "サーバーにつながるのを待っている").foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .frame(width: 640)
        .frame(minHeight: 720)
        .task { state.refresh() }
        .onDisappear { state.closed() }
    }
}

/// 名前・説明・渡るロールか場所。場所は Finder で開ける
private struct RowView: View {
    let row: SkillList.Row

    var body: some View {
        LabeledContent {
            if let roles = row.roles { Text(roles) }
            if let path = row.path {
                Button("Finder で表示") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]) }
            }
        } label: {
            Text(row.title)
            Text(row.about)
            if let path = row.path {
                Text((path as NSString).abbreviatingWithTildeInPath).font(.callout.monospaced()).lineLimit(1).truncationMode(.middle)
                    .textSelection(.enabled).help(path)
            }
        }
    }
}

private struct Prominent: ViewModifier {
    let on: Bool
    func body(content: Content) -> some View {
        if on { content.buttonStyle(.borderedProminent) } else { content.buttonStyle(.bordered) }
    }
}

#if DEBUG
extension SelfTest {
    /// インストールの画面(GARENNE_SELFTEST=skills)。試し用のサーバーに、本当にインストールして、外す
    static func skills() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let state = SkillsState.shared
        func until(_ what: String, _ ok: () -> Bool) async {
            for _ in 0..<100 where !ok() { try? await Task.sleep(for: .milliseconds(100)) }
            log("SELFTEST \(ok() ? "ok" : "BAD") \(what)")
        }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && AppDelegate.isSkills($0) } }
        func item(_ m: NSMenu?) -> (NSMenu, Int)? {
            for (i, x) in (m?.items ?? []).enumerated() {
                if x.title == SkillsState.menuTitle, let m { return (m, i) }
                if let got = item(x.submenu) { return got }
            }
            return nil
        }
        func rest() async { try? await Task.sleep(for: .seconds(1)) }
        await until("absent") { state.view?.state == .absent }
        await rest()
        let main = NSApp.windows.first(where: AppDelegate.isMain)
        shoot(main, "\(shots)/1-toolbar.png")
        if let (menu, i) = item(NSApp.mainMenu) { menu.performActionForItem(at: i) } else { log("SELFTEST BAD no-menu") }
        await until("window") { window() != nil }
        await rest()
        shoot(window(), "\(shots)/2-absent.png")
        state.act(.install)
        await until("installed") { state.view?.state == .latest && state.view?.path != nil && !state.busy }
        await rest()
        shoot(window(), "\(shots)/3-latest.png")
        shoot(main, "\(shots)/4-toolbar-quiet.png")
        // 入れたものが読めなくなったら、わけが出て、ツールバーにも戻る
        if let p = state.view?.path { try? FileManager.default.moveItem(atPath: p, toPath: "\(p).\(UUID().uuidString)") }
        state.refresh()
        await until("broken") { state.view?.state == .broken && !state.busy }
        await rest()
        shoot(window(), "\(shots)/5-broken.png")
        state.act(.install)
        await until("installed again") { state.view?.state == .latest && !state.busy }
        // 前のバージョンの skill で動いているもの(一覧の見た目だけ。起動し直すのは、サーバーのテストで見る)
        let model = SessionsModel.shared
        let was = model.sessions
        model.sessions = [("idle", Role.lead), ("working", .implement)].map {
            SessionView(activity: AgentStatus(state: $0.0), agent: .claude, cwd: "/", id: "claude-\($0.0)", oldSkills: true, pty: "-", ptySock: "-",
                        role: $0.1, startedMs: 0, state: "running")
        }
        await rest()
        func scroll(_ v: NSView?) -> NSScrollView? { (v as? NSScrollView) ?? v?.subviews.lazy.compactMap { scroll($0) }.first }
        if let s = scroll(window()?.contentView), let d = s.documentView {
            d.scroll(NSPoint(x: 0, y: d.isFlipped ? d.bounds.maxY : 0))
        } else { log("SELFTEST BAD no-scroll") }
        await rest()
        shoot(window(), "\(shots)/6-older.png")
        // 起動し直せずに止まったあと
        model.sessions = []
        state.stuck = "止めたが、起動し直せなかった。会話は残っている。ターミナルのペインで / に移り、`claude --resume 0000` を実行すると続けられる"
        await rest()
        if let s = scroll(window()?.contentView), let d = s.documentView { d.scroll(NSPoint(x: 0, y: d.isFlipped ? d.bounds.maxY : 0)) }
        await rest()
        shoot(window(), "\(shots)/7-stuck.png")
        state.stuck = nil
        model.sessions = was
        state.act(.remove)
        await until("removed") { state.view?.state == .absent && !state.busy }
        window()?.close()
        log("SELFTEST done")
    }
}
#endif
