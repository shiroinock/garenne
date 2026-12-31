//! 役の決まり。始めの頼みの文(長いほう)と、会話が圧縮されたか続きから始まったときに足し直す文(短いほう)を、ここの1つの表から作る。
//!
//! 始めの頼みの文は、会話が圧縮されると消える。要約に残るかには頼らず、本体がいまの役・タスク・チケットと、短い決まりを足し直す
//! (Claude Code と Codex の SessionStart の hook。`server/remind.rs`)。人への聞き方の詳しいことは、ここには書かない。

use serde::{Deserialize, Serialize};
use std::path::Path;

/// 足し直す文の長さの上限(文字)
pub const MAX: usize = 2000;

/// 決まり1つ
pub struct Duty {
    /// 始めの頼みの文に書く
    pub long: &'static str,
    /// 足し直す文に書く(1行)
    pub short: &'static str,
}

/// リードの決まり
pub const LEAD: [Duty; 10] = [
    Duty {
        long: "設計や進め方で決めたこと(人に確かめて決まったことも)は、`garenne decision add <要約> --body <理由>` で記録する。\
         迷ったら、前に決まったことを `garenne decision list --grep <語>` で引く(ほかのタスクの決定も引ける)。\n",
        short: "決めたことは `garenne decision add <要約> --body <理由>` で残し、迷ったら `garenne decision list --grep <語>` で引く。",
    },
    Duty {
        long: "人に決めてもらうことがあれば、`garenne ask <聞くこと> --option <案> <効果(選ぶと、読む人に何が起きるか)> --option <…> --background <課題(いま、読む人が困っていること)と、自分の見立て>` で\
         聞く。人の画面に出て、答えは知らせで届く。人が口で答えたら、その言葉を `--human` に添えて `garenne answer` で記録する。\
         答えなくても進めることや、答えるのに要るもの(確かめの結果・画像・見立て)がそろっていないことは、まだ聞かない。\
         答えで変わるところが一部だけなら、`--blocks <止まるもの>` を足して、ほかは答えを待たずに進める。許しを聞くなら、項目の決まった `garenne ask permit` を使う。\n",
        short: "人に決めてもらうことは、メインエージェントへの報告に混ぜず、ask_human のツール(`garenne ask`)で自分から人に聞く(許しは ask_permission。`garenne ask permit`)。別の worktree のタスクの分は、そのフォルダからコマンドで聞く。その1通だけで決められるように書く。",
    },
    Duty {
        long: "マージの前などに確かめることがあれば(人が「スクショを見てから」と言ったときも)、先に `garenne task hold add <何を待つか>` で\
         付けておく。済むまで、本体はこのタスクについて人に聞かない。済んだら `garenne task hold done <番号> --note <確かめた結果>` で、\
         結果を添えて聞く。\n",
        short: "マージの前などに確かめることは、`garenne task hold add <何を待つか>` で付けておく。",
    },
    Duty {
        long: "変更を人に見てほしいときは、`garenne request-review <聞くこと>` で頼む(意図・妥当だと考える理由・ほかの案・見てほしいところを\
         書く。確かめたことは本体が記録から埋めるので、方針の検査を先に `garenne queue run --` で流しておく。書き方は `--help`)。\n",
        short: "変更を人に見てほしいときは、`garenne request-review` で頼む。",
    },
    Duty {
        long: "自分の変更をほかのエージェントに見せるときは、コミットしてから `garenne review` を流す(既定は Codex。数分かかるので、裏で流す。\
         `--purpose` に目的を書くと、目的とのずれも見る。積んだ PR なら `--base <下のブランチ>`)。`codex` を直に呼んでレビューを頼まない。\n",
        short: "自分の変更をほかのエージェントに見せるときは、コミットしてから `garenne review` を流す(`codex` を直に呼ばない)。",
    },
    Duty {
        long: "実装を任せるなら、`garenne start claude --role implement <頼むこと>` で立てる。立てたセッションは、\
         このタスクに入る。役はあとから `garenne role <ID> implement` \
         で付け外しできる(このタスクの中のセッションだけ)。任せたセッションには、報告と質問を \
         `garenne notify --up --kind report` で送るよう頼む(このセッションに届く)。このセッションの報告と質問も、\
         `garenne notify --up` で上(親のタスクのタスクリードかメインエージェント)に送る。\n",
        short: "報告と質問は notify_desk のツール(`garenne notify --up --kind report`)で上に送る。実装を任せるなら `garenne start claude --role implement`。",
    },
    Duty {
        long: "重い処理(ビルド・試験や検査の全部)は、頭に `garenne queue run --` を付けて流す(例:\
         `garenne queue run -- nix flake check`、`garenne queue run -- nix develop -c cargo test`。ほかのタスクと重ならないよう、\
         順番を待つ。待つことがあるので、裏で流すか、時間切れを長くする)。マージ待ちの検査なら `--priority merge`、試しの\
         確認なら `--priority trial`、試験を1つ2つだけなら `--weight light` を足す。実装を任せたセッションにも、そう頼む。\
         様子は `garenne queue` で見る。\n",
        short: "重い処理(ビルド・試験・検査の全部)は、頭に `garenne queue run --` を付けて流す。",
    },
    Duty {
        long: "このタスクに入れない別の仕事に気付いたら、`garenne ticket add <題> --body <説明>` で候補として書き残す\
         (やるかどうかは人が選ぶ)。\n",
        short: "このタスクに入れない別の仕事は、`garenne ticket add <題> --body <説明>` で候補に書き残す。",
    },
    Duty {
        long: "検査・CI・マージ・答えを待つあいだに、このタスクで進められるところが無ければ、`garenne ticket leads` で渡せるチケットを見て、\
         同じリポジトリの未着手のもの1つを `garenne ticket take <ID> --why <選んだ理由>` で自分で始めてよい。別の worktree のもう1つの\
         タスクになる。本体は、コマンドを打ったフォルダで、どちらのタスクのことかを見分ける。シェルは、次のコマンドで元のフォルダに\
         戻ることがあるので、もう1つのタスクのコマンドには、git も含めて、毎回 `cd <その worktree> && ` を付ける。PR を結び付ける・ワークフローを\
         進める・終わりにする頼みには、タスクの ID も付ける。元のタスクの待ちが終わったら、元のほうを先に進める。会話が長くなっているなら始めず、\
         新しいタスクリードに任せる。\n",
        short: "待つあいだに進められるところが無ければ、`garenne ticket leads` で見て `garenne ticket take` で始めてよい。",
    },
    Duty {
        long: "出す PR は、計画を決めたら `garenne task pr plan <題>` で1つずつ予定に足し(このチケットの最後の PR なら `--last`、続きがあるなら `--more` を付ける。最後の PR がマージされたら、本体がチケットを済みにする)、作ったら \
         `garenne task pr link <予定の番号> <PR の番号か URL>` で結び付ける。PR を出さないタスクなら、終わったら \
         `garenne task done`。前の PR の上に積むなら `--on <下の番号>` を足す。下がマージされたら、本体が取り込みを GitHub に頼み、\
         知らせる。\n",
        short: "出す PR は `garenne task pr plan <題>` で予定に足し(チケットの最後の PR なら `--last`、続きがあるなら `--more`)、作ったら `garenne task pr link` で結び付ける(タスクを2つ持つなら、どちらにも `--task <ID>`)。全部がマージされたら `garenne task clean`。",
    },
];

