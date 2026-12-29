#if DEBUG
import Backstage
#endif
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
        /// 同じセッションの、別の待ちと見分ける印(コマンドが入るので、知らせにも記録にも写さない)
        var mark: String?
        /// 待ち始めたところを見た時刻
        var born = Date()

        func same(_ o: Item) -> Bool { key == o.key && mark == o.mark }
    }

    /// 通知を押して開いた質問(一覧がそこまで送り、少しのあいだ枠を付ける)
    @Published private(set) var target: String?

    /// 今、人を待っているもの
    private var items: [String: Item] = [:]
    private var order: [String] = []
    /// もう知らせたか、人が答えたとみなしたもの
    private var told: Set<String> = []
    private var sent: [String: Date] = [:]
    /// 一覧が届く前に押されたもの(通知から立ち上がったとき)
    private var pressed: String?
    private var ready = false
    /// セッションのペインで、人が最後にキーを打った時刻
    private var typed: [String: Date] = [:]
    /// 最後に音を鳴らした時刻(まとめて出すときに、1度だけ鳴らす)
    private var rang = Date.distantPast

    /// swift build のままの実行ファイルには名前(bundle ID)が無く、通知の仕組みを呼ぶと落ちる
    private let center = Bundle.main.bundleIdentifier == nil || isTrial ? nil : UNUserNotificationCenter.current()

    /// 試しでは、包んだものから立てても、本物の通知を出さない
    private static var isTrial: Bool {
        #if DEBUG
        Backstage.isOn
        #else
        false
        #endif
    }

    #if DEBUG
    /// 試しで、手前にあるか無いかを決める
    private var pretend: Bool?
    private var inFront: Bool { pretend ?? NSApp.isActive }
    #else
    private var inFront: Bool { NSApp.isActive }
    #endif

    static var isOn: Bool { UserDefaults.standard.object(forKey: key) as? Bool ?? true }

    /// 立ち上がるときに呼ぶ(通知を押して立ち上がったことも受け取れるように、立ち上がり終える前に)
    func start() {
        center?.delegate = self
        if Self.isOn { askPermission() }
        // 手前にあるあいだに見送ったものを、離れたときに見直す
        NotificationCenter.default.addObserver(forName: NSApplication.didResignActiveNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.review() }
        }
        NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] e in
            MainActor.assumeIsolated {
                if !e.modifierFlags.contains(.command), e.window?.firstResponder is TerminalNSView,
                   let s = Workspace.shared.focusedPane.flatMap({ SessionsModel.shared.session(in: $0.content) }) { self?.typed[s.id] = Date() }
            }
            return e
        }
    }

    func switched(_ on: Bool) {
        ViewerLog.write(on ? "on" : "off", to: "notify.jsonl", [:])
        guard on else {
            center?.removeAllDeliveredNotifications()
            return
        }
        review()
        askPermission(settings: true)
    }

    /// まだ聞いていなければ、macOS が人に許可を聞く。`settings` なら、前に断られているときにシステム設定を開く
    private func askPermission(settings: Bool = false) {
        guard let center else { return }
        Task {
            let ok = (try? await center.requestAuthorization(options: [.alert, .sound])) ?? false
            ViewerLog.write("permission", to: "notify.jsonl", ["ok": ok])
            if ok { review() }
            if !ok, settings, let id = Bundle.main.bundleIdentifier,
               let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=\(id)") {
                NSWorkspace.shared.open(url)
            }
        }
    }

    /// 本体の一覧が届くたびに呼ぶ
    func sync(_ model: SessionsModel) {
        let first = !ready
        ready = true
        var now: [String: Item] = [:]
        order = []
        for a in model.asks where a.onlyHuman {
            let title = a.title ?? a.from.map { model.name(of: $0) } ?? "garenne"
            let i = Item(key: "ask:\(a.id)", title: title, body: Self.short(a.question), ask: a.id)
            now[i.key] = i
            order.append(i.key)
        }
        for s in model.waiting {
            let name = model.name(of: s.id), task = model.openTitle(of: s.id)
            // 待っているわけの文(コマンドが入る)は写さない
            let what = switch s.activity?.kind {
            case "permission": "承認を待っている"
            case "question": "答えを待っている"
            case "auth": "ログインを待っている"
            default: "あなたを待っている"
            }
            let i = Item(key: "session:\(s.id):\(s.activity?.kind ?? "-")", title: task ?? name, body: task == nil ? what : "\(name) が\(what)", session: s.id, mark: s.activity?.msg)
            now[i.key] = i
            order.append(i.key)
        }
        let before = items
        items = now
        for (k, i) in before {
            // 続いている待ちは、始まりを引き継ぐ
            if let n = now[k], n.same(i) { items[k]?.born = i.born } else { ended(k, i) }
        }
        for k in order where before[k]?.born != items[k]?.born { schedule(k) }
        if first { adopt() }
        if let k = pressed {
            pressed = nil
            show(k)
        }
    }

    private static func short(_ s: String) -> String { s.count > 120 ? s.prefix(120) + "…" : s }

    /// 前に立ち上げたときに出した通知を引き取る:片付いたものは消し、まだ待っているものは、もう一度は知らせない
    private func adopt() {
        guard let center else { return }
        Task {
            let old = await center.deliveredNotifications().map(\.request.identifier)
            center.removeDeliveredNotifications(withIdentifiers: old.filter { items[$0] == nil })
            told.formUnion(old.filter { items[$0] != nil })
        }
    }

    /// まだ知らせていないものを、少し待って見直す
    private func review() {
        for k in order where !told.contains(k) { schedule(k) }
    }

    private func schedule(_ k: String) {
        guard let born = items[k]?.born, !told.contains(k) else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.delay) { [weak self] in MainActor.assumeIsolated { self?.consider(k, born) } }
    }

    private func consider(_ k: String, _ born: Date) {
        // 待っているあいだに片付いて、別の待ちに替わっていれば、そちらの番に任せる
        guard let i = items[k], i.born == born, !told.contains(k) else { return }
        let model = SessionsModel.shared
        // 本体につなげなくなって、画面の一覧から消えたもの。次に一覧が届いたら、待ち始めから数え直す
        guard i.ask.map({ id in model.asks.contains { $0.id == id } }) ?? model.waiting.contains(where: { $0.id == i.session }) else {
            items[k] = nil
            return
        }
        // 手前にあれば、ツールバーの印で分かる(離れたときに見直す)
        guard !inFront, Self.isOn else {
            ViewerLog.write("silent", to: "notify.jsonl", ["key": k, "why": Self.isOn ? "front" : "off"])
            return
        }
        told.insert(k)
        // 承認しても、道具が動き終わるまでは「待っている」のまま。待ち始めてからそのペインで打っていれば、もう答えたとみなす
        if let id = i.session, let at = typed[id], at > born {
            ViewerLog.write("silent", to: "notify.jsonl", ["key": k, "why": "typed"])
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
        (c.title, c.body) = (i.title, i.body)
        if began.timeIntervalSince(rang) > 1 {
            c.sound = .default
            rang = began
        }
        Task {
            do {
                try await center.add(UNNotificationRequest(identifier: k, content: c, trigger: nil))
                ViewerLog.write("sent", to: "notify.jsonl", ["key": k])
                // 渡しているあいだに片付いたか、切られたものは、残さない
                if items[k] == nil || !Self.isOn { center.removeDeliveredNotifications(withIdentifiers: [k]) }
            } catch {
                // 許可されていないときも、ここに来る。許可されるか、次に手前から離れたときに、もう一度試す
                told.remove(k)
                sent[k] = nil
                ViewerLog.write("failed", to: "notify.jsonl", ["key": k, "code": (error as NSError).code])
            }
        }
    }

    /// もう待っていない。質問の ID は使い回されないので、知らせた印を残す(本体が立て直ったときに、もう一度鳴らさないように)
    private func ended(_ k: String, _ i: Item) {
        if i.session != nil { told.remove(k) }
        center?.removeDeliveredNotifications(withIdentifiers: [k])
        guard let at = sent.removeValue(forKey: k) else { return }
        ViewerLog.write("ended", to: "notify.jsonl", began: at, ["key": k])
    }

    /// 通知が押された
    private func press(_ k: String) {
        ViewerLog.write("opened", to: "notify.jsonl", began: sent[k], ["key": k])
        AppDelegate.comeForward()
        if let w = NSApp.windows.first(where: AppDelegate.isMain) {
            if w.isMiniaturized { w.deminiaturize(nil) }
            // スマホの口の窓がキーを受けていたら、こちらに移す
            w.makeKeyAndOrderFront(nil)
        }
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
        pretend = true
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            DispatchQueue.main.asyncAfter(deadline: .now() + t) { MainActor.assumeIsolated { f() } }
        }
        func shot(_ name: String) {
            guard let to = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"], !to.isEmpty else { return }
            SelfTest.shoot(NSApp.windows.first(where: \.isVisible), "\(to)/\(name).png")
        }
        step(6) { [self] in
            // 手前にあるあいだは知らせず、離れたら、まだ待っているものを知らせる。そのペインで打ったものは、答えたとみなす
            if !sent.isEmpty { SelfTest.log("SELFTEST BAD front") }
            let gone = items.values.filter { $0.session != nil }.sorted { $0.key < $1.key }.dropFirst().first
            if let id = gone?.session { typed[id] = Date() }
            pretend = false
            review()
            step(3.5) { [self] in if let k = gone?.key, sent[k] != nil { SelfTest.log("SELFTEST BAD typed") } }
        }
        step(10) { [self] in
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
