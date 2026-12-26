import AppKit
import SwiftUI
import UserNotifications

// macOS の通知。garenne が手前に無いときに、人が答えるもの(質問・承認・ログイン)だけを知らせる。ふつうの報告では知らせない。
// 文は、仕事の名前と質問の題まで。通知は、ほかの人の目に触れたり、鍵のかかった画面に出たりするので、背景やコマンドは写さない。

@MainActor
final class Notifier: NSObject, ObservableObject {
    static let shared = Notifier()
    /// 出すか(UserDefaults。メニューの「セッション」で切り替える)
    static let key = "notifyWaiting"
    /// これだけ待っても片付かないものを知らせる(すぐ通る承認で鳴らさないように)
    static let delay: TimeInterval = 3

    struct Item: Equatable {
        /// 知らせを1度にするための鍵。質問は `ask:<ID>`、セッションは `session:<ID>:<待っているもの>`
        let key: String
        let title: String
        let body: String
        var ask: String?
        var session: String?
    }

    /// 通知を押して開いた質問(一覧がそこまで送り、少しのあいだ枠を付ける)
    @Published private(set) var target: String?

    /// 今、人を待っているもの
    private var items: [String: Item] = [:]
    /// もう知らせたか、見せたもの
    private var told: Set<String> = []
    private var sent: [String: Date] = [:]
    /// 一覧が届く前に押されたもの(通知から立ち上がったとき)
    private var pressed: String?
    private var ready = false

    /// swift build のままの実行ファイルには名前(bundle ID)が無く、通知の仕組みを呼ぶと落ちる
    private let center = Bundle.main.bundleIdentifier == nil ? nil : UNUserNotificationCenter.current()

    #if DEBUG
    /// 試しで、手前に無いことにする
    private var away = false
    private var inFront: Bool { !away && NSApp.isActive }
    #else
    private var inFront: Bool { NSApp.isActive }
    #endif

    static var isOn: Bool { UserDefaults.standard.object(forKey: key) as? Bool ?? true }

    /// 立ち上がるときに呼ぶ(通知を押して立ち上がったことも受け取れるように、立ち上がり終える前に)
    func start() {
        center?.delegate = self
        if Self.isOn { askPermission() }
    }

    func switched(_ on: Bool) {
        ViewerLog.write(on ? "on" : "off", to: "notify.jsonl", [:])
        guard on else {
            center?.removeAllDeliveredNotifications()
            sent = [:]
            return
        }
        askPermission(settings: true)
    }

    /// まだ聞いていなければ、macOS が人に許可を聞く。`settings` なら、前に断られているときにシステム設定を開く
    private func askPermission(settings: Bool = false) {
        guard let center else { return }
        Task {
            let ok = (try? await center.requestAuthorization(options: [.alert, .sound])) ?? false
            ViewerLog.write("permission", to: "notify.jsonl", ["ok": ok])
            if !ok, settings, let id = Bundle.main.bundleIdentifier,
               let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=\(id)") {
                NSWorkspace.shared.open(url)
            }
        }
    }

    /// 本体の一覧が届くたびに呼ぶ
    func sync(_ model: SessionsModel) {
        ready = true
        var now: [String: Item] = [:], order: [String] = []
        for a in model.asks where a.onlyHuman {
            let title = a.title ?? a.from.map { model.name(of: $0) } ?? "garenne"
            let i = Item(key: "ask:\(a.id)", title: title, body: Self.short(a.question), ask: a.id)
            now[i.key] = i
            order.append(i.key)
        }
        for s in model.waiting {
            let name = model.name(of: s.id), task = model.openTask(of: s.id)?.title
            // 待っているわけの文(コマンドが入る)は写さない
            let what = switch s.activity?.kind {
            case "permission": "承認を待っている"
            case "question": "答えを待っている"
            case "auth": "ログインを待っている"
            default: "あなたを待っている"
            }
            let i = Item(key: "session:\(s.id):\(s.activity?.kind ?? "-")", title: task ?? name, body: task == nil ? what : "\(name) が\(what)", session: s.id)
            now[i.key] = i
            order.append(i.key)
        }
        let before = items
        items = now
        for (k, i) in before where now[k] == nil { ended(k, i) }
        for k in order where before[k] == nil && !told.contains(k) {
            DispatchQueue.main.asyncAfter(deadline: .now() + Self.delay) { [weak self] in MainActor.assumeIsolated { self?.consider(k) } }
        }
        if let k = pressed {
            pressed = nil
            show(k)
        }
    }

    private static func short(_ s: String) -> String { s.count > 120 ? s.prefix(120) + "…" : s }

    private func consider(_ k: String) {
        guard let i = items[k], told.insert(k).inserted else { return }
        // 手前にあれば、ツールバーの印で分かる
        guard !inFront, Self.isOn else {
            ViewerLog.write("silent", to: "notify.jsonl", ["key": k, "why": Self.isOn ? "front" : "off"])
            return
        }
        let began = Date()
        sent[k] = began
        guard let center else {
            ViewerLog.write("dry", to: "notify.jsonl", ["key": k])
            #if DEBUG
            SelfTest.log("SELFTEST notify title=\(i.title) body=\(i.body)")
            #endif
            return
        }
        let c = UNMutableNotificationContent()
        (c.title, c.body, c.sound) = (i.title, i.body, .default)
        Task {
            do {
                try await center.add(UNNotificationRequest(identifier: k, content: c, trigger: nil))
                ViewerLog.write("sent", to: "notify.jsonl", ["key": k])
                // 渡しているあいだに片付いたものは、残さない
                if items[k] == nil { center.removeDeliveredNotifications(withIdentifiers: [k]) }
            } catch {
                // 許可されていないときも、ここに来る
                ViewerLog.write("failed", to: "notify.jsonl", ["key": k, "code": (error as NSError).code])
            }
        }
    }

    /// もう待っていない。質問の ID は使い回されないので、知らせた印を残す(本体が立て直ったときに、もう一度鳴らさないように)
    private func ended(_ k: String, _ i: Item) {
        if i.session != nil { told.remove(k) }
        guard let at = sent.removeValue(forKey: k) else { return }
        ViewerLog.write("ended", to: "notify.jsonl", began: at, ["key": k])
        center?.removeDeliveredNotifications(withIdentifiers: [k])
    }

    /// 通知が押された
    private func press(_ k: String) {
        ViewerLog.write("opened", to: "notify.jsonl", began: sent[k], ["key": k])
        NSApp.activate()
        if let w = NSApp.windows.first(where: { $0.isMiniaturized }) { w.deminiaturize(nil) }
        if ready { show(k) } else { pressed = k }
    }

    private func show(_ k: String) {
        let model = SessionsModel.shared
        if let id = items[k]?.session, let s = model.sessions.first(where: { $0.id == id }) {
            SwitcherState.shared.close()
            OverviewState.shared.close()
            SidebarState.shared.yield()
            model.show(s)
            return
        }
        // もう片付いていれば、残っているものの一覧だけを見せる
        SidebarState.shared.open(.waiting)
        guard let id = items[k]?.ask else { return }
        target = id
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.5) { [weak self] in MainActor.assumeIsolated { if self?.target == id { self?.target = nil } } }
    }
}

