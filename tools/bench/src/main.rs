//! Repeatable microbenchmarks for minigun.
//!
//! Run in release mode from `tools/bench` (or via `--manifest-path`):
//!
//! ```sh
//! cargo run --release --manifest-path tools/bench/Cargo.toml -- --out /tmp/minigun-bench
//! cargo run --release --manifest-path tools/bench/Cargo.toml -- --family draw --family shrink
//! ```
//!
//! Families:
//! - `rng`: raw draws (`next_u64`, `draw_int`, `draw_float`, `fork`).
//! - `draw`: dissections drawn per second for built-in generators and a
//!   recursive arithmetic AST.
//! - `shrink`: time and shrink count to bisect fixed failing draws to minimal
//!   counterexamples.
//! - `attempts`: search-loop throughput (`evaluate_property`) on passing laws.
//! - `stateful`: generating and running stateful stack-machine programs.

use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::hint::black_box;
use std::path::{Component, Path, PathBuf};
use std::process;
use std::time::Instant;

use minigun::generate::{
    DEFAULT_ALPHABET, Generator, btree_maps, constant, float_range, floats,
    int_range, lazy, options, results, strings, tuples, vecs, weighted_choice,
};
use minigun::specify::{Allowance, evaluate_property, prop};
use minigun::stateful::{Machine, command, machine, programs};
use minigun::{Rng, shrink};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Family {
    Rng,
    Draw,
    Shrink,
    Attempts,
    Stateful,
}

impl Family {
    const ALL: [Family; 5] = [
        Family::Rng,
        Family::Draw,
        Family::Shrink,
        Family::Attempts,
        Family::Stateful,
    ];

    fn parse(text: &str) -> Option<Vec<Family>> {
        match text {
            "all" => Some(Self::ALL.to_vec()),
            "rng" => Some(vec![Family::Rng]),
            "draw" => Some(vec![Family::Draw]),
            "shrink" => Some(vec![Family::Shrink]),
            "attempts" => Some(vec![Family::Attempts]),
            "stateful" => Some(vec![Family::Stateful]),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Config {
    families: Vec<Family>,
    repeat: usize,
    out: Option<PathBuf>,
    quick: bool,
}

fn parse_args<I>(args: I) -> Result<Option<Config>, String>
where
    I: IntoIterator<Item = String>,
{
    let mut families = BTreeSet::new();
    let mut repeat = 5usize;
    let mut out = None;
    let mut quick = false;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--quick" => quick = true,
            "--family" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--family requires a value".to_string())?;
                let parsed = Family::parse(&value).ok_or_else(|| {
                    format!(
                        "unknown family {value:?}; expected one of: \
                         all, rng, draw, shrink, attempts, stateful"
                    )
                })?;
                families.extend(parsed);
            }
            "--repeat" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--repeat requires a value".to_string())?;
                repeat = value.parse::<usize>().map_err(|_| {
                    format!(
                        "--repeat expects a positive integer, got {value:?}"
                    )
                })?;
                if repeat == 0 {
                    return Err("--repeat must be >= 1".to_string());
                }
            }
            "--out" => {
                let value = iter.next().ok_or_else(|| {
                    "--out requires a directory path".to_string()
                })?;
                if value.is_empty() {
                    return Err("--out path must not be empty".to_string());
                }
                out = Some(PathBuf::from(value));
            }
            other => {
                return Err(format!(
                    "unknown argument: {other:?} (try --help)"
                ));
            }
        }
    }

    let families = if families.is_empty() {
        Family::ALL.to_vec()
    } else {
        families.into_iter().collect()
    };

    Ok(Some(Config {
        families,
        repeat,
        out,
        quick,
    }))
}

fn usage() {
    eprintln!(
        "Usage: bench [--family all|rng|draw|shrink|attempts|stateful]... \
         [--repeat N] [--out DIR] [--quick]"
    );
}

#[derive(Clone, Debug)]
struct BenchResult {
    family: &'static str,
    name: &'static str,
    unit: &'static str,
    iterations: u64,
    median_secs: f64,
    min_secs: f64,
    max_secs: f64,
    median_rate: f64,
    median_us_per_op: f64,
    detail: Option<String>,
}

