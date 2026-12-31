import AppKit
import SwiftUI

/// 操作のキー(⌘⇧D など)。メニューに付けるものと、パレットに出す文を、同じところから作る
struct CommandKey {
    let key: KeyEquivalent
    let modifiers: EventModifiers

    init(_ key: Character, _ modifiers: EventModifiers = .command) { (self.key, self.modifiers) = (KeyEquivalent(key), modifiers) }

    /// メニューと同じ並び(⌃⌥⇧⌘)の文
    var label: String {
        [(EventModifiers.control, "⌃"), (.option, "⌥"), (.shift, "⇧"), (.command, "⌘")]
            .filter { modifiers.contains($0.0) }.map(\.1).joined() + String(key.character).uppercased()
    }
}

/// 操作を使うところ
enum AppSpot: String, CaseIterable {
    case terminal = "ターミナル", viewer = "ビューワー", answer = "答えるモード", kanban = "看板", overview = "ワークスペースの一覧"
    static let everywhere = Set(allCases)
}

/// キーを割り当てた操作でない技(⌘クリックなど)。パレットからは使えない。操作とキーの一覧(チートシート)を作るときに出すもので、
/// まだどこにも出していない
struct AppTip: Identifiable {
    let id: String
    let title: String
    let about: String
    /// どうするか(「⌘ を押しながらクリック」など)
    let how: String
    let spots: Set<AppSpot>
}

/// 画面の操作の1つ。メニューとコマンドパレット(⌘⇧P)の両方が、`Commands.all` から作る(片方だけに足し忘れないように)
@MainActor
struct AppCommand: Identifiable {
    /// パレットの分け方。上から、この順に並べる
    enum Group: String, CaseIterable {
        case session = "セッション", pane = "ペイン", workspace = "ワークスペース", app = "画面"
    }

    /// メニューの場所。無いものは、パレットだけに出す
    enum Place { case about, newSpace, new, close, edit, view, sessions, sessionSettings, panes, workspaces }

    /// 記録に残す名前(変えると、最近使ったものと数が続かなくなる)
    let id: String
    let title: String
    /// 何が起きるかの1行(パレットでは、行にポインタを置くと出る)
    let about: String
    let group: Group
    var place: Place?
    var key: CommandKey?
    /// どこにいるときに使えるか。メニューの操作は、重ねた画面を閉じてから動くので、ふつうはどこでも使える
    var spots: Set<AppSpot> = AppSpot.everywhere
    /// 絞り込みに当てる別名:読み(ひらがな。ローマ字はここから作る)と、英語の名前
    let words: String
    /// 題の横に添える、いまの様子(ワークスペースの名前など)
    var detail: () -> String? = { nil }
    /// 入り切りするものの、いまの様子
    var isOn: (() -> Bool)?
    /// いま使えるか。パレットでは薄く出し、選べなくする(どのキーかは見えるように)。メニューはいつも押せる
    /// (止めると、そのキーがターミナルに入るので)
    var isReady: () -> Bool = { true }
    /// いまは無いもの(使っていない番号のワークスペース)。パレットに出さない
    var isMissing: () -> Bool = { false }
    let run: (OpenWindowAction) -> Void
}

@MainActor
enum Commands {
    static let all: [AppCommand] = sessions + panes + workspaces + app

    static let tips: [AppTip] = [
        AppTip(id: "select-in-program", title: "マウスを受けるプログラムの中で選ぶ", about: "Codex のように、引いても選べないものの中の文を選ぶ",
               how: "⇧ を押しながら引く", spots: [.terminal]),
        AppTip(id: "open-link", title: "リンクやファイルを開く", about: "ターミナルに出ているファイルの場所を、ビューワーで開く",
               how: "⌘ を押しながらクリック", spots: [.terminal]),
        AppTip(id: "zoom-image", title: "画像を拡大・縮小する", about: "ビューワーの画像を、指の動きに合わせて拡大・縮小する",
               how: "ピンチ", spots: [.viewer]),
    ]