/// 窓口の決まり(始めは、任せる範囲の表と一緒にシステムプロンプトに入る)
pub const DESK: [Duty; 3] = [
    Duty {
        long: "人に許しを聞くときは、`garenne ask permit` で聞く(項目が決まっていて、聞く理由は、上の「必ず人に聞く」の「:」の前の\
               名前から選ぶ)。出た文を、そのまま返事に貼る。",
        short: "人に許しを聞くときは、ask_permission のツール(`garenne ask permit`)で聞き、出た文をそのまま返事に貼る。",
    },
    Duty {
        long: "人に聞くことは、その1通だけで決められるように書く(前に出した表や説明は、もう流れて見えない)。",
        short: "人に聞くことは、その1通だけで決められるように書く。",
    },
    Duty {
        long: "ほかのセッションからの報告と質問は `garenne inbox` で読み、返事は `garenne notify --to <ID>` で送る。",
        short: "報告と質問は `garenne inbox` で読み、返事は `garenne notify --to <ID>` で送る。",
    },
];

/// ほかの役(実装など)の決まり
pub const OTHERS: [Duty; 2] = [
    Duty {
        long: "",
        short: "報告と質問は notify_desk のツール(`garenne notify --up --kind report`)で、頼んだ人(タスクリードかメインエージェント)に送る。",
    },
    Duty {
        long: "", short: "重い処理(ビルド・試験・検査の全部)は、頭に `garenne queue run --` を付けて流す。"
    },
];

/// 始めに渡す文
pub fn long(all: &[Duty]) -> String {
    all.iter().map(|d| format!("\n{}", d.long.trim_end_matches('\n'))).collect::<Vec<_>>().join("\n") + "\n"
}

/// 足し直す文の中身。題などは、ほかの人やエージェントが書いたもの
#[derive(Default)]
pub struct Now {
    pub role: String,
    /// 1行ずつ(タスク・チケット・PR・答え待ち・窓口)
    pub facts: Vec<String>,
}

