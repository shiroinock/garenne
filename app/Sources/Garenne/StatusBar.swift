import Charts
import SwiftUI
#if DEBUG
import Vision
#endif

// 窓のいちばん下の、1行のステータスバー。見ておくだけのもの(Claude と Codex の使用量・重い処理の列)と、
// 窓口が知らせを受け取れていないときの印を置く。押して応えるもの(人を待っている・チケット)は、ツールバーに置く。

enum StatusBarState {
    /// 出すか(UserDefaults。メニューの「表示」で切り替える)
    static let key = "statusBar"
    static let height: CGFloat = 26
    static var isOn: Bool { UserDefaults.standard.object(forKey: key) as? Bool ?? true }
}

struct StatusBar: View {
    @ObservedObject var model: SessionsModel

    var body: some View {
        // 時刻のもの(戻るまで・古さ)を、数字が届かなくても直す
        TimelineView(.periodic(from: .now, by: 30)) { now in
            HStack(spacing: 14) {
                ForEach(model.usage, id: \.agent) { UsageMeter(usage: $0, paces: model.paces, now: now.date) }
                Spacer(minLength: 0)
                DeskBadge(now: now.date)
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

    /// バーに並べる利用枠。リセットされたはずのものは除く。`keep` を渡すと、使用率の高いものからその数だけを、元の順で残す
    func live(_ now: Date, keep: Int? = nil) -> [UsageWindow] {
        let all = windows.filter { !$0.isOver(now) }
        guard let keep, keep < all.count else { return all }
        let top = all.indices.sorted { (all[$0].used, $1) > (all[$1].used, $0) }.prefix(keep)
        return top.sorted().map { all[$0] }
    }

    /// バーに出す利用枠の名前。モデル別のもの(「週(Fable)」)は、モデルの名前だけにする。同じ名前が2つになるなら、短くしない
    func short(_ w: UsageWindow) -> String {
        func cut(_ s: String) -> String {
            guard let from = s.firstIndex(of: "("), s.hasSuffix(")") else { return s }
            let inner = s[s.index(after: from)...].dropLast()
            return inner.isEmpty ? s : String(inner)
        }
        let name = cut(w.name)
        return windows.count { cut($0.name) == name } > 1 ? w.name : name
    }

    /// リセットの前に、この利用枠を使い切りそうか(もう使い切ったものも)。見込みがあるのは、週の利用枠だけ
    func over(_ w: UsageWindow, _ paces: [UsagePace], _ now: Date) -> Bool { pace(w, paces, now)?.over == true }

    /// バーに出すものを、読み上げる文にしたもの(画面には出さない注意の文も入れる)
    func spoken(_ paces: [UsagePace], _ now: Date) -> String {
        let all = live(now).map { w in
            "\(short(w)) \(w.used)%" + (over(w, paces, now) ? w.used >= 100 ? "、使い切った" : "、使いすぎ気味" : "")
        }
        return all.isEmpty ? "不明" : all.joined(separator: "、") + (stockText(now).map { "、\($0)" } ?? "") + (old(now).map { "、\($0)の数字" } ?? "")
    }

    /// ためてあるリセット(使うと 0% に戻る)。無ければ nil
    var stock: BankedResets? { banked.flatMap { $0.count > 0 ? $0 : nil } }

    /// 期限の近い(48時間より短い)リセットがあるか。サーバーの `usage.rs` の `EXPIRES_SOON` と同じ
    func expiring(_ now: Date) -> Bool {
        stock?.expiresMs?.contains { let left = Double($0) / 1000 - now.timeIntervalSince1970; return left > 0 && left <= 48 * 3600 } ?? false
    }

    /// 「リセット 2 回分(1/7 まで)」。期限が1つでも分かれば、いちばん早いものを書く
    func stockText(_ now: Date) -> String? {
        guard let stock else { return nil }
        let first = stock.expiresMs?.first.map { ms in
            let f = DateFormatter()
            f.locale = Locale(identifier: "ja_JP")
            // 期限の近いものは、時刻まで書く
            f.dateFormat = expiring(now) ? "M/d(E) H:mm" : "M/d"
            return "(\(stock.count > 1 && (stock.expiresMs?.count ?? 0) > 1 ? "早いものは " : "")\(f.string(from: Date(timeIntervalSince1970: Double(ms) / 1000))) まで)"
        }
        return "リセット \(stock.count) 回分" + (first ?? "")
    }

    /// いつ取った数字か(ポップオーバーに出す)
    func fetched(_ now: Date) -> String? {
        atMs.map { "\(UsageWindow.label(Date(timeIntervalSince1970: Double($0) / 1000), now)) に取った数字" }
    }

    /// 数字を取ってから長くたっているか、いま取れないなら、「40分前」(聞く間は5分)
    func old(_ now: Date) -> String? {
        guard let atMs else { return nil }
        let min = max(1, Int(now.timeIntervalSince1970 - Double(atMs) / 1000) / 60)
        return why == nil && min < 15 ? nil : min < 60 ? "\(min)分前" : min < 48 * 60 ? "\(min / 60)時間前" : "\(min / 1440)日前"
    }
}

/// 1つのエージェントの、利用枠の全部。クリックすると、リセットの時刻などの詳細を出す
private struct UsageMeter: View {
    let usage: AgentUsage
    let paces: [UsagePace]
    let now: Date
    @State private var open = false

    var body: some View {
        let said = usage.spoken(paces, now), count = usage.live(now).count
        Button { open.toggle() } label: {
            // ウィンドウが狭ければ、使用率の低い利用枠から省く
            ViewThatFits(in: .horizontal) {
                ForEach(Array((0..<max(count, 1)).reversed()), id: \.self) { row(usage.live(now, keep: $0 + 1)) }
                // それでも入らなければ、ゲージを省いて、名前の途中で切る(ウィンドウより広がって、ペインを動かさないように)
                row(usage.live(now, keep: 1), narrow: true)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("\(usage.name) \(said)\nクリックすると、リセットの時刻と、いつ取った数字かを出す")
        .accessibilityLabel("\(usage.name) の使用量")
        .accessibilityValue(said)
        .popover(isPresented: $open, arrowEdge: .top) { UsageDetail(usage: usage, paces: paces, now: now) }
    }

    private func row(_ windows: [UsageWindow], narrow: Bool = false) -> some View {
        HStack(spacing: 12) {
            Text(usage.name).fontWeight(.medium)
            ForEach(windows, id: \.name) { w in
                HStack(spacing: 4) {
                    Text(usage.short(w)).foregroundStyle(.secondary)
                    if !narrow { SlimGauge(window: w) }
                    // 名前を切っても、使用率は残す
                    Text("\(w.used)%").monospacedDigit().fixedSize()
                        .foregroundStyle(w.used >= 75 ? AnyShapeStyle(w.tint) : AnyShapeStyle(.primary))
                    if usage.over(w, paces, now) { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange) }
                }
            }
            if windows.isEmpty { Text("不明").foregroundStyle(.secondary) }
            // ためてあるリセットは、あるときだけ。期限が近ければオレンジ
            if !narrow, let stock = usage.stock {
                HStack(spacing: 2) {
                    Image(systemName: "arrow.counterclockwise")
                    Text("\(stock.count)").monospacedDigit()
                }
                .font(.caption).foregroundStyle(usage.expiring(now) ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
            }
        }
        .lineLimit(1).fixedSize(horizontal: !narrow, vertical: true)
        // 古い数字か、いま取れないときは、全体を薄くする(理由はポップオーバー)
        .opacity(usage.old(now) == nil ? 1 : 0.5)
    }
}

/// バーに出す、細くて短いゲージ
private struct SlimGauge: View {
    let window: UsageWindow
    private static let size = CGSize(width: 36, height: 4)

    var body: some View {
        Capsule().fill(.primary.opacity(0.15)).frame(width: Self.size.width, height: Self.size.height)
            .overlay(alignment: .leading) {
                if window.used > 0 {
                    Capsule().fill(window.tint)
                        .frame(width: max(Self.size.height, Self.size.width * Double(min(window.used, 100)) / 100))
                }
            }
    }
}

/// 使った割合の目盛りに、期間がどこまで進んだかの縦の線を重ねる。使った分が線より手前なら余り気味、越えていれば使いすぎ気味
private struct UsageGauge: View {
    let window: UsageWindow
    /// 期間の過ぎた割合(0〜1)
    let past: Double?

    var body: some View {
        Gauge(value: Double(min(window.used, 100)), in: 0...100) { EmptyView() }
            .gaugeStyle(.accessoryLinearCapacity).tint(window.tint).labelsHidden()
            .overlay {
                if let past {
                    GeometryReader { g in
                        Capsule().fill(.primary).frame(width: 2, height: 12)
                            .position(x: g.size.width * past, y: g.size.height / 2)
                    }
                }
            }
    }
}

private struct UsageDetail: View {
    let usage: AgentUsage
    let paces: [UsagePace]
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
                    if !w.isOver(now) { UsageGauge(window: w, past: usage.pace(w, paces, now)?.past(w, now)) }
                    if let at = w.resets(now) {
                        Text(w.isOver(now) ? "\(at) にリセットされたはず。次に取れるまで分からない" : "\(at) にリセット")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    if let p = usage.pace(w, paces, now), w.name == UsagePace.week {
                        PaceDetail(window: w, pace: p, banked: usage.stock != nil, now: now)
                    } else if w.name == UsagePace.week, !w.isOver(now), usage.stale(now) {
                        PaceUnknown(why: "使用量の数字が古いため")
                    }
                }
            }
            if let text = usage.stockText(now) {
                VStack(alignment: .leading, spacing: 2) {
                    Label(text, systemImage: "arrow.counterclockwise").foregroundStyle(usage.expiring(now) ? .orange : .primary)
                    Text("使うと、使用率が 0% に戻る。使うときは、\(usage.name) のアプリの設定(Usage & billing)で操作する").font(.callout).foregroundStyle(.secondary)
                }
            }
            if let why = usage.why {
                Label("いまは取れない:\(why)", systemImage: "exclamationmark.triangle").font(.callout).foregroundStyle(.orange)
            }
            if let at = usage.fetched(now) { Text(at).font(.callout).foregroundStyle(.secondary) }
        }
        .padding(16).frame(width: 380, alignment: .leading)
    }
}

extension UsagePace {
    /// 見込みを出す枠の名前
    static let week = "週"

    /// 期間の過ぎた割合(0〜1)。始まりが分からなければ無し
    func past(_ w: UsageWindow, _ now: Date) -> Double? {
        guard let startMs, let end = w.resetsMs, end > startMs else { return nil }
        let at = (now.timeIntervalSince1970 * 1000 - Double(startMs)) / Double(end - startMs)
        return (0...1).contains(at) ? at : nil
    }

    /// 2つの速さのどちらかで、リセットの前に使い切りそうか
    var over: Bool { outMeanMs != nil || outRecentMs != nil }

    /// ためてあるリセットを使った場合の見込み。使い切る速さのうち、1つでも足りなくなるなら、その時刻を書く
    var withStock: String {
        Self.span([outMeanMs == nil ? nil : bankedMeanMs, outRecentMs == nil ? nil : bankedRecentMs])
            .map { "リセットを使うと、\($0)まで使える" } ?? "リセットを使えば、使い切らない"
    }

    /// 使い切りそうな時刻。2つの速さで違えば「2/5(金) 13時ごろ〜2/6(土) 2時ごろ」
    var out: String? { Self.span([outMeanMs, outRecentMs]) }

    private static func span(_ times: [UInt64?]) -> String? {
        let f = DateFormatter()
        f.locale = Locale(identifier: "ja_JP")
        f.dateFormat = "M/d(E) H時ごろ"
        let at = times.compactMap { $0 }.sorted().map { Date(timeIntervalSince1970: Double($0) / 1000) }
        guard let first = at.first, let last = at.last else { return nil }
        let from = f.string(from: first)
        if from == f.string(from: last) { return from }
        if Calendar.current.isDate(first, inSameDayAs: last) { f.dateFormat = "H時ごろ" }
        return "\(from)〜\(f.string(from: last))"
    }
}

extension AgentUsage {
    /// 見込みに使えないほど、数字が古いか(本体の `pace.rs` の `FRESH` と同じ30分。本体が聞き直す前に見ても出さないように、ここでも見る)
    func stale(_ now: Date) -> Bool { atMs.map { now.timeIntervalSince1970 - Double($0) / 1000 > 30 * 60 } ?? true }

    /// この枠のペース。数字が古いときと、もうリセットされたはずの枠では、見込みも線も出さない
    func pace(_ w: UsageWindow, _ paces: [UsagePace], _ now: Date) -> UsagePace? {
        w.isOver(now) || stale(now) ? nil : paces.first { $0.agent == agent && $0.name == w.name }
    }
}

private struct PaceUnknown: View {
    let why: String

    var body: some View {
        Label { Text("見込みは、まだ分からない") } icon: { Image(systemName: "questionmark.circle").foregroundStyle(.secondary) }
        Text(why).font(.callout).foregroundStyle(.secondary)
    }
}

/// 週の枠の、終わりの見込みと、使った割合の移り変わり
private struct PaceDetail: View {
    let window: UsageWindow
    let pace: UsagePace
    /// ためてあるリセットがあるか
    let banked: Bool
    let now: Date

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let past = pace.past(window, now) {
                Text("縦の線は、期間がどこまで進んだか(\(Int(past * 100))%)").font(.callout).foregroundStyle(.secondary)
            }
            if window.used >= 100 {
                verdict("使い切った", over: true)
                if banked { Text(pace.withStock).font(.callout) }
            } else if let why = pace.why {
                PaceUnknown(why: why)
            } else if let out = pace.out {
                verdict("このままだと、リセット前に使い切る", over: true)
                Text("使い切るのは \(out)").font(.callout)
                if banked { Text(pace.withStock).font(.callout) }
            } else {
                verdict("このままだと、余る", over: false)
            }
            if let start = pace.startMs, let end = window.resetsMs {
                chart(date(start), date(end))
                HStack(spacing: 12) {
                    key("使った割合", .accentColor, [])
                    if pace.why == nil { key("見込み", .accentColor, [2, 3]) }
                    key("まんべんなく使う線", .secondary, [5, 3])
                    if !rounds.isEmpty { Label("枠が戻った", systemImage: "arrow.counterclockwise").labelStyle(.titleAndIcon) }
                }
                .font(.caption).foregroundStyle(.secondary)
                if pace.why == nil {
                    line("終わりの見込み(期間の平均の速さ)", percent(pace.endMean))
                    line("終わりの見込み(直近24時間の速さ)", percent(pace.endRecent))
                }
                line("期間", "\(UsageWindow.label(date(start), .distantPast)) 〜 \(UsageWindow.label(date(end), .distantPast))")
                line("残り", rest(date(end)))
            }
        }
    }

