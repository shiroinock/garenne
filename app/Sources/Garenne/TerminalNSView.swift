// ターミナルを1枚描く NSView。libghostty の surface を持ち、キー・IME・マウス・大きさを渡す。
//
// キーと IME の扱いは、Ghostty の macOS アプリ(MIT License、Copyright (c) 2024 Mitchell Hashimoto,
// Ghostty contributors)の SurfaceView_AppKit.swift と NSEvent+Extension.swift から、試作に要る分だけ移した。
// https://github.com/ghostty-org/ghostty/tree/v1.4.0/macos/Sources/Ghostty
// ドラッグ&ドロップは、同じ版の SurfaceView_AppKit.swift(NSDraggingDestination)、Ghostty.Shell.swift(escape)、
// Helpers/Extensions/NSPasteboard+Extension.swift(getOpinionatedStringContents)から移した。
// Ghostty のライセンスの全文は app/ThirdParty/ghostty/LICENSE にある。

import AppKit
import GarenneLogic
import UniformTypeIdentifiers
import GhosttyKit

final class TerminalNSView: NSView, @preconcurrency NSTextInputClient {
    private(set) var surface: ghostty_surface_t?
    /// surface が起動するコマンド(PTY の持ち手につなぐ garenne-pty open)
    private let command: String
    private let workingDirectory: String?

    /// IME で組み立て中の文
    private var markedText = NSMutableAttributedString()
    /// keyDown の中で interpretKeyEvents が確定させた文(keyDown の外では nil)
    private var keyTextAccumulator: [String]?

    /// ターミナルが閉じたいと言ってきたとき(中のプログラムが終わってキーが押された、など)。
    /// ペインに載せたターミナルでは、そのペインを閉じる。nil ならウィンドウを閉じる
    var onClose: (() -> Void)?
    /// キーの受け手になったとき(クリックされた、など)。手前のペインを合わせるのに使う
    var onFocus: (() -> Void)?

    /// ファイルへのリンクが ⌘クリックされたとき(引数は、パスか file:// のまま)
    var onOpenFile: ((String) -> Void)?

    func closeRequested() {
        if let onClose { onClose() } else { window?.close() }
    }

    /// 中のコマンドが終わったとき(引数は動いていたミリ秒。Ghostty はキーを押すまで待つ。それより先に閉じたいときに使う)
    var onChildExited: ((UInt64) -> Void)?
    /// このターミナルで Ctrl+D が押されたか(立ててすぐ終わったのが、人が Ctrl+D で閉じたのか、立てられなかったのかを
    /// 見分けるため。ほかのキーは数えない。打ち始めただけで、立てられなかったシェルの案内を消さないように)
    private(set) var sentEOF = false

    init(command: String, workingDirectory: String?) {
        self.command = command
        self.workingDirectory = workingDirectory
        super.init(frame: NSRect(x: 0, y: 0, width: 800, height: 600))
        Self.liveViews.add(self)
    }

    /// 生きている view(弱く持つ)。主スレッドでだけ触る
    private static let liveViews = NSHashTable<TerminalNSView>.weakObjects()

    /// 番地から、生きている view を探す(解放済みなら nil)。主スレッドで呼ぶ
    static func live(_ key: UInt?) -> TerminalNSView? {
        guard let key else { return nil }
        return liveViews.allObjects.first { UInt(bitPattern: Unmanaged.passUnretained($0).toOpaque()) == key }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("使わない") }

    deinit {
        if let surface { ghostty_surface_free(surface) }
    }

    static func from(_ userdata: UnsafeMutableRawPointer?) -> TerminalNSView? {
        guard let userdata else { return nil }
        return Unmanaged<TerminalNSView>.fromOpaque(userdata).takeUnretainedValue()
    }

