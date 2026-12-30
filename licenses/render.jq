# cargo-about の JSON を、読む形にする。source_path(組み立てた場所のパス)は出さない
def line: "=" * 80;
# garenne 自身のもの(path の部品)は、部品の一覧には入れない
def ours: .crate.source == null;
($std | not) as $skip
| [.licenses[] | .used_by |= map(select((ours and $skip) | not)) | select(.used_by != [])]
| sort_by(.id, .used_by[0].crate.name)[]
| line,
  "\(.id):",
  (.used_by | map("  \(.crate.name) \(.crate.version)\(.crate.repository // "" | if . == "" then "" else "  \(.)" end)") | unique[]),
  "",
  (if .source_path == null and ($std | not) then "(部品にライセンスの文が入っていないので、SPDX のひな形を添える)\n" else empty end),
  (.text | sub("\\s+$"; "")),
  ""
