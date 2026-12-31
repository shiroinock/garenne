use super::*;

const SETTINGS: &str = r#"
daily = 1.0
monthly = 2.0
credit = 3.0
per_million = 0.1
[[viewpoint]]
name = "時間"
ask = "時間だけで成否を決めているか"
threshold = 0.8
target = "design"
"#;

pub(super) fn config() -> Config {
    parse(SETTINGS).unwrap()
}

fn answer(score: f64) -> Option<Answer> {
    Some(Answer { model: "版1".into(), likelihood: score, input_tokens: 10_000_000, output_tokens: 2 })
}

const DESIGN: Work<'_> = Work::Public(Target::Design, "設計の文");

fn run(
    book: &mut Book,
    cfg: Option<&Config>,
    work: Work<'_>,
    at: u64,
    reply: impl Fn(&str, &str, &str) -> Option<Answer>,
) -> Vec<String> {
    book.review(cfg, work, at, |_| Some("仮".into()), reply)
}

#[test]
fn the_judge_is_not_called_over_the_limit() {
    for (daily, monthly, credit, delay) in [(1., 5., 5., 0), (5., 1., 5., DAY), (5., 5., 1., DAY)] {
        let mut c = config();
        (c.daily, c.monthly, c.credit) = (daily, monthly, credit);
        let mut book = Book::default();
        run(&mut book, Some(&c), DESIGN, 5 * DAY, |_, _, _| answer(0.9));
        assert!(run(&mut book, Some(&c), DESIGN, 5 * DAY + delay, |_, _, _| panic!()).is_empty());
        assert_eq!(book.summary(&c, 5 * DAY + delay).skipped, 1);
    }
}

#[test]
fn work_goes_on_without_the_judge() {
    let mut c = config();
    c.viewpoint[0].stop = true;
    for reply in [None, answer(1.1)] {
        let mut book = Book::default();
        assert!(run(&mut book, Some(&c), DESIGN, DAY, |_, _, _| reply.clone()).is_empty());
        assert_eq!(book.summary(&c, DAY).skipped, 1);
    }
}

#[test]
fn private_work_is_never_sent() {
    let secret = format!("sk-{}", "a".repeat(25));
    let other = format!("ghp_{}", "a".repeat(32));
    for work in [
        Work::Private,
        Work::File,
        Work::Terrier,
        Work::Public(Target::Design, &secret),
        Work::Public(Target::Design, &other),
        Work::Public(Target::Ticket, "別の対象"),
    ] {
        assert!(run(&mut Book::default(), Some(&config()), work, DAY, |_, _, _| panic!()).is_empty());
    }
    assert!(parse(&SETTINGS.replace("時間だけで成否を決めているか", &secret)).is_none());
}

#[test]
fn nothing_is_judged_without_a_setting() {
    let mut book = Book::default();
    assert!(run(&mut book, None, DESIGN, DAY, |_, _, _| panic!()).is_empty());
    assert!(book.0.is_empty());
    assert!(parse(&SETTINGS.replace("0.8", "1.1")).is_none());
}

#[test]
fn a_pass_from_the_judge_is_never_used_as_a_reason_to_go_on() {
    let mut c = config();
    c.viewpoint[0].stop = true;
    let mut reasons = vec!["既存の検査で停止".to_string()];
    reasons.extend(run(&mut Book::default(), Some(&c), DESIGN, DAY, |_, _, _| answer(0.1)));
    assert_eq!(reasons, ["既存の検査で停止"]);
}

#[test]
fn the_model_the_likelihood_and_the_threshold_are_recorded() {
    let mut book = Book::default();
    run(&mut book, Some(&config()), DESIGN, DAY, |_, _, _| answer(0.75));
    let line = serde_json::to_string(&book.0[0]).unwrap();
    assert!(!line.contains("設計の文"));
    let record: Line = serde_json::from_str(&line).unwrap();
    let a = record.answer.unwrap();
    assert_eq!((a.model.as_str(), a.likelihood, record.threshold), ("版1", 0.75, 0.8));
}

#[test]
fn usage_is_recorded_per_viewpoint_and_day() {
    let mut c = config();
    c.daily = 5.;
    c.monthly = 5.;
    c.credit = 5.;
    c.viewpoint
        .push(Viewpoint { name: "例外".into(), ask: "例外で緩めているか".into(), ..c.viewpoint[0].clone() });
    let mut book = Book::default();
    for day in [5, 6] {
        run(&mut book, Some(&c), DESIGN, day * DAY, |_, _, _| answer(0.4));
    }
    let s = book.summary(&c, 6 * DAY);
    assert_eq!(s.days.len(), 2);
    for day in s.days.values() {
        assert_eq!(day.len(), 2);
        for usage in day.values() {
            assert_eq!((usage.input, usage.output, usage.cost), (10_000_000, 2, 1.));
        }
    }
    assert_eq!((s.month, s.remaining), (4., 1.));
    assert!(s.until.is_some());
    assert_eq!(book.summary(&c, 35 * DAY).month, 0.);
}

#[test]
fn the_key_is_read_from_the_environment_only() {
    assert!(parse(&format!("key = '仮'\n{SETTINGS}")).is_none());
    let mut book = Book::default();
    book.review(
        Some(&config()),
        DESIGN,
        DAY,
        |name| {
            assert_eq!(name, "OPENAI_API_KEY");
            None
        },
        |_, _, _| panic!(),
    );
    run(&mut book, Some(&config()), DESIGN, DAY, |key, ask, text| {
        assert_eq!((key, ask, text), ("仮", "時間だけで成否を決めているか", "設計の文"));
        answer(0.2)
    });
    assert!(!serde_json::to_string(&book.0).unwrap().contains("仮"));
}

#[test]
fn the_judge_only_records_until_it_is_told_to_stop_things() {
    let mut c = config();
    for stop in [false, true] {
        let mut book = Book::default();
        let reasons = run(&mut book, Some(&c), DESIGN, DAY, |_, _, _| answer(0.8));
        assert_eq!(reasons.is_empty(), !stop);
        assert_eq!(book.0.len(), 1);
        c.viewpoint[0].stop = true;
    }
}

#[test]
fn fractional_costs_reach_the_limit_between_viewpoints() {
    let mut c = config();
    for n in 1..11 {
        c.viewpoint.push(Viewpoint { name: format!("観点{n}"), ..c.viewpoint[0].clone() });
    }
    let mut book = Book::default();
    let calls = std::cell::Cell::new(0);
    run(&mut book, Some(&c), DESIGN, DAY, |_, _, _| {
        calls.set(calls.get() + 1);
        Some(Answer { input_tokens: 1_000_000, ..answer(0.8).unwrap() })
    });
    assert_eq!(calls.get(), 10);
    assert_eq!(book.summary(&c, DAY).today, 1.);
    run(&mut book, Some(&c), DESIGN, DAY, |_, _, _| panic!());
}
