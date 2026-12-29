#if DEBUG
import AppKit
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

    /// 窓の左上から見た `from` を押して引き、`to` に置く。引き始めたか、受け取られたかを返す
    static func drag(_ w: NSWindow, _ from: CGPoint, _ to: CGPoint) async -> (began: Bool, dropped: Bool) {
        guard let begin = class_getInstanceMethod(NSView.self, #selector(NSView.beginDraggingSession(with:event:source:))),
              let stand = class_getInstanceMethod(NSView.self, #selector(NSView.selfTestBegin(with:event:source:))) else { return (false, false) }
        caught = nil
        method_exchangeImplementations(begin, stand)
        func at(_ p: CGPoint) -> NSPoint { NSPoint(x: p.x, y: w.frame.height - p.y) }
        send(w, .leftMouseDown, from)
        for i in 1...6 {
            try? await Task.sleep(for: .milliseconds(30))
            send(w, .leftMouseDragged, CGPoint(x: from.x, y: from.y + CGFloat(i) * 4))
        }
        try? await Task.sleep(for: .milliseconds(200))
        send(w, .leftMouseUp, CGPoint(x: from.x, y: from.y + 24))
        method_exchangeImplementations(begin, stand)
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

    fileprivate static func took(_ items: [NSDraggingItem], _ source: any NSDraggingSource) -> NSDraggingSession {
        let session = NSDraggingSession()
        caught = (items, session, source)
        return session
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

extension NSView {
    /// 引き始めの代わり:引くものを控えるだけで、macOS には渡さない
    @objc fileprivate func selfTestBegin(with items: [NSDraggingItem], event: NSEvent, source: any NSDraggingSource) -> NSDraggingSession {
        DragTest.took(items, source)
    }
}
#endif
