import GarenneLogic
import Testing

/// 前のバージョンの skill で動いているセッションの一覧
struct SkillRelaunchTests {
    private func row(old: Bool = true, _ activity: String?, subagents: Int = 0, relaunching: Bool = false) -> SkillRelaunch? {
        SkillRelaunch(id: "a", name: "タスクリード", old: old, activity: activity, subagents: subagents, relaunching: relaunching)
    }

    @Test func relaunchIsOfferedOnlyToIdleSessionsOnAnOlderVersion() {
        // いまのバージョンのものは、手が空いていても出ない
        #expect(row(old: false, "idle") == nil)
        #expect(row("idle")?.enabled == true)
        // 作業中・答えを待っている・分からないものは、出すが押せない
        for state in ["working", "blocked", "done", "error", nil] {
            #expect(row(state)?.enabled == false, "\(state ?? "nil")")
        }
        #expect(row("idle", subagents: 1)?.enabled == false)
    }

    @Test func aSessionBeingRelaunchedStaysListedUntilItIsDone() {
        let r = row(old: false, nil, relaunching: true)
        #expect(r?.enabled == false && r?.note == "起動し直している")
    }
}
