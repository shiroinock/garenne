// 試しのビルドだけに入れる(release では空になる)
#if DEBUG
import AppKit
import ObjectiveC

/// 試しのアプリを、人の画面の裏だけで動かす。
///
/// 前に出すところを1つずつ探してふさぐと、足したときに漏れる。そこで、AppKit の入口をまとめて差し替え、どの道を通っても次を守る。
/// - 窓は、作ったときから、壁紙より後ろの段に置く(段を上げても、前に出しても、そこから動かない)
/// - アプリは、手前に来られず、Dock にもメニューバーにも出ない種類にする
/// - キーの受け手・カーソル・音・クリップボードを人から取らず、ほかのアプリを開かない
/// - ものを引く動きを始めない(始めると、macOS が、引く絵を出す窓を、画面いっぱいに、いちばん前へ出す)
///
/// 試しが動く Mac の違い(画面の大きさ・動きを減らす設定)で結果が変わらないように、それも、ここでそろえる。
///
/// 窓は自分で撮る(WindowShot)ので、見えないところにあっても写る。ほんとうに裏にいるかは、別のプロセス(trialwatch)が見張る。
@MainActor
public enum Backstage {
    /// 前に出してよいと、人が目の前で言った言葉。`1` のような印だけでは、前に出さない
    public nonisolated static let said: String? = env["GARENNE_SELFTEST_FRONT"].flatMap { $0.count >= 2 ? $0 : nil }

    /// 裏で動かすか。試しのときと、エージェントが立てたとき(試しの指定を忘れても、人の画面に出ないように)
    public nonisolated static let isOn = said == nil
        && ["GARENNE_SELFTEST", "GARENNE_SESSION_ID", "CLAUDECODE", "CODEX_THREAD_ID", "CODEX_SANDBOX"].contains { env[$0] != nil }

    private nonisolated static let env = ProcessInfo.processInfo.environment

    /// 壁紙のすぐ後ろ
    static let level = NSWindow.Level(rawValue: Int(CGWindowLevelForKey(.desktopWindow)) - 1)
    private static let board = NSPasteboard.withUniqueName()
    private static var entered = false
    private static var told: Set<String> = []

    /// 窓を1つも作らないうちに呼ぶ。裏で動かさないときは、何もしない
    public static func enter() {
        guard !entered else { return }
        entered = true
        // 人の前に出して流す試しでも、Mac の違いはそろえ、引く動きは始めない
        guard isOn else {
            if said != nil { machine(); holdDrags() }
            return
        }
        // 環境は、このあとアプリが外すので、先に読んでおく
        FileHandle.standardError.write(Data("BACKSTAGE 裏で動かす(人の画面には出ない)\n".utf8))
        app()
        windows()
        others()
        machine()
        holdDrags()
    }

    /// 音を止める部品(Hush)が読み込まれているか
    public nonisolated static var isHushed: Bool { dlsym(UnsafeMutableRawPointer(bitPattern: -2), "garenne_hush") != nil }

    /// 裏で動かすのに部品が無ければ、窓を作る前に終わる(人の Mac で警告音を鳴らさないように)
    public static func needHush() {
        guard isOn, !isHushed else { return }
        FileHandle.standardError.write(Data("BACKSTAGE 音を止める部品が無いので動かさない。scripts/verify.sh app で動かす\n".utf8))
        exit(1)
    }

    /// 引き始めを受け取る、試しの側の口。無ければ、引き始めは止めるだけにする
    public static var onDrag: (([NSDraggingItem], any NSDraggingSource) -> NSDraggingSession)?
    /// 最後に通った、引き始めの入り口の名前
    public private(set) static var entry: String?
    /// 入り口を通らずに、macOS の引く動きに入ろうとしたもの。空でなければ、止める入り口が足りない(窓は出していない)
    public private(set) static var escaped: [String] = []
    private static var holding = false
    /// 差し替えたもの(まだ効いているかを、あとから見る)
    private static var bolts: [(cls: AnyClass, name: Selector, imp: IMP)] = []

