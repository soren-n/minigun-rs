//! The rich report, as minigun-py's `RichReporter` draws it: a header
//! panel and the table of properties, a progress line per property, a
//! panel for each counterexample found and each failure, a summary line
//! per module, the summary table and the verdict panel.
//!
//! Panels and tables are drawn with rounded box characters; on a
//! terminal, text is coloured with ANSI escape codes. Without colour the
//! report has the layout and text of minigun-py's uncoloured at the same
//! width (a golden test compares them), except as PLAN's phase 4
//! decisions list: the width is `COLUMNS` or 80, not the terminal's; a
//! line or title too long for a panel widens it instead of wrapping or
//! being cut; widths count characters, so double-width characters (CJK)
//! misalign a border; colour has no automatic highlighting; the verdict
//! panel names broken modules; and the verdict line follows it.

use std::fmt::Write as _;
use std::time::Duration;

use super::{
    ModuleReport, Report, describe_outcome, describe_path, format_arguments,
    format_distribution, reproduce_flags,
};
use crate::budget::PropertyPlan;
use crate::search::CounterExample;
use crate::specify::Outcome;

/// Select Graphic Rendition parameters, the styles minigun-py's report
/// uses.
mod sgr {
    pub(super) const PLAIN: &str = "";
    pub(super) const BOLD: &str = "1";
    pub(super) const DIM: &str = "2";
    pub(super) const ITALIC: &str = "3";
    pub(super) const RED: &str = "31";
    pub(super) const GREEN: &str = "32";
    pub(super) const YELLOW: &str = "33";
    pub(super) const CYAN: &str = "36";
    pub(super) const BRIGHT_BLUE: &str = "94";
    pub(super) const BOLD_RED: &str = "1;31";
    pub(super) const BOLD_GREEN: &str = "1;32";
    pub(super) const BOLD_BLUE: &str = "1;34";
    pub(super) const BOLD_CYAN: &str = "1;36";
    pub(super) const BLUE: &str = "34";
}

/// When the rich report is coloured, `--color`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Color {
    /// When stdout is a terminal and `NO_COLOR` is unset or empty.
    #[default]
    Auto,
    /// Always.
    Always,
    /// Never.
    Never,
}

impl Color {
    /// The choice `text` names: `auto`, `always` or `never`.
    pub(crate) fn parse(text: &str) -> Option<Color> {
        match text {
            "auto" => Some(Color::Auto),
            "always" => Some(Color::Always),
            "never" => Some(Color::Never),
            _ => None,
        }
    }

    /// Whether to colour, on a terminal or not, with `NO_COLOR` set to
    /// `no_color`: under `auto`, on a terminal when `NO_COLOR` is unset or
    /// empty, as <https://no-color.org> asks.
    pub(crate) fn styled(
        self,
        terminal: bool,
        no_color: Option<&std::ffi::OsStr>,
    ) -> bool {
        match self {
            Color::Always => true,
            Color::Never => false,
            Color::Auto => {
                terminal && no_color.is_none_or(std::ffi::OsStr::is_empty)
            }
        }
    }
}

/// The width of a panel that is not fitted to its text: `COLUMNS` when
/// it holds a positive number, else 80, as `rich` falls back to.
pub(crate) fn width(columns: Option<&std::ffi::OsStr>) -> usize {
    columns
        .and_then(|columns| columns.to_str()?.trim().parse().ok())
        .filter(|&columns: &usize| columns > 0)
        .unwrap_or(80)
}

/// A piece of a line and its style.
type Span<'a> = (&'a str, &'static str);

/// How a table column aligns its text.
#[derive(Clone, Copy)]
enum Justify {
    Left,
    Right,
    Center,
}

/// A table column: its header, alignment, style, and width when fixed.
struct Column {
    header: &'static str,
    justify: Justify,
    style: &'static str,
    width: Option<usize>,
}

