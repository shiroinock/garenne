import AppKit
import SwiftUI

// 1つのタスクの中身(PR・工程の結果・決めたこと・報告)を、本体から読む。看板の詳細(KanbanDetail.swift)で見せる。ファイルや画像は、
// 横のペインのビューワーで開く。

extension PrState {
    var label: String {
        switch self {
        case .notCreated: "まだ出していない"
        case .open: "開いている"
        case .merged: "マージ済み"
        case .closed: "マージせずに閉じた"
        case .superseded: "ほかの PR に置き換えた"
        case .cancelled: "取りやめた"
        }
    }

    var look: (symbol: String, color: Color) {
        switch self {
        case .notCreated: ("circle.dotted", .secondary)
        case .open: ("arrow.triangle.pull", .green)
        case .merged: ("arrow.triangle.merge", .purple)
        case .closed: ("xmark.circle", .red)
        case .superseded, .cancelled: ("minus.circle", .secondary)
        }
    }
}

extension RunResult {
    var look: (label: String, symbol: String, color: Color) {
        switch self {
        case .passed: ("通った", "checkmark.circle.fill", .green)
        case .failed: ("落ちた", "xmark.circle.fill", .red)
        case .interrupted: ("途中で止まった", "stop.circle", .secondary)
        case .void: ("結果が決まらなかった", "questionmark.circle", .orange)
        case .skipped: ("飛ばした", "arrow.right.circle", .secondary)
        case .waived: ("通っていないが、人が進めると決めた", "hand.raised.circle", .orange)
        }
    }
}

extension Outcome {
    var look: (label: String, color: Color) {
        switch self {
        case .passed: ("通った", .green)
        case .failed: ("落ちた", .red)
        case .noticed: ("気付いたこと", .secondary)
        case .unverified: ("確かめられなかった", .orange)
        }
    }
}

/// 工程の証拠と出力
enum Shot: Hashable {
    /// 証拠(成果物の置き場の名前と、証拠の名前)
    case evidence(String, String)
    /// 出力
    case output(String)

    private static let kinds: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "heic", "tiff", "mov", "mp4", "m4v"]
    static func isMedia(_ name: String) -> Bool { kinds.contains((name as NSString).pathExtension.lowercased()) }
}

@MainActor
final class TaskPageState: ObservableObject {
    static let shared = TaskPageState()

    /// 見ているタスク
    @Published private(set) var id: String?
    @Published private(set) var page: TaskPage?
    @Published private(set) var loadError: String?

    private var ask: ((ScreenRequestOp, TimeInterval) async throws -> Reply)?
    private(set) var watching = false
    private var loading = false
    private var stale = false

    /// 本体から一覧が届いた。見ていれば読み直す
    func sync(ask: @escaping (ScreenRequestOp, TimeInterval) async throws -> Reply) {
        self.ask = ask
        if watching { load() }
    }

    /// そのタスクを見る(見終えたら nil。読んだ中身は、次に同じものを見るときのために残す)
    func watch(_ task: String?) {
        watching = task != nil
        guard let task else { return }
        if id != task { (id, page, loadError) = (task, nil, nil) }
        load()
    }

    private func load() {
        guard let ask, let id else { return }
        guard !loading else { return stale = true }
        (loading, stale) = (true, false)
        let began = Date()
        Task {
            var got: TaskPage?, failed: String?
            do {
                got = try await ask(.task(ScreenRequestTask(task: id)), 10).task
            } catch {
                failed = error.localizedDescription
            }
            if self.id == id {
                if failed == nil {
                    if page == nil {
                        ViewerLog.write("loaded", to: "task.jsonl", began: began, ["task": id, "prs": got?.prs.count ?? 0, "runs": got?.runs.count ?? 0,
                                                                                  "decisions": got?.decisions.count ?? 0, "reports": got?.reports.count ?? 0])
                    }
                    // 変わっていなければ、描き直さない
                    if page != got { page = got }
                }
                if loadError != failed { loadError = failed }
                // 静かなあいだは一覧も届かないので、自分で読み直す
                if failed != nil { stale = true }
            } else {
                stale = true
            }
            // 続けて変わるあいだは、間を空ける(別の仕事に替わったときは、待たない)
            if self.id == id { try? await Task.sleep(for: .seconds(failed == nil ? 1 : 2)) }
            loading = false
            if watching, stale { load() }
        }
    }

    /// 開けるファイルの場所(工程の証拠と出力は、本体に名前の付いた写しを置いてもらう)
    func path(_ s: Shot) async throws -> String? {
        switch s {
        case .evidence(let blob, let name): return try await copy(blob, name)
        case .output(let blob): return try await copy(blob, nil)
        }
    }

    private func copy(_ blob: String, _ name: String?) async throws -> String? {
        guard let ask, let id else { return nil }
        return try await ask(.taskFile(ScreenRequestTaskFile(blob: blob, name: name, task: id)), 30).path
    }

    /// 横のペインのビューワーで開く
    func open(_ s: Shot, kind: String) {
        Task {
            do {
                guard let p = try await path(s) else { return }
                ViewerLog.write("file", to: "task.jsonl", ["task": id ?? "", "kind": kind])
                SidebarState.shared.yield()
                Workspace.shared.openLink(p, in: (p as NSString).deletingLastPathComponent)
            } catch {
                SessionsModel.shared.error = "ファイルを開けない: \(error.localizedDescription)"
            }
        }
    }
}
