import AVFoundation
import SwiftUI

/// アプリの中のカメラで、登録の QR を読む。登録の QR でないものを読んでも、閉じずにそう出す
struct ScanView: View {
    let found: (PairLink) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var other = false

    var body: some View {
        NavigationStack {
            Camera { text in
                if let l = PairLink(scanned: text) { found(l) } else { other = true }
            }
            .ignoresSafeArea()
            .overlay(alignment: .bottom) {
                Text(other ? "これは garenne の登録の QR ではない" : "Mac の画面に出ている QR を写す")
                    .padding()
                    .background(.regularMaterial, in: .capsule)
                    .padding(.bottom)
            }
            .navigationTitle("QR を読む")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("やめる") { dismiss() } } }
        }
    }
}

private struct Camera: UIViewControllerRepresentable {
    let read: (String) -> Void

    func makeUIViewController(context _: Context) -> CameraController { CameraController(read: read) }
    func updateUIViewController(_ c: CameraController, context _: Context) { c.read = read }
}

private final class CameraController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    var read: (String) -> Void
    private let session = AVCaptureSession()
    private lazy var preview = AVCaptureVideoPreviewLayer(session: session)
    private var last: String?
    /// 始めるのと止めるのは時間がかかるので、画面の外の1列でする
    private let queue = DispatchQueue(label: "garenne.camera")

    init(read: @escaping (String) -> Void) {
        self.read = read
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder _: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        preview.videoGravity = .resizeAspectFill
        view.layer.addSublayer(preview)
        let output = AVCaptureMetadataOutput()
        guard let camera = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: camera),
            session.canAddInput(input), session.canAddOutput(output)
        else { return }
        session.addInput(input)
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        preview.frame = view.bounds
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        nonisolated(unsafe) let s = session
        queue.async { s.startRunning() }
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        nonisolated(unsafe) let s = session
        queue.async { s.stopRunning() }
    }

    nonisolated func metadataOutput(
        _: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from _: AVCaptureConnection
    ) {
        let text = objects.lazy.compactMap { ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }.first
        // 知らせは main の列で受けている
        MainActor.assumeIsolated {
            // 写しているあいだ何度も来るので、同じものは1度だけ
            guard let text, text != last else { return }
            last = text
            read(text)
        }
    }
}
