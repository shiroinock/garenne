// garenne が足したもの(SwiftTerm には無い)。部品の中からしか触れないところを、アプリから使えるようにする。

#if os(iOS)
    extension TerminalView {
        /// 開発用に組み立てると、知らない制御の列を(届いた中身ごと)記録に書くので、切る
        public func quiet() { withTerminal { $0.silentLog = true } }
    }
#endif