#[allow(clippy::cast_precision_loss)]
fn measure(
    family: &'static str,
    name: &'static str,
    unit: &'static str,
    iterations: u64,
    repeat: usize,
    detail: Option<String>,
    mut run_once: impl FnMut(u64),
) -> BenchResult {
    assert!(
        iterations >= 1 && repeat >= 1,
        "measure requires iterations >= 1 and repeat >= 1"
    );
    // Warmup pass (at least 1 iteration, at most 1/10th of full batch).
    run_once((iterations / 10).max(1));

    let mut samples = Vec::with_capacity(repeat);
    for _ in 0..repeat {
        let start = Instant::now();
        run_once(iterations);
        samples.push(start.elapsed());
    }
    samples.sort();

    let min_secs = samples[0].as_secs_f64();
    let max_secs = samples[samples.len() - 1].as_secs_f64();
    let median_secs = if samples.len() % 2 == 1 {
        samples[samples.len() / 2].as_secs_f64()
    } else {
        let mid = samples.len() / 2;
        f64::midpoint(
            samples[mid - 1].as_secs_f64(),
            samples[mid].as_secs_f64(),
        )
    };
    let ops = iterations as f64;
    let safe_median = median_secs.max(1e-12);
    let median_rate = ops / safe_median;
    let median_us_per_op = (safe_median * 1_000_000.0) / ops;

    BenchResult {
        family,
        name,
        unit,
        iterations,
        median_secs,
        min_secs,
        max_secs,
        median_rate,
        median_us_per_op,
        detail,
    }
}

fn scale(base: u64, quick: bool) -> u64 {
    if quick { (base / 10).max(1) } else { base }
}

///////////////////////////////////////////////////////////////////////////////
// Recursive arithmetic AST (mirrors minigun-py/scripts/bench/micro.py)
///////////////////////////////////////////////////////////////////////////////

#[derive(Clone, Debug, PartialEq, Eq)]
enum Expr {
    Num(i32),
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
}

impl Expr {
    fn eval(&self) -> i64 {
        match self {
            Expr::Num(n) => i64::from(*n),
            Expr::Add(a, b) => a.eval().saturating_add(b.eval()),
            Expr::Sub(a, b) => a.eval().saturating_sub(b.eval()),
            Expr::Mul(a, b) => a.eval().saturating_mul(b.eval()),
        }
    }
}

fn arith_sized(size: usize) -> Generator<Expr> {
    if size == 0 {
        return int_range(-20, 20).map(Expr::Num);
    }
    let half = size / 2;
    let sub = lazy(move || arith_sized(half));
    let weight = u64::try_from(half).unwrap_or(1).max(1);
    weighted_choice(vec![
        (1, int_range(-20, 20).map(Expr::Num)),
        (
            weight,
            tuples((sub.clone(), sub.clone()))
                .map(|(a, b)| Expr::Add(Box::new(a), Box::new(b))),
        ),
        (
            weight,
            tuples((sub.clone(), sub.clone()))
                .map(|(a, b)| Expr::Sub(Box::new(a), Box::new(b))),
        ),
        (
            weight,
            tuples((sub.clone(), sub))
                .map(|(a, b)| Expr::Mul(Box::new(a), Box::new(b))),
        ),
    ])
}

fn arith_generator() -> Generator<Expr> {
    int_range(0usize, 16).bind(arith_sized)
}

///////////////////////////////////////////////////////////////////////////////
// Benchmark families
///////////////////////////////////////////////////////////////////////////////