/// A table cell: its text and its own style, the column's when empty.
type Cell = (String, &'static str);

/// The number of characters of `text`, its width on a terminal for all
/// but double-width characters.
fn text_width(text: &str) -> usize {
    text.chars().count()
}

/// `name` cut to `max` characters with an ellipsis, as minigun-py's
/// `_truncate`.
fn truncate(name: &str, max: usize) -> String {
    if text_width(name) <= max {
        return name.to_string();
    }
    let kept: String = name.chars().take(max - 3).collect();
    format!("{kept}...")
}

/// `text` padded with spaces to `width`, as `justify` aligns it.
fn justify(text: &str, width: usize, justify: Justify) -> String {
    let room = width.saturating_sub(text_width(text));
    let (left, right) = match justify {
        Justify::Left => (0, room),
        Justify::Right => (room, 0),
        Justify::Center => (room / 2, room - room / 2),
    };
    format!("{}{text}{}", " ".repeat(left), " ".repeat(right))
}

/// The lines of `text`, an empty last one included, as `rich` splits a
/// panel's text.
fn split_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
}

/// `seconds` as minigun-py writes a duration, `0.123s`.
fn seconds(duration: Duration) -> String {
    format!("{:.3}s", duration.as_secs_f64())
}

/// Draws the rich report, coloured or not.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Painter {
    /// Whether text is coloured.
    pub(crate) styled: bool,
    /// The width of panels that are not fitted to their text.
    pub(crate) width: usize,
}

impl Painter {
    /// The painter for stdout under `color`.
    pub(crate) fn detect(color: Color) -> Painter {
        use std::io::IsTerminal as _;
        let no_color = std::env::var_os("NO_COLOR");
        let columns = std::env::var_os("COLUMNS");
        Painter {
            styled: color
                .styled(std::io::stdout().is_terminal(), no_color.as_deref()),
            width: width(columns.as_deref()),
        }
    }

    /// `text` in `style`.
    fn paint(&self, text: &str, style: &str) -> String {
        if !self.styled || style.is_empty() || text.is_empty() {
            return text.to_string();
        }
        format!("\x1b[{style}m{text}\x1b[0m")
    }

    /// `spans` painted one after the other.
    fn line(&self, spans: &[Span]) -> String {
        spans
            .iter()
            .map(|(text, style)| self.paint(text, style))
            .collect()
    }

    /// A panel around `lines`, each one style, with `title` in its top
    /// border: as wide as the widest line when `fit`, else at least the
    /// painter's width, as minigun-py's `Panel.fit` and `Panel`.
    fn panel(
        &self,
        title: Option<&str>,
        lines: &[Span],
        border: &'static str,
        fit: bool,
    ) -> String {
        let inner = lines
            .iter()
            .map(|(text, _)| text_width(text))
            .max()
            .unwrap_or(0);
        let mut width = if fit {
            inner + 4
        } else {
            self.width.max(inner + 4)
        };
        // A title wider than the panel widens it, where `rich` cuts it.
        if let Some(title) = title {
            width = width.max(text_width(title) + 6);
        }
        let top = match title {
            Some(title) => format!(
                "╭─ {title} {}╮",
                "─".repeat(width - 5 - text_width(title))
            ),
            None => format!("╭{}╮", "─".repeat(width - 2)),
        };
        let mut out = vec![self.paint(&top, border)];
        // An empty panel has one empty line, as `rich` draws it.
        let empty: &[Span] = &[("", sgr::PLAIN)];
        let lines = if lines.is_empty() { empty } else { lines };
        for &(text, style) in lines {
            let pad = " ".repeat(width - 4 - text_width(text));
            out.push(format!(
                "{}{}{pad}{}",
                self.paint("│ ", border),
                self.paint(text, style),
                self.paint(" │", border)
            ));
        }
        out.push(self.paint(&format!("╰{}╯", "─".repeat(width - 2)), border));
        out.join("\n")
    }