    static func at(_ place: AppCommand.Place) -> [AppCommand] { all.filter { $0.place == place } }

    private static let sessions: [AppCommand] = [
        AppCommand(id: "switcher", title: "切り替える…", about: "ほかのセッションを探して、手前のペインに出す", group: .session, place: .sessions, key: CommandKey("p"),
                   words: "きりかえる せっしょんをさがす switch session") { _ in SwitcherState.shared.toggle() },
        AppCommand(id: "palette", title: "コマンドパレット…", about: "操作を探して使う", group: .session, place: .sessions, key: CommandKey("p", [.command, .shift]),
                   words: "こまんどぱれっと command palette") { _ in PaletteState.shared.toggle() },
        AppCommand(id: "answer", title: AnswerText.title, about: "質問の一覧・質問・タスクリードのターミナルを並べて、答える", group: .session, place: .sessions, key: CommandKey("a", [.command, .shift]),
                   words: "こたえるもーど しつもんにこたえる answer questions") { _ in AnswerState.shared.toggle() },
        AppCommand(id: "kanban", title: KanbanText.title, about: "チケットを5列に並べて、窓いっぱいに出す", group: .session, place: .sessions, key: CommandKey("j", [.command, .shift]),
                   words: "かんばん kanban") { _ in KanbanState.shared.toggle() },
        AppCommand(id: "slides", title: SlidesText.title, about: "最後に読んだ所から後に起きたことを、仕事ごとに1枚ずつめくる", group: .session, place: .sessions, key: CommandKey("u", [.command, .shift]),
                   words: "よんでいないできごと かみしばい slides unread catch up") { _ in SlidesState.shared.toggle() },
        AppCommand(id: "routines", title: RoutineText.title, about: "決めた時刻にチケットを書く作業を、看板で見る。オン・オフもここで", group: .session, place: .sessions, key: CommandKey("t", [.command, .shift]),
                   words: "ていきのさぎょう るーちん routines schedule recurring") { _ in KanbanState.shared.toggleRoutines() },
        AppCommand(id: "desk", title: "メインエージェントに戻る", about: "メインエージェントのセッションを、手前のペインに出す", group: .session, place: .sessions, key: CommandKey("0"),
                   words: "まどぐちにもどる desk home", isReady: { SessionsModel.shared.desk != nil }) { _ in
            SwitcherState.command { SessionsModel.shared.showDesk() }
        },
        AppCommand(id: "write-todo", title: KanbanText.write, about: "看板を開いて、着手してよいチケットを書く", group: .session,
                   words: "とぅどぅをかきたす ちけっとをかく add todo new ticket") { _ in KanbanState.shared.openWriting() },
        AppCommand(id: "start-claude", title: "Claude Code を立てる", about: "Claude Code をホームのフォルダで立てる", group: .session,
                   words: "くろーどこーどをたてる start new claude code agent") { _ in SessionsModel.shared.start(.claude) },
        AppCommand(id: "start-codex", title: "Codex を立てる", about: "Codex をホームのフォルダで立てる", group: .session,
                   words: "こーでっくすをたてる start new codex agent") { _ in SessionsModel.shared.start(.codex) },
        AppCommand(id: "phone", title: PhoneState.menuTitle, about: "スマホのアプリをつなぐための窓を出す", group: .session, place: .sessionSettings,
                   words: "すまほにつなぐ phone mobile") { $0(id: PhoneState.window) },
        AppCommand(id: "notify", title: "答えを待っているときに通知する", about: "答えを待っているものがあると、macOS の通知を出す", group: .session, place: .sessionSettings,
                   words: "こたえをまっているときにつうちする notifications alert", isOn: { Notifier.isOn }) { _ in
            let on = !Notifier.isOn
            UserDefaults.standard.set(on, forKey: Notifier.key)
            Notifier.shared.switched(on)
        },
    ]