    // MARK: - surface を作る

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window != nil { placeSearch() }
        guard surface == nil, let window, let app = GhosttyRuntime.shared.app else { return }
        var cfg = ghostty_surface_config_new()
        cfg.platform_tag = GHOSTTY_PLATFORM_MACOS
        cfg.platform = ghostty_platform_u(macos: ghostty_platform_macos_s(
            nsview: Unmanaged.passUnretained(self).toOpaque()))
        cfg.userdata = Unmanaged.passUnretained(self).toOpaque()
        cfg.scale_factor = window.backingScaleFactor
        surface = command.withCString { cmd in
            (workingDirectory ?? "").withCString { wd in
                cfg.command = cmd
                if workingDirectory != nil { cfg.working_directory = wd }
                return ghostty_surface_new(app, &cfg)
            }
        }
        // ファイルや文字を、ターミナルに落とせるようにする
        registerForDraggedTypes(Array(Self.dropTypes))
        // 大きさを伝えるまでのあいだ、前の絵を引き伸ばさずに左上に置く
        layer?.contentsGravity = .topLeft
        updateSize()
        updateTrackingAreas()
        // キーの受け手は、載せた側(ペイン)が決める(ペインが何枚もあるときに、最後に作ったものが奪わないように)。
        // 作ったばかりの surface には、いま受け手かどうかを伝えておく(手前でないペインがカーソルを手前の形で描かないように)
        if let surface { ghostty_surface_set_focus(surface, window.isKeyWindow && window.firstResponder === self) }
        // ウィンドウやアプリが前から外れたら、ターミナルにもフォーカスを失ったと伝える(vim の FocusLost など)
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            NotificationCenter.default.addObserver(
                self, selector: #selector(windowKeyChanged), name: name, object: window)
        }
    }

    @objc private func windowKeyChanged() {
        guard let surface, let window else { return }
        ghostty_surface_set_focus(surface, window.isKeyWindow && window.firstResponder === self)
    }

    // MARK: - 大きさ

    /// 大きさを伝える予定(窓の端を引いているときのように、1コマごとに大きさが変わるあいだは伝えず、
    /// 止まってから一度だけ伝える。毎コマ伝えると、PTY の大きさが変わるたびに中のプログラムが描き直して引っかかる)
    private var pendingSize: DispatchWorkItem?

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        pendingSize?.cancel()
        // ウィンドウを手で引き伸ばしているあいだは、すぐに伝える(Ghostty と同じ振る舞い)
        if inLiveResize {
            updateSize()
            return
        }
        let work = DispatchWorkItem { [weak self] in self?.updateSize() }
        pendingSize = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12, execute: work)
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        if let window {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            layer?.contentsScale = window.backingScaleFactor
            CATransaction.commit()
        }
        guard let surface, frame.width > 0, frame.height > 0 else { return }
        let fb = convertToBacking(frame)
        ghostty_surface_set_content_scale(surface, fb.width / frame.width, fb.height / frame.height)
        updateSize()
    }

    private func updateSize() {
        pendingSize = nil
        guard let surface else { return }
        let scaled = convertToBacking(bounds.size)
        ghostty_surface_set_size(surface, UInt32(scaled.width), UInt32(scaled.height))
    }

    // MARK: - フォーカス

    override var acceptsFirstResponder: Bool { true }

    override func becomeFirstResponder() -> Bool {
        let ok = super.becomeFirstResponder()
        if ok, let surface { ghostty_surface_set_focus(surface, true) }
        if ok {
            searchHasKeys = false
            onFocus?()
        }
        return ok
    }

    override func resignFirstResponder() -> Bool {
        let ok = super.resignFirstResponder()
        if ok, let surface { ghostty_surface_set_focus(surface, false) }
        return ok
    }

    // MARK: - メニューの編集(コピー・貼り付け・すべて選択)

    // Edit メニューの項目からも、Ghostty の束ねの action を呼ぶ(Cmd+C・Cmd+V をメニューが取っても効くように)
    @objc func copy(_ sender: Any?) { bindingAction("copy_to_clipboard") }
    @objc func paste(_ sender: Any?) {
        HandedInbox.strokes += 1
        touched = Date()
        bindingAction("paste_from_clipboard")
    }
    @objc override func selectAll(_ sender: Any?) {
        copied = nil
        bindingAction("select_all")
    }

    // MARK: - 検索(GhosttyKit の検索を使う。言葉は、記録にもファイルにも残さない)

    /// いま、エージェントが動いているペインか(シェルの中で立てたものも)
    var isAgent: () -> Bool = { false }
    /// ターミナルが持っている行と、見えている行の数
    var rows = (total: 0, shown: 0) {
        didSet { if let search, search.state.scope != scope { search.state.scope = scope } }
    }
    private var scope: PaneSearch.Scope { PaneSearch.Scope(isAgent: isAgent(), total: rows.total, shown: rows.shown) }

    /// 検索の欄を出しているあいだの様子(出していなければ nil)
    private(set) var search: SearchModel?
    private var searchBar: SearchBarHost?
    /// このペインでキーを受けるのが、ターミナルでなく検索の欄か(載せ替えたあとに、打っていた続きが中のプログラムに届かないように覚える)
    var searchHasKeys = false

    /// このペインがキーを受ける(検索の欄に打っていたなら、その続きから)
    func takeKeys() {
        if searchHasKeys, let searchBar { searchBar.takeKeys(all: false) } else { window?.makeFirstResponder(self) }
    }

    /// 検索のキー。使わなかったら false(中のプログラムに渡す)
    func search(_ key: TerminalKey) -> Bool {
        guard let to = key.move else {
            openSearch()
            return true
        }
        guard search != nil else { return false }
        moveMatch(to)
        return true
    }

    private func openSearch() {
        if let searchBar { return searchBar.takeKeys(all: true) }
        let m = SearchModel()
        m.state.scope = scope
        m.onText = { [weak self] in self?.bindingAction(PaneSearch.find($0)) }
        m.onMove = { [weak self] in self?.moveMatch($0) }
        m.onClose = { [weak self] in self?.endSearch() }
        search = m
        placeSearch()
        searchBar?.takeKeys(all: true)
    }

    private func moveMatch(_ to: PaneSearch.Move) { bindingAction(to.action) }

    /// `endSearch` の中か(Ghostty からの「終えた」は遅れて届くので、次に開いた欄まで閉じないように、そのあいだのものは受けない)
    static var endingSearch = false

    private func endSearch() {
        // esc を押し続けても、閉じたあとの続きを、中のプログラムに渡さない(エージェントの仕事を止めてしまう)
        if let e = NSApp.currentEvent, e.type == .keyDown, e.keyCode == 53 { HeldKey.hold(e.keyCode) }
        Self.endingSearch = true
        bindingAction(PaneSearch.end)
        Self.endingSearch = false
        closeSearch()
        // ほかのペインから欄の × を押したときも、手前になったこのペインがキーを受ける
        window?.makeFirstResponder(self)
    }

    /// 欄をしまい、キーをターミナルに戻す(Ghostty が検索を終えたときにも呼ばれる)
    func closeSearch() {
        guard search != nil else { return }
        let bar = searchBar, had = bar != nil && SearchBarHost.holding(window?.firstResponder) === bar
        (search, searchBar, searchHasKeys) = (nil, nil, false)
        if had { window?.makeFirstResponder(self) }
        bar?.removeFromSuperview()
    }

    override func viewDidMoveToSuperview() {
        super.viewDidMoveToSuperview()
        placeSearch()
    }

    /// 欄を、ターミナルと同じ器の右上に載せる(人が選んだ。ターミナルの大きさは変えない。答えるモードに貸すと、欄も付いていく)。
    /// 載せ替えるたびに作り直す。同じものを載せ直すと、キーを受けたまま外れた欄に SwiftUI が受け手を戻し、手前のペインから奪う
    private func placeSearch() {
        searchBar?.removeFromSuperview()
        searchBar = nil
        guard let search, let superview else { return }
        let bar = SearchBarHost(rootView: SearchBar(model: search))
        searchBar = bar
        bar.terminal = self
        bar.onKey = { [weak self] in self?.search($0) ?? false }
        // 欄のボタンを押しただけでは受け手が移らないので、キーが前のペインに残らないように、欄に移す
        bar.onPress = { [weak self, weak bar] in
            guard let self, let bar, bar === searchBar else { return }
            onFocus?()
            if SearchBarHost.holding(window?.firstResponder) === bar {
                searchHasKeys = true
            } else if window?.firstResponder !== self {
                bar.takeKeys(all: true)
            }
        }
        superview.addSubview(bar, positioned: .above, relativeTo: self)
        bar.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            bar.topAnchor.constraint(equalTo: superview.topAnchor, constant: 6),
            bar.trailingAnchor.constraint(equalTo: superview.trailingAnchor, constant: -6),
            bar.leadingAnchor.constraint(greaterThanOrEqualTo: superview.leadingAnchor, constant: 6),
        ])
    }

    private func bindingAction(_ action: String) {
        guard let surface else { return }
        _ = ghostty_surface_binding_action(surface, action, UInt(action.utf8.count))
    }

    // MARK: - キー

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        // Cmd+C・Cmd+V など、Ghostty のキーの束ね(binding)に当たるものは、メニューより先にターミナルに渡す
        guard event.type == .keyDown, window?.firstResponder === self, let surface else { return false }
        if let k = TerminalKey(chars: event.charactersIgnoringModifiers, modifiers: event.modifierFlags), search(k) { return true }
        // Ctrl+Return と Ctrl+/ は、AppKit が鍵の代わりとして飲み込むので、ターミナルに渡す(Ghostty と同じ)
        if event.modifierFlags.contains(.control),
           ["\r", "/"].contains(event.charactersIgnoringModifiers ?? "") {
            keyDown(with: event)
            return true
        }
        // メニューにある鍵(Cmd+Q・Cmd+W など)は、メニューに先に渡す。Ghostty の束ねのうち、
        // この画面が扱わない action(新しいタブなど)で、メニューの鍵が効かなくならないように
        if event.modifierFlags.contains(.command), NSApp.mainMenu?.performKeyEquivalent(with: event) == true {
            return true
        }
        var ev = keyEvent(event, GHOSTTY_ACTION_PRESS)
        var flags = ghostty_binding_flags_e(0)
        let isBinding = (event.characters ?? "").withCString { ptr in
            ev.text = ptr
            return ghostty_surface_key_is_binding(surface, ev, &flags)
        }
        guard isBinding else { return false }
        keyDown(with: event)
        return true
    }

    /// 作った時刻(つないだばかりかを見る)
    let made = Date()

    /// 打たれたキーの数(引用を貼っている途中で、人が打ち始めたかを見る)
    private(set) var typed = 0
    /// 最後に打つか貼るかした時刻
    var touched = Date.distantPast
    /// 空行で終わる引用を入れ終えた時刻(そのあと何もしていなければ、`touched` と同じ)
    var leftGap: Date?

    override func keyDown(with event: NSEvent) {
        // 検索の欄が出ていれば、esc は欄を閉じるだけで、中のプログラムには渡さない(組み立て中の esc は IME のもの)
        if event.keyCode == 53, search != nil, markedText.length == 0, event.modifierFlags.isDisjoint(with: [.shift, .control, .option, .command]) {
            return endSearch()
        }
        typed += 1
        touched = Date()
        HandedInbox.strokes += 1
        copied = nil
        if event.modifierFlags.intersection([.shift, .control, .option, .command]) == .control,
           event.charactersIgnoringModifiers?.lowercased() == "d" || event.keyCode == 2 /* kVK_ANSI_D(ロシア語などの配列でも) */ {
            sentEOF = true
        }
        guard let surface else {
            interpretKeyEvents([event])
            return
        }
        // option を alt として扱うかなどの設定に合わせて、文に訳すときの修飾キーを決める(Ghostty と同じ)
        let translationGhostty = Self.eventModifierFlags(
            ghostty_surface_key_translation_mods(surface, Self.ghosttyMods(event.modifierFlags)))
        var translationMods = event.modifierFlags
        for flag in [NSEvent.ModifierFlags.shift, .control, .option, .command] {
            if translationGhostty.contains(flag) { translationMods.insert(flag) } else { translationMods.remove(flag) }
        }
        // 修飾キーが同じなら、元の event をそのまま使う(韓国語などの IME のため。Ghostty の注記どおり)
        let translationEvent: NSEvent
        if translationMods == event.modifierFlags {
            translationEvent = event
        } else {
            translationEvent = NSEvent.keyEvent(
                with: event.type,
                location: event.locationInWindow,
                modifierFlags: translationMods,
                timestamp: event.timestamp,
                windowNumber: event.windowNumber,
                context: nil,
                characters: event.characters(byApplyingModifiers: translationMods) ?? "",
                charactersIgnoringModifiers: event.charactersIgnoringModifiers ?? "",
                isARepeat: event.isARepeat,
                keyCode: event.keyCode) ?? event
        }

        let action = event.isARepeat ? GHOSTTY_ACTION_REPEAT : GHOSTTY_ACTION_PRESS
        let markedBefore = markedText.length > 0
        keyTextAccumulator = []
        defer { keyTextAccumulator = nil }

        // IME を通す。確定した文は insertText で keyTextAccumulator に入る
        interpretKeyEvents([translationEvent])
        syncPreedit(clearIfNeeded: markedBefore)

        if let list = keyTextAccumulator, !list.isEmpty {
            // IME が文を確定させた(日本語の変換の確定など)。確定した文をキーの文として送る
            for text in list {
                sendKey(action, event: event, translationMods: translationMods, text: text, composing: false)
            }
        } else {
            // 組み立て中か、組み立てを今やめたなら、端末にはキーとして送らない合図(composing)を付ける
            let composing = markedText.length > 0 || markedBefore
            sendKey(action, event: event, translationMods: translationMods,
                    text: Self.ghosttyCharacters(translationEvent), composing: composing)
        }
    }

    /// 修飾キーだけの押し下げと離し(Kitty のキーの決まりや、Cmd を押したときのリンクの強調に要る)
    override func flagsChanged(with event: NSEvent) {
        guard markedText.length == 0 else { return }
        // 押されたか離されたかは、左右それぞれの印で見る(左を押したまま右を離したときも、右の離しを伝えるため)
        let device: Int32
        switch event.keyCode {
        case 0x38: device = NX_DEVICELSHIFTKEYMASK
        case 0x3C: device = NX_DEVICERSHIFTKEYMASK
        case 0x3B: device = NX_DEVICELCTLKEYMASK
        case 0x3E: device = NX_DEVICERCTLKEYMASK
        case 0x3A: device = NX_DEVICELALTKEYMASK
        case 0x3D: device = NX_DEVICERALTKEYMASK
        case 0x37: device = NX_DEVICELCMDKEYMASK
        case 0x36: device = NX_DEVICERCMDKEYMASK
        case 0x39:
            let caps = event.modifierFlags.contains(.capsLock) ? GHOSTTY_ACTION_PRESS : GHOSTTY_ACTION_RELEASE
            sendKey(caps, event: event, translationMods: nil, text: nil, composing: false)
            return
        default: return
        }
        let pressed = event.modifierFlags.rawValue & UInt(device) != 0
        let action = pressed ? GHOSTTY_ACTION_PRESS : GHOSTTY_ACTION_RELEASE
        sendKey(action, event: event, translationMods: nil, text: nil, composing: false)
    }

    override func keyUp(with event: NSEvent) {
        sendKey(GHOSTTY_ACTION_RELEASE, event: event, translationMods: nil, text: nil, composing: false)
    }

    private func sendKey(
        _ action: ghostty_input_action_e,
        event: NSEvent,
        translationMods: NSEvent.ModifierFlags?,
        text: String?,
        composing: Bool
    ) {
        guard let surface else { return }
        var ev = keyEvent(event, action, translationMods: translationMods)
        ev.composing = composing
        // Enter・Tab・Backspace などの制御文字は、文として渡さない(渡すと、Shift が文を打つのに使われたとみなされ、Shift+Enter が
        // ただの Enter になる。符号化は libghostty がする。Ghostty と同じ)
        if let text, let first = text.utf8.first, first >= 0x20, first != 0x7F, !composing {
            text.withCString { ptr in
                ev.text = ptr
                _ = ghostty_surface_key(surface, ev)
            }
        } else {
            _ = ghostty_surface_key(surface, ev)
        }
    }

    /// NSEvent から libghostty のキーの event を作る(text と composing は呼ぶ側が決める。Ghostty と同じ)
    private func keyEvent(
        _ event: NSEvent,
        _ action: ghostty_input_action_e,
        translationMods: NSEvent.ModifierFlags? = nil
    ) -> ghostty_input_key_s {
        var ev = ghostty_input_key_s()
        ev.action = action
        ev.keycode = UInt32(event.keyCode)
        ev.text = nil
        ev.composing = false
        ev.mods = Self.ghosttyMods(event.modifierFlags)
        // control と command は文の組み立てに効かない、とみなす(Ghostty の経験則)
        ev.consumed_mods = Self.ghosttyMods((translationMods ?? event.modifierFlags).subtracting([.control, .command]))
        ev.unshifted_codepoint = 0
        if event.type == .keyDown || event.type == .keyUp,
           let chars = event.characters(byApplyingModifiers: []),
           let scalar = chars.unicodeScalars.first {
            ev.unshifted_codepoint = scalar.value
        }
        return ev
    }

    /// 端末に送る文。制御文字1つなら control を外した文にし(符号化は libghostty がする)、
    /// 機能キーの私用領域の文字は送らない(Ghostty と同じ)
    private static func ghosttyCharacters(_ event: NSEvent) -> String? {
        guard let characters = event.characters else { return nil }
        if characters.count == 1, let scalar = characters.unicodeScalars.first {
            if scalar.value < 0x20 {
                return event.characters(byApplyingModifiers: event.modifierFlags.subtracting(.control))
            }
            if scalar.value >= 0xF700 && scalar.value <= 0xF8FF { return nil }
        }
        return characters
    }

    static func ghosttyMods(_ flags: NSEvent.ModifierFlags) -> ghostty_input_mods_e {
        var mods = GHOSTTY_MODS_NONE.rawValue
        if flags.contains(.shift) { mods |= GHOSTTY_MODS_SHIFT.rawValue }
        if flags.contains(.control) { mods |= GHOSTTY_MODS_CTRL.rawValue }
        if flags.contains(.option) { mods |= GHOSTTY_MODS_ALT.rawValue }
        if flags.contains(.command) { mods |= GHOSTTY_MODS_SUPER.rawValue }
        if flags.contains(.capsLock) { mods |= GHOSTTY_MODS_CAPS.rawValue }
        // 右側の修飾キーの印(macos-option-as-alt = right などに要る。Ghostty と同じ)
        let raw = flags.rawValue
        if raw & UInt(NX_DEVICERSHIFTKEYMASK) != 0 { mods |= GHOSTTY_MODS_SHIFT_RIGHT.rawValue }
        if raw & UInt(NX_DEVICERCTLKEYMASK) != 0 { mods |= GHOSTTY_MODS_CTRL_RIGHT.rawValue }
        if raw & UInt(NX_DEVICERALTKEYMASK) != 0 { mods |= GHOSTTY_MODS_ALT_RIGHT.rawValue }
        if raw & UInt(NX_DEVICERCMDKEYMASK) != 0 { mods |= GHOSTTY_MODS_SUPER_RIGHT.rawValue }
        return ghostty_input_mods_e(mods)
    }

    static func eventModifierFlags(_ mods: ghostty_input_mods_e) -> NSEvent.ModifierFlags {
        var flags = NSEvent.ModifierFlags()
        if mods.rawValue & GHOSTTY_MODS_SHIFT.rawValue != 0 { flags.insert(.shift) }
        if mods.rawValue & GHOSTTY_MODS_CTRL.rawValue != 0 { flags.insert(.control) }
        if mods.rawValue & GHOSTTY_MODS_ALT.rawValue != 0 { flags.insert(.option) }
        if mods.rawValue & GHOSTTY_MODS_SUPER.rawValue != 0 { flags.insert(.command) }
        return flags
    }

    // MARK: - IME(NSTextInputClient)

    func insertText(_ string: Any, replacementRange: NSRange) {
        let text = (string as? NSAttributedString)?.string ?? (string as? String) ?? ""
        unmarkText()
        if keyTextAccumulator != nil {
            keyTextAccumulator?.append(text)
        } else if let surface {
            // keyDown の外から来た文(音声入力など)は、そのまま貼る
            touched = Date()
            HandedInbox.strokes += 1
            text.withCString { ghostty_surface_text(surface, $0, UInt(text.utf8.count)) }
        }
    }

    func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        if let attr = string as? NSAttributedString {
            markedText = NSMutableAttributedString(attributedString: attr)
        } else if let str = string as? String {
            markedText = NSMutableAttributedString(string: str)
        }
        // keyDown の中なら、keyDown の終わりにまとめて伝える
        if keyTextAccumulator == nil { syncPreedit() }
    }

    func unmarkText() {
        if markedText.length > 0 {
            markedText.mutableString.setString("")
            syncPreedit()
        }
    }

    /// 組み立て中の文を libghostty に伝える(画面に下線付きで出る)
    private func syncPreedit(clearIfNeeded: Bool = true) {
        guard let surface else { return }
        if markedText.length > 0 {
            let str = markedText.string
            str.withCString { ghostty_surface_preedit(surface, $0, UInt(str.utf8.count)) }
        } else if clearIfNeeded {
            ghostty_surface_preedit(surface, nil, 0)
        }
    }

    func hasMarkedText() -> Bool { markedText.length > 0 }

    func markedRange() -> NSRange {
        markedText.length > 0 ? NSRange(location: 0, length: markedText.length) : NSRange(location: NSNotFound, length: 0)
    }

    func selectedRange() -> NSRange { NSRange(location: NSNotFound, length: 0) }

    func validAttributesForMarkedText() -> [NSAttributedString.Key] { [] }

    func attributedSubstring(forProposedRange range: NSRange, actualRange: NSRangePointer?) -> NSAttributedString? { nil }

    func characterIndex(for point: NSPoint) -> Int { 0 }

    /// IME の候補の窓を出す場所(カーソルの位置)
    func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
        guard let surface, let window else { return .zero }
        var x = 0.0, y = 0.0, w = 0.0, h = 0.0
        ghostty_surface_ime_point(surface, &x, &y, &w, &h)
        // libghostty は左上が原点。NSView は左下が原点
        let viewRect = NSRect(x: x, y: frame.height - y, width: w, height: max(h, 1))
        return window.convertToScreen(convert(viewRect, to: nil))
    }

    override func doCommand(by selector: Selector) {
        // Enter や Backspace などは interpretKeyEvents から来るが、キーとして keyDown で送るので何もしない
    }

    // MARK: - マウス

    override func updateTrackingAreas() {
        trackingAreas.forEach { removeTrackingArea($0) }
        addTrackingArea(NSTrackingArea(
            rect: bounds,
            options: [.mouseMoved, .mouseEnteredAndExited, .inVisibleRect, .activeAlways],
            owner: self, userInfo: nil))
        super.updateTrackingAreas()
    }

    /// マウスを自分で受けるプログラム(Claude Code など)の中で、押しているリンク。Ghostty は、そこでは ⇧ のあるクリックだけをリンクと
    /// みるが、⇧ を付けて渡すと選んだ範囲を伸ばすこともあるので、クリックは渡さず、離したときにこちらで開く
    private var pressedLink: String?
    /// Ghostty が教えてきた、マウスの下のリンク。`linkUnder` のあいだだけ見る
    static var overLink: String?

    private func mouse(_ state: ghostty_input_mouse_state_e, _ button: ghostty_input_mouse_button_e, _ event: NSEvent) {
        guard let surface else { return }
        mouseMoved(with: event)
        _ = ghostty_surface_mouse_button(surface, state, button, mouseMods(event))
    }

    /// ⌘ か ⌃ だけを押しているか(リンクを開く。ほかのキーもあれば、選び方を変える操作などなので、そのまま渡す)
    private func wantsLink(_ event: NSEvent) -> Bool {
        let flags = event.modifierFlags.intersection([.command, .control, .option, .shift])
        return flags == .command || flags == .control
    }

    private var isCaptured: Bool { surface.map(ghostty_surface_mouse_captured) ?? false }

    /// Ghostty に伝える修飾キー。Ghostty は ⌘ のときにリンクを見るので、⌃ だけのときも ⌘ と伝える(プログラムがマウスを受けていれば、
    /// ⌃ のままプログラムに届ける)
    private func mouseMods(_ event: NSEvent) -> ghostty_input_mods_e {
        Self.ghosttyMods(wantsLink(event) && !isCaptured ? .command : event.modifierFlags)
    }

    /// マウスの下のリンク。位置を伝えると、Ghostty がその場で探して教えてくる
    private func linkUnder(_ event: NSEvent) -> String? {
        // ⇧ は、マウスを受けるプログラムの中でも探させるため。Ghostty は伝えた修飾キーを覚えていてスクロールにも付けるので、終わったらもとに戻す
        Self.overLink = nil
        enter(event, Self.ghosttyMods([.command, .shift]))
        let link = Self.overLink
        enter(event, Self.ghosttyMods(event.modifierFlags))
        return link
    }

    /// マウスを外からいまの場所に入れ直したことにする(Ghostty は、同じところではリンクを探し直さないので)
    private func enter(_ event: NSEvent, _ mods: ghostty_input_mods_e) {
        guard let surface else { return }
        let pos = convert(event.locationInWindow, from: nil)
        ghostty_surface_mouse_pos(surface, -1, -1, mods)
        ghostty_surface_mouse_pos(surface, pos.x, frame.height - pos.y, mods)
    }

    /// リンクを開く。開けないものなら false
    private func openLink(_ link: String, dry: Bool = false) -> Bool {
        if let url = WebLink.url(link) {
            if !dry { WebLink.open(url) }
        } else if FileLink.isFile(link) {
            if !dry { onOpenFile?(link) }
        } else { return false }
        return true
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        // 開けないリンクのクリックは、ふつうのクリックとして渡す
        pressedLink = wantsLink(event) && isCaptured ? linkUnder(event).flatMap { openLink($0, dry: true) ? $0 : nil } : nil
        if pressedLink != nil { return }
        (copied, released) = (nil, nil)
        // マウスを置いてから ⌃ を押したときは、Ghostty はまだリンクを探していない
        if wantsLink(event), !isCaptured { enter(event, mouseMods(event)) }
        mouse(GHOSTTY_MOUSE_PRESS, GHOSTTY_MOUSE_LEFT, event)
    }
    override func mouseUp(with event: NSEvent) {
        guard let link = pressedLink else {
            mouse(GHOSTTY_MOUSE_RELEASE, GHOSTTY_MOUSE_LEFT, event)
            if isCaptured { released = CACurrentMediaTime() }
            return
        }
        pressedLink = nil
        // 押したところから離れていたら、やめたとみる
        if linkUnder(event) == link { _ = openLink(link) }
    }

    // MARK: - 選んだ文

    /// マウスを受けているプログラムの中で、ボタンを放した時刻
    private var released: CFTimeInterval?
    /// そのプログラムが、放した直後に写した文。中で選ばれた文は外から読めないので(Claude Code など)、これを選んだ文とみなす。
    /// ほかのアプリが写したものを取り違えないように、この端末から届いたものだけを使う。次に押すか打つと、選び直したとみて忘れる
    private var copied: String?
    /// 引用を貼っている途中か。Ghostty が確かめを求めたら、断って false に戻す
    var quoting = false

    func programCopied(_ text: String) {
        if let released, CACurrentMediaTime() - released < 1 { copied = text }
    }

    /// 選んである文(無ければ nil)
    var selectedText: String? {
        if let copied, isCaptured { return copied }
        guard let surface, ghostty_surface_has_selection(surface) else { return nil }
        var t = ghostty_text_s()
        guard ghostty_surface_read_selection(surface, &t) else { return nil }
        defer { ghostty_surface_free_text(surface, &t) }
        return t.text.flatMap { String(bytes: UnsafeRawBufferPointer(start: $0, count: Int(t.text_len)), encoding: .utf8) }
    }

    /// 入力欄が空か。打つか貼るかしたばかりのあいだは、画面に出ているものがまだ追い付いていないかもしれないので、false
    var isEmptyInput: Bool { Date().timeIntervalSince(touched) > 1 && atPrompt }

    /// 引用のあとの空行の、次の行の頭か。最後にしたのが引用を入れたことで、画面でもそう見えるとき(入れたばかりのあいだは、画面がまだ
    /// 追い付いていないかもしれないので、見ない)。画面だけでは決めない(余白が広いと、入力欄の下の空いた行を読んで、書きかけに引用がくっつく)
    var isAfterGap: Bool { leftGap == touched && (Date().timeIntervalSince(touched) <= 1 || afterGap) }

    /// カーソルが、エージェントの空の入力欄の頭(`❯` か `›` のすぐ後ろ)にあるか。書きかけがあっても、カーソルを頭に戻してあれば true
    /// (そこに入れたものは行の頭から始まり、書きかけは次の行に送られる)。分からなければ false
    var atPrompt: Bool { beforeCursor().map { ["❯", "›"].contains($0.line) } ?? false }

    /// カーソルのある行の、カーソルより前と、1つ上の行が、どちらも空か(引用を入れたあと、まだ何も書いていないとき)。分からなければ false
    var afterGap: Bool { beforeCursor().map { $0.line.isEmpty && $0.above?.isEmpty == true } ?? false }

    /// カーソルのある行の、カーソルより前の文と、1つ上の行の文(どちらも、前後の空白は落とす)
    private func beforeCursor() -> (line: String, above: String?)? {
        guard let surface else { return nil }
        let size = ghostty_surface_size(surface), scale = window?.backingScaleFactor ?? 2
        guard size.cell_width_px > 0, size.cell_height_px > 0 else { return nil }
        var x = 0.0, y = 0.0, w = 0.0, h = 0.0
        // カーソルのます目の、横は真ん中、縦は下の縁。端の余白も入っている(設定で変わり、広さは分からない)ので、1ます分より狭いあいだだけ正しく読める。
        // それより広ければ、後ろのますを読んで false になる(前のますは読まないので、書きかけを空と取り違えない)
        ghostty_surface_ime_point(surface, &x, &y, &w, &h)
        let column = Int(x * scale / Double(size.cell_width_px) - 0.5 + 0.01), row = Int(y * scale / Double(size.cell_height_px) + 0.01) - 1
        guard column > 0, column < Int(size.columns), row >= 0, row < Int(size.rows) else { return nil }
        func read(_ row: Int, to last: Int) -> String? {
            func point(_ column: Int) -> ghostty_point_s { ghostty_point_s(tag: GHOSTTY_POINT_ACTIVE, coord: GHOSTTY_POINT_COORD_EXACT, x: UInt32(column), y: UInt32(row)) }
            var t = ghostty_text_s()
            guard ghostty_surface_read_text(surface, ghostty_selection_s(top_left: point(0), bottom_right: point(last), rectangle: false), &t) else { return nil }
            defer { ghostty_surface_free_text(surface, &t) }
            return (t.text.flatMap { String(bytes: UnsafeRawBufferPointer(start: $0, count: Int(t.text_len)), encoding: .utf8) } ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard let line = read(row, to: column - 1) else { return nil }
        return (line, row > 0 ? read(row - 1, to: Int(size.columns) - 1) : nil)
    }

    /// 何か描かれているか(つないだばかりのターミナルは、まだ空)
    var hasOutput: Bool {
        guard let surface else { return false }
        func point(_ c: ghostty_point_coord_e) -> ghostty_point_s { ghostty_point_s(tag: GHOSTTY_POINT_VIEWPORT, coord: c, x: 0, y: 0) }
        var t = ghostty_text_s()
        guard ghostty_surface_read_text(surface, ghostty_selection_s(top_left: point(GHOSTTY_POINT_COORD_TOP_LEFT), bottom_right: point(GHOSTTY_POINT_COORD_BOTTOM_RIGHT), rectangle: false), &t) else { return false }
        defer { ghostty_surface_free_text(surface, &t) }
        return t.text.map { UnsafeRawBufferPointer(start: $0, count: Int(t.text_len)).contains { $0 > 0x20 } } ?? false
    }

    override func rightMouseDown(with event: NSEvent) { mouse(GHOSTTY_MOUSE_PRESS, GHOSTTY_MOUSE_RIGHT, event) }
    override func rightMouseUp(with event: NSEvent) { mouse(GHOSTTY_MOUSE_RELEASE, GHOSTTY_MOUSE_RIGHT, event) }
    override func otherMouseDown(with event: NSEvent) {
        if event.buttonNumber == 2 { mouse(GHOSTTY_MOUSE_PRESS, GHOSTTY_MOUSE_MIDDLE, event) }
    }
    override func otherMouseUp(with event: NSEvent) {
        if event.buttonNumber == 2 { mouse(GHOSTTY_MOUSE_RELEASE, GHOSTTY_MOUSE_MIDDLE, event) }
    }
    override func otherMouseDragged(with event: NSEvent) { mouseMoved(with: event) }

    override func mouseMoved(with event: NSEvent) {
        guard let surface, pressedLink == nil else { return }
        let pos = convert(event.locationInWindow, from: nil)
        ghostty_surface_mouse_pos(surface, pos.x, frame.height - pos.y, mouseMods(event))
    }
    override func mouseDragged(with event: NSEvent) { mouseMoved(with: event) }
    override func rightMouseDragged(with event: NSEvent) { mouseMoved(with: event) }

    override func scrollWheel(with event: NSEvent) {
        guard let surface else { return }
        var x = event.scrollingDeltaX
        var y = event.scrollingDeltaY
        // トラックパッドの細かい量は、Ghostty と同じく 2 倍にして手触りを合わせる
        if event.hasPreciseScrollingDeltas {
            x *= 2
            y *= 2
        }
        // 下位の 1 ビットが「細かい量」の印、その上の 3 ビットが慣性の段階(Ghostty と同じ詰め方)
        let momentum: ghostty_input_mouse_momentum_e
        switch event.momentumPhase {
        case .began: momentum = GHOSTTY_MOUSE_MOMENTUM_BEGAN
        case .stationary: momentum = GHOSTTY_MOUSE_MOMENTUM_STATIONARY
        case .changed: momentum = GHOSTTY_MOUSE_MOMENTUM_CHANGED
        case .ended: momentum = GHOSTTY_MOUSE_MOMENTUM_ENDED
        case .cancelled: momentum = GHOSTTY_MOUSE_MOMENTUM_CANCELLED
        case .mayBegin: momentum = GHOSTTY_MOUSE_MOMENTUM_MAY_BEGIN
        default: momentum = GHOSTTY_MOUSE_MOMENTUM_NONE
        }
        let mods = ghostty_input_scroll_mods_t(
            (event.hasPreciseScrollingDeltas ? 1 : 0) | (Int32(momentum.rawValue) << 1))
        ghostty_surface_mouse_scroll(surface, x, y, mods)
    }
}

// MARK: - ドラッグ&ドロップ(Ghostty の SurfaceView_AppKit.swift の NSDraggingDestination から。file promise と画像の
// データは garenne で足した)

extension TerminalNSView {
    /// 受け付けるもの:ファイルの場所(Finder など)、あとで書き出す約束(写真・メールの添付など)、画像のデータ
    /// (Safari など)、文字
    static let dropTypes: Set<NSPasteboard.PasteboardType> = Set(
        [.string, .fileURL, .png, .tiff] + NSFilePromiseReceiver.readableDraggedTypes.map { NSPasteboard.PasteboardType($0) })

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        // 窓に重ねた画面(切り替えの画面・ワークスペースの一覧)の後ろに隠れているあいだは、受けない
        guard !SwitcherState.hides(self), let types = sender.draggingPasteboard.types, !Set(types).isDisjoint(with: Self.dropTypes) else { return [] }
        return .copy
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        guard !SwitcherState.hides(self) else { return false }
        let pb = sender.draggingPasteboard
        // 落とした先のペインを手前にし、キーを受けるようにする(落としたあとの Enter が、このペインに届くように)
        onFocus?()
        // ほかのアプリから落としたときは、garenne を前に出す(落としたあとの Enter が、落とし元のアプリに届かないように)
        AppDelegate.comeForward()
        window?.makeKeyAndOrderFront(nil)
        window?.makeFirstResponder(self)
        // 順に見る:ファイルの場所、書き出す約束、画像のデータ、文字(Safari の画像のように、画像と一緒に URL の文字が
        // 付いてくるものは、画像を入れる。Claude Code に画像を渡すため)
        // ファイルの場所が1つでもあれば、ここで終える(名前に制御文字があってはじいたものを、文字として入れないように)
        if pb.canReadItem(withDataConformingToTypes: [UTType.fileURL.identifier]) {
            let files = Self.dropFiles(pb)
            guard !files.isEmpty else { return false }
            paste(files.joined(separator: " "))
            return true
        }
        // あとで書き出す約束:一時の置き場に書き出させてから、その場所を入れる
        if let promises = pb.readObjects(forClasses: [NSFilePromiseReceiver.self]) as? [NSFilePromiseReceiver],
           !promises.isEmpty, let dir = Self.dropDir() {
            receive(promises, into: dir)
            return true
        }
        let strings = (pb.pasteboardItems ?? []).compactMap { $0.string(forType: .string) }
        // 画像のデータ:一時の置き場に PNG で書いてから、その場所を入れる。文字が付いているときは、それが URL だけ
        // (Safari の画像など)のときに限る(Word などの文章には、描いた絵が付いてくるので、文章を入れる)
        // 文字が無いか、URL だけのとき(画像の URL には拡張子の無いものが多いので、拡張子では見ない。ブラウザでリンクを
        // 引いたときの絵は、ふつう貼り付けの中身には入らないので、画像のデータがあれば画像を落としたとみなす)
        let onlyURLs = strings.allSatisfy { s in
            URL(string: s.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap(\.scheme)
                .map { ["http", "https", "file", "data"].contains($0.lowercased()) } ?? false
        }
        if onlyURLs, let data = pb.data(forType: .png) ?? pb.data(forType: .tiff).flatMap({ NSBitmapImageRep(data: $0)?.representation(using: .png, properties: [:]) }),
           let dir = Self.dropDir() {
            let url = dir.appendingPathComponent("drop.png")
            guard (try? data.write(to: url)) != nil else { return false }
            paste(Self.shellEscape(url.path))
            return true
        }
        if !strings.isEmpty {
            paste(strings.joined(separator: " "))
            return true
        }
        return false
    }

    /// 落とされた文を貼る。落とされた文は信用しないので、貼り付けと同じ確かめを通す(複数行なら確かめる、など)
    private func paste(_ content: String) {
        DispatchQueue.main.async { [weak self] in
            guard let self, let surface else { return }
            HandedInbox.strokes += 1
            touched = Date()
            content.withCString { ghostty_surface_paste_text(surface, $0, UInt(content.utf8.count)) }
        }
    }

    /// 約束をすべて書き出させてから、書き出せたものの場所を、落とされた順に空白でつないで入れる。書き出しの知らせは、
    /// 約束の中のファイルごとに来るはずだが、数が合わないこともあるので、約束ごとに「ファイルの名前の数だけ来たら済み」と
    /// し、それより多い知らせは数えない。知らせが足りないこともあるので、すべての約束から知らせが来たあと、最後の知らせから
    /// 30 秒、次が来なければ、それまでの分で済ませる。10 分たっても済まなければ、貼らない(書き残すだけ)
    private func receive(_ promises: [NSFilePromiseReceiver], into dir: URL) {
        let queue = OperationQueue()
        let lock = NSLock()
        var got: [(Int, Int, URL)] = []
        var pending = promises.count
        var finished = false
        // 届いた知らせの通し番号(最後の知らせから間が空いたかを見るため)
        var last = 0
        // 1 度でも知らせが来た約束(3 秒の待ちは、すべての約束から知らせが来てから始める。遅い約束を置いていかないように)
        var heard = Set<Int>()
        func finish() {
            lock.lock()
            guard !finished else { lock.unlock(); return }
            finished = true
            let paths = got.sorted { ($0.0, $0.1) < ($1.0, $1.1) }.map(\.2.path).filter { !Self.hasControl($0) }
                .map(Self.shellEscape)
            lock.unlock()
            DispatchQueue.main.async { [weak self] in
                if !paths.isEmpty { self?.paste(paths.joined(separator: " ")) }
            }
        }
        for (n, p) in promises.enumerated() {
            let expected = max(1, p.fileNames.count)
            var seen = 0
            // 約束ごとに別のフォルダに書かせる(同じ名前のファイルがぶつからないように)
            let sub = dir.appendingPathComponent(String(n), isDirectory: true)
            guard (try? Launch.privateDir(sub.path)) != nil else {
                lock.lock(); pending -= 1; heard.insert(n); let done = pending == 0; lock.unlock()
                if done { finish() }
                continue
            }
            p.receivePromisedFiles(atDestination: sub, options: [:], operationQueue: queue) { url, error in
                lock.lock()
                guard seen < expected else { lock.unlock(); return }
                if error == nil { got.append((n, seen, url)) }
                // エラーは、その約束の終わりとして数える(残りの知らせは来ないことがある)
                seen = error == nil ? seen + 1 : expected
                if seen == expected { pending -= 1 }
                let done = pending == 0
                last += 1
                let mine = last
                heard.insert(n)
                let allHeard = heard.count == promises.count
                lock.unlock()
                if done {
                    finish()
                } else if allHeard {
                    // 知らせが名前の数より少ないこともあるので、最後の知らせから 30 秒、次が来なければ、それまでの分で済ませる
                    // (Live Photo の動画のように、同じ約束の中で書き出しに時間のかかるものを、置いていかないように長めに)
                    DispatchQueue.main.asyncAfter(deadline: .now() + 30) {
                        lock.lock(); let quiet = last == mine; lock.unlock()
                        if quiet { finish() }
                    }
                }
            }
        }
        // 大きな写真やビデオは書き出しに時間がかかるので、長めに待つ。期限が来たら貼らずに書き残すだけにする(遅れて
        // 貼ると、そのとき打っている文に混ざるので)
        DispatchQueue.main.asyncAfter(deadline: .now() + 600) {
            // 約束は、済むまで持ち続ける(先に手放すと、書き出しの知らせが来ないことがある)
            withExtendedLifetime(promises) {}
            lock.lock()
            let late = !finished
            finished = true
            lock.unlock()
            if late { NSLog("garenne: 落とされたものの書き出しが 10 分で済まなかったので、貼らない(\(dir.path))") }
        }
    }

    /// 落とされたものを書く一時の置き場(利用者ごとの一時フォルダの下に、落とすたびに新しく作る)
    static func dropDir() -> URL? {
        let dir = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("garenne-drops", isDirectory: true)
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        return (try? Launch.privateDir(dir.path)) != nil ? dir : nil
    }

    /// 改行などの制御文字を含むか(引用しても、打ち込まれた改行は Enter として効き、入力中のコマンドが動いてしまう。
    /// Ghostty の containsControlCharacters の説明のとおり、そういう名前は入れない)
    /// 表示の向きを変える字(U+202E など)や、行・段落の区切り(U+2028・U+2029)も、見た目をごまかせるので入れない
    static func hasControl(_ s: String) -> Bool {
        s.unicodeScalars.contains {
            [.control, .format, .lineSeparator, .paragraphSeparator].contains($0.properties.generalCategory)
        }
    }

    /// 落とされたファイルの場所を、シェル向けに引用して返す(Ghostty の getOpinionatedStringContents のファイルの扱いと
    /// 同じ)。名前に制御文字があるものは入れない
    static func dropFiles(_ pb: NSPasteboard) -> [String] {
        (pb.pasteboardItems ?? []).compactMap { item -> String? in
            guard let plist = item.propertyList(forType: .fileURL),
                  let url = NSURL(pasteboardPropertyList: plist, ofType: .fileURL) as URL?, url.isFileURL,
                  !hasControl(url.path) else { return nil }
            return shellEscape(url.path)
        }
    }

    /// シェルで意味を持つ字の前に `\` を付ける(Ghostty の Ghostty.Shell.escape と同じ)
    static func shellEscape(_ str: String) -> String {
        var result = str
        for char in "\\ ()[]{}<>\"'`!#$&;|*?\t" {
            result = result.replacingOccurrences(of: String(char), with: "\\\(char)")
        }
        return result
    }
}
