import AppKit
#if DEBUG
import Backstage
#endif
import Packaging
import SwiftUI

/// garenne の画面(試作)。窓にはペインだけを出し、ほかのセッションは ⌘P の切り替えの画面から呼び出す。
/// 画面のシェルは、PTY の持ち手のセッション(ID は terminal.id に覚える)。本体が立てたセッションには `garenne attach` でつなぐ。
/// 画面を閉じても、選び替えても、持ち手の中のセッションは生き残る。
@main
enum Entry {
    static func main() {
        // 使うプログラムの場所を書いて終わる(scripts/release.sh が、配る形のアプリを確かめる)。画面には触らない
        let args = CommandLine.arguments
        if args.count == 3, args[1] == "--print-program-path", let key = ["garenne": "GARENNE_BIN", "garenne-pty": "GARENNE_PTY"][args[2]] {
            guard let path = Launch.binary(args[2], envKey: key) else { exit(1) }
            print(path)
            exit(0)
        }
        GarenneApp.main()
    }
}

struct GarenneApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate

    init() {
        #if DEBUG
        // 窓を作る前に、環境を変える前に
        Backstage.enter()
        Backstage.needHush()
        #endif
        // 画面は誰のセッションでもない(エージェントのシェルから立てても、その ID で本体に頼まないように。
        // 画面のシェルとつなぐ子にも渡さない)
        unsetenv("GARENNE_SESSION_ID")
        // エージェントの会話の一時フォルダも、画面のシェルに渡さない(人が自分で決めた場所は残す)
        if ProcessInfo.processInfo.environment["CLAUDE_CODE_TMPDIR"]?.contains("/garenne/claude-tmp/") == true {
            unsetenv("CLAUDE_CODE_TMPDIR")
        }
        // Finder や Dock から立ち上げたときは、ログインシェルの PATH にそろえる
        LoginEnvironment.adopt()
        // 本体に頼む前に、自分の garenne を今のものにする(シェルのペインが無くても、古い版の本体を立てないように)
        Launch.claimCurrent()
    }

    var body: some Scene {
        // ウィンドウは1枚だけ(同じセッションに2枚つなぐと、片方の大きさがもう片方を描き直させるので。
        // ペインの間でも、同じセッションは1つのペインにしか開かない)
        Window("garenne", id: "main") {
            MainView()
        }
        .commands {
            // メニューの鍵は、ターミナルより先に効く(TerminalNSView.performKeyEquivalent)。
            // 手前のペインを動かす命令は、切り替えの画面を閉じてから動く(SwitcherState.command)。
            // ⌘W はウィンドウでなくペインを閉じる
            // 操作は Commands.swift の一覧に足す(コマンドパレットにも同じものが出る)
            CommandGroup(replacing: .appInfo) { CommandItems(.about) }
            CommandGroup(replacing: .newItem) {
                CommandItems(.newSpace)
                CommandItems(.new)
            }
            CommandGroup(replacing: .saveItem) { CommandItems(.close) }
            CommandGroup(after: .pasteboard) { CommandItems(.edit) }
            CommandGroup(before: .toolbar) { CommandItems(.view) }
            CommandMenu("セッション") {
                CommandItems(.sessions)
                Divider()
                CommandItems(.sessionSettings)
            }
            CommandMenu("ペイン") {
                CommandItems(.panes)
                Divider()
                CommandItems(.workspaces)
            }
        }
        Window(PhoneText.title, id: PhoneState.window) { PhoneWindow() }
            .windowResizability(.contentSize)
            .defaultLaunchBehavior(.suppressed)
            .restorationBehavior(.disabled)
            .commandsRemoved()
        Window(SkillsState.title, id: SkillsState.window) { SkillsWindow() }
            .windowResizability(.contentSize)
            .defaultLaunchBehavior(.suppressed)
            .restorationBehavior(.disabled)
            .commandsRemoved()
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    /// アプリを手前に出す(試しのあいだは、Backstage が止める)
    @MainActor static func comeForward() { NSApp.activate() }

    /// 作業の窓か(スマホの口の窓や、小さい窓でなく)
    @MainActor static func isMain(_ w: NSWindow?) -> Bool { w?.identifier?.rawValue.hasPrefix("main") ?? false }
    /// スマホの口の窓か(題は、ターミナルの中のプログラムが同じものにできるので、題では見分けない)
    @MainActor static func isPhone(_ w: NSWindow?) -> Bool { w?.identifier?.rawValue.hasPrefix(PhoneState.window) ?? false }
    /// エージェントに入れるもののウィンドウか
    @MainActor static func isSkills(_ w: NSWindow?) -> Bool { w?.identifier?.rawValue.hasPrefix(SkillsState.window) ?? false }
    /// 作業のウィンドウの横に出す、設定のウィンドウか
    @MainActor static func isSide(_ w: NSWindow?) -> Bool { isPhone(w) || isSkills(w) }

    func applicationWillFinishLaunching(_ notification: Notification) { MainActor.assumeIsolated { HandedInbox.shared.start() } }

    func applicationDidFinishLaunching(_ notification: Notification) {
        // swift run で .app の外から動かしても、前に出る普通のアプリとして振る舞う
        NSApp.setActivationPolicy(.regular)
        Self.comeForward()
        RunLog.start()
        _ = GhosttyRuntime.shared
        Quote.shared.start()
        Launch.finishClosing()
        // 作業の窓を閉じたら、スマホの口の窓も閉じて終わる(残すと、通知を押しても、見えない窓の中で開いてしまう)
        NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: nil, queue: .main) { n in
            MainActor.assumeIsolated {
                guard Self.isMain(n.object as? NSWindow) else { return }
                NSApp.windows.filter(Self.isSide).forEach { $0.close() }
            }
        }
        MainActor.assumeIsolated { Notifier.shared.start() }
        #if DEBUG
        SelfTest.run()
        #endif
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    /// 取り消せる間に終わるなら、その答えを送り終えてから終わる
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        let model = SessionsModel.shared, last = AnswerState.shared.pending?.ask.id
        AnswerState.shared.flush()
        // もう送り始めているものも待つ。一度やめたのに、また終えようとしたなら、待たずに終わる
        let ids = model.answering.union(last.map { [$0] } ?? []).subtracting(model.quitStopped)
        guard !ids.isEmpty else { return .terminateNow }
        Task { @MainActor in
            for _ in 0..<150 where !model.answering.isDisjoint(with: ids) { try? await Task.sleep(for: .milliseconds(100)) }
            // 通っていなければ、終わるのをやめて見せる。窓を閉じて終わるところなら、見せる窓が無い
            let bad = ids.first { model.unanswered[$0] != nil || model.answering.contains($0) }
            let main = NSApp.windows.first { Self.isMain($0) && ($0.isVisible || $0.isMiniaturized || NSApp.isHidden) }
            guard let bad, let main else { return sender.reply(toApplicationShouldTerminate: true) }
            model.quitStopped.formUnion(ids)
            NSApp.unhide(nil)
            if main.isMiniaturized { main.deminiaturize(nil) }
            AnswerState.shared.open(bad)
            model.error = model.unanswered[bad] ?? "答えが届いたか、まだ分からない"
            sender.reply(toApplicationShouldTerminate: false)
        }
        return .terminateLater
    }

    func applicationWillTerminate(_ notification: Notification) {
        // まとめて書き出すのを待たずに、並べ方を保つ
        MainActor.assumeIsolated { Workspace.shared.flush() }
        RunLog.end()
    }
}