fn bench_rng(cfg: &Config) -> Vec<BenchResult> {
    let mut out = Vec::new();
    let fast_n = scale(500_000, cfg.quick);
    let med_n = scale(200_000, cfg.quick);

    out.push(measure(
        "rng",
        "next_u64",
        "ops/s",
        fast_n,
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(1);
            let mut acc = 0u64;
            for _ in 0..n {
                acc ^= rng.next_u64();
            }
            black_box(acc);
        },
    ));

    out.push(measure(
        "rng",
        "draw_int_small",
        "ops/s",
        med_n,
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(2);
            let mut acc = 0i64;
            for _ in 0..n {
                acc = acc.wrapping_add(rng.draw_int(0i64, 100));
            }
            black_box(acc);
        },
    ));

    out.push(measure(
        "rng",
        "draw_int_u128",
        "ops/s",
        med_n,
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(3);
            let mut acc = 0u128;
            let bound = u128::MAX / 3;
            for _ in 0..n {
                acc ^= rng.draw_int(0u128, bound);
            }
            black_box(acc);
        },
    ));

    out.push(measure(
        "rng",
        "draw_float",
        "ops/s",
        med_n,
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(4);
            let mut acc = 0.0f64;
            for _ in 0..n {
                acc += rng.draw_float(-100.0, 100.0);
            }
            black_box(acc);
        },
    ));

    out.push(measure(
        "rng",
        "fork",
        "ops/s",
        med_n,
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(5);
            let mut acc = 0u64;
            for _ in 0..n {
                let mut child = rng.fork();
                acc ^= child.next_u64();
            }
            black_box(acc);
        },
    ));

    out
}

#[allow(clippy::too_many_lines)]
fn bench_draw(cfg: &Config) -> Vec<BenchResult> {
    let mut out = Vec::new();

    let int_gen = int_range(-1_000i32, 1_000);
    out.push(measure(
        "draw",
        "int_range",
        "draws/s",
        scale(50_000, cfg.quick),
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(11);
            for _ in 0..n {
                black_box(int_gen.sample(&mut rng));
            }
        },
    ));

    let float_gen = floats::<f64>();
    out.push(measure(
        "draw",
        "floats",
        "draws/s",
        scale(50_000, cfg.quick),
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(12);
            for _ in 0..n {
                black_box(float_gen.sample(&mut rng));
            }
        },
    ));

    let float_range_gen = float_range(-100.0f64, 100.0);
    out.push(measure(
        "draw",
        "float_range",
        "draws/s",
        scale(50_000, cfg.quick),
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(18);
            for _ in 0..n {
                black_box(float_range_gen.sample(&mut rng));
            }
        },
    ));

    let str_gen = strings(DEFAULT_ALPHABET);
    out.push(measure(
        "draw",
        "strings",
        "draws/s",
        scale(2_000, cfg.quick),
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(13);
            for _ in 0..n {
                black_box(str_gen.sample(&mut rng));
            }
        },
    ));

    let vec_gen = vecs(int_range(0u8, 99));
    out.push(measure(
        "draw",
        "vecs",
        "draws/s",
        scale(2_000, cfg.quick),
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(14);
            for _ in 0..n {
                black_box(vec_gen.sample(&mut rng));
            }
        },
    ));

    let map_gen = btree_maps(int_range(0u8, 31), int_range(0i32, 99));
    out.push(measure(
        "draw",
        "btree_maps",
        "draws/s",
        scale(1_000, cfg.quick),
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(15);
            for _ in 0..n {
                black_box(map_gen.sample(&mut rng));
            }
        },
    ));

    let ast_gen = arith_generator();
    out.push(measure(
        "draw",
        "arith",
        "draws/s",
        scale(2_000, cfg.quick),
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(16);
            for _ in 0..n {
                black_box(ast_gen.sample(&mut rng));
            }
        },
    ));

    let opt_res_gen = results(
        options(tuples((int_range(0u8, 99), int_range(-1_000i32, 1_000)))),
        strings(DEFAULT_ALPHABET),
    );
    out.push(measure(
        "draw",
        "options_results",
        "draws/s",
        scale(5_000, cfg.quick),
        cfg.repeat,
        None,
        |n| {
            let mut rng = Rng::seed(17);
            for _ in 0..n {
                black_box(opt_res_gen.sample(&mut rng));
            }
        },
    ));

    out
}

/// Greedily walk a dissection's shrink tree to a locally minimal failing node,
/// returning `(final_value, shrinks, evaluations)`.
fn trim_dissection<T: 'static>(
    mut current: minigun::Dissection<T>,
    mut holds: impl FnMut(&T) -> bool,
) -> (T, usize, usize) {
    let mut shrinks = 0usize;
    let mut evals = 0usize;
    'outer: loop {
        for next in &current.shrinks {
            evals += 1;
            if !holds(&next.head) {
                current = next;
                shrinks += 1;
                continue 'outer;
            }
        }
        return (current.head, shrinks, evals);
    }
}