    private static let panes: [AppCommand] = [
        AppCommand(id: "split-right", title: "右に分ける", about: "手前のペインを左右に分け、右にシェルを開く", group: .pane, place: .new, key: CommandKey("d"),
                   words: "みぎにわける ぶんかつ split right vertical pane") { _ in
            // 答えるモードでは、見ている質問を出す
            AnswerState.shared.canMove ? AnswerState.shared.moveOut(newSpace: false) : SwitcherState.command { Workspace.shared.split(.horizontal) }
        },
        AppCommand(id: "split-down", title: "下に分ける", about: "手前のペインを上下に分け、下にシェルを開く", group: .pane, place: .new, key: CommandKey("d", [.command, .shift]),
                   words: "したにわける ぶんかつ split down horizontal pane") { _ in SwitcherState.command { Workspace.shared.split(.vertical) } },
        AppCommand(id: "viewer", title: "ファイルを見る", about: "手前のペインのフォルダを、右のビューワーで開く", group: .pane, place: .new, key: CommandKey("o"),
                   words: "ふぁいるをみる びゅーわー open file viewer") { _ in SwitcherState.command { Workspace.shared.openViewer() } },
        AppCommand(id: "next-pane", title: "次のペイン", about: "次のペインにキーを移す", group: .pane, place: .panes, key: CommandKey("]"),
                   words: "つぎのぺいん next pane focus", isReady: { AnswerState.shared.isOpen || Workspace.shared.panes.count > 1 }) { _ in
            // 答えるモードでは、質問とターミナルを行き来する
            AnswerState.shared.isOpen ? AnswerState.shared.toTerminal() : SwitcherState.command { Workspace.shared.moveFocus(1) }
        },
        AppCommand(id: "previous-pane", title: "前のペイン", about: "前のペインにキーを移す", group: .pane, place: .panes, key: CommandKey("["),
                   words: "まえのぺいん previous pane focus", isReady: { AnswerState.shared.isOpen || Workspace.shared.panes.count > 1 }) { _ in
            // 答えるモードでは、質問とターミナルを行き来する
            AnswerState.shared.isOpen ? AnswerState.shared.back() : SwitcherState.command { Workspace.shared.moveFocus(-1) }
        },
        AppCommand(id: "quote", title: "選んだ文や画像を引用", about: "選んだ文や画像を、エージェントの入力欄に引用として入れる(送らない)", group: .pane, place: .edit, key: CommandKey("c", [.command, .shift]),
                   spots: [.terminal, .viewer, .answer, .kanban], words: "えらんだぶんやがぞうをいんよう quote selection image") { _ in Quote.shared.run() },
        AppCommand(id: "close-pane", title: "ペインを閉じる", about: "ペインだけを閉じる。中のものは裏で動き続け、⌘P から戻せる", group: .pane, place: .close, key: CommandKey("w"),
                   words: "ぺいんをとじる でたっち close pane detach") { _ in SwitcherState.closeOr { Workspace.shared.closeFocused() } },
        AppCommand(id: "stop-pane", title: "中のものを止めて、ペインを閉じる", about: "シェルと、その中で動いているものを終わらせて閉じる。何か動いていれば、先に確かめる", group: .pane, place: .close,
                   key: CommandKey("w", [.command, .shift]),
                   words: "なかのものをとめてとじる しぇるをとめる stop kill terminate pane") { _ in SwitcherState.closeOr { StopAsk.shared.pane() } },
    ]

