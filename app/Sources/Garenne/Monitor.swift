import Charts
import SwiftUI

// リソースモニター。ステータスバーの右の印(重い処理の列の数)を押すと開く。上のグラフは固定し、下の「いま重いもの」と
// 「作業のキュー」だけを送る。中身は、開いているあいだだけ本体に聞く。

@MainActor final class MonitorState: ObservableObject {
    static let shared = MonitorState()
    @Published var isOpen = false
    @Published var monitor: Monitor?
    @Published var error: String?
    /// 見ている、跳ねたところ(無ければ、いま)。押したときの中身を持っておく(聞き直すたびに探すと、窓の外へ流れたり、もっと高くなった
    /// りしたときに見失う)
    @Published var spike: LoadSpike?
    var ask: ((ScreenRequestOp) async throws -> Reply)?
    /// 1度だけ聞く(試しが、作りものに差し替えるため)
    var held = false

    /// 列の操作をしているもの(答えが来るまで、もう押せない)
    @Published var busy: Set<UInt64> = []
    /// 止めてよいか確かめているもの
    @Published var asking: UInt64?
    /// 列の操作が断られたわけ
    @Published var refused: String?

    func act(_ job: UInt64, _ op: ScreenRequestOp) {
        guard let ask, busy.insert(job).inserted else { return }
        (refused, asking) = (nil, nil)
        Task {
            do { _ = try await ask(op) } catch { refused = error.localizedDescription }
            // 読み直せなくても、操作はできている(次に聞くときに直る)
            if let m = try? await ask(.monitor).monitor { monitor = m }
            busy.remove(job)
        }
    }

    /// 開いているあいだ、聞き続ける
    func watch() async {
        // 前に開いたときのものを、いまのものとして見せない
        (spike, monitor, error, asking, refused) = (nil, nil, nil, nil, nil)
        while !Task.isCancelled {
            do {
                if let ask {
                    monitor = try await ask(.monitor).monitor
                    error = nil
                } else { error = "本体につながっていない" }
            } catch is CancellationError { return } catch { self.error = error.localizedDescription }
            if held { return }
            try? await Task.sleep(for: .seconds(5))
        }
    }
}

/// ステータスバーの右の印。重い処理が無くても、重さを見られるように、いつも置く
struct QueueBadge: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = MonitorState.shared

    var body: some View {
        let q = model.queue.flatMap { $0.running + $0.waiting > 0 ? $0 : nil }
        Button { state.isOpen.toggle() } label: {
            Group {
                if let q {
                    Label(q.waiting > 0 ? "重い処理 \(q.running)・待ち \(q.waiting)" : "重い処理 \(q.running)", systemImage: "hourglass").labelStyle(.titleAndIcon)
                } else {
                    Label("Mac の重さ", systemImage: "gauge.with.dots.needle.33percent").labelStyle(.iconOnly)
                }
            }
            .monospacedDigit().foregroundStyle(.secondary).lineLimit(1).fixedSize().contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("押すと、Mac の重さと、重い処理の列を出す")
        .popover(isPresented: $state.isOpen, arrowEdge: .top) { MonitorPanel() }
    }
}

struct MonitorPanel: View {
    @ObservedObject private var state = MonitorState.shared
    @State private var below: CGFloat = 0

    /// 下の部分に使える高さ。グラフと、メニューバーなどの分を除いて、画面に入るだけ
    private var room: CGFloat { max(260, (NSScreen.main?.visibleFrame.height ?? 800) - 460) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let m = state.monitor {
                if m.points.count > 1 {
                    MonitorGraphs(m: m, spike: $state.spike).padding(18)
                    Divider()
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        if m.points.count < 2 { Text("重さの記録は、まだ無い").foregroundStyle(.secondary) }
                        MonitorTops(m: m, spike: $state.spike)
                        Divider()
                        MonitorQueue(m: m)
                    }
                    .padding(18)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { below = $0 }
                }
                .frame(height: min(max(below, 120), room))
            } else if state.error == nil {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity).padding(40)
            }
            if let e = state.error {
                Label(e, systemImage: "exclamationmark.triangle").foregroundStyle(.orange).padding(18)
            }
        }
        .frame(width: 620)
        .task { await state.watch() }
    }
}

