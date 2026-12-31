import AppKit
import CoreImage.CIFilterBuiltins
import GarenneLogic
import SwiftUI

// スマホの口の窓(メニューの「セッション」→「スマホにつなぐ…」。アプリができるまで、メニューには出さない):入れる・切る・端末を登録する・取り消す。できるのは画面からだけで、
// CLI には無い(スマホからの答えは人の答えになるので)。

@MainActor
final class PhoneState: ObservableObject {
    static let shared = PhoneState()
    static let window = "phone"
    static let menuTitle = "スマホにつなぐ…"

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
    /// 操作も許すか、答えるだけに戻す(戻すと、操作しているつなぎは、その場で切れる)
    /// `failed` には、だめだったわけを渡す
    func allow(_ id: String, _ operate: Bool, failed: @escaping (String) -> Void = { _ in }) {
        let op = ScreenRequestOp.phoneStage(ScreenRequestPhoneStage(device: id, operate: operate))
        if operate { return act(op, failed: failed) }
        // 切るのは、ほかの頼みの返事を待たずに、いつでも送る
        Task {
            let e = await send(op)
            error = e
            if let e { failed(e) }
        }
    }
    /// 番号をしまう(もう使えないようにする)
    func hidePairing() {
        guard pairing != nil else { return }
        pairing = nil
        Task { if let e = await send(.phoneUnpair) { error = e } }
    }

    private func act(_ op: ScreenRequestOp, failed: @escaping (String) -> Void = { _ in }) {
        guard !busy else { return }
        busy = true
        Task {
            error = await send(op)
            busy = false
            if let error { failed(error) }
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

struct PhoneWindow: View {
    @ObservedObject private var state = PhoneState.shared
    @State private var removing: PhoneDevice?
    @State private var allowing: PhoneDevice?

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
                Text("Tailscale でつながった自分の端末のうち、ここで登録したものだけがつなげる。できるのは、質問に答えること、候補を着手してよいにすること、様子を見ること。操作も許した端末は、ターミナルを見て、打てる。")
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
                            HStack {
                                if d.operate == true {
                                    Button(PhoneText.lower) { state.allow(d.id, false) }
                                } else if d.canOperate == true {
                                    Button(PhoneText.allow) { allowing = d }.disabled(state.busy)
                                }
                                Button("取り消す…", role: .destructive) { removing = d }.disabled(state.busy)
                            }
                        } label: {
                            Text(d.name)
                            Text(d.operate == true ? PhoneText.operate : d.canOperate == true ? PhoneText.answer : PhoneText.old)
                            Text(Self.used(d))
                        }
                    }
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 560)
        .frame(minHeight: 680)
        .task { await state.watch() }
        .confirmationDialog(PhoneText.ask(allowing?.name ?? ""), isPresented: Binding(get: { allowing != nil }, set: { if !$0 { allowing = nil } }), presenting: allowing) { d in
            Button("許す") { state.allow(d.id, true) }
            Button("やめる", role: .cancel) {}
        } message: { _ in Text(PhoneText.meaning) }
        .confirmationDialog("「\(removing?.name ?? "")」の登録を取り消す?", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing) { d in
            Button("取り消す", role: .destructive) { state.remove(d) }
            Button("やめる", role: .cancel) {}
        } message: { _ in Text("その端末からは、すぐにつなげなくなる。使うには、もう一度登録する。") }
    }

    /// 今年のものは、年を省く
    private static func used(_ d: PhoneDevice) -> String {
        let day = { (ms: UInt64) in
            let at = Date(timeIntervalSince1970: Double(ms) / 1000)
            let this = Calendar.current.isDate(at, equalTo: .now, toGranularity: .year)
            return at.formatted(this ? .dateTime.month().day().hour().minute() : .dateTime.year().month().day().hour().minute())
        }
        return "登録 \(day(d.pairedMs))" + (d.seenMs.map { "\n最後に使った \(day($0))" } ?? "")
    }
}