    /// 引く動きを、このあとずっと始めさせない(前に出して流すときも、試しで引くなら呼ぶ)。
    /// 引くところだけを差し替えて戻すと、機械が遅いとき、戻したあとに引き始めが届いて、本物が始まる
    public static func holdDrags() {
        guard !holding else { return }
        holding = true
        // 公開の入り口。どれも、引くもの・きっかけ(出来事かジェスチャー)・引く元の3つを受け取る
        typealias Begin = @convention(c) (AnyObject, Selector, NSArray, AnyObject, AnyObject) -> AnyObject
        for (c, name) in [(NSView.self as AnyClass, "beginDraggingSessionWithItems:event:source:"),
                          (NSView.self, "beginDraggingSessionWithItems:gesture:source:"), // macOS 27 から
                          (NSWindow.self, "beginDraggingSessionWithItems:event:source:")]
        where class_getInstanceMethod(c, Selector((name))) != nil {
            swap(c, name) { (_: Begin, _) in
                { _, items, _, source in
                    entry = "\(c) \(name)"
                    guard let onDrag, let items = items as? [NSDraggingItem], let source = source as? any NSDraggingSource else {
                        held("beginDraggingSession")
                        return NSDraggingSession()
                    }
                    return onDrag(items, source)
                } as @convention(block) (AnyObject, NSArray, AnyObject, AnyObject) -> AnyObject
            }
            bolt(c, name)
        }
        // どの入り口から来ても集まる、窓を出すところ。macOS が変わって入り口が増えても、窓が出る前に止まるように、
        // 引き始めるものを、名前の頭で全部ふさぐ。引数は読まないので、並びが違っても壊れない
        var names: [String] = []
        if let c = NSClassFromString("NSCoreDragManager") {
            var n: UInt32 = 0
            let list = class_copyMethodList(c, &n)
            names = (0..<Int(n)).compactMap { i in list.map { NSStringFromSelector(method_getName($0[i])) } }
                .filter { name in ["beginDragg", "_beginDrag", "dragImage:", "_dragUntil", "_tryCatchDrag"].contains { name.hasPrefix($0) } }.sorted()
            free(list)
            for name in names {
                swap(c, name) { (_: @convention(c) (AnyObject, Selector) -> Int, _) in
                    { _ in
                        escaped.append(name)
                        if !probed { FileHandle.standardError.write(Data("SELFTEST BAD 本物の引く動きが始まるところだった \(name)\n".utf8)) }
                        return 0
                    } as @convention(block) (AnyObject) -> Int
                }
                bolt(c, name)
            }
        }
        // 公開の入り口が通る2つ(引き始めと、わざと通す dragImage)が、どちらもふさがっていること
        let through = ["beginDraggingSessionWithItems:fromWindow:", "dragImage:fromWindow:"].allSatisfy { p in names.contains { $0.hasPrefix(p) } }
        // 通り道は macOS の版で変わる。まだ見ていない版では、人の画面の無い GitHub の Mac で通るまで、引かない
        deep = through && (seen.contains(ProcessInfo.processInfo.operatingSystemVersion.majorVersion) || env["GITHUB_ACTIONS"] == "true")
        FileHandle.standardError.write(Data("BACKSTAGE 引く動きをふさいだ \(bolts.map { "\($0.cls) \(NSStringFromSelector($0.name))" })\n".utf8))
    }

    private static var deep = false
    /// 引く動きをふさげると確かめた macOS(GitHub の Mac で kanban が通ったら足す)
    private static let seen = [26, 27]
    private static func bolt(_ c: AnyClass, _ name: String) {
        let s = Selector((name))
        if let m = class_getMethodImplementation(c, s) { bolts.append((c, s, m)) }
    }

    /// 引く動きが、いまもふさがっているか。集まる先が見つからない macOS では false(試しで引いてはいけない)
    public static var dragsHeld: Bool { holding && deep && bolts.allSatisfy { class_getMethodImplementation($0.cls, $0.name) == $0.imp } }

