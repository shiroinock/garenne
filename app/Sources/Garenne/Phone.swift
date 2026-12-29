import AppKit
import CoreImage.CIFilterBuiltins
import SwiftUI

// スマホの口の窓(メニューの「セッション」→「スマホにつなぐ…」。アプリができるまで、メニューには出さない):入れる・切る・端末を登録する・取り消す。できるのは画面からだけで、
// CLI には無い(スマホからの答えは人の答えになるので)。

@MainActor
final class PhoneState: ObservableObject {
    static let shared = PhoneState()
    static let window = "phone"

    /// 本体に頼む道(つながると、一覧と一緒に渡される)
    var ask: ((ScreenRequestOp, TimeInterval) async throws -> Reply)?

    @Published private(set) var view: PhoneView?
    /// 出している登録の番号
    @Published private(set) var pairing: PhonePairing?
    /// 頼んだことが断られた理由(次に頼むか、窓を閉じるまで残す)
    @Published private(set) var error: String?
    /// 様子を読めない理由(読めたら消える)
    @Published private(set) var unread: String?
    @Published private(set) var busy = false

    /// 出している窓の番号(閉じていれば nil)。閉じてすぐ開き直したとき、前の窓の片付けが、新しい窓のものを片付けないように
    private var open: UUID?

    /// 窓を出しているあいだ、様子を読み続ける(登録が済んだことや、待ち受けられないことが分かるように)
    func watch() async {
        let me = UUID()
        open = me
        while !Task.isCancelled {
            if !busy { unread = await send(.phone) }
            try? await Task.sleep(for: .seconds(1))
        }
        guard open == me else { return }
        open = nil
        error = nil
        hidePairing()
    }

    func turn(_ on: Bool) { act(.phoneSwitch(ScreenRequestPhoneSwitch(on: on))) }
    func pair() { act(.phonePair) }
    func remove(_ d: PhoneDevice) { act(.phoneRemove(ScreenRequestPhoneRemove(device: d.id))) }
    /// 番号をしまう(もう使えないようにする)
    func hidePairing() {
        guard pairing != nil else { return }
        pairing = nil
        Task { if let e = await send(.phoneUnpair) { error = e } }
    }

    private func act(_ op: ScreenRequestOp) {
        guard !busy else { return }
        busy = true
        Task {
            error = await send(op)
            busy = false
        }
    }

    /// 頼んで、様子を受け取る。だめなら、そのわけを返す
    private func send(_ op: ScreenRequestOp) async -> String? {
        guard let ask else { return "本体につながっていない" }
        do {
            guard let got = try await ask(op, 10).phone else { return "本体が古い。アプリを立ち上げ直す" }
            // 登録が済むか、期限が切れるか、切ったら、番号をしまう
            let joined = view.map { old in got.devices.contains { d in !old.devices.contains { $0.id == d.id } } } ?? false
            if let p = got.pairing {
                pairing = p
                // 番号が届く前に窓を閉じていたら、見えないまま残さない
                if open == nil { hidePairing() }
            } else if joined || !got.on || expired { pairing = nil }
            if view != got { view = got }
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    private var expired: Bool { pairing.map { Double($0.expiresMs) / 1000 < Date().timeIntervalSince1970 } ?? false }
}

/// メニューの項目
struct PhoneMenuItem: View {
    static let title = "スマホにつなぐ…"
    /// メニューに出すか。スマホのアプリの最初の版ができたら、true にする
    private static let ready = false
    static var shown: Bool {
        #if DEBUG
        if ProcessInfo.processInfo.environment["GARENNE_SELFTEST"] == "phone" { return true }
        #endif
        return ready
    }
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        if Self.shown { Button(Self.title) { openWindow(id: PhoneState.window) } }
    }
}

struct PhoneWindow: View {
    @ObservedObject private var state = PhoneState.shared
    @State private var removing: PhoneDevice?