struct MainView: View {
    @ObservedObject private var model = SessionsModel.shared
    @ObservedObject private var ws = Workspace.shared
    @ObservedObject private var window = WindowWidth.shared
    @AppStorage(StatusBarState.key) private var bar = true
    /// タスクの進み具合を、ツールバーの空きに置ける窓の幅(これより狭いと、ツールバーは項目ごと隠すので、ペインの上に1行取る)
    private static let wide: CGFloat = 1020
    /// ツールバーの真ん中に置くときに、左右のもの(窓のボタンとワークスペース・右の印)に残す幅。足りないと、macOS がそれらを隠す
    private static let others: CGFloat = 710

    var body: some View {
        let width = window.value
        let task = model.task(of: ws.focusedPane?.content)
        let inToolbar = width >= Self.wide
        // ツールバーに入りきらないと、macOS は項目ごと隠す。操作されていることと、切るボタンが見えなくならないように、入らなければ
        // ペインの上に重ねて出す(行を取ると、ターミナルの大きさが変わるので)
        let middle: CGFloat = task != nil && inToolbar ? Self.wide - Self.others : 0
        let badge = width >= Self.others + OperatingBadge.width + middle
        // 普段はペインだけを出す(ほかのセッションは並べず、⌘P の切り替えの画面から呼び出す)
        VStack(spacing: 0) {
            PaneNodeView(node: ws.root, model: model, edges: PaneEdges(leading: true, trailing: true, bottom: !bar))
                .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .global) }) { OverviewState.shared.area = $0 }
            // ペインの枠の外に、少しすき間を取る
            .padding([.top, .horizontal], PaneFrame.gap)
            .padding(.bottom, bar ? 2 : PaneFrame.gap)
            if bar { StatusBar(model: model) }
        }
            .safeAreaInset(edge: .top, spacing: 0) {
                // タスクでないペインに移っても、行は空けたままにする(移るたびにターミナルの大きさが変わり、中のプログラムが
                // 描き直すので)。開いているタスクが無ければ取らない
                if !inToolbar, model.tasks.contains(where: { !($0.closed ?? false) }) {
                    ZStack(alignment: .leading) {
                        Color.clear
                        if let task { FocusedTaskProgress(model: model, task: task) }
                    }
                    .frame(height: 18).padding(.horizontal, 12)
                }
            }
            // ツールバーの下には描かない(下の縁だけ、ウィンドウの端まで使う)
            .ignoresSafeArea(edges: .bottom)
            .frame(minWidth: 420, minHeight: 360)
            // ステータスバーを消していても、窓口が受け取れていないことは出す
            .overlay(alignment: .bottom) { if !bar { DeskOverlay().padding(.bottom, model.error == nil ? 16 : 52) } }
            .overlay { OverviewOverlay(model: model) }
            .overlay { KanbanOverlay(model: model) }
            .overlay { AnswerOverlay(model: model) }
            .overlay { SwitcherOverlay(model: model) }
            .overlay { PaletteOverlay() }
            .overlay { SheetOverlay() }
            // 角には、答える画面や看板やサイドバーの、閉じるボタンがある
            .overlay(alignment: .top) {
                if !badge {
                    FloatingOperatingBadge(model: model)
                }
            }
            .background { WorkspaceAlerts() }
            .overlay(alignment: .bottom) {
                if let e = model.error {
                    Text(e).font(.caption).foregroundStyle(.red).padding(.horizontal, 12).padding(.vertical, 6)
                        .glassEffect(.regular, in: Capsule())
                        .padding(.bottom, 16 + (bar ? StatusBarState.height : 0))
                        .onTapGesture { model.error = nil }
                }
            }
            .overlay(alignment: .bottom) {
                if model.error == nil, let n = ws.notice {
                    Text(n).font(.caption).padding(.horizontal, 12).padding(.vertical, 6)
                        .glassEffect(.regular, in: Capsule())
                        .padding(.bottom, 16 + (bar ? StatusBarState.height : 0))
                        .allowsHitTesting(false)
                }
            }
            .onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { window.value = $0 }
            // 窓の後ろも少し透かす(ペインの隙間と、重ねたもののガラスに透ける)
            .containerBackground(.ultraThinMaterial, for: .window)
            // タスクの題を出すあいだは、窓の題(ターミナルの題)を出さない
            .toolbar(removing: task != nil && inToolbar ? .title : nil)
            .toolbar {
                ToolbarItem(placement: .navigation) { WorkspaceMenu() }
                // ターミナルの行を減らさないように、ツールバーの空いているところに置く
                if let task, inToolbar {
                    ToolbarItem(placement: .principal) {
                        FocusedTaskProgress(model: model, task: task)
                            .frame(width: width - Self.others - (badge && !model.operating.isEmpty ? OperatingBadge.width : 0))
                    }
                    .sharedBackgroundVisibility(.hidden)
                }
                ToolbarItem(placement: .primaryAction) { if badge { OperatingBadge(model: model) } }
                ToolbarItem(placement: .primaryAction) { SkillsBadge() }
                ToolbarItem(placement: .primaryAction) { WaitingBadge(model: model) }
                ToolbarItem(placement: .primaryAction) { BoardBadge() }
                ToolbarItem(placement: .primaryAction) { SwitcherButton() }
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        Button("Claude Code") { model.start(.claude) }
                        Button("Codex") { model.start(.codex) }
                    } label: {
                        Label("立てる", systemImage: "plus")
                    }
                }
            }
            .onAppear {
                model.watched = ws.openSessions
                model.visible = ws.visibleSessions
            }
            .onChange(of: ws.openSessions) { _, v in model.watched = v }
            .onChange(of: ws.visibleSessions) { _, v in model.visible = v }
    }
}