private struct MonitorTitle: View {
    let title: String, note: String

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(title).font(.headline)
            Spacer(minLength: 8)
            Text(note).font(.callout).foregroundStyle(.secondary).monospacedDigit()
        }
    }
}

enum MonitorText {
    static func clock(_ ms: UInt64) -> String { UsageWindow.label(date(ms), Date()) }
    static func date(_ ms: UInt64) -> Date { Date(timeIntervalSince1970: Double(ms) / 1000) }

    /// `45秒`・`9分`・`2時間5分`
    static func length(_ from: UInt64, _ to: UInt64) -> String {
        let s = to > from ? (to - from) / 1000 : 0
        return s < 60 ? "\(s)秒" : s < 3600 ? "\(s / 60)分" : "\(s / 3600)時間\(s / 60 % 60)分"
    }

    static func size(_ mb: UInt64) -> String { String(format: "%.1f GB", Double(mb) / 1024) }

    static func pressure(_ v: UInt32) -> String { v >= 4 ? "危ない" : v >= 2 ? "注意" : "ふつう" }

    /// 点の間がこれより空いていれば、記録が無かったとみなす(ふつうの間の5倍。短くても 90 秒)
    static func gap(_ points: [LoadPoint]) -> UInt64 {
        let spans = zip(points.dropFirst(), points).map { $0.atMs - min($0.atMs, $1.atMs) }.sorted()
        return max(90_000, 5 * (spans.isEmpty ? 0 : spans[spans.count / 2]))
    }

    /// グラフの上の端。きりのよい数にする
    static func top(_ v: Double) -> Double {
        let steps: [Double] = [4, 8, 16, 24, 40, 60, 100, 200, 300, 400, 600, 1000]
        return steps.first { $0 >= v } ?? (v / 500).rounded(.up) * 500
    }

    /// 列の1つの、時間の文
    static func times(_ i: QueueItem, _ now: UInt64) -> String {
        if let started = i.startedMs {
            let rest = i.endsMs.map { "あと\(length(now, $0))くらい" } ?? (i.late == true ? "いつもより長い" : "終わりは分からない")
            return "\(length(started, now)) · \(rest)"
        }
        let start = i.startsMs.map { $0 <= now + 60_000 ? "まもなく" : "\(length(now, $0))後くらい" } ?? "始まりは分からない"
        return "\(length(i.queuedMs, now))待ち · \(start)"
    }
}

private struct MonitorGraphs: View {
    let m: Monitor
    @Binding var spike: LoadSpike?

    private var from: Date { MonitorText.date(m.nowMs - 3_600_000) }
    private var now: Date { MonitorText.date(m.nowMs) }
    /// 記録が1分より前で止まっている
    private var stale: Bool { (m.points.last?.atMs ?? 0) + 60_000 < m.nowMs }

    var body: some View {
        let last = m.points.last, most = m.points.max { $0.load < $1.load }
        VStack(alignment: .leading, spacing: 10) {
            MonitorTitle(title: "負荷", note: "\(stale ? "最後" : "いま") \(Int((last?.load ?? 0).rounded())) · 1時間の最大 \(Int((most?.load ?? 0).rounded()))(\(MonitorText.clock(most?.atMs ?? 0)))")
                .help("順番待ちも含めて、同時に動こうとしている処理の数。コアの数(\(m.cores))を大きく超えると重く感じる")
            if stale, let last {
                Label("重さの記録が \(MonitorText.clock(last.atMs)) で止まっている。下の数字も、そのときのもの", systemImage: "exclamationmark.triangle")
                    .font(.callout).foregroundStyle(.orange)
            }
            load(MonitorText.top(max(most?.load ?? 0, Double(m.cores))))
            HStack(spacing: 14) {
                HStack(spacing: 6) {
                    Image(systemName: "square.fill").foregroundStyle(.orange.opacity(0.6))
                    Text("検査やビルドが動いていた時間")
                }
                Text("┄ コアの数(\(m.cores))")
                if !m.spikes.isEmpty {
                    HStack(spacing: 6) {
                        Image(systemName: "circle.fill").imageScale(.small).foregroundStyle(.red)
                        Text("跳ねた(押すと、そのとき重かったもの)")
                    }
                }
            }
            .font(.callout).foregroundStyle(.secondary)
            HStack(alignment: .top, spacing: 18) {
                small("CPU", last?.cpu.map { "\($0)%" } ?? "不明", .blue, 100) { $0.cpu.map(Double.init) }
                small("メモリ", "\(last?.memory ?? 0)% · 圧力 \(MonitorText.pressure(m.pressure))", .green, 100) { Double($0.memory) }
                let gb = m.points.map { Double($0.swapMb) / 1024 }.max() ?? 0
                small("スワップ", MonitorText.size(last?.swapMb ?? 0), .purple, MonitorText.top(gb)) { Double($0.swapMb) / 1024 }
            }
        }
    }

