//! Properties of reports.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use minigun::generate::{
    bounded_btree_maps, bounded_btree_sets, int_range, strings,
};
use minigun::report::{format_distribution, reproduce_flags};
use minigun::search::Coverage;
use minigun::specify::Outcome;
use minigun::{Spec, conj, prop};

/// A passing outcome of `evaluations` attempts with `labels`, each count
/// reduced to at most `evaluations`, and a requirement of 25% for each of
/// `covered`.
fn labelled(
    evaluations: usize,
    labels: BTreeMap<String, usize>,
    covered: BTreeSet<String>,
) -> Outcome {
    Outcome {
        desc: "labelled".to_string(),
        negated: false,
        holds: true,
        duration: Duration::from_millis(10),
        attempts: evaluations,
        discards: 0,
        counter_example: None,
        error: None,
        labels: labels
            .into_iter()
            .map(|(name, count)| (name, count % (evaluations + 1)))
            .filter(|&(_, count)| count > 0)
            .collect(),
        coverage: covered
            .into_iter()
            .map(|name| Coverage {
                name,
                fraction: 0.25,
            })
            .collect(),
    }
}

#[prop(
    "a distribution lists every label most frequent first, with requirements",
    evaluations = int_range(1usize, 1000),
    labels = bounded_btree_maps(0, 5, strings("abc"), int_range(1usize, 1000)),
    covered = bounded_btree_sets(0, 3, strings("abc"))
)]
fn distribution(
    evaluations: usize,
    labels: BTreeMap<String, usize>,
    covered: BTreeSet<String>,
) -> bool {
    let outcome = labelled(evaluations, labels, covered);
    let names: BTreeSet<&str> = outcome
        .labels
        .keys()
        .chain(outcome.coverage.iter().map(|made| &made.name))
        .map(String::as_str)
        .collect();
    let Some(text) = format_distribution(&outcome) else {
        return names.is_empty();
    };
    // Each line as (share text, name, count, required), parsed back.
    let parsed: Option<Vec<(&str, &str, usize, bool)>> = text
        .lines()
        .map(|line| {
            let (share, rest) = line.split_once("% ")?;
            let (rest, required) = match rest.strip_suffix(", required 25%") {
                Some(rest) => (rest, true),
                None => (rest, false),
            };
            let (name, count) = rest.rsplit_once(" (")?;
            let count = count.strip_suffix(')')?.parse().ok()?;
            Some((share, name, count, required))
        })
        .collect();
    let Some(parsed) = parsed else {
        return false;
    };
    let count = |name: &str| outcome.labels.get(name).copied().unwrap_or(0);
    let mut order: Vec<&str> = names.iter().copied().collect();
    order.sort_by(|a, b| count(b).cmp(&count(a)).then_with(|| a.cmp(b)));
    parsed.len() == names.len()
        && parsed.iter().map(|&(_, name, _, _)| name).eq(order)
        && parsed.iter().all(|&(share, name, hits, required)| {
            hits == count(name)
                && share
                    == format!(
                        "{:5.1}",
                        100.0 * hits as f64 / evaluations as f64
                    )
                && required
                    == outcome.coverage.iter().any(|made| made.name == name)
        })
}

/// The words a POSIX shell reads from `line`, for the text
/// `reproduce_flags` writes: plain characters, and single- and
/// double-quoted strings, separated by spaces; `None` for a
/// double-quoted string holding a character a shell would expand there.
fn words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = None::<String>;
    let mut quote = None::<char>;
    for c in line.chars() {
        match (quote, c) {
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_with(String::new);
            }
            (Some(open), c) if c == open => quote = None,
            (Some('"'), '$' | '`' | '\\' | '!') => return None,
            (None, ' ') => words.extend(word.take()),
            (_, c) => word.get_or_insert_with(String::new).push(c),
        }
    }
    words.extend(word);
    Some(words)
}

#[prop(
    "reproduce flags read back as the seed, module and description",
    seed = int_range(0u64, u64::MAX),
    module = strings("ab_ -'"),
    desc = strings("ab \"'\\$-\u{e9}\n")
)]
fn reproduce(seed: u64, module: String, desc: String) -> bool {
    words(&reproduce_flags(seed, &module, &desc))
        == Some(vec![
            "--seed".to_string(),
            seed.to_string(),
            format!("--modules={module}"),
            format!("--select={desc}"),
        ])
}

pub fn spec() -> Spec {
    conj![distribution(), reproduce()]
}