/// ターミナルが起動するコマンドを組み立てる
enum Launch {
    /// 前からある画面のシェルのキー(ID のファイルは terminal.id のまま)
    static let mainShell = "main"

    static func command(for content: PaneContent) -> String {
        switch content {
        case .shell(let key): command(shell: key)
        case .session(let id): command(attach: id)
        case .viewer, .ask: message("このペインに、ターミナルは無い")
        }
    }

    /// 本体が立てたそのセッションにつなぐ
    static func command(attach id: String) -> String {
        guard let garenne = binary("garenne", envKey: "GARENNE_BIN") else {
            return message(notFound("garenne", envKey: "GARENNE_BIN"))
        }
        return [garenne, "attach", id].map(shellQuote).joined(separator: " ")
    }

    /// 見つからないときの案内(.app はリポジトリの result を見ないので、包み直すよう案内する)
    static func notFound(_ name: String, envKey: String) -> String {
        if Bundle.main.bundleURL.pathExtension == "app" {
            return "\(name) が見つからない。リリースから取ったものなら、一緒に入っていた core フォルダの隣に置く。リポジトリなら scripts/app.sh を流して包み直す。または、\(envKey)=<\(name) の場所> を付けて起動する"
        }
        return "\(name) が見つからない。リポジトリで nix build .#garenne を流すか、\(envKey)=<\(name) の場所> を付けて起動する"
    }