/// ツールバーの、スマホから操作していることの印。押すと、どの端末がどのターミナルを開いているかが出て、切れる
struct OperatingBadge: View {
    @ObservedObject var model: SessionsModel
    @State private var open = false
    /// ツールバーで、この印のために空けておく幅
    static let width: CGFloat = ToolbarRoom.operating

    var body: some View {
        if !model.operating.isEmpty {
            Button { open.toggle() } label: {
                Label(model.operatingUnsure ? PhoneText.unsure : PhoneText.now(model.operating), systemImage: "iphone.radiowaves.left.and.right")
                    .labelStyle(.titleAndIcon).foregroundStyle(.red)
                    .lineLimit(1).truncationMode(.middle).frame(maxWidth: Self.width - 30)
            }
            .help("スマホから操作しているもの")
            .popover(isPresented: $open, arrowEdge: .bottom) { OperatingList(model: model) }
            // 終わったら閉じておく(次に操作が始まったとき、押していないのに一覧が開かないように)
            .onDisappear { open = false }
        }
    }
}

/// ツールバーに入りきらない窓で、ペインの上に重ねて出す印
struct FloatingOperatingBadge: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var answer = AnswerState.shared
    @ObservedObject private var kanban = KanbanState.shared
    @ObservedObject private var overview = OverviewState.shared

    var body: some View {
        // 窓いっぱいの画面が開いているあいだは、その見出しのボタンに重ならないように下げる
        let covered = answer.isOpen || kanban.isOpen || overview.isOpen
        OperatingBadge(model: model).buttonStyle(.glass).fixedSize().padding(.top, covered ? 60 : 8)
    }
}

