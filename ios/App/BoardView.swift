import SwiftUI

/// 候補のチケットの並び。ここからは直に選べない(中身を見てから選ぶ)
struct CandidatesView: View {
    let board: Board

    var body: some View {
        Group {
            if let all = board.candidates {
                List(all, id: \.id) { t in
                    NavigationLink(value: AsksView.Page.candidate(t.id)) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(t.title).font(.headline)
                            Kind(ticket: t)
                        }
                    }
                }
                .overlay {
                    if all.isEmpty { ContentUnavailableView("候補は無い", systemImage: "checkmark.circle") }
                }
                .safeAreaInset(edge: .bottom) {
                    if let t = board.trouble { Label("\(t.title)。前に読めたもの", systemImage: "wifi.exclamationmark").font(.footnote).foregroundStyle(.secondary).padding(8) }
                }
            } else if let t = board.trouble {
                ContentUnavailableView(t.title, systemImage: "wifi.exclamationmark", description: Text(t.hint))
            } else {
                ProgressView("読んでいる…").frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .navigationTitle("候補")
        .refreshable { await board.refresh() }
    }
}

/// 優先度とリポジトリ
private struct Kind: View {
    let ticket: TicketShown

    var body: some View {
        HStack(spacing: 10) {
            if ticket.priority == .high { Label("急ぎ", systemImage: "exclamationmark").foregroundStyle(.orange) }
            if let r = ticket.repo { Text(r) }
        }
        .font(.subheadline)
        .foregroundStyle(.secondary)
    }
}

/// 候補の1枚。説明と、着手してよいにするボタン
struct CandidateView: View {
    let id: String
    let board: Board
    let mac: Mac
    /// 最後に見えた中身。選んだあとと、ほかで選ばれたあとも、読んでいる文を消さない
    @State private var seen: TicketShown?
    @State private var sideways = false
    @State private var picking = Picking()

    var body: some View {
        let now = board.candidates?.first { $0.id == id }
        let pick = board.picks[id]
        Group {
            if let t = now ?? seen {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        Text(t.title).font(.title2.bold())
                        Kind(ticket: t)
                        if !t.waiting.isEmpty {
                            Label("先に済ませるもの:\(t.waiting.joined(separator: "、"))", systemImage: "hourglass").font(.subheadline)
                        }
                        if let b = t.body, !b.isEmpty {
                            AskText(text: b, images: [], mac: mac, sideways: $sideways, picking: picking)
                        } else {
                            Text("説明は無い").foregroundStyle(.secondary)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding()
                }
                .safeAreaInset(edge: .bottom) { foot(open: now != nil, pick) }
            } else {
                ProgressView()
            }
        }
        .navigationBarTitleDisplayMode(.inline)
        .onChange(of: now, initial: true) { if let now { seen = now } }
        .sensoryFeedback(.success, trigger: pick) { _, new in new == .done }
    }

    private func foot(open: Bool, _ pick: Board.Pick?) -> some View {
        VStack(spacing: 8) {
            if case .failed(let why) = pick { Text(why).font(.footnote).foregroundStyle(.orange) }
            Button {
                Task { await board.pick(id) }
            } label: {
                Group {
                    switch pick {
                    case .done: Label("着手してよいにした", systemImage: "checkmark")
                    case .sending: ProgressView()
                    default: Text(open ? "着手してよいにする" : "もう候補ではない")
                    }
                }
                .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .disabled(!open || pick == .sending || pick == .done)
        }
        .padding()
        .background(.bar)
    }
}