    /// A table with `title` centred above it, a header row and `sections`
    /// of rows parted by rules, as minigun-py's `Table` with
    /// `box.ROUNDED`.
    fn table(
        &self,
        title: &str,
        columns: &[Column],
        sections: &[Vec<Vec<Cell>>],
    ) -> String {
        let widths: Vec<usize> = columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                column.width.unwrap_or_else(|| {
                    sections
                        .iter()
                        .flatten()
                        .map(|row| text_width(&row[index].0))
                        .chain([text_width(column.header)])
                        .max()
                        .unwrap_or(0)
                })
            })
            .collect();
        let rule = |left: &str, middle: &str, right: &str| {
            let parts: Vec<String> =
                widths.iter().map(|width| "─".repeat(width + 2)).collect();
            format!("{left}{}{right}", parts.join(middle))
        };
        let row = |cells: Vec<(String, &'static str)>| {
            let parts: Vec<String> = cells
                .iter()
                .zip(columns)
                .zip(&widths)
                .map(|(((text, style), column), &width)| {
                    let style = if style.is_empty() {
                        column.style
                    } else {
                        style
                    };
                    format!(
                        " {} ",
                        self.paint(
                            &justify(text, width, column.justify),
                            style
                        )
                    )
                })
                .collect();
            format!("│{}│", parts.join("│"))
        };
        let total = widths.iter().map(|width| width + 3).sum::<usize>() + 1;
        let mut out = vec![
            self.paint(&justify(title, total, Justify::Center), sgr::ITALIC),
            rule("╭", "┬", "╮"),
            row(columns
                .iter()
                .map(|column| (column.header.to_string(), sgr::BOLD))
                .collect()),
        ];
        // As `rich`, an empty section draws no second rule.
        for (index, section) in sections.iter().enumerate() {
            if index > 0 && section.is_empty() {
                continue;
            }
            out.push(rule("├", "┼", "┤"));
            out.extend(section.iter().map(|cells| row(cells.clone())));
        }
        out.push(rule("╰", "┴", "╯"));
        out.join("\n")
    }

    /// The start of a run: the header panel, with the budget and the
    /// seed, and the table of properties, each with the size of its
    /// domain and its attempt limit.
    pub(crate) fn header(
        &self,
        seed: u64,
        time_budget: Duration,
        plans: &[PropertyPlan],
    ) -> String {
        let settings = format!(
            "Time Budget: {:.1}s | Seed: {seed}",
            time_budget.as_secs_f64()
        );
        let panel = self.panel(
            None,
            &[
                ("Minigun Property-Based Testing", sgr::BOLD_BLUE),
                (&settings, sgr::DIM),
            ],
            sgr::BLUE,
            true,
        );
        let columns = [
            Column {
                header: "Property",
                justify: Justify::Left,
                style: sgr::YELLOW,
                width: Some(40),
            },
            Column {
                header: "Domain Size",
                justify: Justify::Right,
                style: sgr::BRIGHT_BLUE,
                width: None,
            },
            Column {
                header: "Attempt Limit",
                justify: Justify::Right,
                style: sgr::CYAN,
                width: None,
            },
        ];
        let rows = plans
            .iter()
            .map(|plan| {
                vec![
                    (truncate(&plan.desc, 40), sgr::PLAIN),
                    (plan.cardinality.to_string(), sgr::PLAIN),
                    (plan.attempt_limit.to_string(), sgr::PLAIN),
                ]
            })
            .collect();
        let table = self.table("Properties", &columns, &[rows]);
        format!("{panel}\n\n{table}")
    }

    /// A line reporting a broken module, in red.
    pub(crate) fn broken(&self, line: &str) -> String {
        self.paint(line, sgr::RED)
    }

    /// The line naming a module about to run, after an empty line.
    pub(crate) fn module_start(&self, name: &str) -> String {
        format!(
            "\n{}",
            self.paint(&format!("Testing module: {name}"), sgr::BOLD_CYAN)
        )
    }

    /// The start of a property's progress line, which its outcome ends.
    pub(crate) fn running(&self, desc: &str) -> String {
        self.line(&[
            ("  ", ""),
            ("Running:", sgr::YELLOW),
            (" ", ""),
            (desc, ""),
        ])
    }

    /// A counterexample found, before shrinking: the end of the progress
    /// line, a panel of its arguments, and the start of the line the
    /// outcome ends.
    pub(crate) fn found(&self, desc: &str, example: &CounterExample) -> String {
        let found = format!(
            "counter example found on attempt {}, shrinking",
            example.attempt + 1
        );
        let arguments = format_arguments(example);
        let lines: Vec<Span> = split_lines(&arguments)
            .map(|line| (line, sgr::PLAIN))
            .collect();
        format!(
            " {}\n{}\n{}",
            self.paint(&found, sgr::RED),
            self.panel(Some("Found"), &lines, sgr::RED, false),
            self.line(&[
                ("  ", ""),
                ("Shrinking:", sgr::YELLOW),
                (" ", ""),
                (desc, "")
            ])
        )
    }

    /// The line telling where a property's new counterexample was
    /// recorded, as minigun-py's rich reporter prints it.
    pub(crate) fn recorded(&self, file: &str) -> String {
        self.paint(&format!("  Recorded in {file}"), sgr::DIM)
    }

    /// A panel showing tail-capped `stdout`/`stderr` captured from a failing
    /// process-mode worker.
    pub(crate) fn captured(&self, output: &str) -> String {
        let normalized = output.replace("\r\n", "\n").replace('\r', "\n");
        let trimmed = normalized.trim_end_matches('\n');
        let lines: Vec<Span> = split_lines(trimmed)
            .map(|line| (line, sgr::PLAIN))
            .collect();
        self.panel(Some("Captured output"), &lines, sgr::RED, false)
    }

    /// The end of a property's progress line: its verdict, attempts
    /// (out of `limit` when it stopped short of its attempt limit),
    /// discards and duration; then its label distribution and, when it
    /// failed, a panel of why with the flags that reproduce it, and one of
    /// its shrink path when `verbose`.
    pub(crate) fn ended(
        &self,
        outcome: &Outcome,
        limit: Option<usize>,
        module: &str,
        seed: u64,
        verbose: bool,
    ) -> String {
        let mut detail = String::new();
        if outcome.replayed > 0 {
            let _ = write!(detail, "{} replayed, ", outcome.replayed);
        }
        let _ = write!(detail, "{}", outcome.attempts);
        if let Some(limit) = limit {
            let _ = write!(detail, "/{limit}");
        }
        detail.push_str(" attempts");
        if outcome.discards > 0 {
            let _ = write!(detail, ", {} discarded", outcome.discards);
        }
        let _ = write!(detail, ", {}", seconds(outcome.duration));
        let (status, style) = if outcome.holds {
            ("PASS", sgr::GREEN)
        } else {
            ("FAIL", sgr::RED)
        };
        let mut out = format!(
            " {} {}",
            self.paint(status, style),
            self.paint(&format!("({detail})"), sgr::DIM)
        );
        if let Some(distribution) = format_distribution(outcome) {
            for line in distribution.lines() {
                out.push('\n');
                out.push_str(&self.paint(&format!("      {line}"), sgr::DIM));
            }
        }
        if !outcome.holds {
            let why = describe_outcome(outcome);
            let flags = format!(
                "Reproduce with: {}",
                reproduce_flags(seed, module, &outcome.desc)
            );
            let lines: Vec<Span> = split_lines(&why)
                .chain([flags.as_str()])
                .map(|line| (line, sgr::PLAIN))
                .collect();
            out.push('\n');
            out.push_str(&self.panel(Some("Failure"), &lines, sgr::RED, false));
            let path = outcome
                .counter_example
                .as_ref()
                .filter(|_| verbose)
                .and_then(describe_path);
            if let Some(path) = path {
                let lines: Vec<Span> =
                    split_lines(&path).map(|line| (line, sgr::PLAIN)).collect();
                out.push('\n');
                out.push_str(&self.panel(
                    Some("Shrink path"),
                    &lines,
                    sgr::RED,
                    false,
                ));
            }
        }
        out
    }

    /// A module's summary line: whether its properties held, how many,
    /// and the time they took.
    pub(crate) fn module_end(&self, module: &ModuleReport) -> String {
        let status = if module.holds() {
            self.paint("ALL PASSED", sgr::BOLD_GREEN)
        } else {
            self.paint(&format!("{} FAILED", module.failed()), sgr::BOLD_RED)
        };
        let detail = format!(
            "({}/{} tests, {})",
            module.outcomes.len() - module.failed(),
            module.outcomes.len(),
            seconds(module.duration())
        );
        format!("  {status} {}", self.paint(&detail, sgr::DIM))
    }

    /// The end of a run, `elapsed` after it started: after an empty
    /// line, the summary table, a row per module and the totals; after
    /// another, the verdict panel, with the run time against the budget,
    /// the properties that stopped short of their attempt limit and, on
    /// failure, the seed that reproduces the run.
    pub(crate) fn summary(&self, report: &Report, elapsed: Duration) -> String {
        format!(
            "\n{}\n\n{}",
            self.summary_table(report, elapsed),
            self.verdict(report, elapsed)
        )
    }

    /// The summary table: a row per module, and the totals.
    fn summary_table(&self, report: &Report, elapsed: Duration) -> String {
        let columns = [
            ("Module", Justify::Left, sgr::CYAN),
            ("Tests", Justify::Center, sgr::PLAIN),
            ("Passed", Justify::Center, sgr::GREEN),
            ("Failed", Justify::Center, sgr::RED),
            ("Duration", Justify::Center, sgr::PLAIN),
            ("Status", Justify::Center, sgr::PLAIN),
        ]
        .map(|(header, justify, style)| Column {
            header,
            justify,
            style,
            width: None,
        });
        let status = |holds: bool| {
            if holds {
                ("PASS".to_string(), sgr::GREEN)
            } else {
                ("FAIL".to_string(), sgr::RED)
            }
        };
        let rows = report
            .modules
            .iter()
            .map(|module| {
                let failed = module.failed();
                let total = module.outcomes.len();
                vec![
                    (module.name.clone(), sgr::PLAIN),
                    (total.to_string(), sgr::PLAIN),
                    ((total - failed).to_string(), sgr::PLAIN),
                    (failed.to_string(), sgr::PLAIN),
                    (seconds(module.duration()), sgr::PLAIN),
                    status(module.holds()),
                ]
            })
            .collect();
        let total: usize = report
            .modules
            .iter()
            .map(|module| module.outcomes.len())
            .sum();
        let failed: usize =
            report.modules.iter().map(ModuleReport::failed).sum();
        let holds = report.holds();
        let (verdict, _) = status(holds);
        let totals = vec![
            ("TOTAL".to_string(), sgr::BOLD),
            (total.to_string(), sgr::BOLD),
            ((total - failed).to_string(), sgr::BOLD_GREEN),
            (failed.to_string(), sgr::BOLD_RED),
            (seconds(elapsed), sgr::BOLD),
            (
                verdict,
                if holds {
                    sgr::BOLD_GREEN
                } else {
                    sgr::BOLD_RED
                },
            ),
        ];
        self.table("Test Summary", &columns, &[rows, vec![totals]])
    }

    /// The verdict panel: whether the run held, broken modules, the run
    /// time against the budget, the properties that stopped short of
    /// their attempt limit and, on failure, the seed that reproduces the
    /// run.
    fn verdict(&self, report: &Report, elapsed: Duration) -> String {
        let total: usize = report
            .modules
            .iter()
            .map(|module| module.outcomes.len())
            .sum();
        let failed: usize =
            report.modules.iter().map(ModuleReport::failed).sum();
        let holds = report.holds();

        let budget = report.time_budget.as_secs_f64();
        let first = if holds {
            format!("All {total} tests passed")
        } else {
            format!("{failed} of {total} tests failed")
        };
        let broken =
            report.modules.iter().filter(|module| module.broken).count();
        let broken = match broken {
            0 => None,
            1 => Some("1 module broken: its spec() panicked".to_string()),
            count => {
                Some(format!("{count} modules broken: their spec() panicked"))
            }
        };
        let run_time = format!(
            "Run time: {:.3}s / {budget:.1}s ({:.1}%)",
            elapsed.as_secs_f64(),
            100.0 * elapsed.as_secs_f64() / budget
        );
        let short = report
            .modules
            .iter()
            .flat_map(|module| &module.outcomes)
            .filter(|outcome| report.short_of_limit(outcome).is_some())
            .count();
        let short = (short > 0).then(|| {
            format!(
                "{short} of {total} properties stopped short of their \
                 attempt limit"
            )
        });
        let reproduce = format!("Reproduce with: --seed {}", report.seed);
        let mut lines: Vec<Span> = vec![(
            &first,
            if holds {
                sgr::BOLD_GREEN
            } else {
                sgr::BOLD_RED
            },
        )];
        if let Some(broken) = &broken {
            lines.push((broken, sgr::RED));
        }
        lines.push((&run_time, sgr::DIM));
        if let Some(short) = &short {
            lines.push((short, sgr::YELLOW));
        }
        if !holds {
            lines.push((&reproduce, sgr::DIM));
        }
        let border = if holds { sgr::GREEN } else { sgr::RED };
        self.panel(None, &lines, border, true)
    }
}