#[allow(clippy::too_many_lines)]
fn bench_shrink(cfg: &Config) -> Vec<BenchResult> {
    let mut out = Vec::new();

    // 1. Integer bisection from 999_999 down to 1001.
    let (_, int_shrinks, int_evals) =
        trim_dissection(shrink::integer(0i64, 999_999), |&x| x <= 1_000);
    out.push(measure(
        "shrink",
        "int_range",
        "runs/s",
        scale(5_000, cfg.quick),
        cfg.repeat,
        Some(format!("steps={int_shrinks} evals={int_evals}")),
        |n| {
            for _ in 0..n {
                let d = shrink::integer(0i64, 999_999);
                black_box(trim_dissection(d, |&x| x <= 1_000));
            }
        },
    ));

    // 1b. Float bisection from 999_999.75 down to ~1000.25.
    let (_, flt_shrinks, flt_evals) =
        trim_dissection(shrink::floating(0.0f64, 999_999.75), |&x| {
            x <= 1_000.25
        });
    out.push(measure(
        "shrink",
        "floats",
        "runs/s",
        scale(5_000, cfg.quick),
        cfg.repeat,
        Some(format!("steps={flt_shrinks} evals={flt_evals}")),
        |n| {
            for _ in 0..n {
                let d = shrink::floating(0.0f64, 999_999.75);
                black_box(trim_dissection(d, |&x| x <= 1_000.25));
            }
        },
    ));

    // 2. Vector containing 42 shrunk from a 64-element sequence down to [42].
    let mut rng = Rng::seed(21);
    let fixed_vec: Vec<u8> = (0..64)
        .map(|i| if i == 37 { 42 } else { rng.draw_int(0, 99) })
        .collect();
    let sample_vec_d = shrink::sequence(
        fixed_vec.iter().map(|&v| shrink::integer(0u8, v)).collect(),
        0,
    );
    let (_, vec_shrinks, vec_evals) =
        trim_dissection(sample_vec_d, |xs| !xs.contains(&42));
    out.push(measure(
        "shrink",
        "vecs",
        "runs/s",
        scale(500, cfg.quick),
        cfg.repeat,
        Some(format!("steps={vec_shrinks} evals={vec_evals}")),
        |n| {
            for _ in 0..n {
                let d = shrink::sequence(
                    fixed_vec
                        .iter()
                        .map(|&v| shrink::integer(0u8, v))
                        .collect(),
                    0,
                );
                black_box(trim_dissection(d, |xs| !xs.contains(&42)));
            }
        },
    ));

    // 3. String containing 'z' shrunk down to "z".
    let fixed_str = "abcdefghijklmnopqrstuvwxyzaaabbbcccdddeeefffggghhh";
    let (_, str_shrinks, str_evals) =
        trim_dissection(shrink::string(fixed_str.to_string(), 0), |s| {
            !s.contains('z')
        });
    out.push(measure(
        "shrink",
        "strings",
        "runs/s",
        scale(500, cfg.quick),
        cfg.repeat,
        Some(format!("steps={str_shrinks} evals={str_evals}")),
        |n| {
            for _ in 0..n {
                let d = shrink::string(fixed_str.to_string(), 0);
                black_box(trim_dissection(d, |s| !s.contains('z')));
            }
        },
    ));

    // 3b. Multi-byte UTF-8 string containing 'é' shrunk down to "é".
    let fixed_unicode = "αβγδεζηθικλμνξοπρστυφχψωéαβγδεζηθικλμνξοπρστυφχψω";
    let (_, ustr_shrinks, ustr_evals) =
        trim_dissection(shrink::string(fixed_unicode.to_string(), 0), |s| {
            !s.contains('é')
        });
    out.push(measure(
        "shrink",
        "strings_unicode",
        "runs/s",
        scale(500, cfg.quick),
        cfg.repeat,
        Some(format!("steps={ustr_shrinks} evals={ustr_evals}")),
        |n| {
            for _ in 0..n {
                let d = shrink::string(fixed_unicode.to_string(), 0);
                black_box(trim_dissection(d, |s| !s.contains('é')));
            }
        },
    ));

    // 4. Recursive arithmetic AST shrunk via full property search.
    let ast_prop =
        prop("arith bound", arith_generator(), |e: Expr| e.eval() <= 50);
    let probe =
        evaluate_property(7, &ast_prop, false, &Allowance::new(200), None);
    let ce = probe
        .counter_example
        .as_ref()
        .expect("arith_prop benchmark must find a counterexample to shrink");
    let ast_detail =
        Some(format!("steps={} attempt={}", ce.shrinks, ce.attempt));
    out.push(measure(
        "shrink",
        "arith_prop",
        "runs/s",
        scale(200, cfg.quick),
        cfg.repeat,
        ast_detail,
        |n| {
            for _ in 0..n {
                black_box(evaluate_property(
                    7,
                    &ast_prop,
                    false,
                    &Allowance::new(200),
                    None,
                ));
            }
        },
    ));

    // 5. Failing stateful stack program (drops pushes past capacity 3) shrunk
    // via full property search.
    let buggy_stack = machine(Vec::<u8>::new())
        .command(
            command("push", int_range(0u8, 255), |s: &mut Vec<u8>, &v: &u8| {
                if s.len() < 3 {
                    s.push(v);
                }
            })
            .next_state(|m: &Vec<u8>, &v| {
                let mut next = m.clone();
                next.push(v);
                next
            }),
        )
        .command(
            command("pop", constant(()), |s: &mut Vec<u8>, ()| s.pop())
                .precondition(|m: &Vec<u8>, ()| !m.is_empty())
                .next_state(|m: &Vec<u8>, ()| {
                    let mut next = m.clone();
                    let _ = next.pop();
                    next
                })
                .postcondition(|m: &Vec<u8>, (), got| {
                    *got == m.last().copied()
                }),
        );
    let stateful_prop =
        prop("buggy stack model", programs(&buggy_stack, 20), |prog| {
            prog.run(&mut Vec::new())
        });
    let s_probe = evaluate_property(
        17,
        &stateful_prop,
        false,
        &Allowance::new(200),
        None,
    );
    let s_ce = s_probe
        .counter_example
        .as_ref()
        .expect("shrink/stateful benchmark must find a counterexample");
    let stateful_detail =
        Some(format!("steps={} attempt={}", s_ce.shrinks, s_ce.attempt));
    out.push(measure(
        "shrink",
        "stateful",
        "runs/s",
        scale(50, cfg.quick),
        cfg.repeat,
        stateful_detail,
        |n| {
            for _ in 0..n {
                black_box(evaluate_property(
                    17,
                    &stateful_prop,
                    false,
                    &Allowance::new(200),
                    None,
                ));
            }
        },
    ));

    out
}

