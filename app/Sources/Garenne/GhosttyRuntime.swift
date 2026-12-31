import AppKit
import GarenneLogic
import GhosttyKit

/// libghostty の app を1つ持ち、実行時の呼び返し(起こす・action・クリップボード・閉じる)に答える。
/// 呼び返しの形は Ghostty の macOS アプリ(MIT、Ghostty.App.swift)にならった。
final class GhosttyRuntime {
    static let shared = GhosttyRuntime()

    private(set) var app: ghostty_app_t?
    private var config: ghostty_config_t?

    /// ターミナルの背景の色(Ghostty の設定の background)。ペインの枠の内側の余白を、ターミナルと同じ色で埋めるのに使う
    lazy var background: NSColor = {
        var c = ghostty_config_color_s(r: 0x28, g: 0x2c, b: 0x34)
        if let config {
            let key = "background"
            _ = key.withCString { ghostty_config_get(config, &c, $0, UInt(key.utf8.count)) }
        }
        return NSColor(srgbRed: CGFloat(c.r) / 255, green: CGFloat(c.g) / 255, blue: CGFloat(c.b) / 255, alpha: 1)
    }()

    /// 送信されうる貼り付けを、Ghostty が確かめるか(人の設定で切れる)
    var protectsPaste: Bool {
        guard let config else { return false }
        var on = false
        let key = "clipboard-paste-protection"
        return key.withCString { ghostty_config_get(config, &on, $0, UInt(key.utf8.count)) } && on
    }

    private init() {
        // テーマ・シェルの統合・terminfo は、libghostty と同じ固定した版のビルドのリソースを使う
        // (scripts/ghosttykit.sh が $XDG_DATA_HOME/garenne/ghostty/<版>/share に置く)。指定があればそちら
        if ProcessInfo.processInfo.environment["GHOSTTY_RESOURCES_DIR"] == nil {
            let dir = Self.resourcesDir()
            if FileManager.default.fileExists(atPath: dir) {
                setenv("GHOSTTY_RESOURCES_DIR", dir, 1)
            } else {
                // 無ければ、libghostty は入っている Ghostty.app(版が違いうる)のものを探す。知らせておく
                FileHandle.standardError.write(Data(
                    "garenne: 固定した版の Ghostty のリソースが無い(\(dir))。scripts/ghosttykit.sh を流す\n".utf8))
            }
        }
        // libghostty を初期化する(最初に一度だけ)
        if ghostty_init(UInt(CommandLine.argc), CommandLine.unsafeArgv) != GHOSTTY_SUCCESS {
            fatalError("ghostty_init に失敗した")
        }
        // 設定は Ghostty と同じ既定のファイル(~/.config/ghostty/config など)から読む。字や色をそろえるため
        guard let cfg = ghostty_config_new() else { fatalError("ghostty_config_new に失敗した") }
        ghostty_config_load_default_files(cfg)
        ghostty_config_load_recursive_files(cfg)
        // garenne が決めることは、利用者の設定より後に読んで上書きする
        Self.overrides().withCString { ghostty_config_load_file(cfg, $0) }
        ghostty_config_finalize(cfg)
        config = cfg

        var runtime = ghostty_runtime_config_s(
            userdata: Unmanaged.passUnretained(self).toOpaque(),
            supports_selection_clipboard: false,
            wakeup_cb: { _ in
                // どのスレッドからも呼ばれるので、主スレッドで tick する
                DispatchQueue.main.async { GhosttyRuntime.shared.tick() }
            },
            action_cb: { _, target, action in
                GhosttyRuntime.action(target: target, action: action)
            },
            read_clipboard_cb: { userdata, location, state, mimes, mimesLen, list in
                GhosttyRuntime.readClipboard(userdata, location, state, mimes, mimesLen, list)
            },
            confirm_read_clipboard_cb: { userdata, confirm, state, request in
                guard let view = TerminalNSView.from(userdata), let surface = view.surface else { return }
                // ほかの読み取り(OSC 52 などプログラムからのもの)は断る
                guard request == GHOSTTY_CLIPBOARD_REQUEST_PASTE, let confirm else {
                    ghostty_surface_deny_clipboard_request(surface, state)
                    return
                }
                // 引用は、改行で送信されうるところには入れない(確かめの窓も出さない)
                if view.quoting {
                    view.quoting = false
                    ghostty_surface_deny_clipboard_request(surface, state)
                    return
                }
                // 人の貼り付けで、Ghostty が確かめを求めるもの(複数行など)は、中身を写してすぐ返し、
                // 確かめの窓はあとで開く(libghostty の呼び返しの中で窓を開いて待つと、待つあいだに
                // libghostty を呼び直して絡まりうるので。Ghostty の macOS アプリと同じ形)
                let text = GhosttyRuntime.plainText(confirm.pointee)
                let key = userdata.map { UInt(bitPattern: $0) }
                DispatchQueue.main.async {
                    let ok = GhosttyRuntime.confirmPaste(text)
                    guard let view = TerminalNSView.live(key), let surface = view.surface else { return }
                    if ok {
                        GhosttyRuntime.complete(surface, text: text, list: false, state: state, confirmed: true)
                    } else {
                        ghostty_surface_deny_clipboard_request(surface, state)
                    }
                }
            },
            write_clipboard_cb: { userdata, location, content, len, confirm in
                GhosttyRuntime.writeClipboard(TerminalNSView.from(userdata), location, content, len, confirm)
            },
            close_surface_cb: { userdata, _ in
                // userdata を物に戻すのは主スレッドで、生きている view の中から探して行う
                // (解放済みの view の番地を物に戻さないように)
                let key = userdata.map { UInt(bitPattern: $0) }
                DispatchQueue.main.async { TerminalNSView.live(key)?.closeRequested() }
            }
        )
        guard let app = ghostty_app_new(&runtime, cfg) else { fatalError("ghostty_app_new に失敗した") }
        self.app = app
        // macOS の外観(ライト・ダーク)を伝える。theme = light:…,dark:… の使い分けのため。変わったら伝え直す
        updateColorScheme()
        appearanceObservation = NSApp.observe(\.effectiveAppearance) { _, _ in
            DispatchQueue.main.async { GhosttyRuntime.shared.updateColorScheme() }
        }
    }

