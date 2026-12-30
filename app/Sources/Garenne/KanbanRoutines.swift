import AppKit
import SwiftUI

// 看板の「定期の作業」(routine):看板の見出しのボタンか ⌘⇧T で、看板の画面が替わる。左に一覧、右に選んだものの中身と、オン・オフ。

enum RoutineText {
    static let title = "定期の作業", button = "定期"
    static let help = "決めた時刻に、チケットを書く作業を見る(⌘⇧T)"
    static let empty = "定期の作業はまだ無い", emptyHelp = "設定の置き場の routines/<名前>.toml に書くと、ここに出る"
    static let on = "オン", off = "オフ", idle = "オフなので動かない", never = "まだ無い"
    static func counts(_ on: Int, _ off: Int) -> String { "オン \(on) · オフ \(off)" }
    static func next(_ when: String?, _ at: String) -> String { [when, "次は \(at)"].compactMap(\.self).joined(separator: " · ") }
    static func resting(_ when: String?) -> String { [when, off].compactMap(\.self).joined(separator: " · ") }
    static func unread(_ e: String) -> String { "設定を読めない:\(e.trimmingCharacters(in: .whitespacesAndNewlines))" }
    static let when = "いつ", condition = "条件", nextRun = "次", last = "前の回", skipped = "飛ばした", offWhy = "オフの訳", place = "場所", goal = "頼む中身"
    static let noPr = "(マージした PR は無い)"
    static let warning = "オンにすると、書いてある時刻が来るたびに、確かめずに次のチケットを書く。中身が変わったら、オフに戻る。"
    static let turnOn = "この中身でオンにする", turnOff = "オフにする"
    static let changed = "読んでいるあいだに、中身が変わった。読み直してから、オンにする。", reread = "変わった中身を見る"
}

extension RoutineCard {
    var title: String { config?.title ?? name }
    /// 人が見たほうがよいこと(読めない・本体がオフに戻した)
    var trouble: String? { error.map(RoutineText.unread) ?? (on ? nil : offWhy) }
}

/// 看板の見出しの「定期」。数はオンのもの。人が見たほうがよいものがあれば、橙の点を付ける
struct KanbanRoutineButton: View {
    @ObservedObject private var board = BoardState.shared

    var body: some View {
        let all = board.board?.routines ?? []
        Button { KanbanState.shared.showRoutines() } label: {
            HStack(spacing: 5) {
                Label("\(RoutineText.button) \(all.count(where: \.on))", systemImage: "clock.arrow.circlepath")
                if all.contains(where: { $0.trouble != nil }) { Image(systemName: "circle.fill").imageScale(.small).foregroundStyle(.orange).accessibilityLabel(RoutineText.offWhy) }
            }
        }
        .help(RoutineText.help).fixedSize()
    }
}

struct KanbanRoutines: View {
    @ObservedObject private var state = KanbanState.shared
    @ObservedObject private var board = BoardState.shared
    /// 変わった中身を読み直した回数
    @State private var reads = 0

    var body: some View {
        let all = board.board?.routines ?? [], on = all.count(where: \.on)
        let picked = state.pickedRoutine(all)
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button { state.escape() } label: { Label(KanbanText.back, systemImage: "chevron.left") }.help(KanbanText.backHelp).fixedSize()
                Text(RoutineText.title).font(.title3.bold())
                if !all.isEmpty { Text(RoutineText.counts(on, all.count - on)).foregroundStyle(.secondary) }
                if let e = board.loadError { Text(KanbanText.unread(e)).foregroundStyle(.red).lineLimit(1).help(e) }
                Spacer(minLength: 0)
                KanbanCloseButton()
            }
            .padding(.horizontal, 16).padding(.vertical, 12)
            Divider()
            if board.board == nil {
                if board.loadError == nil { ProgressView(KanbanText.reading).frame(maxWidth: .infinity, maxHeight: .infinity) }
            } else if all.isEmpty {
                ContentUnavailableView(RoutineText.empty, systemImage: "clock.arrow.circlepath", description: Text(RoutineText.emptyHelp))
            } else {
                GeometryReader { geo in
                    HStack(spacing: 0) {
                        ScrollViewReader { proxy in
                            ScrollView {
                                VStack(alignment: .leading, spacing: 4) {
                                    ForEach(all) { r in
                                        Button { state.routine = r.name } label: { RoutineLine(routine: r, picked: r.name == picked?.name) }.buttonStyle(.plain)
                                    }
                                }
                                .padding(10)
                            }
                            // ↑↓ で選んだものが、見えるところに来るように
                            .onChange(of: picked?.name) { _, name in if let name { proxy.scrollTo(name) } }
                        }
                        .scrollBounceBehavior(.basedOnSize)
                        .frame(width: min(340, geo.size.width * 0.4))
                        Divider()
                        ScrollView {
                            if let picked {
                                RoutineDetail(routine: picked) { reads += 1 }.padding(20).frame(maxWidth: 860, alignment: .leading).frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                        .scrollBounceBehavior(.basedOnSize)
                        // 別のものを選ぶか、変わった中身を読み直したら、先頭から見せる(末尾まで送ったままだと、変わった所を見ずにオンにできる)。
                        // 見せた中身も、取り直す
                        .id([picked?.name ?? "", "\(reads)"])
                    }
                }
                // はじめに見せたものを、選んだことにする(オンにして困りごとが無くなったあとなどに、別のものに替わらないように)
                .onChange(of: picked?.name, initial: true) { _, name in if state.routine != name { state.routine = name } }
            }
        }
    }
}

