//! つないでいる画面ごとの大きさと、端末の大きさを決める持ち主。
//!
//! 同じセッションを、大きさの違う画面(Mac の窓とスマホなど)から見ると、端末の大きさは1つしか無いので取り合いになる。
//! 持ち主を1つに決め、その大きさだけを当てる。持ち主は、最後に人が触ったところ。端末が自分で返す応答(問い合わせへの
//! 返事など)も入力として届くので、入力では決めず、画面が「持ち主になる」と言ったとき([`crate::proto::FRAME_OWN`])に替える

use std::collections::BTreeMap;

pub type Size = (u16, u16);

struct Viewer {
    size: Size,
    /// 最後に人が触った順
    touched: u64,
    /// 大きさの知らせを頼んだか。頼んでいない画面(前からあるもの)は「持ち主になる」を言えないので、大きさを
    /// 言ったときに持ち主にする(持ち主を決める前と同じ動き)
    follows: bool,
    /// 大きさがまだ決まっていないうちに触られた。決まったら持ち主になる
    wants: bool,
}

fn known(size: Size) -> bool {
    size.0 > 0 && size.1 > 0
}

#[derive(Default)]
pub struct Viewers {
    next: u64,
    clock: u64,
    owner: Option<u64>,
    all: BTreeMap<u64, Viewer>,
    /// 最後に替わったときの、出力の位置。ここまでの出力は前の大きさのものなので、知らせより先に送る
    pub at: u64,
}

impl Viewers {
    /// つないだ。人が開いたので、持ち主になる
    pub fn join(&mut self, size: Size) -> u64 {
        self.next += 1;
        let id = self.next;
        self.all.insert(id, Viewer { size, touched: 0, follows: false, wants: false });
        self.own(id);
        id
    }

    /// 切れた。持ち主だったら、残りのうち最後に触ったところに移す
    pub fn leave(&mut self, id: u64) {
        self.all.remove(&id);
        if self.owner == Some(id) {
            self.owner =
                self.all.iter().filter(|(_, v)| known(v.size)).max_by_key(|(_, v)| v.touched).map(|(id, _)| *id);
        }
    }

    pub fn own(&mut self, id: u64) {
        self.clock += 1;
        if let Some(v) = self.all.get_mut(&id) {
            v.touched = self.clock;
            v.wants = !known(v.size);
            // 大きさの分からない画面には渡さない(端末に当てるものが無く、前の持ち主にも知らせられないので)
            if !v.wants {
                self.owner = Some(id);
            }
        }
    }

    pub fn follow(&mut self, id: u64) {
        if let Some(v) = self.all.get_mut(&id) {
            v.follows = true;
        }
    }

    /// その画面の大きさが変わった
    pub fn resize(&mut self, id: u64, size: Size) {
        let Some(v) = self.all.get_mut(&id).filter(|_| known(size)) else { return };
        // 前からある画面は、つないだ直後に同じ大きさを送り直すので、変わったときだけ、触ったとみなす
        let moved = v.size != size;
        v.size = size;
        if v.wants || (moved && !v.follows) {
            self.own(id);
        }
    }

    /// 端末に当てる大きさ。大きさの分かる画面が1つも無ければ無し
    pub fn size(&self) -> Option<Size> {
        self.owner.and_then(|id| self.all.get(&id)).map(|v| v.size)
    }

    /// いくつの画面がつないでいて、どれが持ち主か
    pub fn state(&self) -> (usize, Option<u64>) {
        (self.all.len(), self.owner)
    }

    /// 知らせを頼んだ画面に送るもの:今の大きさと、その画面が持ち主か
    pub fn notice(&self, id: u64) -> Option<(Size, bool)> {
        self.all.get(&id).filter(|v| v.follows)?;
        Some((self.size()?, self.owner == Some(id)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_touched_screen_owns_the_size() {
        let mut v = Viewers::default();
        let mac = v.join((200, 50));
        v.follow(mac);
        let phone = v.join((60, 30));
        v.follow(phone);
        assert_eq!(v.size(), Some((60, 30)));
        assert_eq!(v.notice(mac), Some(((60, 30), false)));

        // 持ち主でない画面の大きさは、覚えるだけ
        v.resize(mac, (180, 50));
        assert_eq!(v.size(), Some((60, 30)));
        v.own(mac);
        assert_eq!(v.size(), Some((180, 50)));
        assert_eq!(v.notice(phone), Some(((180, 50), false)));
    }

    #[test]
    fn the_owner_leaving_hands_over_to_the_last_touched() {
        let mut v = Viewers::default();
        let (a, b, c) = (v.join((10, 10)), v.join((20, 20)), v.join((30, 30)));
        v.own(a);
        v.own(c);
        v.leave(c);
        assert_eq!(v.size(), Some((10, 10)));
        // 持ち主でない画面が切れても、変わらない
        v.leave(b);
        assert_eq!(v.size(), Some((10, 10)));
        v.leave(a);
        assert_eq!(v.size(), None);
    }

    #[test]
    fn a_screen_that_cannot_claim_owns_by_resizing() {
        let mut v = Viewers::default();
        let old = v.join((80, 24));
        let new = v.join((60, 30));
        v.follow(new);
        v.resize(old, (100, 30));
        assert_eq!(v.size(), Some((100, 30)));
        assert_eq!(v.notice(old), None);
        assert_eq!(v.notice(new), Some(((100, 30), false)));
    }

    #[test]
    fn a_screen_without_a_size_owns_once_it_has_one() {
        let mut v = Viewers::default();
        let a = v.join((80, 24));
        v.follow(a);
        let b = v.join((0, 0));
        v.follow(b);
        assert_eq!(v.notice(a), Some(((80, 24), true)));
        assert_eq!(v.notice(b), Some(((80, 24), false)));
        v.resize(b, (60, 30));
        assert_eq!(v.notice(a), Some(((60, 30), false)));
    }

    #[test]
    fn sending_the_same_size_again_does_not_take_over() {
        let mut v = Viewers::default();
        let old = v.join((80, 24));
        v.join((120, 40));
        v.resize(old, (80, 24));
        assert_eq!(v.size(), Some((120, 40)));
    }
}
