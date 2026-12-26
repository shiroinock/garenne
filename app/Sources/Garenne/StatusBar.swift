import SwiftUI

// 窓のいちばん下の、1行のステータスバー。見ておくだけのもの(Claude と Codex の使用量・重い処理の列)を置く。
// 押して応えるもの(人を待っている・知らせ・チケット)は、ツールバーに置く。

enum StatusBarState {
    /// 出すか(UserDefaults。メニューの「表示」で切り替える)
    static let key = "statusBar"
    static let height: CGFloat = 26
}

struct StatusBar: View {
    @ObservedObject var model: SessionsModel

    var body: some View {
        // 時刻のもの(戻るまで・古さ)を、数字が届かなくても直す
        TimelineView(.periodic(from: .now, by: 30)) { now in
            HStack(spacing: 14) {
                ForEach(model.usage, id: \.agent) { UsageMeter(usage: $0, now: now.date) }
                Spacer(minLength: 0)
                QueueBadge(model: model)
            }
            .font(.subheadline)
        }
        // 窓の角の丸みにかからないように、左右は広めに空ける
        .padding(.horizontal, 18)
        .frame(height: StatusBarState.height)
        .padding(.bottom, 4)
    }
}

extension UsageWindow {
    /// もう戻ったはずの枠の数字は、当てにならない
    func isOver(_ now: Date) -> Bool { resetsMs.map { Double($0) / 1000 <= now.timeIntervalSince1970 } ?? false }

    var tint: Color { used >= 90 ? .red : used >= 75 ? .orange : .accentColor }

    /// 「1/1(金) 23:00」。今日のものは時刻だけ
    func resets(_ now: Date) -> String? {
        guard let resetsMs else { return nil }
        let d = Date(timeIntervalSince1970: Double(resetsMs) / 1000)
        return Self.label(d, now)
    }

    static func label(_ d: Date, _ now: Date) -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "ja_JP")
        f.dateFormat = Calendar.current.isDate(d, inSameDayAs: now) ? "H:mm" : "M/d(E) H:mm"
        return f.string(from: d)
    }
}

extension AgentUsage {
    var name: String { agent == .claude ? "Claude" : "Codex" }

    /// いちばん詰まっている枠(もう戻ったはずのものは除く)
    func tightest(_ now: Date) -> UsageWindow? { windows.filter { !$0.isOver(now) }.max { $0.used < $1.used } }

    /// 数字を取ってから長くたっているか、いま取れないなら、「40分前」(聞く間は5分)
    func old(_ now: Date) -> String? {
        guard let atMs else { return nil }
        let min = max(1, Int(now.timeIntervalSince1970 - Double(atMs) / 1000) / 60)
        return why == nil && min < 15 ? nil : min < 60 ? "\(min)分前" : min < 48 * 60 ? "\(min / 60)時間前" : "\(min / 1440)日前"
    }
}

/// 1つのエージェントの、いちばん詰まっている枠。押すと、全部の枠を出す
private struct UsageMeter: View {
    let usage: AgentUsage
    let now: Date
    @State private var open = false

    var body: some View {
        let w = usage.tightest(now), old = usage.old(now)
        Button { open.toggle() } label: {
            // 狭い窓では、後ろのものから省く
            ViewThatFits(in: .horizontal) {
                row(w, old, meter: true, resets: true)
                row(w, old, meter: true, resets: false)
                row(w, old, meter: false, resets: false)
                // それでも入らなければ、名前の途中で切る(窓より広がって、ペインを動かさないように)
                row(w, nil, meter: false, resets: false, fixed: false)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("押すと、すべての枠と、いつ取った数字かを出す")
        .accessibilityLabel("\(usage.name) の使用量")
        .accessibilityValue(w.map { "\($0.name) \($0.used)%" } ?? "不明")
        .popover(isPresented: $open, arrowEdge: .top) { UsageDetail(usage: usage, now: now) }
    }

    @ViewBuilder private func row(_ w: UsageWindow?, _ old: String?, meter: Bool, resets: Bool, fixed: Bool = true) -> some View {
        HStack(spacing: 6) {
            Text(usage.name).fontWeight(.medium)
            if let w {
                if meter { UsageGauge(window: w).frame(width: 64) }
                HStack(spacing: 4) {
                    Text(w.name)
                    // 名前を切っても、割合は残す
                    Text("\(w.used)%").monospacedDigit().fixedSize()
                }
                .foregroundStyle(w.used >= 75 ? AnyShapeStyle(w.tint) : AnyShapeStyle(.primary))
                if resets, let at = w.resets(now) { Text("\(at) に戻る").foregroundStyle(.secondary) }
                if let old { Text("(\(old))").foregroundStyle(.secondary) }
            } else {
                Text("不明").foregroundStyle(.secondary)
            }
        }
        .lineLimit(1).fixedSize(horizontal: fixed, vertical: true)
        .opacity(old == nil ? 1 : 0.7)
    }
}

private struct UsageGauge: View {
    let window: UsageWindow

    var body: some View {
        Gauge(value: Double(min(window.used, 100)), in: 0...100) { EmptyView() }
            .gaugeStyle(.accessoryLinearCapacity).tint(window.tint).labelsHidden()
    }
}

private struct UsageDetail: View {
    let usage: AgentUsage
    let now: Date

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("\(usage.name) の使用量").font(.headline)
            ForEach(usage.windows, id: \.name) { w in
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(w.name)
                        Spacer()
                        Text(w.isOver(now) ? "不明" : "\(w.used)% 使った").monospacedDigit()
                    }
                    if !w.isOver(now) { UsageGauge(window: w) }
                    if let at = w.resets(now) {
                        Text(w.isOver(now) ? "\(at) に戻ったはず。次に取れるまで分からない" : "\(at) に 0% に戻る")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                }
            }
            if let why = usage.why {
                Label("いまは取れない:\(why)", systemImage: "exclamationmark.triangle").font(.callout).foregroundStyle(.orange)
            }
            if let at = usage.atMs {
                Text("\(UsageWindow.label(Date(timeIntervalSince1970: Double(at) / 1000), now)) に取った数字").font(.callout).foregroundStyle(.secondary)
            }
        }
        .padding(16).frame(width: 300, alignment: .leading)
    }
}