    private func bands(_ top: Double) -> some ChartContent {
        ForEach(m.bands.indices, id: \.self) { (i: Int) in
            let b = m.bands[i]
            RectangleMark(xStart: .value("始まり", max(from, MonitorText.date(b.startMs))), xEnd: .value("終わり", b.endMs.map(MonitorText.date) ?? now),
                          yStart: .value("下", 0.0), yEnd: .value("上", top))
                .foregroundStyle(Color.orange.opacity(b.heavy ? 0.16 : 0.07))
        }
    }

    private func line(_ color: Color, _ value: @escaping (LoadPoint) -> Double?) -> some ChartContent {
        // 記録の空いたところ(Mac が寝ていた・本体が止まっていた)で、線を切る
        var part = 0, before: UInt64?
        let dots = m.points.compactMap { p -> (at: Date, v: Double, part: Int)? in
            if let b = before, p.atMs > b + MonitorText.gap(m.points) { part += 1 }
            before = p.atMs
            return value(p).map { (MonitorText.date(p.atMs), $0, part) }
        }
        return ForEach(dots.indices, id: \.self) { (i: Int) in
            LineMark(x: .value("時刻", dots[i].at), y: .value("値", dots[i].v), series: .value("続き", dots[i].part)).foregroundStyle(color).lineStyle(StrokeStyle(lineWidth: 2))
        }
    }

    private func load(_ top: Double) -> some View {
        Chart {
            bands(top)
            line(.blue) { $0.load }
            RuleMark(y: .value("コアの数", Double(m.cores))).foregroundStyle(.secondary).lineStyle(StrokeStyle(lineWidth: 1, dash: [3, 3]))
        }
        .chartXScale(domain: from...now).chartYScale(domain: 0...top)
        .chartXAxis {
            AxisMarks(values: [60, 45, 30, 15].map { now.addingTimeInterval(-60 * $0) }) { (v: AxisValue) in
                AxisGridLine()
                AxisValueLabel(anchor: .topLeading) { Text("\(60 - v.index * 15)分前") }
            }
        }
        .chartOverlay { proxy in
            GeometryReader { g in
                let plot = proxy.plotFrame.map { g[$0] } ?? .zero
                ForEach(m.spikes, id: \.atMs) { s in
                    if let x = proxy.position(forX: MonitorText.date(s.atMs)), let y = proxy.position(forY: min(s.load, top)) {
                        let on = spike?.atMs == s.atMs
                        Button { spike = on ? nil : s } label: {
                            Circle().fill(.red).frame(width: 9, height: 9)
                                .overlay { if on { Circle().strokeBorder(.primary, lineWidth: 2).frame(width: 15, height: 15) } }
                                .frame(width: 24, height: 24).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .help("\(MonitorText.clock(s.atMs)) に負荷 \(Int(s.load.rounded()))。押すと、そのとき重かったもの")
                        .accessibilityLabel("\(MonitorText.clock(s.atMs)) に跳ねた。負荷 \(Int(s.load.rounded()))")
                        .position(x: plot.minX + x, y: plot.minY + y)
                    }
                }
            }
        }
        .frame(height: 130)
    }

    private func small(_ title: String, _ note: String, _ color: Color, _ top: Double, _ value: @escaping (LoadPoint) -> Double?) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.callout.bold())
            Text(note).font(.callout).foregroundStyle(.secondary).monospacedDigit()
            Chart {
                bands(top)
                line(color, value)
            }
            .chartXScale(domain: from...now).chartYScale(domain: 0...top).chartXAxis(.hidden)
            .chartYAxis { AxisMarks(values: [0, top / 2, top]) }
            .frame(height: 64)
            .accessibilityLabel("\(title)の移り変わり")
        }
    }
}