#[cfg(test)]
mod tests {
    use super::{Color, Justify, Painter, justify, truncate, width};
    use crate::report::tests::golden_report;
    use std::ffi::OsStr;
    use std::time::Duration;

    const PLAIN: Painter = Painter {
        styled: false,
        width: 80,
    };

    /// The report minigun-py's rich reporter wrote `golden/report-rich.txt`
    /// from, for the golden data, with a counterexample found for
    /// `fails 'x'` before shrinking.
    fn transcript(painter: Painter, verbose: bool) -> String {
        let report = golden_report();
        let module = &report.modules[0];
        let mut out =
            painter.header(report.seed, report.time_budget, &report.plans);
        out.push('\n');
        out.push_str(&painter.module_start(&module.name));
        out.push('\n');
        for outcome in &module.outcomes {
            out.push_str(&painter.running(&outcome.desc));
            if outcome.desc == "fails 'x'" {
                let mut found = outcome.counter_example.clone().unwrap();
                found.arguments[0].value = "7".into();
                found.arguments[1].value = "[1, 2, 3]".into();
                out.push_str(&painter.found(&outcome.desc, &found));
            }
            let limit = report.short_of_limit(outcome);
            out.push_str(&painter.ended(
                outcome,
                limit,
                &module.name,
                report.seed,
                verbose,
            ));
            out.push('\n');
            if let Some(file) = report.recorded.get(&outcome.desc) {
                out.push_str(&painter.recorded(file));
                out.push('\n');
            }
        }
        out.push_str(&painter.module_end(module));
        out.push('\n');
        out.push_str(&painter.summary(&report, Duration::from_secs(4)));
        out.push('\n');
        out
    }

