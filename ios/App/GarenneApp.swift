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
        .veiled()
        // 前に出ているあいだだけ読む。登録し直したら、読み直す
        .task(id: Watching(on: phase == .active, registration: mac.registration)) {
            guard phase == .active else { return }
            mac.wake()
            await mac.watch()
        }
    }

    private struct Watching: Equatable {
        let on: Bool
        let registration: Registration?
    }
}

extension View {
    /// アプリの切り替えの絵に、質問や登録の番号を残さない。シートは別に重なるので、シートの中身にも付ける
    func veiled() -> some View { modifier(Veil()) }
}

private struct Veil: ViewModifier {
    @Environment(\.scenePhase) private var phase

    func body(content: Content) -> some View {
        content.overlay {
            if phase != .active {
                Rectangle().fill(.background).ignoresSafeArea()
                    .overlay { Image(systemName: "eye.slash").font(.largeTitle).foregroundStyle(.secondary) }
            }
        }
    }
}