extension Notifier: UNUserNotificationCenterDelegate {
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        guard response.actionIdentifier == UNNotificationDefaultActionIdentifier else { return }
        let k = response.notification.request.identifier
        await MainActor.run { press(k) }
    }

    /// 出すまでのあいだに garenne が手前に来たら、出さない
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions { [] }
}

/// 通知を押して開いた質問に、少しのあいだ付ける枠
struct TargetMark: ViewModifier {
    let on: Bool
    func body(content: Content) -> some View {
        content.overlay { if on { RoundedRectangle(cornerRadius: 12).strokeBorder(.tint, lineWidth: 2) } }
            .animation(.easeOut(duration: 0.2), value: on)
    }
}

#if DEBUG
extension Notifier {
    /// 通知の試し(GARENNE_SELFTEST=notify)。本物の通知は出さず、出すはずの文を記録に出す。押したことにして、開くところを撮る
    func selfTest() {
        away = true
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            DispatchQueue.main.asyncAfter(deadline: .now() + t) { MainActor.assumeIsolated { f() } }
        }
        func shot(_ name: String) {
            guard let to = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"], let w = NSApp.windows.first(where: \.isVisible) else { return }
            let p = Process()
            p.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
            p.arguments = ["-x", "-o", "-l", "\(w.windowNumber)", "\(to)/\(name).png"]
            try? p.run()
            p.waitUntilExit()
        }
        step(8) { [self] in
            SelfTest.log("SELFTEST waiting=\(items.count) sent=\(sent.count)")
            NSApp.windows.first(where: \.isVisible)?.setFrame(NSRect(x: 80, y: 60, width: 1000, height: 620), display: true)
            // いちばん下の質問を押したことにする
            guard let last = SessionsModel.shared.asks.last(where: \.onlyHuman) else { return SelfTest.log("SELFTEST BAD no-ask\nSELFTEST done") }
            press("ask:\(last.id)")
            if target != last.id { SelfTest.log("SELFTEST BAD target") }
            step(1) {
                if !(SidebarState.shared.isOpen && SidebarState.shared.tab == .waiting) { SelfTest.log("SELFTEST BAD closed") }
                shot("1-pressed")
                step(2.5) { [self] in
                    if target != nil { SelfTest.log("SELFTEST BAD mark-stays") }
                    guard let s = items.values.first(where: { $0.session != nil }) else { return SelfTest.log("SELFTEST done") }
                    press(s.key)
                    step(1) {
                        if !Workspace.shared.openSessions.contains(s.session ?? "") { SelfTest.log("SELFTEST BAD session") }
                        shot("2-session")
                        SelfTest.log("SELFTEST done")
                    }
                }
            }
        }
    }
}
#endif