    private static var probed = false
    /// 試しで、わざと奥の道を通す(止まったことを、BAD と書かない)
    public static func probing(_ f: () -> Void) {
        probed = true
        f()
        probed = false
    }
    /// わざと通したあとに、数えたものを戻す
    public static func forgetEscaped() { escaped = [] }

    /// 止めたことを、道ごとに1度だけ記録に出す
    private static func held(_ what: String) {
        guard told.insert(what).inserted else { return }
        FileHandle.standardError.write(Data("BACKSTAGE 止めた \(what)\n".utf8))
    }

    private static func app() {
        let c: AnyClass = NSApplication.self
        typealias Policy = @convention(c) (AnyObject, Selector, Int) -> Bool
        swap(c, "setActivationPolicy:") { (old: Policy, s) in
            { me, p in
                if p != NSApplication.ActivationPolicy.prohibited.rawValue { held("setActivationPolicy") }
                return old(me, s, NSApplication.ActivationPolicy.prohibited.rawValue)
            } as @convention(block) (AnyObject, Int) -> Bool
        }
        drop(c, "activate")
        drop(c, "activateIgnoringOtherApps:")
        drop(c, "requestUserAttention:")
        drop(NSRunningApplication.self, "activateWithOptions:")
        drop(NSRunningApplication.self, "activateFromApplication:options:")
    }

    private static func windows() {
        let c: AnyClass = NSWindow.self
        typealias Init = @convention(c) (AnyObject, Selector, NSRect, UInt, UInt, Bool) -> Unmanaged<AnyObject>?
        swap(c, "initWithContentRect:styleMask:backing:defer:") { (old: Init, s) in
            { me, r, style, backing, wait in
                let w = old(me, s, r, style, backing, wait)
                (w?.takeUnretainedValue() as? NSWindow)?.level = level
                return w
            } as @convention(block) (AnyObject, NSRect, UInt, UInt, Bool) -> Unmanaged<AnyObject>?
        }
        typealias Level = @convention(c) (AnyObject, Selector, Int) -> Void
        swap(c, "setLevel:") { (old: Level, s) in
            { me, l in
                if l > level.rawValue, l != NSWindow.Level.normal.rawValue { held("setLevel \(l)") }
                old(me, s, level.rawValue)
            } as @convention(block) (AnyObject, Int) -> Void
        }
        // 順を変える前に、段を確かめる(作ったあとに、AppKit の中で段が変わっていても、前に出ないように)
        func lower(_ me: AnyObject) {
            guard let w = me as? NSWindow, w.level.rawValue > level.rawValue else { return }
            held("段が上がっていた \(type(of: w)) \(w.level.rawValue)")
            w.level = level
        }
        typealias One = @convention(c) (AnyObject, Selector, AnyObject?) -> Void
        typealias None = @convention(c) (AnyObject, Selector) -> Void
        typealias Order = @convention(c) (AnyObject, Selector, Int, Int) -> Void
        swap(c, "orderFront:") { (old: One, s) in
            { me, x in lower(me); old(me, s, x) } as @convention(block) (AnyObject, AnyObject?) -> Void
        }
        swap(c, "orderFrontRegardless") { (old: None, s) in
            { me in held("orderFrontRegardless"); lower(me); old(me, s) } as @convention(block) (AnyObject) -> Void
        }
        swap(c, "orderWindow:relativeTo:") { (old: Order, s) in
            { me, place, other in lower(me); old(me, s, place, other) } as @convention(block) (AnyObject, Int, Int) -> Void
        }
        // キーを受ける窓にはしない(手前に来なくても、キーだけを取れる窓がある)。出すことだけをする
        swap(c, "makeKeyAndOrderFront:") { (_: One, _) in
            { me, x in held("makeKeyAndOrderFront"); (me as? NSWindow)?.orderFront(x) } as @convention(block) (AnyObject, AnyObject?) -> Void
        }
        // 壁紙に隠れていても、見えている窓と同じ間合いで描かせる
        swap(c, "occlusionState") { (_: @convention(c) (AnyObject, Selector) -> UInt, _) in
            { _ in NSWindow.OcclusionState.visible.rawValue } as @convention(block) (AnyObject) -> UInt
        }
        drop(c, "makeKeyWindow")
        drop(c, "makeMainWindow")
        drop(c, "toggleFullScreen:")
    }

