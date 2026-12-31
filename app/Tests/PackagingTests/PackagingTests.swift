import Foundation
import Packaging
import Testing

struct PackagingTests {
    /// `printf 'infoexe' | shasum -a 256` の頭 6 文字(scripts/app-swap.sh の key_of と同じ作り方)
    @Test func keyIsTheSameAsInTheScript() throws {
        let p = Process(), out = Pipe()
        p.executableURL = URL(fileURLWithPath: "/bin/sh")
        p.arguments = ["-c", "printf infoexe | shasum -a 256 | cut -c1-6"]
        p.standardOutput = out
        try p.run()
        let sum = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self).trimmingCharacters(in: .newlines)
        #expect(sum.count == 6)
        #expect(Packaging.key(build: "20261231.81122", infoPlist: Data("info".utf8), executable: Data("exe".utf8)) == "20261231.81122-\(sum)")
    }

    @Test(arguments: ["", "../x", "1.2 3", "１.２"]) func strangeBuildsHaveNoKey(_ build: String) {
        #expect(Packaging.key(build: build, infoPlist: Data(), executable: Data()) == nil)
    }

    @Test func dataFolderFollowsTheEnvironment() {
        #expect(Packaging.dataFolder(env: ["GARENNE_DATA_DIR": "/d", "XDG_DATA_HOME": "/x"], home: "/h") == "/d")
        #expect(Packaging.dataFolder(env: ["GARENNE_DATA_DIR": "", "XDG_DATA_HOME": "/x"], home: "/h") == "/x/garenne")
        #expect(Packaging.dataFolder(env: ["XDG_DATA_HOME": "~/.data"], home: "/h") == "/h/.local/share/garenne", "絶対でない場所は使わない")
        #expect(Packaging.dataFolder(env: ["GARENNE_DATA_DIR": "d"], home: "/h") == FileManager.default.currentDirectoryPath + "/d")
        #expect(Packaging.dataFolder(env: ["HOME": "/e"], home: "/h") == "/e/.local/share/garenne")
        #expect(Packaging.dataFolder(env: [:], home: "/h") == "/h/.local/share/garenne")
    }

    @Test func theFolderBesideTheAppComesFirst() {
        let app = URL(fileURLWithPath: "/a/Garenne.app")
        #expect(Packaging.cores(app: app, key: "1-ab", data: "/d").map(\.path) == ["/a/core", "/d/apps/1-ab/core"])
        #expect(Packaging.cores(app: app, key: nil, data: "/d").map(\.path) == ["/a/core"])
        #expect(Packaging.cores(app: URL(fileURLWithPath: "/a/.build/debug"), key: "1-ab", data: "/d").isEmpty)
    }

    /// 一時の場所に、偽のアプリと本体を置いて探す
    @Test func findsOnlyACoreOfTheSameBuild() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("packaging-\(UUID().uuidString)").resolvingSymlinksInPath()
        defer { try? FileManager.default.removeItem(at: root) }
        func write(_ path: String, _ data: Data) throws {
            let u = root.appendingPathComponent(path)
            try FileManager.default.createDirectory(at: u.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: u)
        }
        let info = try PropertyListSerialization.data(fromPropertyList: ["CFBundleVersion": "20261231.1", "CFBundleExecutable": "Garenne"], format: .xml, options: 0)
        try write("Applications/Garenne.app/Contents/Info.plist", info)
        try write("Applications/Garenne.app/Contents/MacOS/Garenne", Data("exe".utf8))
        let app = root.appendingPathComponent("Applications/Garenne.app"), env = ["GARENNE_DATA_DIR": root.appendingPathComponent("data").path]
        let found = { Packaging.core(app: app, env: env, home: "/nowhere")?.path }
        #expect(found() == nil)
        let key = try #require(Packaging.key(build: "20261231.1", infoPlist: info, executable: Data("exe".utf8)))
        try write("data/apps/\(key)/core/share/garenne/build", Data("20261230.9\n".utf8))
        #expect(found() == nil, "版の違う本体は使わない")
        try write("data/apps/\(key)/core/share/garenne/build", Data("20261231.1\n".utf8))
        #expect(found() == root.appendingPathComponent("data/apps/\(key)/core").path)
        try write("Applications/core/share/garenne/build", Data("20261231.1\n".utf8))
        #expect(found() == root.appendingPathComponent("Applications/core").path, "隣にあれば、そちら")
    }
}