    #[test]
    fn the_rich_report_is_drawn_as_minigun_py_draws_it() {
        let expected =
            include_str!("../golden/report-rich.txt").replace("\r\n", "\n");
        assert_eq!(transcript(PLAIN, false), expected);
    }

    #[test]
    fn a_verbose_rich_report_draws_shrink_paths_as_minigun_py_does() {
        let expected = include_str!("../golden/report-rich-verbose.txt")
            .replace("\r\n", "\n");
        assert_eq!(transcript(PLAIN, true), expected);
    }

    /// `text` without its ANSI escape codes.
    fn strip(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn colour_changes_nothing_but_escape_codes() {
        let styled = transcript(
            Painter {
                styled: true,
                ..PLAIN
            },
            true,
        );
        assert!(styled.contains("\x1b[1;34mMinigun"));
        assert!(!transcript(PLAIN, false).contains('\x1b'));
        assert_eq!(strip(&styled), transcript(PLAIN, true));
    }

    #[test]
    fn panels_widen_for_long_lines_and_keep_their_borders_aligned() {
        let long = "x".repeat(100);
        let panel = PLAIN.panel(
            Some("Failure"),
            &[(&long, ""), ("short", "")],
            "",
            false,
        );
        let widths: Vec<usize> =
            panel.lines().map(|line| line.chars().count()).collect();
        assert_eq!(widths, vec![104; 4]);
        let narrow = Painter { width: 20, ..PLAIN };
        let fitted = narrow.panel(None, &[("ab", "")], "", true);
        assert_eq!(fitted.lines().next(), Some("╭────╮"));
        let wide = narrow.panel(Some("T"), &[("ab", "")], "", false);
        assert_eq!(wide.lines().next(), Some("╭─ T ──────────────╮"));
    }

    #[test]
    fn titles_widen_narrow_panels_and_empty_lines_are_kept() {
        let narrow = Painter { width: 8, ..PLAIN };
        let panel = narrow.panel(Some("Failure"), &[("x", "")], "", false);
        let widths: Vec<usize> =
            panel.lines().map(|line| line.chars().count()).collect();
        assert_eq!(widths, vec![13; 3], "{panel}");
        let empty = PLAIN.panel(None, &[], "", true);
        assert_eq!(empty, "╭──╮\n│  │\n╰──╯");
        let lines: Vec<&str> = super::split_lines("a\r\nb\n").collect();
        assert_eq!(lines, ["a", "b", ""]);
    }

    #[test]
    fn long_descriptions_are_truncated_and_cells_justified() {
        assert_eq!(truncate(&"a".repeat(40), 40), "a".repeat(40));
        assert_eq!(
            truncate(&"é".repeat(41), 40),
            format!("{}...", "é".repeat(37))
        );
        assert_eq!(justify("ab", 5, Justify::Left), "ab   ");
        assert_eq!(justify("ab", 5, Justify::Right), "   ab");
        assert_eq!(justify("ab", 5, Justify::Center), " ab  ");
        assert_eq!(justify("abcdef", 5, Justify::Center), "abcdef");
    }

    #[test]
    fn colour_follows_the_flag_then_the_terminal_and_no_color() {
        let set = Some(OsStr::new("1"));
        let empty = Some(OsStr::new(""));
        assert!(Color::Auto.styled(true, None));
        assert!(Color::Auto.styled(true, empty));
        assert!(!Color::Auto.styled(true, set));
        assert!(!Color::Auto.styled(false, None));
        assert!(Color::Always.styled(false, set));
        assert!(!Color::Never.styled(true, None));
        assert_eq!(Color::parse("always"), Some(Color::Always));
        assert_eq!(Color::parse("red"), None);
    }

    #[test]
    fn the_width_is_columns_or_80() {
        assert_eq!(width(None), 80);
        assert_eq!(width(Some(OsStr::new("120"))), 120);
        assert_eq!(width(Some(OsStr::new(" 100 "))), 100);
        assert_eq!(width(Some(OsStr::new("0"))), 80);
        assert_eq!(width(Some(OsStr::new("wide"))), 80);
    }
}
