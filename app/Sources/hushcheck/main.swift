// 警告音が鳴るはずのことを1つして、終わる。Backstage・Hush の試験が、音のサーバーに届かない箱の中で動かす(箱の印が無ければ、何もせずに終わる)
#if DEBUG
import AppKit
import Backstage

@MainActor final class Off: NSObject, NSMenuItemValidation {
    @objc func go(_: Any?) {}
    func validateMenuItem(_: NSMenuItem) -> Bool { false }
}

@MainActor func run() {
    // 箱に入っていなければ、何もしない(人の Mac で鳴らさない)
    guard ProcessInfo.processInfo.environment["GARENNE_HUSH_CHECK"] == "boxed" else { return print("箱の外では動かさない") }
    Backstage.enter()
    // 試しのアプリと同じに、止める部品が無ければここで終わる
    if CommandLine.arguments.last == "need" { Backstage.needHush(); return print("動き続けた") }
    let app = NSApplication.shared
    app.setActivationPolicy(.prohibited)
    let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 100, height: 100), styleMask: [.titled], backing: .buffered, defer: true)
    func key(_ c: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) -> NSEvent {
        NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber, context: nil,
                         characters: c, charactersIgnoringModifiers: c, isARepeat: false, keyCode: code)!
    }
    let off = Off()
    switch CommandLine.arguments.last {
    case "beep": NSSound.beep()
    case "key": w.sendEvent(key("q", 12))
    // キーを受ける窓が無いまま、アプリに届いたキー(画面の試し asks で、本当に鳴った)
    case "app": app.sendEvent(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil,
                                               characters: "q", charactersIgnoringModifiers: "q", isARepeat: false, keyCode: 12)!)
    case "menu":
        let bar = NSMenu(), menu = NSMenu()
        bar.addItem(withTitle: "x", action: nil, keyEquivalent: "").submenu = menu
        menu.addItem(withTitle: "off", action: #selector(Off.go), keyEquivalent: "k").target = off
        app.mainMenu = bar
        _ = bar.performKeyEquivalent(with: key("k", 40, .command))
    default: return print("beep・key・app・menu のどれか")
    }
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.3))
    print("裏=\(Backstage.isOn) 止める部品=\(Backstage.isHushed)")
}
run()
#endif
