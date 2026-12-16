//! Replay the Lean trace against selection, load and cancellation. The model
//! numbers requests. In Rust each view owns the load and workers hold weak handles.

use kade_preview::navigation::{Position, Selection, Step};
use std::sync::{Arc, Weak};

fn paths(count: usize) -> Arc<[Arc<str>]> {
    (0..count)
        .map(|i| Arc::from(format!("/file-{i}")))
        .collect()
}

struct Load {
    path: Arc<str>,
}

#[derive(Default)]
struct Preview {
    selected: Option<Selection<Arc<Load>>>,
    requests: Vec<Weak<Load>>,
}

const fn step_from_delta(delta: isize) -> Option<Step> {
    match delta {
        -1 => Some(Step::Previous),
        1 => Some(Step::Next),
        _ => None,
    }
}

impl Preview {
    fn apply(&mut self, action: &str) -> Option<usize> {
        let before = self.requests.len();
        let load = |path| {
            let view = Arc::new(Load { path });
            self.requests.push(Arc::downgrade(&view));
            view
        };

        match action.split_whitespace().collect::<Vec<_>>()[..] {
            ["open", count, index] => {
                let paths = paths(count.parse().expect("file count"));
                self.selected = Some(Selection::open(
                    paths,
                    index.parse().expect("file index"),
                    load,
                )?);
            }
            ["step", delta] => {
                let step = step_from_delta(delta.parse().expect("signed step"))?;
                self.selected.as_mut()?.step(step, load);
            }
            ["close"] => self.selected = None,
            _ => panic!("Unknown model action {action}"),
        }

        (self.requests.len() != before).then_some(self.requests.len())
    }

    fn active(&self, token: usize) -> Option<Arc<Load>> {
        self.requests.get(token.checked_sub(1)?)?.upgrade()
    }
}

#[test]
fn navigation_matches_lean_traces() {
    let mut navigation = Preview::default();

    for (line, row) in include_str!("fixtures/preview.tsv").lines().enumerate() {
        if row.is_empty() {
            navigation = Preview::default();
            continue;
        }

        let [action, token, index, accepted] = row.split('\t').collect::<Vec<_>>()[..] else {
            panic!("Invalid preview trace row {row}");
        };

        let context = format!("preview.tsv line {} ({action})", line + 1);
        let token = (token != "-").then(|| token.parse().expect("request number"));
        let index = (index != "-").then(|| index.parse::<usize>().expect("selected index"));

        let issued = navigation.apply(action);
        let current = navigation
            .selected
            .as_ref()
            .map(|selected| selected.position().index);
        assert_eq!(issued, token, "{context}");
        assert_eq!(current, index, "{context}");

        for (probe, bit) in accepted.bytes().enumerate() {
            let loaded = navigation.active(probe);
            let result = if loaded.is_some() { b'1' } else { b'0' };
            assert_eq!(result, bit, "{context}, token {probe}");

            if let Some(loaded) = loaded {
                let selected = navigation
                    .selected
                    .as_ref()
                    .expect("active request has a view");
                let index = index.expect("accepted request has a file index");
                assert!(Arc::ptr_eq(&loaded, &selected.view), "{context}");
                assert_eq!(loaded.path.as_ref(), format!("/file-{index}"), "{context}");
                assert!(Arc::ptr_eq(&loaded.path, selected.path()), "{context}");
            }
        }
    }
}

fn check_step(position: Position, step: Step, expected: Option<usize>) {
    let mut selected =
        Selection::open(paths(position.count), position.index, |path| path).expect("valid file");
    let original = Arc::clone(&selected.view);
    let enabled = selected.can_step(step);
    let issued = selected.step(step, |path| path);

    let context = format!("{step:?} at {position:?}");

    assert_eq!(enabled, expected.is_some(), "{context}");
    assert_eq!(enabled, issued, "{context}");
    assert_eq!(
        selected.position().index,
        expected.unwrap_or(position.index),
        "{context}"
    );
    assert_eq!(
        Arc::ptr_eq(&original, &selected.view),
        !enabled,
        "{context}"
    );
}

#[test]
fn available_steps_match_actual_loads_at_every_file() {
    for count in 1..=5 {
        for index in 0..count {
            let position = Position { index, count };
            check_step(position, Step::Previous, index.checked_sub(1));
            check_step(
                position,
                Step::Next,
                (index + 1 < count).then_some(index + 1),
            );
        }
    }
}

#[test]
fn invalid_navigation_keeps_the_view_and_does_not_start_a_load() {
    let mut file = Selection::open(paths(2), 1, |path| path).expect("second file");
    let unexpected = |_| panic!("invalid request started work");

    for delta in [isize::MIN, -2, 0, 2, isize::MAX] {
        assert_eq!(step_from_delta(delta), None, "delta {delta}");
    }

    assert!(!file.step(Step::Next, unexpected));
    assert!(Selection::<Arc<str>>::open(paths(2), usize::MAX, unexpected).is_none());
    assert!(Selection::<Arc<str>>::open(paths(0), 0, unexpected).is_none());
    assert_eq!(file.path().as_ref(), "/file-1");
    assert!(Arc::ptr_eq(&file.view, file.path()));
}

#[test]
fn promoting_and_reopening_the_same_path_keep_distinct_loads() {
    let mut preview = Preview::default();
    let first = preview.apply("open 2 0").expect("first file");
    let mut pane = preview.selected.take().expect("promoted file");
    let other = preview.apply("open 2 0").expect("independent preview");
    let shown = preview.selected.as_ref().expect("reopened file");
    assert_eq!(shown.path(), pane.path());
    assert!(!Arc::ptr_eq(&shown.view, &pane.view));

    preview.apply("close");
    assert!(preview.active(other).is_none());
    assert!(preview.active(first).is_some());
    assert!(pane.step(Step::Next, |path| Arc::new(Load { path })));
    assert!(preview.active(first).is_none());
}

#[test]
fn stepping_and_closing_drop_only_the_replaced_load() {
    let mut preview = Preview::default();
    let first = preview.apply("open 2 0").expect("first file");
    assert_eq!(preview.apply("step -1"), None);
    assert!(preview.active(first).is_some());
    let second = preview.apply("step 1").expect("second file");
    assert!(preview.active(first).is_none());
    assert!(preview.active(second).is_some());

    preview.apply("close");
    assert!(preview.active(second).is_none());
}