#if DEBUG
extension SelfTest {
    /// ステータスバー(GARENNE_SELFTEST=status)。本体から届いた数字と、色・古い・不明のときの見え方、出し入れで変わる大きさを見る
    static func statusBar() {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let model = SessionsModel.shared, bar = UserDefaults.standard
        let kept = bar.object(forKey: StatusBarState.key)
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            RunLoop.main.add(Timer(timeInterval: t, repeats: false) { _ in MainActor.assumeIsolated { f() } }, forMode: .common)
        }
        func main() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func shot(_ name: String, _ w: NSWindow?) {
            guard let w else { return log("SELFTEST BAD no-window \(name)") }
            let p = Process()
            p.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
            p.arguments = ["-x", "-o", "-l", "\(w.windowNumber)", "\(shots)/\(name).png"]
            try? p.run()
        }
        func height() -> CGFloat {
            Workspace.shared.focusedPane.flatMap { TerminalStore.shared.view(for: $0).frame.height } ?? 0
        }
        func size(_ w: CGFloat) { main()?.setFrame(NSRect(x: 80, y: 140, width: w, height: 640), display: true) }
        let ms = { (min: Double) in UInt64((Date().timeIntervalSince1970 + min * 60) * 1000) }
        func usage(_ a: Agent, _ used: [(String, UInt32, Double)], at: Double?, why: String? = nil) -> AgentUsage {
            AgentUsage(agent: a, atMs: at.map(ms), why: why, windows: used.map { UsageWindow(name: $0.0, resetsMs: ms($0.2), used: $0.1) })
        }
        var heights: [CGFloat] = []
        log("SELFTEST start")
        step(1.5) { bar.set(true, forKey: StatusBarState.key); size(1200); NSApp.activate(ignoringOtherApps: true); main()?.makeKeyAndOrderFront(nil) }
        step(4) {
            let got = model.usage.map { "\($0.agent.rawValue):\($0.windows.map { "\($0.name)=\($0.used)" })" }
            log("SELFTEST usage \(got)")
            if model.usage.count != 2 || model.usage.contains(where: { $0.windows.isEmpty }) { log("SELFTEST BAD usage") }
            shot("0-real", main())
        }
        step(5) {
            model.usage = [usage(.claude, [("5時間", 92, 80), ("週", 60, 5000)], at: -3), usage(.codex, [("週", 78, 4000)], at: -40, why: "codex app-server が答えない")]
            model.queue = QueueCount(running: 1, waiting: 3)
        }
        step(5.2) { NSApp.activate(ignoringOtherApps: true) }
        step(5.6) { log("SELFTEST key \(main()?.isKeyWindow ?? false)"); shot("1-tight", main()) }
        step(6) { size(700) }
        step(6.6) { shot("2-narrow", main()) }
        step(7) { size(440) }
        step(7.6) { shot("3-narrowest", main()) }
        step(7.7) {
            model.usage = [usage(.claude, [("週(とても長い名前のモデルのための枠)", 60, 5000)], at: -400), usage(.codex, [("週(とても長い名前のモデルのための枠)", 78, 4000)], at: -400)]
        }
        step(8.1) {
            shot("3b-long", main())
            let w = SidebarState.shared.windowWidth
            log("SELFTEST width \(w)")
            if w > 441 { log("SELFTEST BAD width") }
        }
        step(8.3) {
            size(1200)
            model.usage = [usage(.claude, [("週", 60, -5)], at: -400), usage(.codex, [], at: nil, why: "codex の答えに、使用量が無い")]
        }
        step(8.9) { shot("4-unknown", main()); heights.append(height()) }
        step(9.1) { bar.set(false, forKey: StatusBarState.key) }
        step(9.6) { shot("5-hidden", main()); heights.append(height()) }
        step(10) { bar.set(true, forKey: StatusBarState.key) }
        step(10.6) {
            heights.append(height())
            log("SELFTEST heights \(heights)")
            if heights[1] <= heights[0] || heights[2] != heights[0] { log("SELFTEST BAD heights") }
            model.usage = [usage(.claude, [("5時間", 92, 80), ("週", 60, 5000), ("週(Fable)", 12, -5)], at: -40, why: "claude が時間内(30 秒)に答えない")]
        }
        step(11) {
            // Claude のメーターを、本物のクリックで押す
            guard let w = main() else { return }
            let at = NSPoint(x: 40, y: 4 + StatusBarState.height / 2)
            for t in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                NSEvent.mouseEvent(with: t, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                   windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)
                    .map { NSApp.postEvent($0, atStart: false) }
            }
        }
        step(12) { shot("6-detail", NSApp.windows.first { $0.isVisible && $0.className.contains("Popover") }) }
        step(12.8) {
            bar.set(kept, forKey: StatusBarState.key)
            log("SELFTEST done")
        }
    }
}
#endif