    static func message(_ msg: String) -> String {
        // 終了コードは garenne-pty 自身の失敗と同じ 125 にする(シェルのペインでも閉じずに、案内を読めるように)
        ["/bin/sh", "-c", "printf '%s\\n' \"$0\"; exit 125", msg].map(shellQuote).joined(separator: " ")
    }

    /// garenne-pty open --id-file <画面の ID のファイル> -- <シェル> -l。libghostty はこれをシェルの文として起動する
    static func command(shell key: String) -> String {
        guard let pty = binary("garenne-pty", envKey: "GARENNE_PTY") else {
            // 見つからなければ、何をすればよいかをターミナルに出す
            return message(notFound("garenne-pty", envKey: "GARENNE_PTY"))
        }
        let shell = ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh"
        let changes = hidden() + shellEnv(shell: shell)
        return ((changes.isEmpty ? [] : ["/usr/bin/env"] + changes) + [pty, "open", "--id-file", idFile(shell: key), "--cwd", FileManager.default.currentDirectoryPath, "--", shell, "-l"])
            .map(shellQuote).joined(separator: " ")
    }

    /// 包んだ画面(.app)が、組になっている garenne(`packagedPath`)を使っていれば、それを今のもの(本体を
    /// 立てるときに使う)にする。使っている garenne がそれと違う(`GARENNE_BIN` や PATH で別のものを
    /// 指した)ときと、リポジトリから立てた開発版の画面は、今のものを差し替えない(このときは何も呼ばない)
    /// 決めたあとで、前の版の garenne で動いている本体があれば、裏で止めて今の garenne で立て直す(画面を更新したあとに、
    /// 前の版の本体が動き続けないように。セッションは持ち手の中で動き続け、画面はつなぎ直す)
    static func claimCurrent() {
        guard let garenne = binary("garenne", envKey: "GARENNE_BIN"), packaged(garenne) else { return }
        guard setup(garenne) != nil else { return }
        DispatchQueue.global(qos: .utility).async { _ = run(garenne, ["restart-stale-core"]) }
    }

    private static func packaged(_ garenne: String) -> Bool {
        Bundle.main.bundleURL.pathExtension == "app"
            && packagedPath("garenne", envKey: "GARENNE_BIN") == garenne
    }

    private static func setup(_ garenne: String) -> String? {
        run(garenne, ["shell-setup"] + (packaged(garenne) ? ["--current"] : []))
    }

    /// シェルに渡さない環境(`/usr/bin/env` の `-u`)。libghostty は、使うリソースの場所をシェルにも渡す。配る形のアプリの中には
    /// シェルの統合を入れていないので(scripts/app-bundle.sh)、渡すと、Ghostty の説明どおりにそれを読む人の設定が、無いファイルを探す
    private static func hidden() -> [String] {
        let dir = ProcessInfo.processInfo.environment["GHOSTTY_RESOURCES_DIR"] ?? GhosttyRuntime.resourcesDir()
        return FileManager.default.fileExists(atPath: dir + "/shell-integration") ? [] : ["-u", "GHOSTTY_RESOURCES_DIR"]
    }