    var body: some View {
        Form {
            Section {
                Toggle("スマホのアプリからつなげるようにする", isOn: Binding(get: { state.view?.on ?? false }, set: { state.turn($0) }))
                    .disabled(state.view == nil || state.busy)
                if let url = state.view?.url {
                    LabeledContent("待っている場所") { Text(url).textSelection(.enabled) }
                }
                if let e = state.error ?? state.unread ?? state.view?.error.map({ "まだつなげない:\($0)" }) {
                    Text(e).foregroundStyle(.red).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                }
            } footer: {
                Text("Tailscale でつながった自分の端末のうち、ここで登録したものだけがつなげる。できるのは、質問に答えること、候補を着手してよいにすること、様子を見ること。")
            }
            if state.view?.url != nil {
                Section("端末の登録") {
                    if let p = state.pairing {
                        PairingCode(pairing: p)
                        Button("番号をしまう") { state.hidePairing() }
                    } else {
                        Button("端末を登録する") { state.pair() }.disabled(state.busy)
                    }
                }
            }
            if let devices = state.view?.devices, !devices.isEmpty {
                Section("登録した端末") {
                    ForEach(devices, id: \.id) { d in
                        LabeledContent {
                            Button("取り消す…", role: .destructive) { removing = d }.disabled(state.busy)
                        } label: {
                            Text(d.name)
                            Text(Self.used(d))
                        }
                    }
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 460)
        .frame(minHeight: 680)
        .task { await state.watch() }
        .confirmationDialog("「\(removing?.name ?? "")」の登録を取り消す?", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing) { d in
            Button("取り消す", role: .destructive) { state.remove(d) }
            Button("やめる", role: .cancel) {}
        } message: { _ in Text("その端末からは、すぐにつなげなくなる。使うには、もう一度登録する。") }
    }

    private static func used(_ d: PhoneDevice) -> String {
        let day = { (ms: UInt64) in Date(timeIntervalSince1970: Double(ms) / 1000).formatted(date: .abbreviated, time: .shortened) }
        return "登録 \(day(d.pairedMs))" + (d.seenMs.map { " · 最後に使った \(day($0))" } ?? "")
    }
}

/// QR と番号
private struct PairingCode: View {
    let pairing: PhonePairing

    var body: some View {
        VStack(spacing: 12) {
            if let qr = Self.qr(pairing.url) {
                // QR は、暗い見た目でも白地に黒で出す(読めないカメラがあるので)
                Image(decorative: qr, scale: 1).interpolation(.none).resizable().scaledToFit().frame(width: 200, height: 200)
                    .padding(12).background(.white, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .accessibilityElement().accessibilityLabel("登録のための QR コード")
            }
            Text(pairing.code.prefix(4) + " " + pairing.code.suffix(4)).font(.title.monospaced()).textSelection(.enabled)
            // QR を読めないときは、アドレスと番号を手で打つ
            if let at = URLComponents(string: pairing.url)?.queryItems?.first(where: { $0.name == "at" })?.value {
                Text(at).font(.title3.monospaced()).textSelection(.enabled)
            }
            Text("\(Text(Date(timeIntervalSince1970: Double(pairing.expiresMs) / 1000), style: .timer)) のあいだ、1回だけ使える")
                .foregroundStyle(.secondary).monospacedDigit()
            Text("スマホの garenne のアプリの中で読む。読めなければ、アドレスと番号を打つ。")
                .font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 8)
    }

    private static func qr(_ s: String) -> CGImage? {
        let f = CIFilter.qrCodeGenerator()
        f.message = Data(s.utf8)
        f.correctionLevel = "M"
        return f.outputImage.flatMap { CIContext().createCGImage($0, from: $0.extent) }
    }
}

#if DEBUG
extension SelfTest {
    /// スマホの口の窓:メニューから開き、入れて、番号を出し、切る
    static func phone() async {
        let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"]
        let state = PhoneState.shared
        func wait(_ what: String, _ ok: () -> Bool) async {
            for _ in 0..<100 where !ok() { try? await Task.sleep(for: .milliseconds(100)) }
            if !ok() { log("SELFTEST BAD \(what) error=\(state.error ?? "-") view=\(String(describing: state.view))") }
        }
        func shot(_ name: String) async {
            try? await Task.sleep(for: .milliseconds(600))
            let w = NSApp.windows.first { $0.isVisible && AppDelegate.isPhone($0) }
            if let shots { shoot(w, "\(shots)/\(name).png") }
        }
        func item(_ m: NSMenu?) -> (NSMenu, Int)? {
            for (i, x) in (m?.items ?? []).enumerated() {
                if x.title == PhoneMenuItem.title, let m { return (m, i) }
                if let got = item(x.submenu) { return got }
            }
            return nil
        }
        await wait("linked") { state.ask != nil }
        guard let (menu, i) = item(NSApp.mainMenu) else { return log("SELFTEST BAD no-menu") }
        menu.performActionForItem(at: i)
        await wait("view") { state.view != nil }
        if state.view?.on != false { log("SELFTEST BAD not-off") }
        await shot("1-off")
        state.turn(true)
        await wait("open") { state.view?.url != nil && !state.busy }
        let before = state.view?.devices.count ?? 0
        state.pair()
        await wait("pairing") { state.pairing != nil }
        await shot("2-pairing")
        // 番号は、試しで登録するために記録に出す(試しの置き場の本体のもの)
        if ProcessInfo.processInfo.environment["GARENNE_FAKE_TAILSCALED"] != nil { log("SELFTEST phone \(state.pairing?.url ?? "-")") }
        // 外から登録されたら、番号がしまわれて、端末が並ぶ
        for _ in 0..<150 where state.view?.devices.count == before { try? await Task.sleep(for: .milliseconds(100)) }
        if state.view?.devices.count == before {
            log("SELFTEST phone 登録は来なかった")
        } else {
            await wait("pairing-gone") { state.pairing == nil }
            await shot("3-device")
        }
        state.turn(false)
        await wait("closed") { state.view.map { !$0.on && $0.url == nil } ?? false }
        await shot("4-closed")
        // 作業の窓を閉じたら、この窓だけを残さずに終わる
        guard let main = NSApp.windows.first(where: AppDelegate.isMain), NSApp.windows.contains(where: AppDelegate.isPhone) else { return log("SELFTEST BAD main-window \(NSApp.windows.map { $0.identifier?.rawValue ?? "-" })") }
        main.performClose(nil)
        await wait("phone-window-closed") { !NSApp.windows.contains { $0.isVisible && AppDelegate.isPhone($0) } }
        log("SELFTEST done")
    }
}
#endif

enum PhoneText {
    static let title = "スマホ"
}