    private static let workspaces: [AppCommand] = [
        AppCommand(id: "overview", title: "ワークスペースの一覧", about: "開いているワークスペースを、縮小した絵で並べる", group: .workspace, place: .workspaces, key: CommandKey("e", [.command, .shift]),
                   words: "わーくすぺーすのいちらん overview expose workspaces") { _ in OverviewState.shared.toggle() },
        AppCommand(id: "new-workspace", title: "新しいワークスペース", about: "シェルが1枚のワークスペースを足す", group: .workspace, place: .newSpace, key: CommandKey("n"),
                   words: "あたらしいわーくすぺーす new workspace") { _ in
            AnswerState.shared.canMove ? AnswerState.shared.moveOut(newSpace: true) : SwitcherState.command { Workspace.shared.newSpace() }
        },
        AppCommand(id: "rename-workspace", title: "ワークスペースの名前を変える…", about: "いまのワークスペースの名前を変える", group: .workspace,
                   words: "わーくすぺーすのなまえをかえる rename workspace") { _ in SwitcherState.command { RenameSpace.shared.begin() } },
        AppCommand(id: "close-workspace", title: "ワークスペースを閉じる", about: "ワークスペースだけを閉じる。中のものは裏で動き続け、⌘P から戻せる", group: .workspace, place: .close,
                   words: "わーくすぺーすをとじる close workspace", isReady: { Workspace.shared.spaces.count > 1 }) { _ in
            SwitcherState.command { Workspace.shared.closeSpaceKeeping(Workspace.shared.current) }
        },
        AppCommand(id: "stop-workspace", title: "中のものを止めて、ワークスペースを閉じる…", about: "止めるものの一覧を見せてから、全部を終わらせて閉じる", group: .workspace, place: .close,
                   words: "なかのものをとめてわーくすぺーすをとじる stop kill terminate workspace", isReady: { Workspace.shared.spaces.count > 1 }) { _ in
            SwitcherState.command { StopAsk.shared.askSpace() }
        },
    ] + (1...9).map(workspace)

    /// いま使えるもの全部。`all` に、10 個目からのワークスペースを足す(キーが無いので、メニューには置かない)
    static var now: [AppCommand] { all + Workspace.shared.spaces.indices.dropFirst(9).map { workspace($0 + 1) } }

    private static func workspace(_ n: Int) -> AppCommand {
        AppCommand(id: "workspace-\(n)", title: "ワークスペース \(n)", about: "\(n) 番目のワークスペースに移る", group: .workspace,
                   place: n <= 9 ? .workspaces : nil, key: n <= 9 ? CommandKey(Character("\(n)")) : nil,
                   words: "わーくすぺーす go to workspace",
                   detail: {
                       let all = Workspace.shared.spaces
                       guard all.indices.contains(n - 1), all[n - 1].name != "ワークスペース \(n)" else { return nil }
                       return all[n - 1].name
                   },
                   isMissing: { !Workspace.shared.spaces.indices.contains(n - 1) }) { _ in
            SwitcherState.command { Workspace.shared.switchTo(index: n - 1) }
        }
    }

    private static let app: [AppCommand] = [
        AppCommand(id: "status-bar", title: "ステータスバー", about: "窓の下に、使用量と重い処理の列を出す", group: .app, place: .view,
                   words: "すてーたすばー status bar", isOn: { StatusBarState.isOn }) { _ in
            UserDefaults.standard.set(!StatusBarState.isOn, forKey: StatusBarState.key)
        },
        AppCommand(id: "about", title: "Garenne について", about: "版を見る", group: .app, place: .about,
                   words: "がれんぬについて ばーじょん about version") { _ in showAbout() },
    ]
}

/// メニューの1か所に置く操作
struct CommandItems: View {
    let place: AppCommand.Place
    @Environment(\.openWindow) private var openWindow
    // 入り切りの印を描き直すため(中身は `AppCommand.isOn` が読む)
    @AppStorage(StatusBarState.key) private var bar = true
    @AppStorage(Notifier.key) private var notify = true

    init(_ place: AppCommand.Place) { self.place = place }

    var body: some View {
        let _ = (bar, notify)
        ForEach(Commands.at(place)) { c in
            item(c).keyboardShortcut(c.key.map { KeyboardShortcut($0.key, modifiers: $0.modifiers) })
        }
    }

    @ViewBuilder private func item(_ c: AppCommand) -> some View {
        if let isOn = c.isOn {
            Toggle(c.title, isOn: Binding(get: isOn, set: { if $0 != isOn() { c.run(openWindow) } }))
        } else {
            Button(c.title) { c.run(openWindow) }
        }
    }
}
