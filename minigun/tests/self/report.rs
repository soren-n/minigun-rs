//! Properties of reports.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use minigun::generate::{
    bools, bounded_btree_maps, bounded_btree_sets, bounded_vecs, choice,
    constant, float_range, int_range, one_of, options, strings, tuples,
};
use minigun::report::{
    describe_outcome, describe_path, format_arguments, format_distribution,
    reproduce_flags,
};
use minigun::search::{Argument, CounterExample, Coverage};
use minigun::specify::{self, Allowance, Outcome, evaluate_property};
use minigun::{Prop, Spec, conj, prop};

/// A passing outcome of `evaluations` attempts with `labels`, each count
/// reduced to at most `evaluations`, and a requirement of 25% for each of
/// `covered`.
fn labelled(
    evaluations: usize,
    labels: BTreeMap<String, usize>,
    covered: BTreeSet<String>,
) -> Outcome {
    let mut outcome = Outcome::new("labelled", true);
    outcome.duration = Duration::from_millis(10);
    outcome.attempts = evaluations;
    outcome.labels = labels
        .into_iter()
        .map(|(name, count)| (name, count % (evaluations + 1)))
        .filter(|&(_, count)| count > 0)
        .collect();
    outcome.coverage = covered
        .into_iter()
        .map(|name| Coverage::new(name, 0.25))
        .collect();
    outcome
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

#[prop(
    "a large number and a long list",
    x = int_range(0u32, 1000),
    xs = bounded_vecs(0, 6, int_range(0u8, 100))
)]
fn large_and_long(x: u32, xs: Vec<u8>) -> bool {
    x < 10 || xs.len() < 2
}

/// `large_and_long` written with `prop()`, its arguments unnamed.
fn large_and_long_unnamed() -> Prop {
    prop(
        "a large number and a long list, unnamed",
        tuples((
            int_range(0u32, 1000),
            bounded_vecs(0, 6, int_range(0u8, 100)),
        )),
        |(x, xs): (u32, Vec<u8>)| x < 10 || xs.len() < 2,
    )
}

/// The counterexample `prop` finds from `seed`.
fn shrunk(seed: u64, prop: &Prop) -> Option<CounterExample> {
    let allowance = Allowance::new(1000);
    evaluate_property(seed, prop, false, &allowance, None).counter_example
}

/// Whether `example`'s shrink path, as `describe_path` writes it, names
/// its shrinks, shows the arguments first found and has a block per
/// step, ending at the arguments it reports.
fn path_reads_back(example: &CounterExample) -> bool {
    let steps = example.shrinks;
    let named = !example.arguments.is_empty();
    let found: Vec<String> = if named {
        example.path_arguments[0]
            .iter()
            .map(|argument| format!("  {} = {}", argument.name, argument.value))
            .collect()
    } else {
        vec![format!("  {}", example.path[0])]
    };
    let ends_reported = example.path.last() == Some(&example.args)
        && example.path.len() == steps + 1;
    let Some(text) = describe_path(example) else {
        return steps == 0 && ends_reported;
    };
    let lines: Vec<&str> = text.lines().collect();
    let header = format!(
        "Shrink path, {steps} step{}:",
        if steps == 1 { "" } else { "s" }
    );
    let blocks: Vec<usize> = (1..=steps)
        .map(|step| {
            let start = format!("step {step}:");
            lines.iter().position(|line| *line == start).unwrap_or(0)
        })
        .collect();
    ends_reported
        && steps > 0
        && lines[0] == header
        && lines[1] == "found:"
        && blocks[0] > 2
        && lines[2..blocks[0]] == found[..]
        && blocks.windows(2).all(|pair| pair[0] + 1 < pair[1])
        && blocks.last().is_some_and(|&last| last + 1 < lines.len())
}

#[prop(
    "shrink paths read back from what the search shrank",
    seed = int_range(0u64, u64::MAX)
)]
fn shrink_paths(seed: u64) -> bool {
    let spec = large_and_long();
    let named = specify::collect(&spec);
    let unnamed = large_and_long_unnamed();
    [named[0], &unnamed].into_iter().all(|prop| {
        shrunk(seed, prop).is_some_and(|example| path_reads_back(&example))
    })
}

