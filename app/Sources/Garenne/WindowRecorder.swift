#if DEBUG
import AppKit
import ScreenCaptureKit

/// 窓だけを、変わったコマごとに録る(試しの手順で、動きの途中を1コマずつ見るため)。録り終えてから PNG に書き出す
final class WindowRecorder: NSObject, SCStreamOutput, @unchecked Sendable {
    private let queue = DispatchQueue(label: "garenne.recorder")
    private var stream: SCStream?
    private var frames: [(at: CFTimeInterval, data: Data, width: Int, height: Int, row: Int)] = []

    @MainActor func start(_ window: NSWindow) async throws {
        let scale = window.backingScaleFactor, number = CGWindowID(window.windowNumber), size = window.frame.size
        let all = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        guard let w = all.windows.first(where: { $0.windowID == number }) else { throw CocoaError(.featureUnsupported) }
        let c = SCStreamConfiguration()
        (c.width, c.height) = (Int(size.width * scale), Int(size.height * scale))
        c.pixelFormat = kCVPixelFormatType_32BGRA
        c.showsCursor = false
        c.ignoreShadowsSingleWindow = true
        c.minimumFrameInterval = CMTime(value: 1, timescale: 120)
        c.queueDepth = 8
        let s = SCStream(filter: SCContentFilter(desktopIndependentWindow: w), configuration: c, delegate: nil)
        try s.addStreamOutput(self, type: .screen, sampleHandlerQueue: queue)
        try await s.startCapture()
        stream = s
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer b: CMSampleBuffer, of type: SCStreamOutputType) {
        // 変わっていないコマは、絵を持たない
        guard let info = (CMSampleBufferGetSampleAttachmentsArray(b, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]])?.first,
              info[.status] as? Int == SCFrameStatus.complete.rawValue, let p = b.imageBuffer else { return }
        // 画面に出た時刻(CACurrentMediaTime と同じ時計)
        let at = (info[.displayTime] as? UInt64).map { CMClockMakeHostTimeFromSystemUnits($0).seconds } ?? b.presentationTimeStamp.seconds
        CVPixelBufferLockBaseAddress(p, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(p, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddress(p) else { return }
        let (row, height) = (CVPixelBufferGetBytesPerRow(p), CVPixelBufferGetHeight(p))
        frames.append((at, Data(bytes: base, count: row * height), CVPixelBufferGetWidth(p), height, row))
    }

    /// 1コマの、`area` の中の平均の明るさと、最後のコマとの平均の差(0〜255)
    struct Look {
        let ms: Int
        let light: Double
        let diff: Double
    }

    /// 止めて、`<dir>/<コマの番号>_<zero からのミリ秒>.png` に書く。`area` はピクセル
    func stop(into dir: String, zero: CFTimeInterval, area: CGRect) async -> [Look] {
        try? await stream?.stopCapture()
        let got = queue.sync { frames }
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        let info = CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
        for (i, f) in got.enumerated() {
            guard let d = CGDataProvider(data: f.data as CFData),
                  let image = CGImage(width: f.width, height: f.height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: f.row,
                                      space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGBitmapInfo(rawValue: info), provider: d,
                                      decode: nil, shouldInterpolate: false, intent: .defaultIntent) else { continue }
            let name = String(format: "%03d_%05d", i, Int(((f.at - zero) * 1000).rounded()))
            let out = CGImageDestinationCreateWithURL(URL(fileURLWithPath: "\(dir)/\(name).png") as CFURL, "public.png" as CFString, 1, nil)
            out.map { CGImageDestinationAddImage($0, image, nil); CGImageDestinationFinalize($0) }
        }
        guard let last = got.last else { return [] }
        // 試しはデバッグのビルドで流すので、間を空けて見る。字の升の幅が間の倍数だと、いつも字の同じところを拾うので、行ごとにずらす
        let points = stride(from: Int(area.minY), to: min(Int(area.maxY), last.height), by: 3).flatMap { y in
            stride(from: Int(area.minX) + y % 7, to: min(Int(area.maxX), last.width), by: 7).map { x in y * last.row + x * 4 }
        }
        func values(_ d: Data) -> [Int] {
            d.withUnsafeBytes { (b: UnsafeRawBufferPointer) in
                points.flatMap { (i: Int) -> [Int] in [Int(b[i]), Int(b[i + 1]), Int(b[i + 2])] }
            }
        }
        let end = values(last.data)
        return got.map { f in
            let v = values(f.data), n = Double(max(v.count, 1))
            return Look(ms: Int((f.at - zero) * 1000), light: Double(v.reduce(0, +)) / n, diff: Double(zip(v, end).reduce(0) { $0 + abs($1.0 - $1.1) }) / n)
        }
    }
}
#endif
