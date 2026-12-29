import AVFoundation
import SwiftUI

/// 登録:Mac の画面に出た QR を読むか、アドレスと番号を打つ。どちらも、つなぐ先を見せて、人が確かめてから番号を送る
struct PairView: View {
    let mac: Mac
    @State private var at = ""
    @State private var code = ""
    @State private var link: PairLink?
    @State private var scanning = false
    /// カメラで読んだもの(カメラのシートが閉じてから、確かめる画面を出す)
    @State private var scanned: PairLink?
    @State private var noCamera = false

    var body: some View {
        NavigationStack {
            Form {
                if let why = mac.parted {
                    Section { Label(why, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange) }
                }
                Section {
                    Button("QR を読む", systemImage: "qrcode.viewfinder") { Task { await scan() } }
                } footer: {
                    Text("Mac の garenne で、メニューの「セッション」→「スマホにつなぐ…」を開き、「端末を登録する」を押すと、QR と番号が出る。")
                }
                Section {
                    TextField("アドレス(100.…)", text: $at).keyboardType(.numbersAndPunctuation)
                    TextField("番号(8字)", text: $code).textInputAutocapitalization(.characters)
                    Button("次へ") { link = typed }.disabled(typed == nil)
                } header: {
                    Text("QR を読めないとき")
                } footer: {
                    Text("アドレスは、Tailscale の中のもの(100.64〜100.127 で始まる)だけを使える。")
                }
                .autocorrectionDisabled()
            }
            .navigationTitle("Mac を登録")
        }
        .sheet(isPresented: $scanning) {
            link = scanned
            scanned = nil
        } content: {
            ScanView { got in
                scanned = got
                scanning = false
            }
            .veiled()
        }
        .sheet(item: $link) { ConfirmView(mac: mac, link: $0).veiled() }
        .alert("カメラを使えない", isPresented: $noCamera) {
            Button("設定を開く") {
                if let u = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(u) }
            }
            Button("閉じる", role: .cancel) {}
        } message: {
            Text("設定でカメラを許すか、下の欄にアドレスと番号を打つ。")
        }
        #if DEBUG && targetEnvironment(simulator)
        // シミュレーターにはカメラが無いので、読んだ QR の中身を環境変数で渡せるようにする
        .task {
            if let s = ProcessInfo.processInfo.environment["GARENNE_TRIAL_QR"] { link = PairLink(scanned: s) }
            // 登録が取り消されて戻ってきたときに、同じものを読み直さない
            unsetenv("GARENNE_TRIAL_QR")
        }
        #endif
    }

    private var typed: PairLink? {
        Address(at.trimmingCharacters(in: .whitespaces)).flatMap { PairLink(at: $0, code: code) }
    }

    private func scan() async {
        guard AVCaptureDevice.default(for: .video) != nil, await AVCaptureDevice.requestAccess(for: .video) else {
            noCamera = true
            return
        }
        scanning = true
    }
}

/// つなぐ先を見せて、確かめてもらう
private struct ConfirmView: View {
    let mac: Mac
    let link: PairLink
    @Environment(\.dismiss) private var dismiss
    @State private var busy = false
    @State private var trouble: String?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    LabeledContent("つなぐ先", value: link.at.text)
                    LabeledContent("番号", value: link.code.prefix(4) + " " + link.code.suffix(4))
                } footer: {
                    Text("Mac の画面に出ているアドレスと番号に、同じものがあるかを確かめる。違っていたら、登録しない。")
                }
                Section {
                    Button(busy ? "登録している…" : "この Mac を登録する") { Task { await pair() } }.disabled(busy)
                } footer: {
                    if let trouble { Text(trouble).foregroundStyle(.red) }
                }
            }
            .navigationTitle("この Mac でよいか")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("やめる") { dismiss() }.disabled(busy) } }
        }
        .interactiveDismissDisabled(busy)
        #if DEBUG && targetEnvironment(simulator)
        .task { if ProcessInfo.processInfo.environment["GARENNE_TRIAL_GO"] == "1" { await pair() } }
        #endif
    }

    private func pair() async {
        busy = true
        defer { busy = false }
        do {
            try await mac.pair(link)
            dismiss()
        } catch let t as Trouble {
            if case .refused(let why) = t { trouble = why } else { trouble = "\(t.title)。\(t.hint)" }
        } catch {
            trouble = error.localizedDescription
        }
    }
}
