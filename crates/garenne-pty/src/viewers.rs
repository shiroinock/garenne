//! つないでいる画面ごとの大きさと、端末の大きさを決める持ち主。
//!
//! 同じセッションを、大きさの違う画面(Mac の窓とスマホなど)から見ると、端末の大きさは1つしか無いので取り合いになる。
//! 持ち主を1つに決め、その大きさだけを当てる。持ち主は、最後に人が触ったところ。端末が自分で返す応答(問い合わせへの
//! 返事など)も入力として届くので、入力では決めず、画面が「持ち主になる」と言ったとき([`crate::proto::FRAME_OWN`])に替える

use std::collections::{BTreeMap, VecDeque};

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

/// 大きさか持ち主が替わったこと
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    /// 何番目の変更か(1 から)
    pub seq: u64,
    /// 出力のどこで替わったか。ここまでの出力は、前の大きさのもの
    at: u64,
    pub size: Size,
    owner: u64,
}

/// 覚えておく変更の数。遅れている画面が、これより多くの変更をまたいだら、間を飛ばす
const CHANGES: usize = 256;

fn known(size: Size) -> bool {
    size.0 > 0 && size.1 > 0
}

#[derive(Default)]
pub struct Viewers {
    next: u64,
    clock: u64,
    owner: Option<u64>,
    all: BTreeMap<u64, Viewer>,
    changes: VecDeque<Change>,
    seq: u64,
}

impl Viewers {
    /// 立てたときの大きさから始める(持ち主はまだいない。0 番の画面は無い)
    pub fn new(size: Size) -> Self {
        Self { seq: 1, changes: [Change { seq: 1, at: 0, size, owner: 0 }].into(), ..Self::default() }
    }