private struct MonitorTops: View {
    let m: Monitor
    @Binding var spike: LoadSpike?

    var body: some View {
        let then = spike
        VStack(alignment: .leading, spacing: 12) {
            if let then {
                HStack(alignment: .firstTextBaseline) {
                    Text("\(MonitorText.clock(then.atMs)) に重かったもの").font(.headline)
                    Text("負荷 \(Int(then.load.rounded()))").font(.callout).foregroundStyle(.secondary).monospacedDigit()
                    Spacer(minLength: 8)
                    Button("いまに戻す") { spike = nil }
                }
            } else {
                MonitorTitle(title: "いま重いもの", note: "CPU(1コア = 100%)と メモリ")
            }
            let tops = then?.tops ?? m.tops
            if tops.isEmpty { Text("記録が無い").foregroundStyle(.secondary) }
            ForEach(tops.indices, id: \.self) { MonitorTopRow(top: tops[$0], cores: m.cores) }
            if then == nil, let at = m.topsMs, m.nowMs > at + 120_000 {
                Text("\(MonitorText.clock(at)) の様子").font(.callout).foregroundStyle(.secondary)
            }
        }
    }
}

private struct MonitorTopRow: View {
    let top: LoadTop
    let cores: UInt32

    private var look: (icon: String, tint: Color) {
        switch top.kind {
        case .work: ("hammer.fill", .orange)
        case .session: ("bolt.fill", .blue)
        case .simulator: ("iphone", .teal)
        case .system: ("apple.logo", .gray)
        case .app: ("app.fill", .gray)
        }
    }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: look.icon).foregroundStyle(look.tint).frame(width: 18)
            MonitorName(name: top.name, what: top.what)
            Spacer(minLength: 8)
            ZStack(alignment: .leading) {
                Capsule().fill(.quaternary)
                Capsule().fill(look.tint).frame(width: 70 * min(1, Double(top.cpu) / Double(max(cores, 1) * 100)))
            }
            .frame(width: 70, height: 5).accessibilityHidden(true)
            Text("\(top.cpu)%").monospacedDigit().frame(width: 48, alignment: .trailing)
            Text(MonitorText.size(top.memoryMb)).monospacedDigit().foregroundStyle(.secondary).frame(width: 64, alignment: .trailing)
        }
        .accessibilityElement(children: .combine)
    }
}

/// 題と、その下の小さい文。長ければ切り、触ると全部が出る
private struct MonitorName: View {
    let name: String, what: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(name).font(.body.weight(.medium)).lineLimit(1)
            if let what { Text(what).font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle) }
        }
        .help([name, what].compactMap { $0 }.joined(separator: "\n"))
    }
}

private struct MonitorQueue: View {
    let m: Monitor
    @ObservedObject private var state = MonitorState.shared

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            MonitorTitle(title: "作業のキュー", note: "動いている \(m.running.count) · 待っている \(m.waiting.count)")
            if let e = state.refused { Label(e, systemImage: "exclamationmark.triangle").font(.callout).foregroundStyle(.orange) }
            if m.running.isEmpty && m.waiting.isEmpty { Text("いまは無い").foregroundStyle(.secondary) }
            ForEach(m.running, id: \.id) { i in
                row(i) { Image(systemName: "play.fill").foregroundStyle(.orange).accessibilityLabel("動いている") } buttons: {
                    if i.step != true { Button("止める…") { state.asking = i.id }.disabled(state.asking == i.id) }
                }
                if state.asking == i.id { sure(i) }
            }
            ForEach(Array(m.waiting.enumerated()), id: \.element.id) { n, i in
                row(i) { Text("\(n + 1)").monospacedDigit().foregroundStyle(.secondary) } buttons: {
                    if n > 0 { Button("先に流す") { state.act(i.id, .queueFirst(.init(job: i.id, queuedMs: i.queuedMs))) } }
                    if i.step != true { Button("取り下げる") { state.act(i.id, .queueWithdraw(.init(job: i.id, queuedMs: i.queuedMs))) } }
                }
            }
            if let w = m.warning { Label(w, systemImage: "exclamationmark.triangle").font(.callout).foregroundStyle(.orange) }
        }
    }

    private func row(_ i: QueueItem, @ViewBuilder _ mark: () -> some View, @ViewBuilder buttons: () -> some View) -> some View {
        HStack(spacing: 10) {
            mark().frame(width: 18)
            MonitorName(name: i.name, what: i.cmd)
            Spacer(minLength: 8)
            Text(MonitorText.times(i, m.nowMs)).font(.callout).monospacedDigit().foregroundStyle(.secondary).fixedSize()
            if state.busy.contains(i.id) { ProgressView().controlSize(.small) } else { buttons().fixedSize() }
        }
    }

    /// 止めてよいかの確かめ。吹き出しの中に出す(別の窓を出すと、吹き出しが閉じる)
    private func sure(_ i: QueueItem) -> some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 8) {
                Text("「\(i.name)」の、流している途中の処理を止める。ここまでの分は、やり直しになる。頼んだエージェントには、人が止めたと伝える。")
                    .fixedSize(horizontal: false, vertical: true)
                HStack {
                    Spacer()
                    Button("やめておく") { state.asking = nil }
                    Button("止める", role: .destructive) { state.act(i.id, .queueStop(.init(job: i.id, queuedMs: i.queuedMs))) }
                }
            }
            .padding(6)
        }
        .padding(.leading, 28)
    }
}

