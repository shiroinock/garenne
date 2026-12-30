import SwiftUI
import UserNotifications

/// 通知。届くのは「答え待ちが○件」だけで、中身は、開いてから Mac に取りに行く
@MainActor @Observable
final class Bell: NSObject, UIApplicationDelegate {
    /// Apple がこの端末に渡した番号(16進)。通知を許していなければ nil
    private(set) var token: String?
    /// 許すかどうかの答えが出た(出るまでは、Mac に何も言わない)
    private(set) var decided = false

    /// 開いてから、アイコンに出した数字
    @ObservationIgnored private var shown: Int?

    /// 裏に回ったら、次に開いたときにまた合わせる(そのあいだに通知が数字を替えるので)
    func leave() { shown = nil }

    /// 登録した端末で、前に出るたびに呼ぶ。初めてなら、許すかを iOS が聞く。番号は変わることがあるので、毎回もらい直す
    func ask() async {
        let center = UNUserNotificationCenter.current()
        // 答える前に閉じられたら、次に前に出たときに見直す
        guard let ok = try? await center.requestAuthorization(options: [.alert, .badge, .sound]) else { return }
        if ok {
            UIApplication.shared.registerForRemoteNotifications()
        } else {
            token = nil
            decided = true
        }
    }

    /// 開いているあいだは、画面に出ているので、アイコンの数字を合わせて、出ている通知を片付ける
    func show(_ count: Int) {
        if shown == count { return }
        shown = count
        let center = UNUserNotificationCenter.current()
        center.setBadgeCount(count)
        center.removeAllDeliveredNotifications()
    }

    /// 登録を外したら、もう受けない
    func stop() {
        UIApplication.shared.unregisterForRemoteNotifications()
        token = nil
        decided = false
        show(0)
    }

    func application(_: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken t: Data) {
        token = t.map { String(format: "%02x", $0) }.joined()
        decided = true
    }

    /// 裏で起こされた。答え待ちが無くなっていれば、出ている通知を消す
    func application(
        _: UIApplication, didReceiveRemoteNotification info: [AnyHashable: Any],
        fetchCompletionHandler done: @escaping (UIBackgroundFetchResult) -> Void
    ) {
        guard Notice.clears(info) else { return done(.noData) }
        let center = UNUserNotificationCenter.current()
        center.removeAllDeliveredNotifications()
        Task {
            // 消すのは頼むだけなので、次の頼みの答えが返るまで、アプリを止めさせない
            try? await center.setBadgeCount(0)
            _ = await center.deliveredNotifications().count
            done(.newData)
        }
    }

    // 番号をもらえなければ(ネットにつながっていない、など)、前に渡したものを、そのままにする
    func application(_: UIApplication, didFailToRegisterForRemoteNotificationsWithError _: Error) {}
}