/// 一覧の1行
private struct RoutineLine: View {
    let routine: RoutineCard
    let picked: Bool

    var body: some View {
        let r = routine
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: r.on ? "checkmark.circle.fill" : "pause.circle").foregroundStyle(r.on ? AnyShapeStyle(.green) : AnyShapeStyle(.secondary)).accessibilityLabel(r.on ? RoutineText.on : RoutineText.off)
            VStack(alignment: .leading, spacing: 3) {
                Text(r.title).font(.body.weight(.medium)).multilineTextAlignment(.leading).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                Text(r.on ? r.nextMs.map { RoutineText.next(r.when, ShortTime.text($0)) } ?? r.when ?? "" : RoutineText.resting(r.when)).font(.callout).foregroundStyle(.secondary)
                if let t = r.trouble { Label(t, systemImage: "exclamationmark.triangle.fill").font(.callout).foregroundStyle(.orange).lineLimit(2).help(t) }
            }
            Spacer(minLength: 0)
        }
        .padding(10).frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(picked ? AnyShapeStyle(.tint.opacity(0.18)) : AnyShapeStyle(.clear)))
        .contentShape(Rectangle())
        .accessibilityAddTraits(picked ? .isSelected : [])
    }
}

/// 選んだものの中身と、オン・オフ
private struct RoutineDetail: View {
    let routine: RoutineCard
    /// 変わった中身を、先頭から見せ直す
    let reread: () -> Void
    @ObservedObject private var board = BoardState.shared
    /// 見せているもの。オンにするときは、読んだ中身をそのまま本体に渡す(読んでいるあいだに設定が変わっても、読んでいないものをオンにしない)
    @State private var seen: RoutineCard

    init(routine: RoutineCard, reread: @escaping () -> Void) {
        (self.routine, self.reread) = (routine, reread)
        _seen = State(initialValue: routine)
    }

    var body: some View {
        let r = routine
        // オンのものは、いまの中身をそのまま見せる
        let shown = r.on ? r : seen, changed = !r.on && r.config != seen.config
        VStack(alignment: .leading, spacing: 14) {
            Text(shown.title).font(.title3.bold()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if let e = r.error { Text(RoutineText.unread(e)).foregroundStyle(.red).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }
            VStack(alignment: .leading, spacing: 6) {
                if let w = shown.when { row(RoutineText.when, w) }
                if let c = shown.condition { row(RoutineText.condition, c) }
                row(RoutineText.nextRun, r.nextMs.map(ShortTime.text) ?? RoutineText.idle)
                if let l = r.last {
                    row(RoutineText.last, "\(ShortTime.text(l.atMs)) · \(l.state.label)" + (l.state == .done && l.merged?.isEmpty ?? false ? RoutineText.noPr : ""))
                    ForEach(Array((l.merged ?? []).enumerated()), id: \.offset) { _, p in
                        HStack(spacing: 4) {
                            Image(systemName: "arrow.triangle.merge").foregroundStyle(.secondary)
                            if let u = p.url.flatMap(WebLink.url) { Button(p.title) { WebLink.open(u) }.buttonStyle(.link) } else { Text(p.title) }
                        }
                        .padding(.leading, Self.keys + 8)
                    }
                } else {
                    row(RoutineText.last, RoutineText.never)
                }
                if let s = r.skipped { row(RoutineText.skipped, "\(ShortTime.text(s.atMs)) · \(s.why)") }
                if let w = r.offWhy, r.error == nil, !r.on { row(RoutineText.offWhy, w) }
                if let c = shown.config { row(RoutineText.place, c.repo) }
            }
            if let c = shown.config {
                Text(RoutineText.goal).font(.headline)
                Text(c.goal).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    .padding(10).frame(maxWidth: .infinity, alignment: .leading)
                    .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color(nsColor: .textBackgroundColor)))
            }
            if !r.on, shown.config != nil { Text(changed ? RoutineText.changed : RoutineText.warning).foregroundStyle(changed ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary)).fixedSize(horizontal: false, vertical: true) }
            HStack {
                Spacer(minLength: 0)
                if board.busy.contains(r.name) {
                    ProgressView().controlSize(.small)
                } else if r.on {
                    Button(RoutineText.turnOff) { board.turnOff(r) }
                } else if changed {
                    Button(RoutineText.reread) {
                        board.forget(r.name)
                        reread()
                    }
                } else if let c = seen.config {
                    Button(RoutineText.turnOn) { board.turnOn(r, c) }.buttonStyle(.borderedProminent)
                }
            }
            FailText(key: r.name)
        }
        // ファイルが変わると、本体がオフに戻すより先に、オンのまま新しい中身が届くことがある。変わった中身は、読んだことにしない
        .onChange(of: r) { _, now in if now.on, now.config == seen.config { seen = now } }
    }

    private static let keys: CGFloat = 72

    private func row(_ k: String, _ v: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(k).foregroundStyle(.secondary).frame(width: Self.keys, alignment: .leading)
            Text(v).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        }
    }
}
