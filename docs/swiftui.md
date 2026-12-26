# SwiftUI で引っかかったこと

macOS の SwiftUI で、調べても見つけにくかったこと。確かめた版と、効かなかったものも書く。

## 入力欄に、パスワードの自動入力の候補が重なる

確かめた環境:macOS 26.6.2、2026-12-27。

**症状:** ログインと関係のない `TextField` の下に、パスワードの自動入力の候補の窓が出て、下の画面が隠れる。窓のクラスは `SPRoundedWindow`(中身は `NSRemoteView`。SafariPlatformSupport が出している)。

**引き金:** 欄が2つ以上並ぶところで、キーを受けていた欄を `.disabled(true)` にしてから戻すこと。たとえば、送っているあいだだけフォームごと止め、断られて戻したとき。同じ手順で、止める形は 11 回中 10 回出て、止めない形は 6 回中 0 回だった。

**直し方:** 送っているあいだも、入力欄は `.disabled` にしない。書き込みだけを捨てる。止めたいもの(ボタンや選択肢)には、1つずつ `.disabled` を付ける。

```swift
// だめな形:フォームごと止める(入力欄も止まり、戻したときに候補の窓が出る)
VStack {
    TextField("題", text: $title)
    TextField("ひとこと", text: $note)
    Button("送る") { send() }
}
.disabled(sending)

// よい形:入力欄は止めず、書き込みだけを捨てる
VStack {
    LockableField("題", text: $title, locked: sending)
    LockableField("ひとこと", text: $note, locked: sending)
    Button("送る") { send() }.disabled(sending)
}

struct LockableField: View {
    let prompt: String
    @Binding var text: String
    let locked: Bool

    init(_ prompt: String, text: Binding<String>, locked: Bool) {
        self.prompt = prompt
        _text = text
        self.locked = locked
    }

    var body: some View {
        TextField(prompt, text: Binding(get: { text }, set: { if !locked { text = $0 } }), axis: .vertical)
            .textFieldStyle(.roundedBorder)
    }
}
```

**効かなかったもの:**

- `UserDefaults` に `NSAutoFillHeuristicControllerEnabled` を `false` で登録する
- `.textContentType` に空の型を渡す
- `.autocorrectionDisabled()`
- 下の `NSTextField` の `isAutomaticTextCompletionEnabled = false`
- 下の `NSTextField` の `contentType` を `nil` か `.oneTimeCode` にする

`TextEditor` に替えると出なくなるが、枠・案内の文・Tab での移動を自分で作ることになる。引き金を無くせば、`TextField` のままでよい。

**出ていないかを試しで見る:** 欄を止めて戻したあとに、次が偽であること。

```swift
NSApp.windows.contains { $0.isVisible && "\(type(of: $0))".contains("SPRounded") }
```

## 行数を限った選べる文を押すと、文だけが伸びてはみ出す

確かめた環境:同じ。

**症状:** `.textSelection(.enabled)` と `.lineLimit(6)` を付けた `Text` を押すと、行数の限りを無視して全部が描かれ、下のものに重なる(まわりの高さは 6 行のまま)。

**直し方:** 行数を限っているあいだは `.textSelection` を付けず、全部を出したときだけ付ける。限っているあいだは `.onTapGesture` で広げると、文の中のリンクはそのまま押せる。