#if DEBUG
extension SelfTest {
    /// リソースモニター(GARENNE_SELFTEST=monitor)。本体から届いたものと、作りもの(混んでいる・跳ねたところを押した・空いている)を撮る
    static func monitor() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let st = MonitorState.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func popover() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.className.contains("Popover") } }
        func check(_ name: String, _ ok: Bool) { log("SELFTEST \(ok ? "ok" : "BAD") \(name)") }
        func shot(_ name: String) { shoot(popover(), "\(shots)/\(name).png") }
        log("SELFTEST start")
        await rest(2)
        NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) }?.setFrame(NSRect(x: 80, y: 60, width: 1200, height: 900), display: true)
        await rest(2)
        st.held = true
        let from = Date()
        st.isOpen = true
        // 混んでいると、答えが遅れる
        while st.monitor == nil, st.error == nil, Date().timeIntervalSince(from) < 12 { await rest(0.05) }
        let took = Int(Date().timeIntervalSince(from) * 1000)
        await rest(1)
        check("open", popover() != nil)
        check("asked", st.monitor != nil && st.error == nil)
        log("SELFTEST real points=\(st.monitor?.points.count ?? -1) tops=\(st.monitor?.tops.count ?? -1) error=\(st.error ?? "-") took=\(took)ms")
        shot("0-real")

        let now = UInt64(Date().timeIntervalSince1970 * 1000), min: UInt64 = 60_000
        func ago(_ m: Double) -> UInt64 { now - UInt64(m * 60_000) }
        let busy: [(Double, Double?, Bool)] = [(70, 51, true), (46, 45, false), (41, 30, true), (27, 24, true), (9, nil, true)]
        let points = (0...240).map { i -> LoadPoint in
            let m = 60 - Double(i) / 4, on = busy.contains { $0.2 && m <= $0.0 && m >= $0.1 ?? 0 } ? 1.0 : 0, wave = sin(m * 1.7) * 0.5 + sin(m * 0.6) * 0.5
            let jump = 250 * exp(-pow((m - 35) / 2.2, 2))
            return LoadPoint(atMs: ago(m), cpu: UInt32(max(8, Swift.min(100, 28 + on * 58 + wave * 12))), load: max(3, 9 + on * 22 + wave * 5 + jump),
                             memory: UInt32(Swift.min(97, 66 + on * 14 + wave * 3 + jump / 18)), swapMb: UInt64(2600 + (60 - m) * 30 + jump * 4))
        }
        let tops = [LoadTop(cpu: 412, kind: .work, memoryMb: 3480, name: "見本の仕事 A:とても長い題が付いていて、1行には収まらないので途中で切れるもの", what: "nix develop --max-jobs 1 -c cargo test"),
                    LoadTop(cpu: 180, kind: .simulator, memoryMb: 2400, name: "iPhone のシミュレータ", what: "使っていた仕事「見本の仕事 B」"),
                    LoadTop(cpu: 96, kind: .session, memoryMb: 1130, name: "見本の仕事 C", what: "エージェント"),
                    LoadTop(cpu: 74, kind: .system, memoryMb: 610, name: "macOS", what: "WindowServer・mds"),
                    LoadTop(cpu: 22, kind: .app, memoryMb: 2150, name: "見本のアプリ")]
        let running = [QueueItem(cmd: "nix develop --max-jobs 1 -c cargo test", endsMs: now + 3 * min, heavy: true, id: 1, name: "見本の仕事 A", queuedMs: ago(12), startedMs: ago(9))]
        let waiting = [QueueItem(cmd: "scripts/verify.sh app", heavy: true, id: 2, name: "見本の仕事 B", queuedMs: ago(32), startsMs: now + 4 * min),
                       QueueItem(cmd: "swift build", heavy: true, id: 3, name: "メインエージェント", queuedMs: ago(24))]
        let bands = busy.map { LoadBand(endMs: $0.1.map(ago), heavy: $0.2, startMs: ago($0.0)) }
        let peak = LoadSpike(atMs: points.max { $0.load < $1.load }!.atMs, load: points.map(\.load).max()!, tops: [tops[1], tops[3]])
        let full = Monitor(bands: bands, cores: 8, nowMs: now, points: points, pressure: 1, running: running, spikes: [peak], tops: tops, topsMs: now, waiting: waiting)
        st.monitor = full
        await rest(1)
        shot("1-busy")
        st.spike = peak
        await rest(0.6)
        shot("2-spike")
        st.spike = nil
        // 列の操作:押したものが、押したとおりに頼まれるか
        let real = st.ask
        var asked: [String] = []
        st.ask = { op in
            switch op {
            case .queueFirst(let q): asked.append("first \(q.job)")
            case .queueWithdraw(let q): throw NSError(domain: "試し", code: 1, userInfo: [NSLocalizedDescriptionKey: "もう流し始めている(試し \(q.job))"])
            case .queueStop(let q): asked.append("stop \(q.job)")
            default: break
            }
            return Reply(id: 0, monitor: full, ok: true)
        }
        st.asking = 1
        await rest(0.6)
        shot("2b-sure")
        st.act(3, .queueFirst(.init(job: 3, queuedMs: 0)))
        await rest(0.3)
        check("sure-closed", st.asking == nil)
        st.act(1, .queueStop(.init(job: 1, queuedMs: 0)))
        await rest(0.3)
        check("acts", asked == ["first 3", "stop 1"] && st.busy.isEmpty && st.refused == nil)
        st.act(2, .queueWithdraw(.init(job: 2, queuedMs: 0)))
        await rest(0.6)
        check("refused", st.refused?.contains("もう流し始めている") == true && st.busy.isEmpty)
        shot("2c-refused")
        (st.ask, st.refused) = (real, nil)
        st.monitor = Monitor(bands: [], cores: 8, nowMs: now, points: points.map { LoadPoint(atMs: $0.atMs, cpu: 9, load: 3, memory: 52, swapMb: 0) }, pressure: 1, running: [], spikes: [], tops: [tops[3]], topsMs: now, waiting: [])
        await rest(1)
        shot("3-idle")
        st.monitor = Monitor(bands: [], cores: 8, nowMs: now, points: points.filter { $0.atMs < ago(20) && !(ago(50)...ago(38)).contains($0.atMs) }, pressure: 1, running: running, spikes: [], tops: tops, topsMs: ago(20), waiting: [])
        await rest(1)
        shot("3b-stopped")
        st.monitor = Monitor(bands: [], cores: 0, nowMs: now, points: [], pressure: 0, running: [], spikes: [], tops: [], waiting: [])
        await rest(1)
        shot("4-empty")
        check("gap", MonitorText.gap(points) == 90_000)
        check("times", MonitorText.times(running[0], now) == "9分 · あと3分くらい" && MonitorText.times(waiting[0], now) == "32分待ち · 4分後くらい"
            && MonitorText.times(waiting[1], now) == "24分待ち · 始まりは分からない")
        st.isOpen = false
        await rest(0.6)
        check("closed", popover() == nil)
        st.held = false
        log("SELFTEST done")
    }
}
#endif
