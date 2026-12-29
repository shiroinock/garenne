import SwiftUI

@main
struct GarenneApp: App {
    @State private var mac = Mac(keep: KeychainKeep())

    var body: some Scene {
        WindowGroup { RootView(mac: mac) }
    }
}

struct RootView: View {
    let mac: Mac
    @Environment(\.scenePhase) private var phase

    var body: some View {
        Group {
            if mac.registration == nil {
                PairView(mac: mac)
            } else {
                AsksView(mac: mac)
            }
        }
        // 前に出ているあいだだけ読む。登録し直したら、読み直す
        .task(id: Watching(on: phase == .active, registration: mac.registration)) {
            if phase == .active { await mac.watch() }
        }
    }

    private struct Watching: Equatable {
        let on: Bool
        let registration: Registration?
    }
}