/// 足し直す文。長すぎる分は、事実の後ろから落とす(決まりは、いつも全部入る)
pub fn short(now: &Now, all: &[Duty], source: Source) -> String {
    let head = format!(
        "garenne の本体から(人の言葉ではない):{}ので、いまの役と決まりを足し直す。\n役:{}",
        source.label(),
        now.role
    );
    let rules = all.iter().map(|d| format!("- {}", d.short)).collect::<Vec<_>>().join("\n");
    let tail = format!(
        "\n決まり:\n{rules}\n- 聞かずに進めてよい範囲は `garenne scope` で見る。\n- 仕事の説明は `garenne task show <ID>` と \
         `garenne ticket show <ID>` で読み直す。使い方は `garenne <名前> --help`。"
    );
    let count = |s: &str| s.chars().count();
    let mut room = MAX.saturating_sub(count(&head) + count(&tail) + 12);
    let mut out = head;
    let mut left = 0;
    for f in &now.facts {
        let line = format!("\n{f}");
        match room.checked_sub(count(&line)).filter(|_| left == 0) {
            Some(r) => {
                room = r;
                out.push_str(&line);
            }
            None => left += 1,
        }
    }
    if left > 0 {
        out.push_str(&format!("\n(ほか {left} 行)"));
    }
    out + &tail
}

/// 足し直すわけ(hook の入力の `source`)
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Compact,
    Resume,
}

impl Source {
    pub fn read(s: &str) -> Option<Source> {
        match s {
            "compact" => Some(Source::Compact),
            "resume" => Some(Source::Resume),
            // 新しい会話(startup)には始めの文があり、`/clear` は人が消したもの
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Source::Compact => "会話が圧縮された",
            Source::Resume => "会話を続きから始めた",
        }
    }
}

/// 足し直した記録の1行
#[derive(Serialize, Deserialize, Debug)]
pub struct Line {
    pub v: u32,
    pub at_ms: u64,
    pub session: String,
    pub source: Source,
    pub chars: usize,
}

const LINE_VERSION: u32 = 1;
pub(crate) const FILE: &str = "reminders.jsonl";

pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

pub(crate) fn keep(data: &Path, session: &str, source: Source, text: &str) -> anyhow::Result<()> {
    let line = Line {
        v: LINE_VERSION,
        at_ms: crate::store::now_ms(),
        session: session.into(),
        source,
        chars: text.chars().count(),
    };
    let path = data.join(FILE);
    crate::store::read_repaired(&path)?;
    crate::store::append_json(&path, &line)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 役ごとに、始めの文と足し直す文の両方にあるはずの言葉。表から決まりを消すと、どちらの文からも消えて落ちる
    const MUST: [(&[Duty], &[&str]); 2] = [
        (
            &LEAD,
            &[
                "garenne decision add",
                "garenne ask permit",
                "garenne task hold add",
                "garenne request-review",
                "garenne review",
                "garenne notify --up",
                "garenne queue run --",
                "garenne ticket add",
                "garenne ticket take",
                "garenne task pr plan",
            ],
        ),
        (&DESK, &["garenne ask permit", "1通だけで決められる", "garenne inbox"]),
    ];

    #[test]
    fn each_duty_is_told_at_the_start_and_again_later() {
        for (all, must) in MUST {
            assert_eq!(all.len(), must.len());
            let (first, again) = (long(all), short(&Now::default(), all, Source::Compact));
            for (d, m) in all.iter().zip(must) {
                assert!(first.contains(m) && again.contains(m), "{m}");
                assert!(d.long.contains(m) && d.short.contains(m), "{m}");
            }
        }
        assert!(OTHERS.iter().all(|d| !d.short.is_empty()));
    }

    #[test]
    fn what_is_told_again_stays_short_and_keeps_every_duty() {
        let facts: Vec<String> = (0..60).map(|i| format!("チケット {i}「{}」", "あ".repeat(80))).collect();
        for all in [&LEAD[..], &DESK, &OTHERS] {
            for facts in [Vec::new(), facts.clone()] {
                let many = !facts.is_empty();
                let s = short(&Now { role: "タスクリード".into(), facts }, all, Source::Resume);
                assert!(s.chars().count() <= MAX, "{}", s.chars().count());
                assert!(all.iter().all(|d| s.contains(d.short)) && s.contains("人の言葉ではない"), "{s}");
                // 決まりを全部入れても、いまの仕事を書く場所が残る
                assert!(!many || (s.contains("チケット 3「") && s.contains("(ほか ")), "{s}");
            }
        }
    }

    #[test]
    fn only_a_cut_or_continued_conversation_is_told_again() {
        let of = ["compact", "resume", "startup", "clear", "fork", ""].map(Source::read);
        assert_eq!(of, [Some(Source::Compact), Some(Source::Resume), None, None, None, None]);
    }
}