struct OperatingList: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = PhoneState.shared

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            ForEach(Array(model.operating.enumerated()), id: \.offset) { _, o in
                VStack(alignment: .leading, spacing: 4) {
                    Text(o.name).font(.headline)
                    Text(o.who.map(PhoneText.terminal) ?? PhoneText.nothing).fixedSize(horizontal: false, vertical: true)
                    Text("\(Date(timeIntervalSince1970: Double(o.sinceMs) / 1000).formatted(date: .omitted, time: .shortened)) から").foregroundStyle(.secondary)
                    // 切れるとこの一覧ごと消えるので、だめだったわけ(記録に書けず、立て直すと元に戻る、など)は、窓に残す
                    Button(PhoneText.cut, role: .destructive) { state.allow(o.device, false) { model.error = $0 } }
                }
            }
        }
        .padding(16)
        .frame(width: 340, alignment: .leading)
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
    /// 操作を許すところと、操作中の表示の絵(GARENNE_SELFTEST=phone-operate)。本体には頼まず、作った様子を見せる
    static func phoneOperate() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let state = PhoneState.shared, model = SessionsModel.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        let now = UInt64(Date().timeIntervalSince1970 * 1000)
        var devices = [
            PhoneDevice(canOperate: true, id: "ph-a", name: "iPhone 18 Pro", operate: false, pairedMs: now - 3_600_000, seenMs: now - 60_000),
            PhoneDevice(canOperate: false, id: "ph-b", name: "前の iPhone", operate: false, pairedMs: now - 90_000_000, seenMs: nil),
        ]
        await rest(2)
        guard let real = state.ask else { return log("SELFTEST BAD no-ask") }
        var asked: [String] = []
        state.ask = { op, wait in
            if case .phoneStage(let r) = op {
                asked.append("\(r.device) \(r.operate)")
                devices[0].operate = r.operate
                if !r.operate { model.operating = [] }
            }
            var reply = try await real(.phone, wait)
            reply.phone = PhoneView(devices: devices, on: true, url: "http://100.64.0.1:47826/")
            return reply
        }
        if let (menu, i) = phoneItem(NSApp.mainMenu) { menu.performActionForItem(at: i) } else { log("SELFTEST BAD no-menu") }
        await rest(2)
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && AppDelegate.isPhone($0) } }
        shoot(window(), "\(shots)/1-devices.png")
        state.allow("ph-a", true)
        await rest(1.5)
        shoot(window(), "\(shots)/2-allowed.png")
        // 確かめの札と、操作中の一覧は、窓に重なって出るので、中身だけを別の窓に描いて撮る
        let desk = model.sessions.first?.id
        model.operating = [OperatingView(device: "ph-a", name: "iPhone 18 Pro", session: desk, sinceMs: now, who: "「看板の速さ」のタスクリード")]
        await rest(1)
        let main = NSApp.windows.first(where: AppDelegate.isMain)
        shoot(main, "\(shots)/3-toolbar.png")
        // 狭い窓では、ペインの上に出る
        if let main {
            let was = main.frame
            main.setFrame(NSRect(x: was.minX, y: was.minY, width: 620, height: was.height), display: true)
            await rest(1)
            shoot(main, "\(shots)/5-narrow.png")
            main.setFrame(was, display: true)
        }
        // 撮る前に本体から様子が届くと、作ったものが消える
        if model.operating.isEmpty { log("SELFTEST BAD overwritten") }
        func draw(_ v: some View, _ name: String) async {
            // 出さない窓に載せて描く(吹き出しと札は、出すと人の画面に重なるので)
            let list = NSHostingView(rootView: v)
            let off = NSWindow(contentRect: NSRect(origin: .zero, size: list.fittingSize), styleMask: .borderless, backing: .buffered, defer: false)
            off.isReleasedWhenClosed = false
            off.contentView = list
            await rest(0.5)
            guard let rep = list.bitmapImageRepForCachingDisplay(in: list.bounds) else { return log("SELFTEST BAD draw") }
            list.cacheDisplay(in: list.bounds, to: rep)
            try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: "\(shots)/\(name).png"))
        }
        await draw(OperatingList(model: model).background(Color(nsColor: .windowBackgroundColor)), "4-list")
        log("SELFTEST text \(PhoneText.ask("iPhone 18 Pro")) \(PhoneText.meaning)")
        state.allow("ph-a", false)
        await rest(1)
        log("SELFTEST \(asked == ["ph-a true", "ph-a false"] && model.operating.isEmpty ? "ok" : "BAD") asked \(asked)")
        state.ask = real
        log("SELFTEST done")
    }

    private static func phoneItem(_ m: NSMenu?) -> (NSMenu, Int)? {
        for (i, x) in (m?.items ?? []).enumerated() {
            if x.title == PhoneState.menuTitle, let m { return (m, i) }
            if let got = phoneItem(x.submenu) { return got }
        }
        return nil
    }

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
        await wait("linked") { state.ask != nil }
        guard let (menu, i) = phoneItem(NSApp.mainMenu) else { return log("SELFTEST BAD no-menu") }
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
    static let allow = "操作も許す…", lower = "答えるだけに戻す"
    static let operate = "操作もできる:ターミナルを見て、打てる", answer = "答えるだけ"
    static let old = "答えるだけ。操作も許すには、登録を取り消して、新しいアプリでもう一度登録する"
    static func ask(_ name: String) -> String { "「\(name)」に、操作も許す?" }
    static let meaning = """
        その端末から、メインエージェントやタスクリードなど、garenne が立てたセッションのターミナルを見て、打てるようになる。この Mac の前に座っているのと同じことができ、打った文は、あなたの言葉として扱われる。

        始めるたびに、端末で顔か指紋かパスコードを確かめる。15分触らないと終わる。操作しているあいだは、この Mac の窓の上に出て、いつでも切れる。
        """
    static func now(_ all: [OperatingView]) -> String {
        Set(all.map(\.device)).count == 1 ? "\(all[0].name) が操作中" : "\(Set(all.map(\.device)).count) 台が操作中"
    }
    static func terminal(_ who: String) -> String { "\(who)のターミナル" }
    static let unsure = "操作中か分からない"
    static let nothing = "ターミナルは、まだ開いていない"
    static let cut = "切って、答えるだけに戻す"
}