#[allow(clippy::too_many_lines)]
fn bench_attempts(cfg: &Config) -> Vec<BenchResult> {
    let mut out = Vec::new();
    let int_attempts = scale(20_000, cfg.quick);
    let int_prop =
        prop("trivial int", int_range(-1_000i32, 1_000), |x: i32| {
            x.checked_add(0) == Some(x)
        });
    out.push(measure(
        "attempts",
        "int_range",
        "attempts/s",
        int_attempts,
        cfg.repeat,
        None,
        |n| {
            let limit = usize::try_from(n).unwrap_or(usize::MAX);
            let outcome = evaluate_property(
                42,
                &int_prop,
                false,
                &Allowance::new(limit),
                None,
            );
            assert!(outcome.holds);
            black_box(outcome.attempts);
        },
    ));

    let vec_attempts = scale(2_000, cfg.quick);
    let vec_prop =
        prop("trivial vec", vecs(int_range(0u8, 99)), |xs: Vec<u8>| {
            xs.len() <= 100
        });
    out.push(measure(
        "attempts",
        "vecs",
        "attempts/s",
        vec_attempts,
        cfg.repeat,
        None,
        |n| {
            let limit = usize::try_from(n).unwrap_or(usize::MAX);
            let outcome = evaluate_property(
                43,
                &vec_prop,
                false,
                &Allowance::new(limit),
                None,
            );
            assert!(outcome.holds);
            black_box(outcome.attempts);
        },
    ));

    let map_attempts = scale(1_000, cfg.quick);
    let map_prop = prop(
        "trivial btree_map",
        btree_maps(int_range(0u8, 31), int_range(0i32, 99)),
        |m| m.len() <= 32,
    );
    out.push(measure(
        "attempts",
        "btree_maps",
        "attempts/s",
        map_attempts,
        cfg.repeat,
        None,
        |n| {
            let limit = usize::try_from(n).unwrap_or(usize::MAX);
            let outcome = evaluate_property(
                44,
                &map_prop,
                false,
                &Allowance::new(limit),
                None,
            );
            assert!(outcome.holds);
            black_box(outcome.attempts);
        },
    ));

    let labeled_attempts = scale(10_000, cfg.quick);
    let labeled_prop =
        prop("labeled int", int_range(-1_000i32, 1_000), |x: i32| {
            minigun::label(if x < 0 { "neg" } else { "nonneg" });
            minigun::cover(0.2, x % 2 == 0, "even");
            x.checked_add(0) == Some(x)
        });
    out.push(measure(
        "attempts",
        "labeled",
        "attempts/s",
        labeled_attempts,
        cfg.repeat,
        None,
        |n| {
            let limit = usize::try_from(n).unwrap_or(usize::MAX);
            let outcome = evaluate_property(
                45,
                &labeled_prop,
                false,
                &Allowance::new(limit),
                None,
            );
            assert!(outcome.holds);
            black_box(outcome.attempts);
        },
    ));

    out
}

