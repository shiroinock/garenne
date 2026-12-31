// 警告音や効果音を鳴らさずに、鳴らそうとしたことだけを記録に出す部品(試しのアプリにだけ、scripts/verify.sh app が読み込ませる)
#ifndef GARENNE_HUSH_H
#define GARENNE_HUSH_H
/// 入っている印(Backstage が dlsym で見る)。返すのは、これまでに止めた回数
int garenne_hush(void);
#endif
