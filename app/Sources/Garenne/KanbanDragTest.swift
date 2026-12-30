#if DEBUG
import AppKit
import Backstage
import ObjectiveC

/// 札を引いて置く動きの試し。引き始めと、置いたあとは本物を通し、あいだ(macOS がマウスを追うところ)だけを飛ばす。
/// 人のマウスは動かさない
@MainActor
enum DragTest {
    private static var caught: (items: [NSDraggingItem], session: NSDraggingSession, source: any NSDraggingSource)?

    private static func send(_ w: NSWindow, _ t: NSEvent.EventType, _ p: CGPoint) {
        NSEvent.mouseEvent(with: t, location: NSPoint(x: p.x, y: w.frame.height - p.y), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                           windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: t == .leftMouseUp ? 0 : 1).map(w.sendEvent)
    }

    /// 窓の左上から見た `p` を、1回押して離す
    static func click(_ w: NSWindow, _ p: CGPoint) async {
        send(w, .leftMouseDown, p)
        try? await Task.sleep(for: .milliseconds(60))
        send(w, .leftMouseUp, p)
    }

    /// 窓の左上から見た `p` を右クリックして出る一覧から、`title` を選ぶ(一覧は画面に出さない)。無ければ false
    static func choose(_ w: NSWindow, _ p: CGPoint, _ title: String) -> Bool {
        let at = NSPoint(x: p.x, y: w.frame.height - p.y)
        guard let e = NSEvent.mouseEvent(with: .rightMouseDown, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                         windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1) else { return false }
        var v = w.contentView?.superview?.hitTest(at)
        while let x = v {
            if let m = x.menu(for: e) {
                m.delegate?.menuNeedsUpdate?(m)
                m.update()
                let i = m.indexOfItem(withTitle: title)
                if i >= 0 {
                    m.performActionForItem(at: i)
                    return true
                }
            }
            v = x.superview
        }
        return false
    }

    /// 窓の上の端を、画面の上の端に合わせる。小さい画面で大きい窓を試すと、押す所が画面の外に出る(人は、画面の外からは引けない)
    static func onScreen(_ w: NSWindow) {
        guard let s = w.screen ?? NSScreen.main else { return }
        w.setFrameOrigin(NSPoint(x: s.frame.minX, y: s.frame.maxY - w.frame.height))
    }

    /// 引き始めるかだけを見る(どこにも置かない)。始まらないわけを、条件を変えて見分けるため
    static func begins(_ w: NSWindow, _ from: CGPoint, _ name: String) async -> Bool {
        await pull(w, from, name)
        guard let (items, session, source) = caught else { return false }
        source.draggingSession?(session, endedAt: w.convertPoint(toScreen: NSPoint(x: from.x, y: w.frame.height - from.y)), operation: [])
        return !items.isEmpty
    }

    /// `from` を押して、下へ 24 引き、離す。引き始めは `caught` に入る。どこまで届いたかを、記録に出す
    private static func pull(_ w: NSWindow, _ from: CGPoint, _ name: String) async {
        // macOS には、試しが終わるまでずっと渡さない(ここだけ止めて戻すと、遅れて届いた引き始めが、本物になる)
        Backstage.holdDrags()
        Backstage.onDrag = took
        caught = nil
        guard Backstage.dragsHeld else { return SelfTest.log("SELFTEST BAD pull \(name) 引く動きをふさげていないので、引かない") }
        let at = NSPoint(x: from.x, y: w.frame.height - from.y), place = w.convertPoint(toScreen: at)
        let hit = w.contentView?.superview?.hitTest(at)
        var chain: [NSView] = []
        var v = hit
        while let x = v { chain.append(x); v = x.superview }
        let hands = chain.flatMap(\.gestureRecognizers)
        /// 引く動きを見分けるものの、いまの段(0 待ち・1 始まった・2 続いている・3 終わった・4 取りやめ・5 違った)
        func states() -> String { hands.map { "\($0.state.rawValue)" }.joined() }
        SelfTest.log("SELFTEST pull \(name) 押す所=\(place) 画面の中=\(NSScreen.screens.contains { $0.frame.contains(place) }) 画面=\(w.screen?.frame.debugDescription ?? "無し") 窓=\(w.frame) 当たる=\(hit.map { "\(type(of: $0))" } ?? "無し") 押しているボタン=\(NSEvent.pressedMouseButtons)")
        SelfTest.log("SELFTEST pull \(name) 見分けるもの=\(hands.map { "\(type(of: $0))" })")
        let seen = Seen(hit)
        let start = ProcessInfo.processInfo.systemUptime
        var steps = [states()]
        send(w, .leftMouseDown, from)
        steps.append(states())
        for i in 1...6 {
            try? await Task.sleep(for: .milliseconds(30))
            send(w, .leftMouseDragged, CGPoint(x: from.x, y: from.y + CGFloat(i) * 4))
            steps.append(states())
        }
        // 引き始めは、画面の部品の都合で、あとから届く
        for _ in 0..<100 where caught == nil { try? await Task.sleep(for: .milliseconds(20)) }
        let waited = Int((ProcessInfo.processInfo.systemUptime - start) * 1000)
        steps.append(states())
        send(w, .leftMouseUp, CGPoint(x: from.x, y: from.y + 24))
        steps.append(states())
        SelfTest.log("SELFTEST pull \(name) 始まった=\(caught != nil) 入り口=\(caught != nil ? Backstage.entry ?? "-" : "-") \(waited)ms 段=\(steps.joined(separator: ">")) 届いた=\(seen.end())")
    }

