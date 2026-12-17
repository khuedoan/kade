use icu_normalizer::ComposingNormalizer;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// Distinguish matching titles in input order. A pane name can qualify a program title.
/// Keep literal titles available when a generated title would match one.
#[must_use]
pub fn distinguish_titles<'a>(
    entries: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> Vec<Cow<'a, str>> {
    let normalizer = ComposingNormalizer::new_nfc();
    let mut groups = HashMap::<_, Vec<_>>::new();
    let mut titles = Vec::new();
    for (title, context) in entries {
        let key = normalizer.normalize(title);
        let context = context.filter(|context| normalizer.normalize(context) != key);
        groups.entry(key).or_default().push((titles.len(), context));
        titles.push(Cow::Borrowed(title));
    }
    if groups.len() == titles.len() {
        return titles;
    }

    let mut numbers = vec![None; titles.len()];
    for group in groups.values().filter(|group| group.len() > 1) {
        let mut seen = HashSet::new();
        let numbered = group.iter().any(|&(_, context)| {
            !seen.insert(context.map(|context| normalizer.normalize(context)))
        });
        for (index, &(row, context)) in group.iter().enumerate() {
            if let Some(context) = context {
                let title = &mut titles[row];
                *title = Cow::Owned(format!("{context} · {title}"));
            }
            numbers[row] = numbered.then_some(index + 1);
        }
    }

    let mut seen = HashSet::new();
    let mut repeats = HashSet::new();
    let keys: Vec<_> = titles
        .iter()
        .map(|title| normalizer.normalize(title))
        .collect();
    for key in &keys {
        if !seen.insert(key.as_ref()) {
            repeats.insert(key.as_ref());
        }
    }
    seen.extend(groups.keys().map(AsRef::as_ref));
    let mut next = HashMap::new();
    let replacements: Vec<_> = titles
        .iter()
        .zip(&keys)
        .zip(numbers)
        .map(|((title, key), number)| {
            let number = number.or_else(|| {
                (matches!(title, Cow::Owned(_)) && repeats.contains(key.as_ref())).then_some(1)
            })?;
            let ordinal = next.entry(key.as_ref()).or_insert(1);
            *ordinal = (*ordinal).max(number);
            loop {
                let candidate = format!("{ordinal} · {title}");
                *ordinal += 1;
                if !seen.contains(normalizer.normalize(&candidate).as_ref()) {
                    return Some(candidate);
                }
            }
        })
        .collect();
    titles
        .into_iter()
        .zip(replacements)
        .map(|(title, replacement)| replacement.map_or(title, Cow::Owned))
        .collect()
}

/// Show the directory separately when the title does not already contain it.
#[must_use]
pub fn directory_detail<'a>(title: &str, directory: Option<&'a str>) -> Option<&'a str> {
    directory.filter(|path| {
        !title
            .strip_suffix(*path)
            .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with(' '))
    })
}
