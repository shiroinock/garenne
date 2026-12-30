import CryptoKit
import LocalAuthentication
import SwiftUI

/// Mac のターミナルを選ぶ。はじめに、顔・指紋・パスコードで持ち主かを確かめる
struct RemoteView: View {
    let mac: Mac
    let remote: Remote

    var body: some View {
        Group {
            if !Remote.can(mac.registration) {
                ContentUnavailableView(
                    "登録し直すと使える", systemImage: "lock.slash",
                    description: Text("この iPhone は、操作の鍵を持たずに登録してある。登録を外し、Mac で古い登録を取り消してから、もう一度登録する。"))
            } else {
                switch remote.phase {
                case .off(let why): off(why)
                case .starting: ProgressView("確かめている…")
                case .on: list
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle("ターミナル")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func off(_ why: Trouble?) -> some View {
        ContentUnavailableView {
            Label(why?.title ?? "Mac のターミナルを操作する", systemImage: why == nil ? "terminal" : "exclamationmark.triangle")
        } description: {
            Text(why?.hint ?? "持ち主かを確かめてから、つなぐ。15 分触らないか、アプリを閉じると切れる。")
        } actions: {
            Button(why == nil ? "確かめてつなぐ" : "もう一度つなぐ") {
                if let r = mac.registration { remote.start(r) }
            }
            .buttonStyle(.borderedProminent)
        }
    }

    @ViewBuilder private var list: some View {
        if let all = remote.sessions {
            List(all, id: \.id) { s in
                NavigationLink(value: AsksView.Page.terminal(s.id, s.name)) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(s.name)
                        if let said = Self.said(s.state) { Text(said).font(.subheadline).foregroundStyle(.secondary) }
                    }
                }
            }
            .overlay { if all.isEmpty { ContentUnavailableView("開けるターミナルが無い", systemImage: "terminal") } }
            .refreshable { remote.list() }
        } else if let why = remote.refused {
            ContentUnavailableView {
                Label("一覧を読めなかった", systemImage: "exclamationmark.triangle")
            } description: {
                Text(why)
            } actions: {
                Button("もう一度読む") { remote.list() }.buttonStyle(.borderedProminent)
            }
        } else {
            ProgressView()
        }
    }

    private static func said(_ state: String?) -> String? {
        switch state {
        case "working": "作業中"
        case "idle": "手が空いている"
        case "blocked": "人を待っている"
        default: nil
        }
    }
}

/// 開いた1つのターミナル
struct TerminalPage: View {
    let remote: Remote
    let session: String
    let name: String
    /// 終わったか切れたかして、もう見るものが無い
    let leave: () -> Void
    /// 1度は開いた
    @State private var opened = false

    var body: some View {
        TerminalScreen(remote: remote, session: session)
            .safeAreaInset(edge: .top, spacing: 0) {
                if remote.screen?.mine == false {
                    Text("Mac の大きさで見ている。触ると、この iPhone の大きさになる").font(.footnote).padding(8)
                        .frame(maxWidth: .infinity).background(.bar)
                }
            }
            .overlay { if remote.opening != nil { ProgressView().tint(.white) } }
            .navigationTitle(name)
            .navigationBarTitleDisplayMode(.inline)
            .onChange(of: remote.screen) { if remote.screen != nil { opened = true } else { gone() } }
            .onChange(of: remote.opening) { gone() }
            .onChange(of: remote.phase) { if remote.phase != .on { leave() } }
            .alert("Mac に断られた", isPresented: .init(get: { remote.refused != nil }, set: { if !$0 { remote.refused = nil; gone() } })) {
            } message: {
                Text(remote.refused ?? "")
            }
    }

    /// 閉じたか、開けなかったなら、一覧に戻る(わけを出しているあいだは、読み終わるまで待つ)
    private func gone() {
        if remote.screen == nil, remote.opening == nil, remote.refused == nil, opened || remote.phase == .on { leave() }
    }
}

/// 顔・指紋・パスコードで確かめて、Secure Enclave の鍵で署名する
struct FaceHand: Hand {
    func unlock(_ seal: Data) async throws -> (@Sendable (Data) throws -> Data)? {
        guard let lock = Seal.lock() else { return nil }
        // 署名を1つしたら捨てるまで、ほかからは触らない
        nonisolated(unsafe) let c = LAContext()
        do {
            guard try await c.evaluateAccessControl(lock, operation: .useKeySign, localizedReason: "Mac のターミナルを操作する") else { return nil }
        } catch let e as LAError where [.userCancel, .appCancel, .systemCancel].contains(e.code) {
            return nil
        }
        let key = try SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: seal, authenticationContext: c)
        return { text in
            // 1回の確かめで、1つだけ署名する
            defer { c.invalidate() }
            return try key.signature(for: text).rawRepresentation
        }
    }
}