    /// 動かす Mac で違うもの
    private static func machine() {
        // 小さい画面でも、窓を頼まれた大きさにする(画面に収めようとすると、決まった大きさで見る試しが、別のものを見る)
        typealias Fit = @convention(c) (AnyObject, Selector, NSRect, AnyObject?) -> NSRect
        swap(NSWindow.self, "constrainFrameRect:toScreen:") { (_: Fit, _) in
            { _, r, _ in r } as @convention(block) (AnyObject, NSRect, AnyObject?) -> NSRect
        }
        // 動きの途中を見る試しがあるので、動きは減らさない。もとの値は、記録に残す
        typealias Still = @convention(c) (AnyObject, Selector) -> Bool
        let still = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        let screen = NSScreen.main?.frame.size ?? .zero
        FileHandle.standardError.write(Data("BACKSTAGE この Mac:視差効果を減らす=\(still) 画面=\(Int(screen.width))x\(Int(screen.height)) macOS=\(ProcessInfo.processInfo.operatingSystemVersionString)\n".utf8))
        swap(NSWorkspace.self, "accessibilityDisplayShouldReduceMotion") { (_: Still, _) in
            { _ in false } as @convention(block) (AnyObject) -> Bool
        }
    }

    private static func others() {
        // クリップボードは、このプロセスだけのものにする
        let mine = board
        swap(object_getClass(NSPasteboard.self)!, "generalPasteboard") { (_: @convention(c) (AnyObject, Selector) -> AnyObject, _) in
            { _ in mine } as @convention(block) (AnyObject) -> NSPasteboard
        }
        // ほかのアプリを開かない
        let ws: AnyClass = NSWorkspace.self
        for s in ["openURL:", "openFile:", "selectFile:inFileViewerRootedAtPath:", "activateFileViewerSelectingURLs:",
                  "openURL:configuration:completionHandler:", "openURLs:withApplicationAtURL:configuration:completionHandler:",
                  "openApplicationAtURL:configuration:completionHandler:"] { drop(ws, s) }
        // メニューは、開いているあいだマウスとキーを全部取る
        drop(NSMenu.self, "popUpMenuPositioningItem:atLocation:inView:")
        drop(object_getClass(NSMenu.self)!, "popUpContextMenu:withEvent:forView:")
        drop(NSCursor.self, "set")
        drop(NSCursor.self, "push")
        drop(NSCursor.self, "pop")
        drop(object_getClass(NSCursor.self)!, "pop")
        // 警告音(NSBeep)は、ここでは止めない(NSWindow・NSMenu など、鳴らす所が多くて漏れる)。Hush が、どこから鳴らしても止める
        drop(NSSound.self, "play")
    }

    /// 何もしない(値を返すものは 0・false・nil を返す)
    private static func drop(_ c: AnyClass, _ name: String) {
        swap(c, name) { (_: @convention(c) (AnyObject, Selector) -> Int, _) in
            { _ in held(name); return 0 } as @convention(block) (AnyObject) -> Int
        }
    }

    /// `c` の `name` を差し替える。無ければ落とす(macOS が変わって、黙って漏れないように)
    private static func swap<Old>(_ c: AnyClass, _ name: String, _ new: (Old, Selector) -> Any) {
        let s = Selector((name))
        guard let m = class_getInstanceMethod(c, s) else { fatalError("BACKSTAGE \(c) に \(name) が無い") }
        let old = unsafeBitCast(method_getImplementation(m), to: Old.self)
        let imp = imp_implementationWithBlock(new(old, s))
        // 親のクラスのものを差し替えないように、このクラスに足せるなら足す
        if !class_addMethod(c, s, imp, method_getTypeEncoding(m)) { method_setImplementation(m, imp) }
    }
}
#endif