fn make_ce(x: i32, variant: u8) -> CounterExample {
    let p = match variant {
        0 => prop("p", constant(x), |_| false),
        1 => prop("p", constant(x), Err::<(), i32>),
        2 => prop("p", constant(x), |v| {
            panic!("boom {v}");
            #[allow(unreachable_code)]
            true
        }),
        _ => prop("p", constant(x), |_| {
            std::panic::resume_unwind(Box::new(99usize));
            #[allow(unreachable_code)]
            true
        }),
    };
    evaluate_property(1, &p, false, &Allowance::new(1), None)
        .counter_example
        .expect("always fails")
}

#[prop(
    "format_arguments formats named, pretty, and unnamed counterexamples",
    x = int_range(-99i32, 99),
    use_named = bools(),
    use_pretty = bools()
)]
fn format_arguments_variants(
    x: i32,
    use_named: bool,
    use_pretty: bool,
) -> bool {
    let mut ce = make_ce(x, 0);
    if use_named {
        let mut arg = Argument::new("x", &x);
        if use_pretty {
            arg.pretty = Some(format!("[\n  {x}\n]"));
        }
        ce.arguments = vec![arg];
    }
    let text = format_arguments(&ce);
    if !use_named {
        text == x.to_string()
    } else if use_pretty {
        text.contains("x =\n  [\n    ")
    } else {
        text == format!("x = {x}")
    }
}

#[prop(
    "describe_outcome renders Failure variants, replay seed, minimal note, and errors",
    variant = int_range(0u8, 3),
    minimal = bools(),
    replay_seed = options(int_range(1u64, 9999)),
    extra_err = options(one_of(&["shortfall", "stale"]).map(str::to_string))
)]
fn describe_outcome_variants(
    variant: u8,
    minimal: bool,
    replay_seed: Option<u64>,
    extra_err: Option<String>,
) -> bool {
    let mut ce = make_ce(7, variant);
    ce.minimal = minimal;
    ce.seed = replay_seed;
    let mut outcome = Outcome::new("p", false);
    outcome.counter_example = Some(ce);
    outcome.error.clone_from(&extra_err);
    let text = describe_outcome(&outcome);

    let minimal_ok = minimal || text.contains("time budget");
    let seed_ok = replay_seed.is_none_or(|s| text.contains(&s.to_string()));
    let err_ok = extra_err.as_deref().is_none_or(|e| text.contains(e));
    // Fallback when neither counter_example nor error is set.
    let fallback = describe_outcome(&Outcome::new("p", false));
    !text.is_empty()
        && minimal_ok
        && seed_ok
        && err_ok
        && fallback == "Property \"p\" did not hold"
}

#[prop(
    "describe_path handles empty paths, unchanged text, and distribution zero/general fractions",
    frac = choice(vec![float_range(0.01, 0.99), constant(1.0)]),
    attempts = 100
)]
fn path_and_distribution_edges(frac: f64) -> bool {
    let empty_ce = make_ce(0, 0);
    let empty_none = describe_path(&empty_ce).is_none();

    let mut same_ce = make_ce(0, 0);
    same_ce.shrinks = 1;
    same_ce.path = vec!["0".to_string(), "0".to_string()];
    let same_text =
        describe_path(&same_ce).is_some_and(|t| t.contains("print as before"));

    let mut zero_evals = Outcome::new("z", true);
    zero_evals.attempts = 5;
    zero_evals.discards = 5;
    zero_evals.coverage = vec![Coverage::new("c", frac)];
    let zero_text = format_distribution(&zero_evals)
        .is_some_and(|t| t.starts_with("  0.0% c (0), required "));

    let mut non_zero = Outcome::new("nz", true);
    non_zero.attempts = 10;
    non_zero.labels.insert("c".to_string(), 5);
    non_zero.coverage = vec![Coverage::new("c", frac)];
    let has_req =
        format_distribution(&non_zero).is_some_and(|t| t.contains("required "));

    empty_none && same_text && zero_text && has_req
}

pub fn spec() -> Spec {
    conj![
        distribution(),
        reproduce(),
        shrink_paths(),
        format_arguments_variants(),
        describe_outcome_variants(),
        path_and_distribution_edges(),
    ]
}