    /// scripts/ghosttykit.sh と同じ版
    static let ghosttyTag = "v1.4.0"

    static func resourcesDir() -> String {
        // リリースのアプリは、中に持っている(scripts/app-bundle.sh の --ghostty)
        if let packed = Bundle.main.resourceURL?.appendingPathComponent("ghostty/share/ghostty").path,
           FileManager.default.fileExists(atPath: packed) { return packed }
        let env = ProcessInfo.processInfo.environment
        let data = env["XDG_DATA_HOME"].flatMap { $0.hasPrefix("/") ? $0 : nil }
            ?? (NSHomeDirectory() + "/.local/share")
        return "\(data)/garenne/ghostty/\(ghosttyTag)/share/ghostty"
    }

    /// 確かめの求めから、text/plain の中身を写す(呼び返しのあいだだけ有効な領域から、持ち出せる形に)
    static func plainText(_ confirm: ghostty_clipboard_confirm_s) -> String {
        for i in 0..<confirm.contents_len {
            let c = confirm.contents[i]
            guard let mime = c.mime, String(cString: mime) == "text/plain", let data = c.data else { continue }
            return String(bytes: UnsafeRawBufferPointer(start: data, count: c.len), encoding: .utf8) ?? ""
        }
        return ""
    }

    /// クリップボードの読み取りを、text/plain の中身(と、求められたら一覧)で仕上げる
    static func complete(
        _ surface: ghostty_surface_t, text: String?, list: Bool, state: UnsafeMutableRawPointer?, confirmed: Bool
    ) {
        "text/plain".withCString { mime in
            var available: UnsafePointer<CChar>? = mime
            withUnsafePointer(to: &available) { availablePtr in
                Array((text ?? "").utf8).withUnsafeBufferPointer { buf in
                    buf.withMemoryRebound(to: CChar.self) { chars in
                        var content = ghostty_clipboard_content_s(mime: mime, data: chars.baseAddress, len: chars.count)
                        withUnsafePointer(to: &content) { contentPtr in
                            var complete = ghostty_clipboard_complete_s(
                                contents: text != nil ? contentPtr : nil, contents_len: text != nil ? 1 : 0,
                                available: list ? availablePtr : nil, available_len: list ? 1 : 0,
                                confirmed: confirmed, remember: false)
                            ghostty_surface_complete_clipboard_request(surface, &complete, state)
                        }
                    }
                }
            }
        }
    }