    /// つないだ。人が開いたので、持ち主になる
    pub fn join(&mut self, size: Size, follows: bool) -> u64 {
        self.next += 1;
        let id = self.next;
        self.all.insert(id, Viewer { size, touched: 0, follows, wants: false });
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
                // 前に触られたまま大きさを待っている画面が、あとから取り返さないように
                self.all.values_mut().for_each(|v| v.wants = false);
            }
        }
    }

    /// その画面の大きさが変わった
    pub fn resize(&mut self, id: u64, size: Size) {
        let Some(v) = self.all.get_mut(&id).filter(|_| known(size)) else { return };
        // 前からある画面は、つないだ直後に同じ大きさを送り直すので、変わったときだけ、触ったとみなす
        let moved = v.size != size;
        v.size = size;
        if v.wants || (moved && !v.follows) || self.owner.is_none() {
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

    /// 替わっていれば、出力の位置 `at` で替わったと覚える
    pub fn note(&mut self, at: u64) {
        let (Some(size), Some(owner)) = (self.size(), self.owner) else { return };
        if self.changes.back().is_some_and(|c| c.size == size && c.owner == owner) {
            return;
        }
        self.seq += 1;
        self.changes.push_back(Change { seq: self.seq, at, size, owner });
        if self.changes.len() > CHANGES {
            self.changes.pop_front();
        }
    }

    /// 出力の位置 `off` での大きさ(覚えていなければ無し)
    pub fn size_at(&self, off: u64) -> Option<Size> {
        self.changes.iter().rev().find(|c| c.at <= off).map(|c| c.size)
    }

    /// `off` まで送り、`seen` 番目の変更まで知らせた画面に、いま知らせるものと、次の変更の位置(そこまでの出力を先に送る)。
    /// 知らせを頼んでいない画面には、どちらも無い
    pub fn due(&self, id: u64, seen: u64, off: u64) -> (Option<Change>, Option<u64>) {
        if !self.all.get(&id).is_some_and(|v| v.follows) {
            return (None, None);
        }
        let fresh = || self.changes.iter().filter(|c| c.seq > seen);
        // 同じ位置で何度も替わっていても、1つずつ知らせる(つないで持ち主になったことを飛ばすと、そのあとほかの画面に
        // 替わったのか、つなぐ前の頃の知らせなのかを、画面の側で見分けられない)
        // 1つずつ知らせるあいだは、出力を送らせない(もう替わった大きさのまま、いまの出力を送らないように)
        let now = fresh().find(|c| c.at <= off).copied();
        (now, fresh().find(|c| now.is_none_or(|n| c.seq > n.seq)).map(|c| c.at))
    }

    /// その変更で、その画面が持ち主になっているか
    pub fn mine(c: &Change, id: u64) -> bool {
        c.owner == id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// いまつないだばかりの画面に届く知らせの、最後のもの
    fn told(v: &mut Viewers, id: u64) -> Option<(Size, bool)> {
        v.note(0);
        let mut last: Option<Change> = None;
        while let Some(c) = v.due(id, last.map_or(0, |c| c.seq), 0).0 {
            last = Some(c);
        }
        last.map(|c| (c.size, Viewers::mine(&c, id)))
    }

    #[test]
    fn the_last_touched_screen_owns_the_size() {
        let mut v = Viewers::default();
        let mac = v.join((200, 50), true);
        let phone = v.join((60, 30), true);
        assert_eq!(v.size(), Some((60, 30)));
        assert_eq!(told(&mut v, mac), Some(((60, 30), false)));

        // 持ち主でない画面の大きさは、覚えるだけ
        v.resize(mac, (180, 50));
        assert_eq!(v.size(), Some((60, 30)));
        v.own(mac);
        assert_eq!(v.size(), Some((180, 50)));
        assert_eq!(told(&mut v, phone), Some(((180, 50), false)));
    }

    #[test]
    fn the_owner_leaving_hands_over_to_the_last_touched() {
        let mut v = Viewers::default();
        let (a, b, c) = (v.join((10, 10), true), v.join((20, 20), true), v.join((30, 30), true));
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
        let old = v.join((80, 24), false);
        let new = v.join((60, 30), true);
        v.resize(old, (100, 30));
        assert_eq!(v.size(), Some((100, 30)));
        assert_eq!(told(&mut v, old), None);
        assert_eq!(told(&mut v, new), Some(((100, 30), false)));
    }

    #[test]
    fn a_screen_without_a_size_owns_once_it_has_one() {
        let mut v = Viewers::default();
        let a = v.join((80, 24), true);
        let b = v.join((0, 0), true);
        assert_eq!(told(&mut v, a), Some(((80, 24), true)));
        assert_eq!(told(&mut v, b), Some(((80, 24), false)));
        v.resize(b, (60, 30));
        assert_eq!(told(&mut v, a), Some(((60, 30), false)));
    }

    #[test]
    fn sending_the_same_size_again_does_not_take_over() {
        let mut v = Viewers::default();
        let old = v.join((80, 24), false);
        v.join((120, 40), true);
        v.resize(old, (80, 24));
        assert_eq!(v.size(), Some((120, 40)));
    }

    /// 遅れている画面にも、替わった順に、替わった位置で知らせる
    #[test]
    fn a_lagging_screen_hears_every_change_in_place() {
        let mut v = Viewers::default();
        let phone = v.join((60, 30), true);
        v.note(0);
        let mac = v.join((200, 50), true);
        v.note(100);
        v.resize(mac, (180, 40));
        v.note(250);
        v.own(phone);
        v.note(400);
        let (first, next) = v.due(phone, 0, 0);
        assert_eq!((first.unwrap().size, next), ((60, 30), Some(100)));
        let (c, next) = v.due(phone, 1, 100);
        assert_eq!((c.unwrap().size, next), ((200, 50), Some(250)));
        let (c, next) = v.due(phone, 2, 250);
        assert_eq!((c.unwrap().size, next), ((180, 40), Some(400)));
        // もとの大きさに戻ったことも知らせる
        let (c, next) = v.due(phone, 3, 400);
        assert_eq!((c.unwrap().size, next), ((60, 30), None));
        assert_eq!(v.due(phone, 4, 500), (None, None));
        assert_eq!(v.size_at(260), Some((180, 40)));
    }

    #[test]
    fn a_later_touch_beats_a_screen_still_waiting_for_its_size() {
        let mut v = Viewers::default();
        let mac = v.join((200, 50), true);
        let phone = v.join((0, 0), true);
        v.own(mac);
        v.resize(phone, (60, 30));
        assert_eq!(v.size(), Some((200, 50)));
    }

    #[test]
    fn a_screen_left_alone_owns_once_it_has_a_size() {
        let mut v = Viewers::default();
        let mac = v.join((200, 50), true);
        let phone = v.join((0, 0), true);
        v.own(mac);
        v.leave(mac);
        v.resize(phone, (60, 30));
        assert_eq!(v.size(), Some((60, 30)));
    }
}