    private func verdict(_ t: String, over: Bool) -> some View {
        Label { Text(t).fontWeight(.semibold) } icon: {
            Image(systemName: over ? "exclamationmark.triangle.fill" : "checkmark.circle.fill").foregroundStyle(over ? .orange : .green)
        }
    }

    private func percent(_ v: UInt32?) -> String { v.map { $0 > 100 ? "100% を越える(\($0)%)" : "\($0)%" } ?? "まだ分からない" }

    private func rest(_ end: Date) -> String {
        let h = Int(end.timeIntervalSince(now)) / 3600
        return h >= 24 ? "\(h / 24)日\(h % 24)時間" : h > 0 ? "\(h)時間" : "1時間より短い"
    }

    private func date(_ ms: UInt64) -> Date { Date(timeIntervalSince1970: Double(ms) / 1000) }

    private func line(_ k: String, _ v: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(k).foregroundStyle(.secondary)
            Spacer(minLength: 8)
            Text(v).monospacedDigit()
        }
        .font(.callout)
    }

    private func key(_ name: String, _ color: Color, _ dash: [CGFloat]) -> some View {
        HStack(spacing: 4) {
            Path { $0.addLines([CGPoint(x: 0, y: 5), CGPoint(x: 20, y: 5)]) }
                .stroke(color, style: StrokeStyle(lineWidth: 2, dash: dash)).frame(width: 20, height: 10)
            Text(name)
        }
    }

    /// グラフの点。追加の枠などで 100% を越えても、グラフの中に収める
    private struct Dot {
        let at: Date, used: Double
        init(at: Date, used: Double) { (self.at, self.used) = (at, min(used, 100)) }
    }

    /// いまから、終わり(使い切るなら、その時刻の 100%)まで
    private func ahead(_ end: Date, _ to: UInt32?, _ out: UInt64?) -> [Dot] {
        guard let to else { return [] }
        return [Dot(at: now, used: Double(window.used)), out.map { Dot(at: date($0), used: 100) } ?? Dot(at: end, used: Double(min(to, 100)))]
    }

    private func lines(_ name: String, _ dots: [Dot], _ color: Color, _ dash: [CGFloat]) -> some ChartContent {
        ForEach(dots.indices, id: \.self) { (i: Int) in
            LineMark(x: .value("時刻", dots[i].at), y: .value("割合", dots[i].used), series: .value("線", name))
                .foregroundStyle(color).lineStyle(StrokeStyle(lineWidth: 2, dash: dash))
        }
    }

    /// 枠が戻って終わった、前の期間
    private var rounds: [PastRound] { pace.before ?? [] }

    private func chart(_ start: Date, _ end: Date) -> some View {
        // 前の期間があれば、そこから見せる
        let from = rounds.first?.points.first.map { min(date($0.atMs), start) } ?? start
        let past = [Dot(at: start, used: 0)] + (pace.points ?? []).map { Dot(at: date($0.atMs), used: Double($0.used)) }
            + [Dot(at: now, used: Double(window.used))]
        let days = stride(from: 0.0, to: end.timeIntervalSince(from) / 86400, by: 2).map { from.addingTimeInterval($0 * 86400) }
        return Chart {
            lines("まんべんなく", [Dot(at: start, used: 0), Dot(at: end, used: 100)], .secondary, [5, 3])
            lines("平均", ahead(end, pace.endMean, pace.outMeanMs), .accentColor, [2, 3])
            lines("直近", ahead(end, pace.endRecent, pace.outRecentMs), .accentColor, [2, 3])
            ForEach(rounds.indices, id: \.self) { (i: Int) in
                let r = rounds[i], at = date(r.endedMs), dots = r.points.map { Dot(at: date($0.atMs), used: Double($0.used)) }
                // 戻るまでは、最後の割合のまま
                lines("前\(i)", dots + [Dot(at: at, used: dots.last?.used ?? 0)], Color.accentColor.opacity(0.45), [])
                // 使った割合の線と見間違えないように、灰色の点線にする
                RuleMark(x: .value("時刻", at)).foregroundStyle(Color.gray).lineStyle(StrokeStyle(lineWidth: 1, dash: [2, 2]))
                    .annotation(position: .top, spacing: 1, overflowResolution: .init(x: .fit(to: .chart), y: .disabled)) {
                        Image(systemName: "arrow.counterclockwise").font(.caption2).foregroundStyle(.secondary)
                    }
            }
            lines("使った", past, .accentColor, [])
            PointMark(x: .value("時刻", now), y: .value("割合", min(Double(window.used), 100))).foregroundStyle(Color.accentColor)
        }
        .chartXScale(domain: from...end).chartYScale(domain: 0...100)
        .chartXAxis {
            AxisMarks(values: days) { (_: AxisValue) in
                AxisGridLine()
                AxisValueLabel(format: .dateTime.month(.defaultDigits).day(), anchor: .topLeading)
            }
        }
        .chartYAxis {
            AxisMarks(values: [0, 50, 100]) { (v: AxisValue) in
                AxisGridLine()
                AxisValueLabel { Text("\(v.as(Int.self) ?? 0)%") }
            }
        }
        .frame(height: 130)
        // 戻った印が、上の文に重ならないように
        .padding(.top, rounds.isEmpty ? 0 : 16)
        .accessibilityLabel("使った割合の移り変わり" + (pace.why == nil ? "と、終わりの見込み" : "") + (rounds.isEmpty ? "" : "。枠が\(rounds.count)回戻った"))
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
            SelfTest.shoot(w, "\(shots)/\(name).png")
        }
        func height() -> CGFloat {
            Workspace.shared.focusedPane.flatMap { TerminalStore.shared.view(for: $0).frame.height } ?? 0
        }
        func size(_ w: CGFloat) { main()?.setFrame(NSRect(x: 80, y: 140, width: w, height: 640), display: true) }
        let ms = { (min: Double) in UInt64((Date().timeIntervalSince1970 + min * 60) * 1000) }
        func usage(_ a: Agent, _ used: [(String, UInt32, Double)], at: Double?, why: String? = nil) -> AgentUsage {
            AgentUsage(agent: a, atMs: at.map(ms), why: why, windows: used.map { UsageWindow(name: $0.0, resetsMs: ms($0.2), used: $0.1) })
        }
        // 期間の `past`(0〜1)まで進んだ週。作りもの
        func week(_ a: Agent, used: UInt32, past: Double, mean: UInt32?, recent: UInt32?, out: [Double?] = [nil, nil], why: String? = nil) -> UsagePace {
            let left = (1 - past) * 10080, start = left - 10080
            let dots = (1..<8).map { i in UsagePoint(atMs: ms(start * (1 - Double(i) / 8)), used: UInt32(Double(used) * pow(Double(i) / 8, 1.3))) }
            return UsagePace(agent: a, endMean: mean, endRecent: recent, name: UsagePace.week, outMeanMs: out[0].map(ms), outRecentMs: out[1].map(ms),
                             points: dots, startMs: ms(start), why: why)
        }
        // 3日のあいだに3回戻された枠。作りもの
        func putBack(used: UInt32, start: Double, why: String) -> (AgentUsage, UsagePace) {
            func round(_ from: Double, _ to: Double, _ used: UInt32) -> PastRound {
                PastRound(endedMs: ms(to), points: (0..<8).map { i in UsagePoint(atMs: ms(from + (to - from) * Double(i) / 8), used: used * UInt32(i) / 7) })
            }
            let before = [round(-4300, -3300, 3), round(-3300, -1900, 6), round(-1900, -380, 22)]
            return (usage(.codex, [("週", used, start + 10080)], at: -1),
                    UsagePace(agent: .codex, before: before, name: UsagePace.week, points: used == 0 ? nil : [UsagePoint(atMs: ms(start / 2), used: used / 2)], startMs: ms(start), why: why))
        }
        func picture(_ view: some View) -> Data? {
            // ImageRenderer は、標準の目盛りを描けない
            let v = NSHostingView(rootView: view.background(Color(nsColor: .windowBackgroundColor)))
            v.frame.size = v.fittingSize
            v.layoutSubtreeIfNeeded()
            guard let r = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { return nil }
            v.cacheDisplay(in: v.bounds, to: r)
            return r.representation(using: .png, properties: [:])
        }
        /// リセットを使えば足りるもの
        func b0(_ p: UsagePace) -> UsagePace {
            var p = p
            (p.bankedMeanMs, p.bankedRecentMs) = (nil, nil)
            return p
        }
        var heights: [CGFloat] = []
        log("SELFTEST start")
        step(1.5) { bar.set(true, forKey: StatusBarState.key); size(1200); SelfTest.front(main()) }
        step(4) {
            let got = model.usage.map { "\($0.agent.rawValue):\($0.windows.map { "\($0.name)=\($0.used)" })" }
            log("SELFTEST usage \(got)")
            if model.usage.count != 2 || model.usage.contains(where: { $0.windows.isEmpty }) { log("SELFTEST BAD usage") }
            shot("0-real", main())
        }
        step(5) {
            model.usage = [usage(.claude, [("5時間", 92, 80), ("週", 60, 5000), ("週(Fable)", 3, 5000)], at: -3), usage(.codex, [("週", 78, 4000)], at: -40, why: "codex app-server が答えない")]
            model.queue = QueueCount(running: 1, waiting: 3)
        }
        step(5.2) { SelfTest.front(main()) }
        step(5.4) {
            // バーに並べるもの(名前は、チケット tk-ihkh29 のもの)
            func check(_ name: String, _ ok: Bool) { log("SELFTEST \(ok ? "ok" : "BAD") \(name)") }
            let now = Date()
            let u = usage(.claude, [("5時間", 12, 80), ("週", 63, 5000), ("週(Fable)", 3, 5000)], at: -40)
            check("the_bar_lists_every_live_window", u.live(now).map(u.short) == ["5時間", "週", "Fable"])
            let done = usage(.claude, [("5時間", 92, -5), ("週", 63, 5000)], at: -1)
            check("a_reset_window_is_left_out", done.live(now).map(\.name) == ["週"])
            check("a_narrow_bar_drops_the_least_used_first", u.live(now, keep: 2).map(\.name) == ["5時間", "週"] && u.live(now, keep: 1).map(\.name) == ["週"])
            let same = usage(.claude, [("5時間(Fable)", 1, 80), ("週(Fable)", 3, 5000)], at: -1)
            check("same_short_names_are_kept_apart", same.live(now).map(same.short) == ["5時間(Fable)", "週(Fable)"])
            var rich = usage(.codex, [("週", 80, 3 * 1440)], at: -1)
            rich.banked = BankedResets(count: 2, expiresMs: [ms(1440), ms(20 * 1440)])
            var out = week(.codex, used: 80, past: 4.0 / 7, mean: 140, recent: 140, out: [1440, 1440])
            (out.bankedMeanMs, out.bankedRecentMs) = (ms(11 * 1440), ms(11 * 1440))
            var none = rich
            none.banked = BankedResets(count: 0)
            check("banked-text", rich.stockText(now)?.hasPrefix("リセット 2 回分(早いものは ") == true && rich.expiring(now) && none.stockText(now) == nil)
            check("banked-pace", out.withStock.hasPrefix("リセットを使うと、") && b0(out).withStock == "リセットを使えば、使い切らない")
            for (name, v) in [("16-banked", picture(UsageDetail(usage: rich, paces: [out], now: now))), ("17-banked-bar", picture(UsageMeter(usage: rich, paces: [out], now: now).padding(12)))] {
                try? v?.write(to: URL(fileURLWithPath: "\(shots)/\(name).png"))
            }
            // 描いた画像から文字を読んで確かめる
            let over = week(.claude, used: 63, past: 0.5, mean: 126, recent: 130, out: [2000, 1900])
            @MainActor func words(_ v: some View) -> String {
                guard let image = NSBitmapImageRep(data: picture(v) ?? Data())?.cgImage else { return "" }
                let ask = VNRecognizeTextRequest()
                ask.recognitionLanguages = ["ja-JP", "en-US"]
                try? VNImageRequestHandler(cgImage: image).perform([ask])
                return (ask.results ?? []).compactMap { $0.topCandidates(1).first?.string }.joined(separator: "\n")
            }
            let bar = words(UsageMeter(usage: u, paces: [over], now: now).padding(12)), more = words(UsageDetail(usage: u, paces: [over], now: now))
            log("SELFTEST read \(bar.debugDescription) / \(more.debugDescription)")
            check("the_bar_has_no_reset_time_or_age_text", bar.contains("63%") && bar.contains("Fable") && !["リセット", "分前", "気味", ":"].contains { bar.contains($0) })
            check("the_popover_still_shows_reset_and_fetch_time", more.contains("リセット") && more.contains("取った"))
        }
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
            let w = WindowWidth.shared.value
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
        // ペース:余り気味・使いすぎ気味・始まったばかり
        func detail(_ u: AgentUsage, _ p: UsagePace) -> Data? { picture(UsageDetail(usage: u, paces: [p], now: Date())) }
        step(12.8) {
            let calm = usage(.claude, [("週", 33, 0.4 * 10080)], at: -1), over = usage(.codex, [("週", 66, 0.56 * 10080)], at: -1)
            let young = usage(.codex, [("週", 4, 0.95 * 10080)], at: -1)
            let a = week(.claude, used: 33, past: 0.6, mean: 55, recent: 67), b = week(.codex, used: 66, past: 0.44, mean: 150, recent: 195, out: [2285, 1484])
            let c = week(.codex, used: 4, past: 0.05, mean: nil, recent: nil, why: "期間が始まったばかりのため")
            for (ok, name) in [(!a.over && a.out == nil, "pace-calm"), (b.over && b.out?.contains("〜") == true, "pace-over"),
                               (abs((a.past(calm.windows[0], Date()) ?? 0) - 0.6) < 0.01, "pace-past"),
                               (usage(.claude, [("週", 33, 4000)], at: -40).pace(calm.windows[0], [a], Date()) == nil, "pace-old"),
                               (usage(.claude, [("週", 33, 4000)], at: -5, why: "時間切れ").pace(calm.windows[0], [a], Date()) != nil, "pace-missed")] {
                log("SELFTEST \(ok ? "ok" : "BAD") \(name)")
            }
            let spent = usage(.claude, [("週", 130, 0.95 * 10080)], at: -1)
            let d = week(.claude, used: 130, past: 0.05, mean: nil, recent: nil, out: [0, 0], why: "期間が始まったばかりのため")
            let stale = usage(.claude, [("週", 33, 0.4 * 10080)], at: -40)
            let back = putBack(used: 2, start: -360, why: "期間が始まったばかりのため"), idle = putBack(used: 0, start: 0, why: "この週は、まだ使い始めていない")
            let more = usage(.claude, [("週", 130, 0.4 * 10080)], at: -1), e = week(.claude, used: 130, past: 0.6, mean: 217, recent: 200, out: [0, 0])
            for (name, u, p) in [("8-calm", calm, a), ("9-over", over, b), ("10-young", young, c), ("11-spent-young", spent, d), ("12-spent", more, e), ("13-old", stale, a),
                                 ("14-put-back", back.0, back.1), ("15-put-back-idle", idle.0, idle.1)] {
                let png = detail(u, p)
                if png == nil { log("SELFTEST BAD \(name)") }
                try? png?.write(to: URL(fileURLWithPath: "\(shots)/\(name).png"))
            }
            // 三角の印は、使いすぎ気味の週だけに付く。ためてあるリセットは、あるときだけ出る
            (model.usage, model.paces) = ([calm, usage(.codex, [("5時間", 70, 80), ("週", 66, 0.56 * 10080)], at: -1)],
                                         [a, b, UsagePace(agent: .codex, name: "5時間", startMs: ms(-220))])
        }
        step(13.4) { shot("7-pace", main()) }
        step(13.8) {
            bar.set(kept, forKey: StatusBarState.key)
            log("SELFTEST done")
        }
    }
}
#endif