    /// 確かめの要る貼り付けを、中身を見せて確かめる(Ghostty の貼り付けの守りと同じ役)。主スレッドで呼ぶ
    static func confirmPaste(_ text: String) -> Bool {
        let alert = NSAlert()
        alert.messageText = "この内容を貼り付けますか?"
        alert.informativeText = "貼り付ける全文(\(text.count) 文字)。スクロールして終わりまで確かめられる。"
        // 全文を、スクロールできる読むだけの欄で見せる(見えない末尾まで貼り付けることのないように)
        let scroll = NSTextView.scrollableTextView()
        scroll.frame = NSRect(x: 0, y: 0, width: 520, height: 240)
        if let view = scroll.documentView as? NSTextView {
            view.string = text
            view.isEditable = false
            view.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        }
        alert.accessoryView = scroll
        alert.addButton(withTitle: "貼り付ける")
        alert.addButton(withTitle: "やめる")
        return alert.runModal() == .alertFirstButtonReturn
    }

    /// 利用者の Ghostty の設定より後に読む、garenne が決めること
    private static func overrides() -> String {
        // 最初の surface も、garenne が渡すコマンド(持ち手につなぐ)で立てる。
        // プログラムからのクリップボードの読み取り(OSC 52 など)は、確かめの画面がまだ無いので、
        // 利用者の設定が allow でも断る
        // シェルの統合は切る(libghostty が起動するのはシェルではなく garenne-pty なので、統合の引数
        // (bash の --posix など)を差し込まれると、garenne-pty が知らない引数として断る)
        // マウスの下のリンクの中身を、いつも教えてもらう(TerminalNSView の linkUnder)
        // コマンドが終わっても、キーを押すまで閉じない(持ち手につなげないときの案内やエラーを読めるように)。
        // シェルのペインは、子が終わった知らせ(SHOW_CHILD_EXITED)を受けて、その場でペインごと閉じる
        let text = "initial-command =\nclipboard-read = deny\nshell-integration = none\nwait-after-command = true\nlink-previews = true\n"
        let env = ProcessInfo.processInfo.environment
        let cache = env["XDG_CACHE_HOME"].flatMap { $0.hasPrefix("/") ? $0 : nil } ?? (NSHomeDirectory() + "/.cache")
        let dir = "\(cache)/garenne"
        let path = "\(dir)/ghostty-overrides.conf"
        do {
            try Launch.privateDir(dir)
            try text.write(toFile: path, atomically: true, encoding: .utf8)
        } catch {
            // 上書きを書けないと、利用者の initial-command で持ち手につながらなくなる。始めずに止める
            fatalError("Ghostty の設定の上書きを書けない(\(path)): \(error)")
        }
        return path
    }

    private var appearanceObservation: NSKeyValueObservation?

    func updateColorScheme() {
        guard let app else { return }
        let dark = NSApp.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        ghostty_app_set_color_scheme(app, dark ? GHOSTTY_COLOR_SCHEME_DARK : GHOSTTY_COLOR_SCHEME_LIGHT)
    }

    func tick() {
        guard let app else { return }
        ghostty_app_tick(app)
    }

    // MARK: - action