fn stack_machine() -> Machine<Vec<u8>, Vec<u8>> {
    machine(Vec::new())
        .command(
            command("push", int_range(0u8, 255), |s: &mut Vec<u8>, &v: &u8| {
                s.push(v);
                s.len()
            })
            .next_state(|m: &Vec<u8>, &v| {
                let mut next = m.clone();
                next.push(v);
                next
            })
            .postcondition(|m: &Vec<u8>, _v, &len| len == m.len() + 1),
        )
        .command(
            command("pop", constant(()), |s: &mut Vec<u8>, ()| s.pop())
                .precondition(|m: &Vec<u8>, ()| !m.is_empty())
                .next_state(|m: &Vec<u8>, ()| {
                    let mut next = m.clone();
                    let _ = next.pop();
                    next
                })
                .postcondition(|m: &Vec<u8>, (), got| {
                    *got == m.last().copied()
                }),
        )
        .command(
            command("clear", constant(()), |s: &mut Vec<u8>, ()| s.clear())
                .next_state(|_m: &Vec<u8>, ()| Vec::new()),
        )
}

fn bench_stateful(cfg: &Config) -> Vec<BenchResult> {
    let prog_gen = programs(&stack_machine(), 12);
    let prop_stack =
        prop("stack model", prog_gen, |prog| prog.run(&mut Vec::new()));
    let n_progs = scale(500, cfg.quick);

    vec![measure(
        "stateful",
        "stack_programs",
        "progs/s",
        n_progs,
        cfg.repeat,
        None,
        |n| {
            let limit = usize::try_from(n).unwrap_or(usize::MAX);
            let outcome = evaluate_property(
                99,
                &prop_stack,
                false,
                &Allowance::new(limit),
                None,
            );
            assert!(outcome.holds);
            black_box(outcome.attempts);
        },
    )]
}

///////////////////////////////////////////////////////////////////////////////
// Output & JSON persistence
///////////////////////////////////////////////////////////////////////////////

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

