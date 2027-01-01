//! Host, session and pane selection wrap around. File previews and history stop at the ends.

pub(crate) use kade_protocol::api::session::{AtEdge, Cycle};

#[cfg(test)]
mod tests {
    use super::{AtEdge, Cycle};
    use std::num::ParseIntError;

    #[test]
    fn lean_navigation_cycle() -> Result<(), ParseIntError> {
        for line in include_str!("../tests/fixtures/cycle.tsv").lines() {
            let [count, current, previous, next]: [&str; 4] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let items: Vec<_> = (0..count.parse::<usize>()?).collect();
            let index = |text: &str| (text != "-").then(|| text.parse::<usize>()).transpose();
            let from = index(current)?;

            assert_eq!(
                Cycle::Previous.select(&items, from, AtEdge::Wrap).copied(),
                index(previous)?,
                "{line}"
            );
            assert_eq!(
                Cycle::Next.select(&items, from, AtEdge::Wrap).copied(),
                index(next)?,
                "{line}"
            );
        }

        Ok(())
    }
}