    private static func action(target: ghostty_target_s, action: ghostty_action_s) -> Bool {
        switch action.tag {
        case GHOSTTY_ACTION_QUIT:
            DispatchQueue.main.async { NSApp.perform(#selector(NSApplication.terminate(_:)), with: nil, afterDelay: 0) }
            return true
        case GHOSTTY_ACTION_SET_TITLE:
            guard target.tag == GHOSTTY_TARGET_SURFACE,
                  let surface = target.target.surface,
                  let title = action.action.set_title.title.map({ String(cString: $0) })
            else { return false }
            let view = TerminalNSView.from(ghostty_surface_userdata(surface))
            DispatchQueue.main.async { view?.window?.title = title }
            return true
        case GHOSTTY_ACTION_MOUSE_OVER_LINK:
            // TerminalNSView の linkUnder の中から、同じスレッドで呼ばれる(リンクから出たときは、空で来る)
            let over = action.action.mouse_over_link
            guard Thread.isMainThread, let ptr = over.url, over.len > 0 else { return false }
            let link = String(decoding: UnsafeRawBufferPointer(start: ptr, count: Int(over.len)), as: UTF8.self)
            MainActor.assumeIsolated { TerminalNSView.overLink = link }
            return false
        case GHOSTTY_ACTION_OPEN_URL:
            // ⌘クリックしたリンク。ファイルならビューワーで、http・https・mailto なら既定のアプリで開く。ほかの scheme は開かない
            // (libghostty も、macOS では確かめていないリンクを開かない)。リンクでないもの(スクロールバックを書き出して開く、など)は libghostty に任せる
            let kind = action.action.open_url.kind
            guard kind == GHOSTTY_ACTION_OPEN_URL_KIND_UNKNOWN || kind == GHOSTTY_ACTION_OPEN_URL_KIND_OSC8 else { return false }
            guard target.tag == GHOSTTY_TARGET_SURFACE, let surface = target.target.surface,
                  let raw = ghostty_surface_userdata(surface), let ptr = action.action.open_url.url else { return false }
            let link = String(decoding: UnsafeRawBufferPointer(start: ptr, count: Int(action.action.open_url.len)), as: UTF8.self)
            if let url = WebLink.url(link) {
                DispatchQueue.main.async { MainActor.assumeIsolated { WebLink.open(url) } }
                return true
            }
            guard FileLink.isFile(link, osc8: kind == GHOSTTY_ACTION_OPEN_URL_KIND_OSC8) else { return false }
            let key = UInt(bitPattern: raw)
            DispatchQueue.main.async { TerminalNSView.live(key)?.onOpenFile?(link) }
            return true
        case GHOSTTY_ACTION_SCROLLBAR:
            // 出力のたびに来るので、主スレッドに送り直さず、その場で覚えるだけにする
            guard Thread.isMainThread, target.tag == GHOSTTY_TARGET_SURFACE, let surface = target.target.surface else { return false }
            let bar = action.action.scrollbar
            TerminalNSView.from(ghostty_surface_userdata(surface))?.rows = (Int(clamping: bar.total), Int(clamping: bar.len))
            return true
        case GHOSTTY_ACTION_SEARCH_TOTAL:
            return search(target) { $0.total = PaneSearch.count(action.action.search_total.total) }
        case GHOSTTY_ACTION_SEARCH_SELECTED:
            return search(target) { $0.selected = PaneSearch.count(action.action.search_selected.selected) }
        case GHOSTTY_ACTION_END_SEARCH:
            guard let key = surfaceKey(target), !(Thread.isMainThread && MainActor.assumeIsolated { TerminalNSView.endingSearch }) else { return false }
            DispatchQueue.main.async { TerminalNSView.live(key)?.closeSearch() }
            return true
        case GHOSTTY_ACTION_SHOW_CHILD_EXITED:
            // 子が終わった。Ghostty の案内(キーを押すまで待つ)はそのまま出し、ペインに知らせる。シェルのペインは、
            // 持ち手の中でシェルが終わったと確かめられたら、すぐ閉じる(Ctrl+D で一度に閉じる)。
            // 終了コードでは見分けない(Ghostty は login 越しにコマンドを立てるので、子の終了コードが届かない)
            // view を物に戻すのは主スレッドで、生きている view の中から探して行う(解放途中の view をつかまないように)
            if target.tag == GHOSTTY_TARGET_SURFACE, let surface = target.target.surface,
               let raw = ghostty_surface_userdata(surface) {
                let key = UInt(bitPattern: raw)
                let ms = action.action.child_exited.timetime_ms
                DispatchQueue.main.async { TerminalNSView.live(key)?.onChildExited?(ms) }
            }
            return false
        default:
            // ほかの action(分割・タブ・設定の再読み込みなど)は、まだ扱わない
            return false
        }
    }

    /// surface を持つ view の番地(view を物に戻すのは、主スレッドで `TerminalNSView.live` から)
    private static func surfaceKey(_ target: ghostty_target_s) -> UInt? {
        guard target.tag == GHOSTTY_TARGET_SURFACE, let surface = target.target.surface else { return nil }
        return ghostty_surface_userdata(surface).map { UInt(bitPattern: $0) }
    }

    /// 検索の様子が変わった
    private static func search(_ target: ghostty_target_s, _ change: @escaping @MainActor (inout PaneSearch) -> Void) -> Bool {
        guard let key = surfaceKey(target) else { return false }
        DispatchQueue.main.async {
            MainActor.assumeIsolated { if let m = TerminalNSView.live(key)?.search { change(&m.state) } }
        }
        return true
    }

    // MARK: - クリップボード(試作では text/plain だけ)

    private static func readClipboard(
        _ userdata: UnsafeMutableRawPointer?,
        _ location: ghostty_clipboard_e,
        _ state: UnsafeMutableRawPointer?,
        _ mimes: UnsafePointer<UnsafePointer<CChar>?>?,
        _ mimesLen: Int,
        _ list: Bool
    ) -> ghostty_clipboard_read_result_e {
        guard location == GHOSTTY_CLIPBOARD_STANDARD,
              let view = TerminalNSView.from(userdata), let surface = view.surface
        else { return GHOSTTY_CLIPBOARD_READ_UNSUPPORTED }
        let wantsText = (0..<mimesLen).contains { i in
            mimes?[i].map { String(cString: $0) } == "text/plain"
        }
        // 空の文は「無い」と同じに扱う
        let text = NSPasteboard.general.string(forType: .string).flatMap { $0.isEmpty ? nil : $0 }
        // 一覧だけを求められる(Kitty の貼り付けの決まり)こともある。そのときは text/plain があると答える
        guard let text, wantsText || list else { return GHOSTTY_CLIPBOARD_READ_UNAVAILABLE }
        complete(surface, text: wantsText ? text : nil, list: list, state: state, confirmed: false)
        return GHOSTTY_CLIPBOARD_READ_STARTED
    }

    private static func writeClipboard(
        _ view: TerminalNSView?,
        _ location: ghostty_clipboard_e,
        _ content: UnsafePointer<ghostty_clipboard_content_s>?,
        _ len: Int,
        _ confirm: Bool
    ) {
        // 確かめの要る書き込み(OSC 52 など)は、確かめの画面がまだ無いので書かない
        guard !confirm, location == GHOSTTY_CLIPBOARD_STANDARD, let content else { return }
        for i in 0..<len {
            let item = content[i]
            guard let mime = item.mime, String(cString: mime) == "text/plain", let data = item.data else { continue }
            let bytes = UnsafeRawBufferPointer(start: data, count: item.len)
            if let text = String(bytes: bytes, encoding: .utf8) {
                let pb = NSPasteboard.general
                pb.declareTypes([.string], owner: nil)
                pb.setString(text, forType: .string)
                view?.programCopied(text)
            }
            return
        }
    }
}
