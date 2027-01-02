# tests/core のテストの仕分け

tk-9x4arr の第 1 段階。[比較元 d32be9ad](https://github.com/shiroinock/garenne/tree/d32be9ad/crates/garenne/tests/core) の有効なテストを関数ごとに数えた。合計 261 件。今回は資料だけを変更した。

| 区分 | 件数 | 判断の基準 |
|---|---:|---|
| a 切り出せる | 1 | 入力と期待値を用意すれば、サーバーを起動せずに全項目を確認できる。 |
| b 残す | 187 | プロセス、通信、記録、権限などの動作を確認する。すでに起動なしで実ファイルを検査するものもここに含めた。 |
| c 混ざっている | 73 | 判断を分け、同じ経路を通る代表例を 1〜2 件残す候補。下の表では「分ける判断／実際に動かして確認すること」の順に書いた。 |

最初の候補は [inbox.rs](#inboxrs) の本文表示。[`print_notices`](../../crates/garenne/src/inbox_cmd.rs#L145) に渡す通知を直接作れば、エスケープ文字が表示用の文字列に変わること、本文に見出しと同じ行があっても引用記号が付き、見出しが一つだけになることを確かめられる。未読を一度だけ返す動作は別のテストで確認している。

混ざっているものは、同じ判断を何通りも試す箇所から分けたい。たとえば [routines.rs](#routinesrs) では使用量の履歴と時刻から余りを計算し、実際にチケットを発行する経路を残す。すでに [マージ許可の取消](../../crates/garenne/src/recall.rs) では場合分けを分離し、[flows.rs](../../crates/garenne/tests/core/flows.rs#L1913) で質問への回答とチケット操作から取消までを確認している。分けた後の連携を確認するこのテストは b とした。

## 所要時間

比較元の [CI](https://github.com/shiroinock/garenne/actions/runs/52998004624) で `Running tests/core/main.rs` に続くテスト結果を読んだ。各環境 1 回の実測で、ビルドや他のテストの時間は含まない。

| 環境とログ | 成功 | 所要時間 |
|---|---:|---:|
| [aarch64-darwin](https://github.com/shiroinock/garenne/actions/runs/52998004624/job/164096822452) | 261 件 | 338.50 秒 |
| [x86_64-linux](https://github.com/shiroinock/garenne/actions/runs/52998004624/job/164096823032) | 259 件 | 118.14 秒 |
| [aarch64-linux](https://github.com/shiroinock/garenne/actions/runs/52998004624/job/164096823038) | 259 件 | 123.19 秒 |

[queue.rs](#queuers) の短時間の処理と [windows.rs](#windowsrs) の xcrun の 2 件は macOS 限定。並列実行を含む全体の時間なので、件数の比率から短縮時間は見積もれない。1 件の中で複数回起動する場合もあり、件数と起動回数は一致しない。

## 過去の不具合と、今後も検出したい条件

- 使用量の不具合を [c8e0aef7](https://github.com/shiroinock/garenne/commit/c8e0aef7) で修正した。問合せ中に時計が進むと、新しい使用量を古い時刻で保存していた。[routines.rs](#routinesrs) では再問合せの結果に加え、時刻が飛んだ区間に古い記録がないことも確認する。
- 定期実行の通知の不具合を [0116c2b0](https://github.com/shiroinock/garenne/commit/0116c2b0) で修正した。同じフォルダで origin を変更しても、前のリポジトリの実行番号と比較していた。[runs.rs](#runsrs) では変更前に 5 回目まで確認済みでも、変更後の最新が 4 回目で失敗なら、その失敗を一度通知することを確認する。

## ファイルごとの内訳

### ask_stop.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`only_the_desk_is_made_to_ask_in_the_fixed_form`](../../crates/garenne/tests/core/ask_stop.rs#L37) | Stop フックが役ごとに質問を差し戻すか、旧 CLI でも終了できるか |

### asks.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`a_dash_reads_the_text_from_standard_input`](../../crates/garenne/tests/core/asks.rs#L7) | 標準入力から質問や説明を読み、空入力や引数の併用を断る |
| b | [`an_agent_asks_a_human_and_gets_the_answer`](../../crates/garenne/tests/core/asks.rs#L49) | 質問を届けて人の回答を元のセッションへ返す |
| b | [`a_question_goes_away_with_its_agent_and_holds_back_the_cleanup`](../../crates/garenne/tests/core/asks.rs#L151) | エージェント終了と古いソケットが残る場合の片付け |
| b | [`the_desk_hears_a_human_answer_to_someone_else_without_being_woken`](../../crates/garenne/tests/core/asks.rs#L208) | 回答の転送先、重複配信と不要な起動の有無 |
| c | [`a_question_says_what_it_holds_up`](../../crates/garenne/tests/core/asks.rs#L265) | 質問で止まる作業の指定と省略時の値／CLI から質問一覧への反映 |
| c | [`the_header_names_the_ticket_the_question_is_about`](../../crates/garenne/tests/core/asks.rs#L293) | 見出しに載せるチケットの選択／複数件を渡したタスクからの参照 |

### auth.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`refuses_other_credentials_and_tells_the_desk`](../../crates/garenne/tests/core/auth.rs#L12) | 認証方法の拒否、起動の抑止とメインエージェントへの通知 |
| b | [`asks_in_the_folder_and_environment_of_the_child`](../../crates/garenne/tests/core/auth.rs#L83) | 子プロセスの作業場所と環境で認証を確認する |
| b | [`a_refused_lead_closes_the_task`](../../crates/garenne/tests/core/auth.rs#L105) | 認証で起動できなかったタスクの終了処理 |
| b | [`a_stuck_git_does_not_hold_the_start`](../../crates/garenne/tests/core/auth.rs#L116) | Git が返らない場合の時間制限と起動拒否 |

### board.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`the_human_handles_tickets_on_the_screen`](../../crates/garenne/tests/core/board.rs#L26) | 画面と CLI からの操作を記録で区別する |
| b | [`a_routine_is_turned_on_after_its_content_is_shown`](../../crates/garenne/tests/core/board.rs#L68) | 画面で確認した設定と実際に有効にした設定の一致 |
| b | [`tickets_are_listed_even_if_the_routines_folder_is_unreadable`](../../crates/garenne/tests/core/board.rs#L115) | 設定を読めない間も一覧を返し、復旧後に再読込する |
| c | [`turning_a_slide_marks_only_that_slide`](../../crates/garenne/tests/core/board.rs#L143) | スライドごとの既読キーと件数／画面から既読にして戻す操作 |

### cloud.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`a_broken_setting_does_not_drop_the_notice_of_local_tickets`](../../crates/garenne/tests/core/cloud.rs#L112) | クラウド設定の読込失敗時もローカルの通知が届く |
| b | [`the_cloud_settings_live_in_a_file_the_previous_core_does_not_read`](../../crates/garenne/tests/core/cloud.rs#L126) | 設定ファイルの配置と削除後の既定値への復帰 |
| b | [`the_prompt_is_refused_when_the_origin_is_no_longer_public`](../../crates/garenne/tests/core/cloud.rs#L140) | 依頼文を出す直前に origin の公開状態を再確認する |
| b | [`sent_is_refused_when_the_origin_is_no_longer_public`](../../crates/garenne/tests/core/cloud.rs#L165) | 送信済みの登録時にも公開状態を再確認する |
| b | [`nothing_goes_out_while_github_cannot_be_asked`](../../crates/garenne/tests/core/cloud.rs#L182) | GitHub に接続できない間の送信抑止と本文の保護 |
| b | [`the_prompt_needs_the_human_word_when_the_table_says_ask`](../../crates/garenne/tests/core/cloud.rs#L196) | 人の明示的な依頼が必要な場合の権限チェック |
| c | [`a_lowered_limit_stops_what_is_already_waiting_to_go`](../../crates/garenne/tests/core/cloud.rs#L216) | 上限から待ち順の何件目まで許すか／設定変更後の待ち行列の更新 |
| c | [`what_was_taken_back_stays_here_after_it_is_cancelled_and_picked_again`](../../crates/garenne/tests/core/cloud.rs#L239) | 取消と再選択後の実行先／チケット操作をまたぐ記録 |
| b | [`the_desk_hears_when_the_core_gives_a_ticket_back`](../../crates/garenne/tests/core/cloud.rs#L254) | 非公開への変更を再検出して取下げを配信する |
| c | [`a_late_ticket_is_told_again_only_once`](../../crates/garenne/tests/core/cloud.rs#L273) | 追加分だけを選ぶ条件／遅れて届いたチケットの通知回数 |
| b | [`a_crash_after_telling_the_desk_does_not_tell_it_twice`](../../crates/garenne/tests/core/cloud.rs#L287) | 配信直後に落ちても同じ通知を再送しない |
| b | [`an_older_core_that_drops_where_it_can_be_done_is_told`](../../crates/garenne/tests/core/cloud.rs#L312) | 旧サーバーが指定欄を無視したときの CLI の検出 |
| c | [`a_finished_ticket_is_told_to_be_finished_before_anything_about_the_cloud`](../../crates/garenne/tests/core/cloud.rs#L339) | 完了済みエラーの優先順位／5 通りの操作で誤った案内が出ないこと |
| b | [`a_ticket_is_not_sent_for_another_repository_at_the_same_path`](../../crates/garenne/tests/core/cloud.rs#L378) | 同じ作業場所で origin が変わった場合の再確認 |
| b | [`a_rewritten_remote_that_is_not_github_is_not_sent`](../../crates/garenne/tests/core/cloud.rs#L406) | Git の URL 書換え後の実際の送信先を確認する |
| b | [`a_sent_ticket_gives_no_second_request`](../../crates/garenne/tests/core/cloud.rs#L423) | 送信済みの依頼文の再発行を防ぐ |
| b | [`a_second_session_does_not_replace_the_first`](../../crates/garenne/tests/core/cloud.rs#L440) | 別セッションによる登録の上書きを防ぐ |
| b | [`a_withdrawal_is_told_after_a_restart`](../../crates/garenne/tests/core/cloud.rs#L455) | 再起動をまたいで取下げを一度だけ通知する |
| b | [`a_withdrawal_is_told_when_the_last_notice_is_unread`](../../crates/garenne/tests/core/cloud.rs#L482) | 前の通知が未読の間と読んだ後の配信順 |
| c | [`a_repository_recreated_under_the_same_name_is_not_the_same`](../../crates/garenne/tests/core/cloud.rs#L498) | 番号による改名と再作成の区別／GitHub からの再取得 |
| b | [`an_inherited_git_dir_does_not_change_the_repository`](../../crates/garenne/tests/core/cloud.rs#L520) | 継承した GIT_DIR による参照先の変更を防ぐ |
| b | [`a_ticket_whose_request_was_handed_out_is_not_given_locally`](../../crates/garenne/tests/core/cloud.rs#L534) | 依頼文を渡した後のローカルでの二重着手を防ぐ |
| b | [`a_failed_check_does_not_lose_the_session`](../../crates/garenne/tests/core/cloud.rs#L566) | 再確認に失敗しても登録した番号とブランチを保持する |
| c | [`a_second_request_needs_again`](../../crates/garenne/tests/core/cloud.rs#L580) | 再発行を許す条件／再発行指定と実際の本文出力 |
| c | [`back_names_the_session_the_core_let_go`](../../crates/garenne/tests/core/cloud.rs#L596) | 取下げ時に案内するセッション番号／遅れて来た登録への応答 |
| c | [`the_older_core_still_reads_what_was_told`](../../crates/garenne/tests/core/cloud.rs#L635) | 旧形式で読める通知理由／配信後に書かれた記録の読込 |

### codex.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`codex_session_gets_queued_nudges`](../../crates/garenne/tests/core/codex.rs#L8) | Codex のキュー呼出しと失敗後の再試行 |
| b | [`codex_hook_outside_garenne_does_nothing`](../../crates/garenne/tests/core/codex.rs#L70) | 環境や入力が欠けたフックの終了コードと標準エラー |
| b | [`core_starts_codex_with_hook_and_session_id`](../../crates/garenne/tests/core/codex.rs#L82) | Codex の起動引数、フックとセッション ID |
| b | [`codex_desk_gets_summary_in_hook_instead_of_queue`](../../crates/garenne/tests/core/codex.rs#L107) | 役が変わる前後のフックとキューの配信経路 |
| b | [`a_session_is_not_running_before_its_first_prompt`](../../crates/garenne/tests/core/codex.rs#L177) | 最初の入力と再起動をまたぐセッション状態 |
| c | [`a_notice_to_a_session_that_has_not_begun_says_so`](../../crates/garenne/tests/core/codex.rs#L208) | 開始前と終了後の案内文／送信時点の実際の状態 |
| c | [`a_request_reviewed_by_codex_itself_is_not_waiting`](../../crates/garenne/tests/core/codex.rs#L270) | 自動審査と並行する人の回答待ちの区別／フックの到着順 |
| c | [`a_request_a_person_reviews_is_waiting`](../../crates/garenne/tests/core/codex.rs#L277) | 人の審査に出す種類と表示文／フックから質問への登録 |
| b | [`an_untrusted_folder_is_asked_before_starting_codex`](../../crates/garenne/tests/core/codex.rs#L321) | Git の作業場所ごとの信頼確認と起動順 |
| b | [`a_free_text_answer_does_not_block_the_trust_question_forever`](../../crates/garenne/tests/core/codex.rs#L370) | 自由記述で答えた後に起動待ちが解消する |
| b | [`the_core_never_writes_the_codex_trust`](../../crates/garenne/tests/core/codex.rs#L397) | Codex の設定ファイルに書き込まない |

### disk.rs

| 区分 | テスト | 理由 |
|---|---|---|
| c | [`a_low_disk_holds_only_new_heavy_work`](../../crates/garenne/tests/core/disk.rs#L77) | 空き容量と処理の重さによる保留条件／実際の待ち時間と再開 |
| b | [`light_work_goes_on_while_nested_heavy_work_is_held`](../../crates/garenne/tests/core/disk.rs#L115) | 入れ子の重い処理が待つ間も軽い処理を実行できる |
| b | [`the_end_of_a_step_keeps_what_a_running_test_may_still_start`](../../crates/garenne/tests/core/disk.rs#L139) | 実行中のテストが後で使うファイルを削除しない |
| b | [`a_low_disk_tells_the_desk_once_and_empties_nothing`](../../crates/garenne/tests/core/disk.rs#L187) | 容量不足の通知回数と作業中のファイルの保護 |
| b | [`a_project_a_person_put_in_an_old_slot_is_kept`](../../crates/garenne/tests/core/disk.rs#L232) | 古い作業場所に置いた別のプロジェクトを保護する |

### doctor.rs

| 区分 | テスト | 理由 |
|---|---|---|
| c | [`the_doctor_finds_broken_records_leftover_processes_and_idle_slots`](../../crates/garenne/tests/core/doctor.rs#L68) | 診断結果の分類／破損記録、リンク、プロセスの実査 |

### far.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`what_is_here_now_runs_there_and_looks_the_same`](../../crates/garenne/tests/core/far.rs#L99) | 転送した作業内容、入出力、終了コードとシグナル |
| b | [`a_cut_link_is_read_on_from_where_it_was`](../../crates/garenne/tests/core/far.rs#L146) | 切断後の再接続と長い出力の続きの読込 |
| b | [`what_is_not_known_is_never_taken_as_passed`](../../crates/garenne/tests/core/far.rs#L165) | 実行結果が不明なときに成功を返さない |
| b | [`keys_and_huge_files_are_not_sent`](../../crates/garenne/tests/core/far.rs#L210) | 転送禁止ファイルがあるときにジョブを作らない |
| b | [`stopping_here_stops_it_there`](../../crates/garenne/tests/core/far.rs#L242) | 送信側での停止と切断が実行先に与える影響 |
| b | [`the_door_takes_only_what_it_should`](../../crates/garenne/tests/core/far.rs#L274) | 受信側が不正な要求や不完全な転送を拒否する |
| c | [`the_queue_sends_what_cannot_run_here`](../../crates/garenne/tests/core/far.rs#L313) | 実行先の選択条件／接続失敗時の枠の解放と再確認 |

### flows.rs

| 区分 | テスト | 理由 |
|---|---|---|
| c | [`a_workflow_goes_back_on_failure_asks_at_the_limit_and_finishes`](../../crates/garenne/tests/core/flows.rs#L55) | 失敗回数から戻り先と質問時点を決定／スクリプト再実行と完了 |
| b | [`a_script_step_is_run_again_after_the_core_dies_and_stops_when_told`](../../crates/garenne/tests/core/flows.rs#L204) | サーバー停止後の再実行と子プロセスの停止 |
| b | [`an_answer_on_the_screen_waits_for_someone_to_tell`](../../crates/garenne/tests/core/flows.rs#L276) | 画面で答えた後に配信先が現れるまで待つ |
| b | [`a_step_that_changes_the_worktree_or_never_ends_does_not_pass`](../../crates/garenne/tests/core/flows.rs#L348) | 作業ツリーの変更検出と時間切れによる停止 |
| b | [`children_left_after_both_the_core_and_the_supervisor_die_are_reported`](../../crates/garenne/tests/core/flows.rs#L417) | 監督プロセスも落ちた後の子の検出と通知 |
| b | [`a_step_does_not_start_the_core_that_runs_it`](../../crates/garenne/tests/core/flows.rs#L455) | 実行中の段からサーバーを起動させない |
| c | [`an_agent_step_tells_what_the_profile_picks`](../../crates/garenne/tests/core/flows.rs#L475) | プロファイルに応じた案内文／役が交代した後の再配信 |
| c | [`a_review_waits_for_judgements_and_a_human_can_go_on_at_the_limit`](../../crates/garenne/tests/core/flows.rs#L571) | 指摘の重さと上限から次の段を決定／人による続行 |
| b | [`a_review_is_run_again_after_the_core_dies_and_asks_when_it_cannot_run`](../../crates/garenne/tests/core/flows.rs#L670) | 再起動後のレビュー再実行と実行失敗時の質問 |
| c | [`the_last_review_goes_to_the_other_agent_when_it_has_not_seen_the_fix`](../../crates/garenne/tests/core/flows.rs#L757) | 修正をまだ見ていないエージェントの選択／実際のレビュー起動 |
| b | [`a_change_is_verified_with_evidence_before_it_goes_on`](../../crates/garenne/tests/core/flows.rs#L838) | 証拠ファイルを受け取ってから次へ進む |
| b | [`the_screen_shows_what_a_task_was_asked_and_did`](../../crates/garenne/tests/core/flows.rs#L971) | 画面からの履歴取得と証拠ファイルの参照制限 |
| b | [`verifying_is_skipped_without_a_procedure_and_run_again_after_the_core_dies`](../../crates/garenne/tests/core/flows.rs#L1034) | 手順がない場合と再起動後の再実行、ファイル欠落の検出 |
| c | [`a_review_sees_what_every_step_verified_at_the_same_commit`](../../crates/garenne/tests/core/flows.rs#L1077) | 同じコミットの検証結果の選択／複数の証拠の保存と受渡し |
| c | [`the_purpose_is_the_ticket_of_the_workflow`](../../crates/garenne/tests/core/flows.rs#L1126) | 明示したチケットと候補の優先順／レビューに渡る依頼文 |
| c | [`the_purpose_keeps_the_tickets_held_since_the_start`](../../crates/garenne/tests/core/flows.rs#L1175) | 開始時点以降の候補集合／途中で変更したチケットの反映 |
| b | [`script_steps_wait_in_the_heavy_queue`](../../crates/garenne/tests/core/flows.rs#L1222) | スクリプトの実行順とキューからの取消 |
| c | [`checks_come_from_the_policy`](../../crates/garenne/tests/core/flows.rs#L1265) | 方針から選ぶ検査と省略条件／実行ログ |
| b | [`a_pr_is_opened_and_waits_at_the_gate_for_its_head`](../../crates/garenne/tests/core/flows.rs#L1369) | PR 作成と head 更新後の再検査 |
| b | [`a_draft_is_lifted_only_after_its_ci`](../../crates/garenne/tests/core/flows.rs#L1452) | CI 完了、下書き解除、修正後の再提出の順序 |
| b | [`verifying_waits_for_the_ci_of_what_it_runs`](../../crates/garenne/tests/core/flows.rs#L1512) | 検証するコミットと CI 結果の更新順 |
| b | [`stopping_while_going_back_to_a_draft_does_not_push`](../../crates/garenne/tests/core/flows.rs#L1552) | 下書きに戻す処理と停止が重なったときの push 抑止 |
| c | [`a_draft_does_not_go_on_without_the_checks_left_to_github`](../../crates/garenne/tests/core/flows.rs#L1595) | 必須の CI が欠けた場合の判断／下書き解除後の再取得 |
| c | [`checks_left_to_github_are_seen_at_the_gate`](../../crates/garenne/tests/core/flows.rs#L1644) | 検査名と方針の照合／方針変更後の再検査 |
| c | [`checks_left_to_github_need_someone_to_see_them`](../../crates/garenne/tests/core/flows.rs#L1709) | 必要な検査を確認する段の有無／ワークフロー開始時の拒否 |
| b | [`approval_at_the_gate_is_only_taken_from_the_human`](../../crates/garenne/tests/core/flows.rs#L1733) | 承認者の権限とマージ済み PR の扱い |
| b | [`the_gate_cannot_be_waived_and_sees_all_of_the_pr`](../../crates/garenne/tests/core/flows.rs#L1775) | 免除を拒否し、PR 全体の差分を検査する |
| b | [`only_the_human_lets_a_merge_through`](../../crates/garenne/tests/core/flows.rs#L1864) | エージェントの操作を拒否し、人の許可後だけマージする |
| b | [`a_later_word_takes_the_consent_back`](../../crates/garenne/tests/core/flows.rs#L1890) | 後から届いた人の回答がマージを止める |
| b | [`what_the_human_does_while_waiting_takes_the_consent_back`](../../crates/garenne/tests/core/flows.rs#L1915) | 待機中の人の操作から許可の取消までの連携 |
| b | [`a_cancel_is_not_lost_when_the_core_dies_right_after_it`](../../crates/garenne/tests/core/flows.rs#L1961) | 取消直後に落ちても許可が戻らない |
| b | [`a_refused_act_keeps_the_consent`](../../crates/garenne/tests/core/flows.rs#L1995) | 拒否された操作では許可を取り消さない |
| c | [`what_a_review_raises_reaches_the_human_even_after_a_restart`](../../crates/garenne/tests/core/flows.rs#L2022) | 未回答の指摘と説明文の選択／再起動後の表示 |
| c | [`approving_and_merging_at_once_shows_the_same_list`](../../crates/garenne/tests/core/flows.rs#L2046) | 同時承認の一覧の内容／実際のマージ回数 |
| b | [`nits_are_not_written_when_the_table_says_to_ask`](../../crates/garenne/tests/core/flows.rs#L2071) | 人に聞く設定で GitHub にコメントを書かない |
| b | [`merging_waits_for_the_human`](../../crates/garenne/tests/core/flows.rs#L2091) | 人への確認とマージ結果の記録 |
| b | [`the_desk_retries_a_fixed_step_without_asking_the_human`](../../crates/garenne/tests/core/flows.rs#L2126) | 修正のコミットを検出し質問先を切り替える |
| b | [`words_alone_allow_nothing_and_move_nothing`](../../crates/garenne/tests/core/flows.rs#L2188) | 自由記述だけで許可や進行が発生しない |
| b | [`words_from_a_terminal_reach_the_lead`](../../crates/garenne/tests/core/flows.rs#L2240) | 端末からタスクリードへ回答を配信して記録する |
| b | [`words_without_a_lead_wake_the_desk`](../../crates/garenne/tests/core/flows.rs#L2256) | タスクリード不在時にメインエージェントを起動する |
| c | [`what_is_raised_after_a_fix_is_shown_to_the_human`](../../crates/garenne/tests/core/flows.rs#L2288) | 修正後の検証状況に応じた質問と選択肢／画面への反映 |
| c | [`a_fix_without_a_desk_is_asked_to_the_human`](../../crates/garenne/tests/core/flows.rs#L2342) | 続行できない選択肢の削除／メインエージェント不在時の転送 |
| c | [`idle_time_goes_on_after_the_core_restarts`](../../crates/garenne/tests/core/flows.rs#L2367) | 経過時間の起点と記録欠落時の扱い／再起動後のタイマー |
| b | [`a_stop_nobody_moves_wakes_the_desk_and_then_the_human`](../../crates/garenne/tests/core/flows.rs#L2410) | メインエージェントを起こしてから人に質問するまでの順序と間隔 |
| c | [`a_second_stop_says_what_became_of_the_first`](../../crates/garenne/tests/core/flows.rs#L2442) | 前回と今回の停止理由の比較／履歴の引継ぎ |
| b | [`the_lead_words_a_question_before_the_human_sees_it`](../../crates/garenne/tests/core/flows.rs#L2471) | 質問文を待ち、時間切れで画面に表示する |
| c | [`a_stop_nobody_can_fix_is_shown_to_the_human`](../../crates/garenne/tests/core/flows.rs#L2528) | 自動で直せない条件／人への通知と非表示の切替 |
| c | [`a_question_is_shown_only_when_nothing_is_waited_for`](../../crates/garenne/tests/core/flows.rs#L2571) | 待ち条件と検証結果の有効性／画面への配信時点 |
| b | [`a_waited_merge_is_not_automatic_and_the_desk_hears_of_long_waits`](../../crates/garenne/tests/core/flows.rs#L2628) | 待機後の自動マージ抑止と長時間待ちの通知 |
| b | [`a_merge_is_not_asked_twice_after_the_core_dies`](../../crates/garenne/tests/core/flows.rs#L2656) | 再起動時のマージとコメントの重複防止 |
| b | [`an_unanswered_merge_is_asked_about_before_it_is_sent_again`](../../crates/garenne/tests/core/flows.rs#L2679) | 応答が途切れたマージの再送前に人へ確認する |
| b | [`consent_to_merge_is_for_one_pr`](../../crates/garenne/tests/core/flows.rs#L2709) | 別の PR に許可が引き継がれない |
| c | [`what_a_lead_waits_for_is_recorded`](../../crates/garenne/tests/core/flows.rs#L2733) | 待ち理由と着手可能件数の集計／記録から統計への反映 |
| b | [`a_waiting_lead_takes_one_more_ticket`](../../crates/garenne/tests/core/flows.rs#L2786) | 待機中の追加着手と CI 終了の記録 |
| b | [`a_stacked_pr_is_updated_when_everything_below_is_merged`](../../crates/garenne/tests/core/flows.rs#L2954) | 下の PR のマージ後に指定した head だけを更新する |
| c | [`the_gate_does_not_pass_a_pr_stacked_on_an_open_one`](../../crates/garenne/tests/core/flows.rs#L3049) | 依存先の状態による通過判定／PR の関連付けの変更 |
| b | [`a_pr_is_linked_to_the_plan_it_was_made_from`](../../crates/garenne/tests/core/flows.rs#L3076) | 作成した PR を元の計画に結び付けて記録する |

### inbox.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`inbox_returns_unread_once`](../../crates/garenne/tests/core/inbox.rs#L8) | セッション別に未読を一度だけ返す |
| a | [`control_chars_are_made_visible_in_text`](../../crates/garenne/tests/core/inbox.rs#L24) | 本文の制御文字を可視化し、見出しに似た行にも引用記号を付ける |
| b | [`body_from_stdin`](../../crates/garenne/tests/core/inbox.rs#L38) | 標準入力から末尾の改行まで配信する |
| b | [`report_without_session_is_refused`](../../crates/garenne/tests/core/inbox.rs#L48) | 送信者 ID がない場合の報告拒否と人の通知の区別 |
| c | [`bad_session_id_is_refused`](../../crates/garenne/tests/core/inbox.rs#L61) | 不正な ID の一覧／人へのなりすまし拒否とファイル未作成 |
| b | [`survives_restart_and_repairs_a_torn_line`](../../crates/garenne/tests/core/inbox.rs#L86) | 再起動後に途中で切れた行を修復して連番を続ける |
| b | [`concurrent_inbox_does_not_duplicate`](../../crates/garenne/tests/core/inbox.rs#L111) | 並行読込でも通知が重複しない |
| b | [`follow_streams_status_and_held_survives_restart`](../../crates/garenne/tests/core/inbox.rs#L128) | 状態のストリーム配信と再起動後の保留 |
| b | [`held_is_kept_across_restart`](../../crates/garenne/tests/core/inbox.rs#L180) | 保留状態を再起動後に読み戻す |
| b | [`notify_to_role_reaches_the_single_holder`](../../crates/garenne/tests/core/inbox.rs#L190) | 役から一人だけに配信し宛先の併用を拒否する |
| b | [`notify_to_role_skips_an_ended_holder`](../../crates/garenne/tests/core/inbox.rs#L220) | 終了したセッションへの配信をやめる |
| c | [`inbox_summary_counts_by_sender_and_kind_without_bodies`](../../crates/garenne/tests/core/inbox.rs#L239) | 送信者と種類ごとの集計と本文の非表示／未読の保持と閲覧権限 |

### leftover.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`stopping_a_session_stops_what_it_left_behind`](../../crates/garenne/tests/core/leftover.rs#L69) | 停止したセッションの子だけを終了する |
| b | [`what_a_session_left_is_stopped_when_it_ends_by_itself`](../../crates/garenne/tests/core/leftover.rs#L96) | 自然終了後に残ったプロセスを終了する |
| b | [`what_a_continued_conversation_may_use_is_kept`](../../crates/garenne/tests/core/leftover.rs#L105) | 継続した会話が使うプロセスを保護する |

### lifecycle.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`other_data_dir_is_refused`](../../crates/garenne/tests/core/lifecycle.rs#L8) | 別のデータ領域からの接続を拒否する |
| b | [`screen_socket_of_other_data_dir_is_refused`](../../crates/garenne/tests/core/lifecycle.rs#L22) | 画面用ソケットでもデータ領域を照合する |
| b | [`version_mismatch_is_refused`](../../crates/garenne/tests/core/lifecycle.rs#L37) | 通信のバージョンが異なる要求を拒否する |
| b | [`second_core_is_refused`](../../crates/garenne/tests/core/lifecycle.rs#L47) | 二重起動でも元のソケットを奪わない |
| b | [`core_is_started_with_the_current_garenne`](../../crates/garenne/tests/core/lifecycle.rs#L82) | 現在の実行ファイルでサーバーを起動する |
| b | [`stale_core_is_restarted_with_the_current_garenne`](../../crates/garenne/tests/core/lifecycle.rs#L122) | 古いサーバーを検出して現在の版で再起動する |

### load.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`load_is_recorded_and_read_back`](../../crates/garenne/tests/core/load.rs#L6) | 負荷の採取、保存と CLI での読戻し |

### mcp.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`a_question_reaches_the_human`](../../crates/garenne/tests/core/mcp.rs#L37) | MCP の質問が人に届き送信者が一致する |
| b | [`refuses_like_the_cli`](../../crates/garenne/tests/core/mcp.rs#L51) | MCP と CLI の拒否結果の一致 |
| b | [`calls_are_recorded_as_tools`](../../crates/garenne/tests/core/mcp.rs#L134) | MCP と CLI の呼出し元を区別して記録する |
| b | [`cannot_supply_human_authority_or_session`](../../crates/garenne/tests/core/mcp.rs#L162) | 人の権限やセッションを要求側から指定できない |
| b | [`notices_go_up_and_inbox_marks_them_read`](../../crates/garenne/tests/core/mcp.rs#L177) | 通知の転送と受領番号による既読の更新 |
| b | [`tickets_are_candidates_and_show_returns_only_the_requested_one`](../../crates/garenne/tests/core/mcp.rs#L211) | MCP の候補登録と指定した一件の取得 |
| b | [`an_older_core_that_drops_a_field_is_not_a_success`](../../crates/garenne/tests/core/mcp.rs#L233) | 旧サーバーが欄を無視した場合の失敗応答 |
| c | [`the_ticket_list_has_no_bodies`](../../crates/garenne/tests/core/mcp.rs#L286) | 一覧と詳細で返す欄の選択／MCP の実際の応答 |
| b | [`looking_up_names_does_not_count_as_another_command`](../../crates/garenne/tests/core/mcp.rs#L306) | 名前の検索でコマンド記録が増えない |
| b | [`a_permission_is_asked_in_the_fixed_form`](../../crates/garenne/tests/core/mcp.rs#L323) | 定型の許可依頼が質問と呼出し記録に届く |

### names.rs

| 区分 | テスト | 理由 |
|---|---|---|
| c | [`tickets_get_short_names_without_touching_what_people_wrote`](../../crates/garenne/tests/core/names.rs#L63) | 手入力の名前を優先する条件／自動命名の実行と記録 |
| b | [`names_are_asked_only_on_a_subscription_and_one_bad_ticket_does_not_stop_the_rest`](../../crates/garenne/tests/core/names.rs#L99) | 購読時だけ実行し、一件の失敗後も継続する |
| b | [`a_dead_cli_is_left_alone_and_a_person_can_ask_again`](../../crates/garenne/tests/core/names.rs#L116) | 外部 CLI が使えないときの再試行間隔と手動再開 |

### operate.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`only_an_allowed_device_begins_and_it_ends_at_once_when_lowered`](../../crates/garenne/tests/core/operate.rs#L110) | 端末の許可を下げると接続中でも終了する |
| b | [`a_signature_works_once_on_its_own_connection`](../../crates/garenne/tests/core/operate.rs#L161) | 署名の接続ごとの照合と再使用の拒否 |
| b | [`a_challenge_and_an_untouched_session_run_out`](../../crates/garenne/tests/core/operate.rs#L200) | チャレンジの期限と無操作による切断 |
| b | [`a_key_is_taken_only_when_pairing`](../../crates/garenne/tests/core/operate.rs#L233) | ペアリング時だけ鍵を受け取る |
| b | [`a_session_is_on_the_record_from_start_to_end`](../../crates/garenne/tests/core/operate.rs#L263) | サーバー交代をまたぐ開始と終了の記録 |
| b | [`a_terminal_is_seen_and_typed_into`](../../crates/garenne/tests/core/operate.rs#L327) | 端末の表示と入力、記録への本文混入の防止 |
| b | [`only_touching_keeps_it_open`](../../crates/garenne/tests/core/operate.rs#L459) | 操作時だけ接続の期限を延ばす |
| b | [`a_silent_phone_is_let_go`](../../crates/garenne/tests/core/operate.rs#L498) | 出力中も応答のない端末を切断する |
| b | [`an_agent_in_a_shell_pane_is_not_opened`](../../crates/garenne/tests/core/operate.rs#L539) | シェル内で動くエージェントへの接続を拒否する |

### permits.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`permission_is_asked_in_one_shape_and_only_for_what_was_shown`](../../crates/garenne/tests/core/permits.rs#L69) | 人に示した内容だけに許可を限定する |
| b | [`a_question_left_alone_is_withdrawn_and_never_allowed`](../../crates/garenne/tests/core/permits.rs#L162) | 未回答時の取下げと再起動後の通知 |

### phone.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`only_the_human_opens_the_door_on_the_mac`](../../crates/garenne/tests/core/phone.rs#L144) | 人に限った登録操作とコードの一回限りの使用 |
| b | [`a_registered_phone_answers_as_the_human`](../../crates/garenne/tests/core/phone.rs#L197) | 登録端末の回答権限と失効後の拒否 |
| b | [`switching_off_cuts_the_connections`](../../crates/garenne/tests/core/phone.rs#L316) | 無効化で接続を切り、再開後に登録を読み戻す |
| b | [`a_phone_only_picks_candidates`](../../crates/garenne/tests/core/phone.rs#L342) | スマホから候補以外の選択を拒否する |
| b | [`a_registered_phone_is_told_only_the_count`](../../crates/garenne/tests/core/phone.rs#L386) | 登録先への送信内容を件数だけに制限する |
| b | [`the_notice_goes_away_when_everything_is_answered`](../../crates/garenne/tests/core/phone.rs#L508) | 全回答後の通知解除と再配信の抑止 |
| b | [`nothing_is_told_without_the_setting`](../../crates/garenne/tests/core/phone.rs#L580) | 設定がない間の外部送信抑止 |
| b | [`a_stuck_key_reader_is_called_only_once`](../../crates/garenne/tests/core/phone.rs#L634) | 応答しない鍵取得コマンドの呼出し回数と再開 |

### policy.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`show_reads_the_tip_of_the_default_branch`](../../crates/garenne/tests/core/policy.rs#L65) | 既定ブランチ先端とオフライン時の Git 参照 |
| b | [`a_broken_policy_on_the_default_branch_is_refused`](../../crates/garenne/tests/core/policy.rs#L122) | 既定ブランチの壊れた方針と同名タグの区別 |
| b | [`closing_the_output_early_is_quiet_but_never_hides_a_mistake`](../../crates/garenne/tests/core/policy.rs#L160) | パイプを閉じた場合の標準エラーと終了コード |
| c | [`check_tells_every_mistake`](../../crates/garenne/tests/core/policy.rs#L183) | 複数の設定エラーの列挙／Git の作業場所とリンクの検査 |

### profile.rs

| 区分 | テスト | 理由 |
|---|---|---|
| c | [`a_tier_picks_the_agent_and_model`](../../crates/garenne/tests/core/profile.rs#L35) | 役と段階からモデルを選ぶ規則／起動したプロセスの引数 |
| c | [`profile_show_prints_what_each_tier_gets`](../../crates/garenne/tests/core/profile.rs#L74) | 役別の表示と警告／実際の起動結果との一致 |
| b | [`a_wrong_start_does_not_launch_the_core`](../../crates/garenne/tests/core/profile.rs#L109) | 引数エラー時にソケットが作られない |

### queue.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`a_command_runs_as_it_is_after_waiting_for_its_turn`](../../crates/garenne/tests/core/queue.rs#L41) | 順番待ち後のコマンド実行と待ち時間の記録 |
| c | [`what_is_always_short_does_not_wait_for_a_heavy_one`](../../crates/garenne/tests/core/queue.rs#L102) | 短時間で終わる処理の判別／macOS での実行順 |
| b | [`what_a_session_asked_for_ends_with_it`](../../crates/garenne/tests/core/queue.rs#L135) | セッション終了による待機中と実行中の処理の停止 |
| b | [`without_the_core_it_runs_right_away`](../../crates/garenne/tests/core/queue.rs#L153) | ソケットが作れないときの直接実行と終了コード |
| b | [`the_screen_is_told_the_counts`](../../crates/garenne/tests/core/queue.rs#L167) | 画面へのキュー件数の配信 |
| b | [`a_heavy_one_inside_a_light_one_waits_for_a_heavy_turn`](../../crates/garenne/tests/core/queue.rs#L186) | 入れ子の重い処理が軽い枠を返して待つ |
| b | [`a_person_can_reorder_take_back_and_stop_from_the_screen`](../../crates/garenne/tests/core/queue.rs#L206) | 画面からの並べ替え、取下げと実行中の停止 |
| b | [`stopping_reaches_everything_inside_and_lets_it_clean_up`](../../crates/garenne/tests/core/queue.rs#L243) | 子孫への停止の伝達と終了処理 |

### remind.rs

| 区分 | テスト | 理由 |
|---|---|---|
| c | [`a_cut_conversation_is_told_its_role_and_work_again`](../../crates/garenne/tests/core/remind.rs#L29) | 会話再開時に渡す役と作業内容／フックと配信記録 |

### requests.rs

| 区分 | テスト | 理由 |
|---|---|---|
| c | [`a_review_is_requested_in_one_shape_or_refused`](../../crates/garenne/tests/core/requests.rs#L7) | レビュー依頼の必須項目／拒否と質問の記録 |

### roles.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`core_sets_roles_from_the_human_only`](../../crates/garenne/tests/core/roles.rs#L7) | 人に限った役の変更と終了済みセッションの拒否 |
| b | [`core_gives_roles_at_start`](../../crates/garenne/tests/core/roles.rs#L53) | 起動時の役の付与と権限制限 |
| b | [`core_clears_the_role_when_the_agent_ends_without_listing`](../../crates/garenne/tests/core/roles.rs#L88) | 一覧を開かなくても終了時に役を外す |
| b | [`desk_sets_lead_and_implement_but_not_desk`](../../crates/garenne/tests/core/roles.rs#L111) | メインエージェントが変更できる役の制限 |
| b | [`review_role_relaunches_a_pane_agent_read_only`](../../crates/garenne/tests/core/roles.rs#L145) | ペインの読取専用での再起動と旧版の拒否 |
| b | [`core_starts_review_read_only`](../../crates/garenne/tests/core/roles.rs#L361) | レビュー用の起動制限と役の変更拒否 |
| c | [`role_main_is_the_same_as_desk`](../../crates/garenne/tests/core/roles.rs#L382) | main と desk の正規化／保存形式と権限の一致 |
| b | [`role_lead_still_works`](../../crates/garenne/tests/core/roles.rs#L410) | 起動時と起動後の役の指定がともに通る |

### routines.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`a_routine_writes_one_ticket_when_its_time_comes`](../../crates/garenne/tests/core/routines.rs#L31) | 時刻が来たときの一度だけの発行と記録 |
| c | [`a_spare_routine_asks_again_when_time_jumps_while_it_asks_for_usage`](../../crates/garenne/tests/core/routines.rs#L122) | 時刻が飛んだときの結果の有効性／再問合せと古い値の書込み防止 |
| c | [`a_spare_routine_starts_only_when_the_week_would_end_with_quota_left`](../../crates/garenne/tests/core/routines.rs#L190) | 週末の残量予測と開始条件／発行と統計への反映 |
| c | [`work_for_the_cloud_does_not_keep_a_spare_routine_from_starting`](../../crates/garenne/tests/core/routines.rs#L310) | 空き判定で数える仕事の種類／クラウド依頼中の定期実行 |

### runs.rs

| 区分 | テスト | 理由 |
|---|---|---|
| c | [`a_failed_nightly_run_is_told_once`](../../crates/garenne/tests/core/runs.rs#L7) | リポジトリ別の実行番号の比較／origin 変更後の取得と通知回数 |

### scope.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`only_the_human_can_widen_what_is_left_to_agents`](../../crates/garenne/tests/core/scope.rs#L6) | 人だけが権限を広げられることと決定の記録 |

### sessions.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`claude_gets_its_own_temp_folder`](../../crates/garenne/tests/core/sessions.rs#L10) | Claude の一時フォルダを子プロセスの環境で確認する |
| b | [`core_starts_lists_and_stops_sessions`](../../crates/garenne/tests/core/sessions.rs#L29) | セッションの起動、一覧と停止 |
| b | [`screen_socket_pushes_the_list_and_takes_requests`](../../crates/garenne/tests/core/sessions.rs#L130) | 画面用ソケットへの一覧配信と要求への応答 |
| b | [`resume_carries_the_id_role_and_unread_notices`](../../crates/garenne/tests/core/sessions.rs#L208) | 再開時の ID、役と未読の引継ぎ |
| b | [`wrapper_relaunches_the_agent_with_the_same_id_and_conversation`](../../crates/garenne/tests/core/sessions.rs#L364) | ラッパーから同じ会話を再起動する |
| b | [`subagents_are_shown_under_their_session_until_they_end`](../../crates/garenne/tests/core/sessions.rs#L428) | 親セッション内での表示と終了検出 |

### setup.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`a_removed_setting_is_shown_until_everything_is_cleaned_up`](../../crates/garenne/tests/core/setup.rs#L7) | 設定削除から片付け完了までの記録の保持 |

### skills.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`no_skill_is_handed_out_without_an_install_record`](../../crates/garenne/tests/core/skills.rs#L75) | インストール記録の有無で起動引数が変わる |
| c | [`a_skill_goes_only_to_the_roles_its_frontmatter_names`](../../crates/garenne/tests/core/skills.rs#L89) | 役ごとに渡す skill の選択／実際の起動引数 |
| c | [`a_skill_with_no_roles_or_an_unknown_role_fails`](../../crates/garenne/tests/core/skills.rs#L120) | 役の欠落と未知の役の判定／CLI の異常終了と出力先の未作成 |
| b | [`the_recorded_version_is_handed_out_until_the_record_changes`](../../crates/garenne/tests/core/skills.rs#L140) | 記録した版の配布と古いセッション用のファイル保持 |
| b | [`a_missing_recorded_version_is_told_not_replaced`](../../crates/garenne/tests/core/skills.rs#L169) | 記録した版がないときの警告と代替配布の防止 |
| b | [`installing_never_writes_to_the_users_claude_or_codex_folders`](../../crates/garenne/tests/core/skills.rs#L213) | インストール前後でユーザーの既存フォルダが変わらない |
| b | [`every_skill_says_how_it_ends`](../../crates/garenne/tests/core/skills.rs#L240) | 起動なし。実際の全 skill に終了条件の見出しがある |
| c | [`every_command_and_tool_named_in_a_skill_exists`](../../crates/garenne/tests/core/skills.rs#L335) | 文中の名前の抽出／実際の CLI ヘルプと MCP 定義との照合 |
| c | [`a_skill_naming_a_missing_command_fails_the_check`](../../crates/garenne/tests/core/skills.rs#L346) | 誤記を検出する入力例／実際の CLI ヘルプでの存在確認 |
| b | [`skill_names_and_descriptions_fit_in_3000_characters_per_role`](../../crates/garenne/tests/core/skills.rs#L372) | 起動なし。役別に名称と説明の合計を 3000 文字以内に制限する |
| b | [`each_skill_body_fits_in_4000_characters`](../../crates/garenne/tests/core/skills.rs#L381) | 起動なし。各 skill の本文を 4000 文字以内に制限する |
| c | [`role_text_and_skills_do_not_repeat_a_sentence`](../../crates/garenne/tests/core/skills.rs#L394) | 文の分割と重複判定／実際に渡した役の説明との比較 |

### tasks.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`task_new_makes_a_worktree_and_starts_a_lead_in_it`](../../crates/garenne/tests/core/tasks.rs#L8) | worktree の作成とその中でのタスクリード起動 |
| b | [`task_clean_waits_for_the_planned_prs_and_frees_the_slot`](../../crates/garenne/tests/core/tasks.rs#L92) | 計画した PR の完了待ちと作業場所の解放 |
| b | [`the_core_watches_task_prs_asks_about_closed_ones_and_cleans_up`](../../crates/garenne/tests/core/tasks.rs#L223) | PR の状態取得、閉じた場合の質問と片付け |
| b | [`a_leads_sessions_join_its_task_and_report_up`](../../crates/garenne/tests/core/tasks.rs#L382) | セッションのタスク参加、報告先と終了の連動 |
| b | [`leads_and_the_desk_record_decisions_and_anyone_can_look_them_up`](../../crates/garenne/tests/core/tasks.rs#L453) | 決定を書ける役の制限と再起動後の索引再作成 |
| b | [`a_lead_removed_while_github_answers_can_no_longer_change_the_task`](../../crates/garenne/tests/core/tasks.rs#L509) | GitHub の応答待ち中に失った権限を再確認する |
| b | [`a_task_with_only_dropped_plans_is_cleaned_only_after_agreeing`](../../crates/garenne/tests/core/tasks.rs#L558) | 全計画を取りやめても同意を待ってから片付ける |
| b | [`the_screen_gets_which_session_works_on_which_task`](../../crates/garenne/tests/core/tasks.rs#L596) | 画面へ作業中と終了後のセッションを配信する |
| c | [`a_lead_of_two_tasks_is_told_apart_by_its_folder`](../../crates/garenne/tests/core/tasks.rs#L641) | 複数タスクから作業場所で選ぶ規則／実際の CLI の作業ディレクトリ |

### tickets.rs

| 区分 | テスト | 理由 |
|---|---|---|
| c | [`tickets_are_written_picked_given_and_finished`](../../crates/garenne/tests/core/tickets.rs#L32) | チケットの状態遷移と一覧の絞込み／役ごとの操作 |
| b | [`old_tickets_without_the_human_word_become_candidates_once`](../../crates/garenne/tests/core/tickets.rs#L162) | 旧記録の一度だけの移行と再起動後の状態 |
| c | [`a_new_lead_waits_until_the_mac_has_room`](../../crates/garenne/tests/core/tickets.rs#L208) | 負荷による開始判定／待機後の起動と測定記録 |
| c | [`a_ticket_finished_by_another_pr_is_closed_with_it`](../../crates/garenne/tests/core/tickets.rs#L296) | 別の PR で完了する条件／画面でのタスクとの関連表示 |
| c | [`a_cleaned_up_task_settles_its_tickets`](../../crates/garenne/tests/core/tickets.rs#L367) | 片付け後の完了と未着手の振分け／終了後の操作拒否 |
| b | [`reports_wake_the_desk_without_their_text`](../../crates/garenne/tests/core/tickets.rs#L431) | 報告本文を渡さず未読の増減に合わせて起動する |
| c | [`ready_tickets_wake_the_desk_without_nagging`](../../crates/garenne/tests/core/tickets.rs#L506) | 再通知する変更の選別／実際の起動回数と理由の保存 |
| c | [`work_is_linked_to_its_ticket`](../../crates/garenne/tests/core/tickets.rs#L604) | チケットに対応する PR の選択／作業記録から画面への反映 |
| c | [`a_card_shows_the_steps_and_prs_of_its_ticket`](../../crates/garenne/tests/core/tickets.rs#L674) | カードに載せる段と PR の選択／進行に伴う画面の更新 |
| b | [`an_older_core_that_drops_the_ticket_is_told`](../../crates/garenne/tests/core/tickets.rs#L752) | 旧サーバーがチケット指定を無視した場合の検出 |
| c | [`a_ticket_is_done_when_its_last_pr_is_merged`](../../crates/garenne/tests/core/tickets.rs#L778) | 最後の PR による完了条件／マージ結果と人の操作の反映 |
| c | [`what_the_former_holder_said_does_not_bind_the_next`](../../crates/garenne/tests/core/tickets.rs#L928) | 引継ぎ前の計画の効力／追加修正時の割当て変更 |
| c | [`earlier_prs_do_not_finish_a_ticket_given_later`](../../crates/garenne/tests/core/tickets.rs#L955) | 引渡し時点と計画の前後関係／再提出後の状態 |
| b | [`a_done_ticket_with_a_later_plan_is_reopened_after_a_crash`](../../crates/garenne/tests/core/tickets.rs#L987) | 記録の途中で落ちても後続計画から作業中に戻す |
| b | [`work_for_the_cloud_waits_for_the_desk_and_not_for_a_lead`](../../crates/garenne/tests/core/tickets.rs#L1010) | クラウド作業の通知先とローカルに戻した人の記録 |
| c | [`starting_a_ticket_says_it_has_not_begun_yet`](../../crates/garenne/tests/core/tickets.rs#L1143) | 開始前の案内を出す条件／実際のセッション開始後の更新 |
| b | [`the_mark_survives_a_restart_of_the_server`](../../crates/garenne/tests/core/tickets.rs#L1195) | サーバー再起動後も既読位置が変わらない |
| c | [`answering_a_question_marks_that_question_as_read`](../../crates/garenne/tests/core/tickets.rs#L1232) | 回答に対応する既読対象と表示の集約／回答後の未読一覧 |
| b | [`one_act_marks_everything_up_to_now_as_read`](../../crates/garenne/tests/core/tickets.rs#L1283) | 一括既読の境界と別セッションからの閲覧制限 |

### usage.rs

| 区分 | テスト | 理由 |
|---|---|---|
| c | [`usage_is_asked_shown_and_recorded`](../../crates/garenne/tests/core/usage.rs#L31) | 使用量の集計と表示項目／外部からの取得と保存内容 |
| c | [`a_tier_goes_to_the_agent_with_more_room`](../../crates/garenne/tests/core/usage.rs#L90) | 残量と明示指定による選択／起動したエージェントと理由の記録 |

### windows.rs

| 区分 | テスト | 理由 |
|---|---|---|
| b | [`only_the_browser_of_an_agent_is_stopped`](../../crates/garenne/tests/core/windows.rs#L23) | エージェントのブラウザだけを停止する |
| b | [`gates_refuse_to_open_things`](../../crates/garenne/tests/core/windows.rs#L105) | 外部アプリの起動拒否と記録内容 |
| b | [`codex_run_by_agents_leaves_no_history`](../../crates/garenne/tests/core/windows.rs#L122) | Codex の履歴抑止と引数を記録しないこと |
| b | [`xcrun_run_by_agents_does_not_start_simulators`](../../crates/garenne/tests/core/windows.rs#L198) | macOS でシミュレーターの起動だけを拒否し他の引数を渡す |
| b | [`git_run_by_agents_keeps_the_shared_settings`](../../crates/garenne/tests/core/windows.rs#L242) | Git の共用設定の変更を拒否し旧版でも実行できる |
