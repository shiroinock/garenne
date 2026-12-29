import SwiftUI

/// 人の番の質問の一覧
struct AsksView: View {
    let mac: Mac
    @State private var parting = false
    @State private var showsTrouble = false
    @State private var failed: String?

    var body: some View {
        NavigationStack {
            content
                .navigationTitle("質問")
                .toolbar {
                    Menu("Mac", systemImage: "desktopcomputer") {
                        Section(mac.registration?.at.text ?? "") {
                            Button("この iPhone の登録を外す…", systemImage: "xmark.circle", role: .destructive) { parting = true }
                        }
                    }
                }
                .safeAreaBar(edge: .bottom) { status }
        }
        .confirmationDialog("この iPhone の登録を外す?", isPresented: $parting, titleVisibility: .visible) {
            Button("登録を外す", role: .destructive) {
                do { try mac.part() } catch { failed = error.localizedDescription }
            }
        } message: {
            Text("もう一度見るには、登録し直す。Mac の側の登録は、Mac の「スマホにつなぐ…」で取り消す。")
        }
        .alert("登録を外せない", isPresented: .init(get: { failed != nil }, set: { if !$0 { failed = nil } })) {
        } message: {
            Text(failed ?? "")
        }
    }

    @ViewBuilder private var content: some View {
        if mac.state != nil {
            List(mac.asks, id: \.id) { ask in
                VStack(alignment: .leading, spacing: 4) {
                    Text(ask.question).font(.headline)
                    if !ask.source.isEmpty {
                        Text(ask.source).font(.subheadline).foregroundStyle(.secondary)
                    }
                }
                .accessibilityElement(children: .combine)
            }
            .overlay {
                if mac.asks.isEmpty {
                    ContentUnavailableView("答えを待っているものは無い", systemImage: "checkmark.circle")
                }
            }
            .refreshable { await mac.refresh() }
        } else if let t = mac.trouble {
            ScrollView {
                ContentUnavailableView(t.title, systemImage: "wifi.exclamationmark", description: Text(t.hint))
                    .containerRelativeFrame(.vertical)
            }
            .refreshable { await mac.refresh() }
        } else {
            ProgressView("読んでいる…").frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    /// いつの一覧か。つながらなくなっても一覧の位置が動かないように、いつも同じ高さで出しておく
    @ViewBuilder private var status: some View {
        if let at = mac.readAt {
            Button {
                showsTrouble = true
            } label: {
                Group {
                    if let t = mac.trouble {
                        Label("\(t.title)(\(at.formatted(date: .omitted, time: .shortened)) の一覧)", systemImage: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                    } else {
                        Label("つながっている", systemImage: "checkmark.circle").foregroundStyle(.secondary)
                    }
                }
                .font(.footnote)
                .lineLimit(1)
                .frame(maxWidth: .infinity, minHeight: 44)
            }
            .buttonStyle(.plain)
            .allowsHitTesting(mac.trouble != nil)
            .alert(mac.trouble?.title ?? "つながった", isPresented: $showsTrouble) {
            } message: {
                Text(mac.trouble?.hint ?? "")
            }
        }
    }
}