fn lexically_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn resolve_path(path: &Path) -> Result<PathBuf, String> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let cwd = env::current_dir()
            .map_err(|e| format!("cannot read current directory: {e}"))?;
        cwd.join(path)
    };
    let normalized = lexically_normalize(&abs);

    // Walk up to the deepest existing ancestor so fs::canonicalize resolves
    // symlinks and normalizes Windows verbatim prefixes consistently.
    let mut existing = normalized.as_path();
    let mut missing = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        missing.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            break;
        };
        existing = parent;
    }

    let mut resolved = fs::canonicalize(existing)
        .map_err(|e| format!("cannot resolve {}: {e}", existing.display()))?;
    for segment in missing.into_iter().rev() {
        resolved.push(segment);
    }
    Ok(resolved)
}

fn ensure_outside_repo(out: &Path, repo: &Path) -> Result<(), String> {
    let resolved_repo = fs::canonicalize(repo).map_err(|e| {
        format!("cannot resolve repository {}: {e}", repo.display())
    })?;
    let resolved_out = resolve_path(out)?;
    if resolved_out.starts_with(&resolved_repo) {
        return Err(format!(
            "--out ({}) must lie outside the repository ({})",
            resolved_out.display(),
            resolved_repo.display()
        ));
    }
    Ok(())
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn render_json(cfg: &Config, results: &[BenchResult]) -> String {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let mut json = String::new();
    let _ = writeln!(json, "{{");
    let _ = writeln!(json, "  \"schema_version\": 1,");
    let _ = writeln!(json, "  \"profile\": {},", json_escape(profile));
    let _ = writeln!(json, "  \"repeat\": {},", cfg.repeat);
    let _ = writeln!(json, "  \"quick\": {},", cfg.quick);
    let _ = writeln!(json, "  \"benchmarks\": [");
    for (i, r) in results.iter().enumerate() {
        let comma = if i + 1 == results.len() { "" } else { "," };
        let detail = r
            .detail
            .as_deref()
            .map_or_else(|| "null".to_string(), json_escape);
        let _ = writeln!(json, "    {{");
        let _ = writeln!(json, "      \"family\": {},", json_escape(r.family));
        let _ = writeln!(json, "      \"name\": {},", json_escape(r.name));
        let _ = writeln!(json, "      \"unit\": {},", json_escape(r.unit));
        let _ = writeln!(json, "      \"iterations\": {},", r.iterations);
        let _ = writeln!(json, "      \"median_secs\": {:.9},", r.median_secs);
        let _ = writeln!(json, "      \"min_secs\": {:.9},", r.min_secs);
        let _ = writeln!(json, "      \"max_secs\": {:.9},", r.max_secs);
        let _ = writeln!(json, "      \"median_rate\": {:.3},", r.median_rate);
        let _ = writeln!(
            json,
            "      \"median_us_per_op\": {:.6},",
            r.median_us_per_op
        );
        let _ = writeln!(json, "      \"detail\": {detail}");
        let _ = writeln!(json, "    }}{comma}");
    }
    let _ = writeln!(json, "  ]");
    let _ = writeln!(json, "}}");
    json
}

fn print_table(results: &[BenchResult]) {
    println!(
        "{:<24} {:>11} {:>23} {:>10}  detail",
        "benchmark", "median", "rate", "us/op"
    );
    println!("{}", "-".repeat(82));
    for r in results {
        let label = format!("{}/{}", r.family, r.name);
        let detail = r.detail.as_deref().unwrap_or("");
        println!(
            "{label:<24} {:>10.4}s {:>12.1} {:<10} {:>10.3}  {detail}",
            r.median_secs, r.median_rate, r.unit, r.median_us_per_op
        );
    }
}

fn run_all(cfg: &Config) -> Vec<BenchResult> {
    let mut results = Vec::new();
    for &family in &cfg.families {
        let batch = match family {
            Family::Rng => bench_rng(cfg),
            Family::Draw => bench_draw(cfg),
            Family::Shrink => bench_shrink(cfg),
            Family::Attempts => bench_attempts(cfg),
            Family::Stateful => bench_stateful(cfg),
        };
        results.extend(batch);
    }
    results
}

fn main() {
    let cfg = match parse_args(env::args().skip(1)) {
        Ok(Some(cfg)) => cfg,
        Ok(None) => {
            usage();
            return;
        }
        Err(err) => {
            eprintln!("error: {err}");
            usage();
            process::exit(2);
        }
    };

    if let Some(out) = &cfg.out
        && let Err(err) = ensure_outside_repo(out, &repo_root())
    {
        eprintln!("error: {err}");
        process::exit(2);
    }

    if cfg!(debug_assertions) {
        eprintln!(
            "note: running unoptimized debug build; pass --release for real numbers"
        );
    }

    let start = Instant::now();
    let results = run_all(&cfg);
    print_table(&results);
    println!(
        "\nCompleted {} benchmarks ({} families, repeat={}) in {:.2}s",
        results.len(),
        cfg.families.len(),
        cfg.repeat,
        start.elapsed().as_secs_f64()
    );

    if let Some(out) = &cfg.out {
        if let Err(err) = fs::create_dir_all(out) {
            eprintln!("error: cannot create {}: {err}", out.display());
            process::exit(1);
        }
        let target = out.join("results.json");
        let tmp = out.join(format!(".results.{}.json.tmp", process::id()));
        let json = render_json(&cfg, &results);
        if let Err(err) =
            fs::write(&tmp, json).and_then(|()| fs::rename(&tmp, &target))
        {
            eprintln!("error: cannot write {}: {err}", target.display());
            process::exit(1);
        }
        println!("Wrote {}", target.display());
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Config, Family, ensure_outside_repo, json_escape, parse_args,
        render_json, repo_root, run_all,
    };
    use std::path::PathBuf;

    #[test]
    fn parse_args_handles_defaults_families_and_errors() {
        let default = parse_args(Vec::<String>::new()).unwrap().unwrap();
        assert_eq!(default.families, Family::ALL);
        assert_eq!(default.repeat, 5);
        assert!(!default.quick);
        assert_eq!(default.out, None);

        let custom = parse_args(
            [
                "--family", "rng", "--family", "shrink", "--repeat", "2",
                "--quick", "--out", "/tmp/x",
            ]
            .into_iter()
            .map(str::to_string),
        )
        .unwrap()
        .unwrap();
        assert_eq!(custom.families, vec![Family::Rng, Family::Shrink]);
        assert_eq!(custom.repeat, 2);
        assert!(custom.quick);
        assert_eq!(custom.out, Some(PathBuf::from("/tmp/x")));

        assert!(
            parse_args(["--repeat", "0"].into_iter().map(str::to_string))
                .is_err()
        );
        assert!(
            parse_args(["--family", "bogus"].into_iter().map(str::to_string))
                .is_err()
        );
    }

    #[test]
    fn out_inside_repo_is_refused() {
        let repo = repo_root();
        assert!(ensure_outside_repo(&repo.join("tmp-bench"), &repo).is_err());
        assert!(
            ensure_outside_repo(&repo.join("nested").join("deep"), &repo)
                .is_err()
        );
        // Traversal via `..` back into the repository must also be refused.
        let repo_name = repo.file_name().expect("repo dir name");
        let traversal = std::env::temp_dir()
            .join("..")
            .join(&repo)
            .join("nested")
            .join("out");
        assert!(ensure_outside_repo(&traversal, &repo).is_err());
        // Traversal out of the repository to a sibling directory is allowed.
        let escaped = repo.join("..").join(format!(
            "{}-bench-outside-nonexistent",
            repo_name.to_string_lossy()
        ));
        assert!(ensure_outside_repo(&escaped, &repo).is_ok());
        assert!(
            ensure_outside_repo(
                &std::env::temp_dir().join("minigun-bench-ok"),
                &repo
            )
            .is_ok()
        );
    }

    #[test]
    fn json_escape_handles_special_chars() {
        assert_eq!(json_escape("a\"b\\c\n\t"), "\"a\\\"b\\\\c\\n\\t\"");
    }

    #[test]
    fn quick_smoke_runs_every_family_and_renders_json() {
        let cfg = Config {
            families: Family::ALL.to_vec(),
            repeat: 1,
            out: None,
            quick: true,
        };
        let results = run_all(&cfg);
        assert!(!results.is_empty());
        let json = render_json(&cfg, &results);
        assert!(json.contains("\"schema_version\": 1"));
        assert!(json.contains("\"stateful\""));
    }
}