    /// シェルに足す環境(`/usr/bin/env` の `K=V …`)。人がシェルで打った `claude`・`codex` を garenne のラッパーに通し、
    /// mod や hook を付けて立てるため(`garenne shell-setup` がラッパーを用意し、差し替える環境を返す)。
    /// garenne が見つからない・用意できないときは、何も足さない(シェルはそのまま使える)
    private static func shellEnv(shell: String) -> [String] {
        guard let garenne = binary("garenne", envKey: "GARENNE_BIN"),
              let out = setup(garenne),
              let env = try? JSONSerialization.jsonObject(with: Data(out.utf8)) as? [String: String] else { return [] }
        // ZDOTDIR の差し替えは zsh のときだけ(ほかのシェルには、PATH の先頭に置くだけ)
        let zsh = (shell as NSString).lastPathComponent == "zsh"
        return env.filter { zsh || ($0.key != "ZDOTDIR" && $0.key != "GARENNE_ZDOTDIR_ORIG") }
            .sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }
    }

    /// 自分だけが使えるフォルダ(0700)を作る。途中のフォルダも同じ。もうあれば、そのまま使う(権限は変えない)
    static func privateDir(_ path: String) throws {
        try FileManager.default.createDirectory(atPath: path, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
    }

    /// 画面のものを置くところ($XDG_STATE_HOME/garenne/screen)
    static func stateDir() -> String {
        let env = ProcessInfo.processInfo.environment
        let state = env["XDG_STATE_HOME"].flatMap { $0.hasPrefix("/") ? $0 : nil }
            ?? (NSHomeDirectory() + "/.local/state")
        return "\(state)/garenne/screen"
    }

    /// ターミナル(libghostty の surface)を立てるフォルダ。Ghostty は、⌘クリックされた相対のパスを、このフォルダからつないで、あれば
    /// 絶対のパスにして渡してくる。シェルは持ち手の中の別のフォルダにいるので、つなぐと違うファイルになる。何も無い(`..` で
    /// 上がっても無い)フォルダにして、出ていたままの文字を受け取る。シェルのフォルダは、持ち手に `--cwd` で渡す
    static func surfaceDir() -> String {
        let dir = stateDir() + "/surface/-/-/-/-"
        return (try? privateDir(dir)) != nil ? dir : FileManager.default.currentDirectoryPath
    }

    /// 画面のシェルがつなぐセッションの ID を覚えるファイル。セッションに名前は無く、どれが画面のものかは画面が覚える
    static func idFile(shell key: String) -> String {
        stateDir() + (key == mainShell ? "/terminal.id" : "/terminal-\(key).id")
    }

    /// シェルのペインがつないでいる、持ち手のセッションの ID(ID のファイルがまだ無ければ nil)
    static func shellPty(_ key: String) -> String? {
        (try? String(contentsOfFile: idFile(shell: key), encoding: .utf8))?
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// 閉じたシェルのペインの、持ち手のセッションを止めて、ID のファイルを消す。
    /// 片付けの記録(キー)を、その場で先に書く(途中でアプリが終わっても、次に立ち上げたときに続ける)。
    /// 記録が残っているあいだは、そのキーを新しいシェルに使い直さない(同じ ID のファイルを読んで、新しい
    /// シェルを止めてしまわないように)
    static func killShell(_ key: String) {
        Closing.add(key)
        DispatchQueue.global().async { cleanUp(key) }
    }

    /// 持ち手の中のシェルの様子。unknown は、持ち手とやりとりできない・ID が分からない
    enum ShellState { case running, ended, unknown }

    /// シェルのペインの子が終わったとき、そのシェルが持ち手の中で終わったか(終了コードが記録されているか)を
    /// 確かめて、主スレッドで答える。確かめられないときは false
    static func shellEnded(_ key: String, answer: @escaping @MainActor (Bool) -> Void) {
        shellState(key) { answer($0 == .ended) }
    }

    /// シェルが持ち手の中で動いているかを確かめて、主スレッドで答える
    static func shellState(_ key: String, answer: @escaping @MainActor (ShellState) -> Void) {
        let file = idFile(shell: key)
        DispatchQueue.global().async {
            var state = ShellState.unknown
            if let pty = binary("garenne-pty", envKey: "GARENNE_PTY"),
               let id = (try? String(contentsOfFile: file, encoding: .utf8))?
                   .trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty,
               let out = run(pty, ["list"]),
               let list = try? JSONSerialization.jsonObject(with: Data(out.utf8)) as? [[String: Any]] {
                // 終了コードが記録されているか、一覧から外れている(持ち手は終わったものを新しい順に少しだけ残す)
                let s = list.first { $0["id"] as? String == id }
                state = s == nil || s?["exit"] is NSNumber ? .ended : .running
            }
            DispatchQueue.main.async { MainActor.assumeIsolated { answer(state) } }
        }
    }

    /// ペインの作業フォルダを、前から順に見て、最初に分かったものを主スレッドで答える(どれも分からなければホーム)。
    /// シェルは、持ち手の中のシェルのプロセスの、今の作業フォルダ。本体が立てたセッションは、立てたときのフォルダ
    @MainActor
    static func folder(of panes: [Pane], answer: @escaping @MainActor (String) -> Void) {
        enum Source { case path(String), pty(String) }
        let sources = panes.compactMap { p -> Source? in
            switch p.content {
            case .shell(let key): shellPty(key).map { .pty($0) }
            case .session(let id): SessionsModel.shared.sessions.first { $0.id == id }.map { .path($0.cwd) }
            case .viewer(let v): .path(v.root)
            case .ask: nil
            }
        }
        DispatchQueue.global(qos: .userInitiated).async {
            // 持ち手に聞くのは、要るときに1度だけ
            lazy var list: [[String: Any]] = {
                guard let pty = binary("garenne-pty", envKey: "GARENNE_PTY"), let out = run(pty, ["list"]) else { return [] }
                return (try? JSONSerialization.jsonObject(with: Data(out.utf8)) as? [[String: Any]]) ?? []
            }()
            var found = NSHomeDirectory()
            for s in sources {
                let path: String? = switch s {
                case .path(let p): p
                case .pty(let id):
                    list.first { $0["id"] as? String == id && !($0["exit"] is NSNumber) }
                        .flatMap { ($0["pid"] as? NSNumber)?.int32Value }.flatMap(workingFolder(of:))
                }
                var d: ObjCBool = false
                if let path, FileManager.default.fileExists(atPath: path, isDirectory: &d), d.boolValue {
                    found = path
                    break
                }
            }
            let root = found
            DispatchQueue.main.async { MainActor.assumeIsolated { answer(root) } }
        }
    }

    /// 持ち手の中で動いているシェルの PID(持ち手のセッションの ID から引く)
    static func shellPids() -> [String: Int32] {
        guard let pty = binary("garenne-pty", envKey: "GARENNE_PTY"), let out = run(pty, ["list"]),
              let list = try? JSONSerialization.jsonObject(with: Data(out.utf8)) as? [[String: Any]] else { return [:] }
        return list.reduce(into: [:]) { all, s in
            if let id = s["id"] as? String, !(s["exit"] is NSNumber), let pid = (s["pid"] as? NSNumber)?.int32Value { all[id] = pid }
        }
    }

    /// プロセスの今の作業フォルダ
    static func workingFolder(of pid: Int32) -> String? {
        var info = proc_vnodepathinfo()
        let size = Int32(MemoryLayout<proc_vnodepathinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDVNODEPATHINFO, 0, &info, size) == size else { return nil }
        let path = withUnsafeBytes(of: info.pvi_cdir.vip_path) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
        return path.isEmpty ? nil : path
    }

    /// 立てたことのあるシェルのキー(ID のファイルがあるもの)
    static func shellKeys() -> [String] {
        ((try? FileManager.default.contentsOfDirectory(atPath: stateDir())) ?? []).compactMap { name in
            if name == "terminal.id" { return mainShell }
            guard name.hasPrefix("terminal-"), name.hasSuffix(".id") else { return nil }
            return String(name.dropFirst("terminal-".count).dropLast(".id".count))
        }.sorted()
    }

    /// 答えが通っていないので、終わるのを一度やめたか(次に頼まれると終わる)。アプリを外から閉じる `scripts/app-swap.sh` が、頼む前に見る
    static func noteQuitStopped(_ on: Bool) {
        let file = stateDir() + "/quit-stopped"
        guard on else { return _ = try? FileManager.default.removeItem(atPath: file) }
        try? privateDir(stateDir())
        try? Data("\(ProcessInfo.processInfo.processIdentifier)\n".utf8).write(to: URL(fileURLWithPath: file), options: .atomic)
    }

    /// 前に立ち上げていたときに片付け終わらなかったシェルを、片付け直す
    @MainActor
    static func finishClosing() {
        // 並べ方にもデタッチの一覧にも無いシェルの ID のファイル(並べ方を書き出す前に落ちた、など)も片付けに回す
        // (並べ方が読めなかったときは、全部デタッチの一覧に入っている)
        let used = Set(Workspace.shared.spaces.flatMap { $0.root.panes }.compactMap {
            if case .shell(let k) = $0.content { k } else { nil }
        } + Workspace.shared.detached)
        for key in shellKeys() where !used.contains(key) { Closing.add(key) }
        let keys = Closing.all()
        guard !keys.isEmpty else { return }
        DispatchQueue.global().async { keys.forEach(cleanUp) }
    }

    /// キーのシェルを片付ける。済めば記録を消す。持ち手とやりとりできなければ、記録を残して次に回す
    private static func cleanUp(_ key: String) {
        let file = idFile(shell: key)
        // garenne-pty が見つからなければ、記録を残して次に立ち上げたときにやり直す(一時的に見つからないだけで、
        // 止めるべきシェルを忘れないように)
        guard let pty = binary("garenne-pty", envKey: "GARENNE_PTY") else { return }
        // 立ち上がりの途中なら、ID のファイルができるのを待つ(10 秒まで。できなければ、立てる前に終わった)
        var exists = false
        for _ in 0..<50 {
            if FileManager.default.fileExists(atPath: file) {
                exists = true
                break
            }
            Thread.sleep(forTimeInterval: 0.2)
        }
        guard exists else {
            forget(key)
            return
        }
        // garenne-pty open は、ID を書き終えるまで ID のファイルに鍵をかけている。同じ鍵を取ってから読む。
        // ファイルを作ってから鍵をかけるまでの合間に読むと空なので、空なら少し待って読み直す(10 秒まで)
        var id: String?
        let deadline = Date().addingTimeInterval(30)
        while Date() < deadline {
            id = readID(file, until: deadline)
            if id != nil { break }
            Thread.sleep(forTimeInterval: 0.2)
        }
        guard let id else {
            try? FileManager.default.removeItem(atPath: file)
            forget(key)
            return
        }
        guard removeFromHolder(pty, id) else { return }
        try? FileManager.default.removeItem(atPath: file)
        forget(key)
    }

    /// 片付けの記録を消す。その前に、ペインを外した並べ方を書き出す(そのあと強制終了しても、閉じたペインが
    /// 戻らないように)
    private static func forget(_ key: String) {
        DispatchQueue.main.sync { MainActor.assumeIsolated { Workspace.shared.flush() } }
        Closing.remove(key)
    }

    /// ID のファイルの鍵を取って(期限まで待つ)、中の ID を読む。空なら nil
    private static func readID(_ file: String, until deadline: Date) -> String? {
        let fd = open(file, O_RDONLY | O_NOFOLLOW)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        while flock(fd, LOCK_EX | LOCK_NB) != 0, Date() < deadline {
            Thread.sleep(forTimeInterval: 0.1)
        }
        let id = ((try? String(contentsOfFile: file, encoding: .utf8)) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return id.isEmpty ? nil : id
    }

    /// 持ち手の kill は、動いているものを止め、止まったものを一覧から外す。一覧から消えるまで繰り返す
    /// (SIGHUP を無視するシェルは、持ち手が少しあとで SIGKILL を送るまで止まらない)。
    /// 一覧から消えたのを確かめられたときだけ true(持ち手とやりとりできなければ false)
    private static func removeFromHolder(_ pty: String, _ id: String) -> Bool {
        for _ in 0..<8 {
            _ = run(pty, ["kill", id])
            guard let list = run(pty, ["list"]) else { return false }
            if !list.contains("\"\(id)\"") { return true }
            Thread.sleep(forTimeInterval: 1)
        }
        return false
    }

    /// 片付け途中のシェルのキー($XDG_STATE_HOME/garenne/screen/closing。1行に1つ)
    enum Closing {
        private static let lock = NSLock()
        private static var file: String { stateDir() + "/closing" }

        static func all() -> [String] {
            lock.lock()
            defer { lock.unlock() }
            return read()
        }

        static func contains(_ key: String) -> Bool { all().contains(key) }
        static func add(_ key: String) { change { $0.contains(key) ? $0 : $0 + [key] } }
        static func remove(_ key: String) { change { $0.filter { $0 != key } } }

        private static func read() -> [String] {
            ((try? String(contentsOfFile: file, encoding: .utf8)) ?? "").split(separator: "\n").map(String.init)
        }

        private static func change(_ f: ([String]) -> [String]) {
            lock.lock()
            defer { lock.unlock() }
            let next = f(read())
            try? privateDir(stateDir())
            if next.isEmpty {
                try? FileManager.default.removeItem(atPath: file)
            } else {
                try? (next.joined(separator: "\n") + "\n").write(toFile: file, atomically: true, encoding: .utf8)
            }
        }
    }

    /// プログラムを動かして、標準出力を返す(動かせない・失敗したら nil)
    private static func run(_ program: String, _ args: [String]) -> String? {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: program)
        p.arguments = args
        let out = Pipe()
        p.standardOutput = out
        p.standardError = FileHandle.nullDevice
        // 終わりは waitUntilExit で待たない(waitUntilExit は待つあいだに主スレッドの run loop を回す。SwiftUI が
        // ペインを組み立てている最中に回すと、窓の描き直しが割り込んで SwiftUI の更新が輪になり、ツールバー
        // などの描き直しが壊れる)
        let done = DispatchSemaphore(value: 0)
        p.terminationHandler = { _ in done.signal() }
        guard (try? p.run()) != nil else { return nil }
        let data = out.fileHandleForReading.readDataToEndOfFile()
        done.wait()
        // 失敗した(持ち手とやりとりできない、など)ときは、空の出力と区別して nil にする
        guard p.terminationStatus == 0 else { return nil }
        return String(decoding: data, as: UTF8.self)
    }

    /// この画面と組になっている `name` の場所。`.app` に包んだときに Info.plist に書いたもの。書いていなければ(GitHub の
    /// リリース)、一緒に配られた本体のもの(Packaging)
    private static func packagedPath(_ name: String, envKey: String) -> String? {
        if let written = Bundle.main.object(forInfoDictionaryKey: "Garenne" + envKey) as? String {
            return written.hasPrefix("/") && isProgram(written) ? written : nil
        }
        guard let path = releasedCore?.appendingPathComponent("bin/\(name)").path else { return nil }
        return isProgram(path) ? path : nil
    }

    /// 配布版の本体のフォルダ。アプリの中身から求めるので、1度だけ探す(動いているあいだに、別の版に置き換わっても変えない)
    private static let releasedCore = Packaging.core(app: Bundle.main.bundleURL, env: ProcessInfo.processInfo.environment, home: NSHomeDirectory())

    /// プログラムの場所:`envKey` の環境変数、無ければ画面と組になっているもの(`packagedPath`。そこに無ければ
    /// 次へ)、無ければ PATH、無ければこのリポジトリの result/bin(nix build の置き場)
    static func binary(_ name: String, envKey: String) -> String? {
        let env = ProcessInfo.processInfo.environment
        // 相対パスは、画面を起動した作業フォルダで解決する(ターミナルの子は別の場所から起動される)
        let here = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        func absolute(_ p: String) -> String { URL(fileURLWithPath: p, relativeTo: here).standardizedFileURL.path }
        // 指定があれば、それだけを見る(指定先に無ければ、ほかを探さずに案内を出す)
        if let explicit = env[envKey], !explicit.isEmpty {
            let path = absolute(explicit)
            return isProgram(path) ? path : nil
        }
        // 包んだときの場所は Info.plist から読む(環境変数にすると、ペインのシェルや、その中で立てた開発版の画面にも
        // 受け継がれるので)
        if let packaged = packagedPath(name, envKey: envKey) { return packaged }
        // PATH の空の項目は作業フォルダのこと(シェルと同じ)。ペインの中から立てたときは、ラッパーの置き場
        // (GARENNE_WRAP_DIR の1つ上、wrap/bin と wrap/cli/…)の下を飛ばす(そこの garenne は、ペインを開いた画面のもの。
        // 開発版の画面が、それを拾わないように)。シンボリックリンクをたどってから比べる
        func resolved(_ p: String) -> String { URL(fileURLWithPath: p).resolvingSymlinksInPath().standardizedFileURL.path }
        let wrapRoot = env["GARENNE_WRAP_DIR"].map { resolved((absolute($0) as NSString).deletingLastPathComponent) }
        for dir in (env["PATH"] ?? "").split(separator: ":", omittingEmptySubsequences: false) {
            let dirPath = resolved(absolute(dir.isEmpty ? "." : String(dir)))
            if let wrapRoot, dirPath == wrapRoot || dirPath.hasPrefix(wrapRoot + "/") { continue }
            let candidate = absolute((dir.isEmpty ? "." : String(dir)) + "/" + name)
            if isProgram(candidate) { return candidate }
        }
        // .app のときは、リポジトリの result を探さない(ただの nix build で別のものを指すので)
        if Bundle.main.bundleURL.pathExtension == "app" { return nil }
        // swift run の実行ファイルは app/.build/ の下にある。そこから上へたどり、リポジトリの result/bin を探す
        var dir = URL(fileURLWithPath: CommandLine.arguments[0], relativeTo: here).standardizedFileURL
            .resolvingSymlinksInPath().deletingLastPathComponent()
        for _ in 0..<8 {
            let built = dir.appendingPathComponent("result/bin/" + name).path
            if isProgram(built) { return built }
            let parent = dir.deletingLastPathComponent()
            if parent.path == dir.path { break }
            dir = parent
        }
        return nil
    }

    static func isProgram(_ path: String) -> Bool {
        var isDir: ObjCBool = false
        return FileManager.default.fileExists(atPath: path, isDirectory: &isDir) && !isDir.boolValue
            && FileManager.default.isExecutableFile(atPath: path)
    }

    static func shellQuote(_ s: String) -> String {
        "'" + s.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}

/// 版は `garenne --version` と同じもの(scripts/app.sh が Info.plist に書く)。既定の表示では、日付の後ろに組み立ての番号が
/// 出るので、代わりに版をそのまま出す
@MainActor func showAbout() {
    let version = Bundle.main.object(forInfoDictionaryKey: "GarenneVersion") as? String
    NSApp.orderFrontStandardAboutPanel(options: [
        .applicationVersion: version ?? "版の記録なし(swift で組み立てたもの)",
        .version: "",
    ])
    NSApp.activate()
}