    /// 窓の左上から見た `from` を押して引き、`to` に置く。引き始めたか、受け取られたかを返す
    static func drag(_ w: NSWindow, _ from: CGPoint, _ to: CGPoint) async -> (began: Bool, dropped: Bool) {
        func at(_ p: CGPoint) -> NSPoint { NSPoint(x: p.x, y: w.frame.height - p.y) }
        await pull(w, from, "drag")
        guard let (items, session, source) = caught, !items.isEmpty else { return (false, false) }
        // 引き終わったことも伝える(伝えないと、次に引き始められない)
        defer { source.draggingSession?(session, endedAt: w.convertPoint(toScreen: at(to)), operation: .copy) }

        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        board.writeObjects(items.compactMap { $0.item as? NSPasteboardWriting })
        // 受け取る口を持つ view のうち、そこに重なるもの(手前から)
        func takers(_ v: NSView) -> [NSView] {
            v.isHidden ? [] : v.subviews.reversed().flatMap(takers) + (v.registeredDraggedTypes.isEmpty || !v.convert(v.bounds, to: nil).contains(at(to)) ? [] : [v])
        }
        let info = Info(w, at(to), board, items.count)
        for x in w.contentView?.superview.map(takers) ?? [] {
            guard x.draggingEntered(info) != [], x.draggingUpdated(info) != [] else { continue }
            let ok = x.prepareForDragOperation(info) && x.performDragOperation(info)
            x.concludeDragOperation(info)
            return (true, ok)
        }
        return (true, false)
    }

    /// 入り口を通らずに、奥の道(窓を出すところ)から始めても、出る前に止まるか
    static func holds(_ w: NSWindow) -> Bool {
        // ふさぐ前に通すと、本物が始まる
        Backstage.holdDrags()
        guard Backstage.dragsHeld, Backstage.escaped.isEmpty, let e = NSEvent.mouseEvent(with: .leftMouseDragged, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                                                    windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1) else { return false }
        Backstage.probing { w.drag(NSImage(size: NSSize(width: 8, height: 8)), at: .zero, offset: .zero, event: e, pasteboard: .withUniqueName(), source: w, slideBack: false) }
        defer { Backstage.forgetEscaped() }
        SelfTest.log("SELFTEST held 止めた所=\(Backstage.escaped)")
        return !Backstage.escaped.isEmpty
    }

    private static func took(_ items: [NSDraggingItem], _ source: any NSDraggingSource) -> NSDraggingSession {
        let session = NSDraggingSession()
        caught = (items, session, source)
        return session
    }

    /// 押した所の view に、押す・引く・離すが届いた数。届いたものは、そのまま元の動きに渡す
    @MainActor private final class Seen {
        private var counts = [0, 0, 0]
        private var undo: [() -> Void] = []

        init(_ v: NSView?) {
            guard let v else { return }
            typealias Take = @convention(c) (AnyObject, Selector, NSEvent) -> Void
            for (n, s) in [#selector(NSResponder.mouseDown(with:)), #selector(NSResponder.mouseDragged(with:)), #selector(NSResponder.mouseUp(with:))].enumerated() {
                guard let m = class_getInstanceMethod(type(of: v), s) else { continue }
                let old = method_getImplementation(m), run = unsafeBitCast(old, to: Take.self)
                let imp = imp_implementationWithBlock({ [weak self, weak v] me, e in
                    if me === v { self?.counts[n] += 1 }
                    run(me, s, e)
                } as @convention(block) (AnyObject, NSEvent) -> Void)
                method_setImplementation(m, imp)
                undo.append { method_setImplementation(m, old) }
            }
        }

        func end() -> String {
            undo.reversed().forEach { $0() }
            undo = []
            return "押す\(counts[0])・引く\(counts[1])・離す\(counts[2])"
        }
    }

    @MainActor private final class Info: NSObject, @preconcurrency NSDraggingInfo {
        let draggingDestinationWindow: NSWindow?
        let draggingLocation: NSPoint
        let draggingPasteboard: NSPasteboard
        var numberOfValidItemsForDrop: Int
        var draggingFormation: NSDraggingFormation = .default
        var animatesToDestination = false
        let draggingSourceOperationMask: NSDragOperation = [.copy, .move, .generic]
        var draggedImageLocation: NSPoint { draggingLocation }
        var draggedImage: NSImage? { nil }
        var draggingSource: Any? { nil }
        let draggingSequenceNumber = Int.random(in: 1_000_000...2_000_000)
        var springLoadingHighlight: NSSpringLoadingHighlight { .none }

        init(_ w: NSWindow, _ at: NSPoint, _ board: NSPasteboard, _ n: Int) {
            (draggingDestinationWindow, draggingLocation, draggingPasteboard, numberOfValidItemsForDrop) = (w, at, board, n)
        }

        func slideDraggedImage(to screenPoint: NSPoint) {}
        func enumerateDraggingItems(options: NSDraggingItemEnumerationOptions, for view: NSView?, classes: [AnyClass], searchOptions: [NSPasteboard.ReadingOptionKey: Any],
                                    using block: (NSDraggingItem, Int, UnsafeMutablePointer<ObjCBool>) -> Void) {}
        func resetSpringLoading() {}
    }
}
#endif
