//! Module and property selection for harness runs and `--examples`.

use crate::specify::{self, Prop, Spec};

use super::Module;
use super::cli::{RUN_NAME, SelectionFilter};

/// Errors that stop a run before it starts, and a note after them.
pub(super) type Refusal = (Vec<String>, Option<String>);

/// The modules `--modules` names, in the order named and each once, or
/// all; errors naming the unknown names, noting the modules there are.
pub(super) fn select_modules(
    modules: &[Module],
    names: &[String],
) -> Result<Vec<Module>, Refusal> {
    if names.is_empty() {
        return Ok(modules.to_vec());
    }
    let find = |name: &str| modules.iter().find(|(known, _)| *known == name);
    let unknown: Vec<String> = names
        .iter()
        .filter(|name| find(name).is_none())
        .map(|name| format!("Module '{name}' not found."))
        .collect();
    if !unknown.is_empty() {
        let mut available: Vec<&str> =
            modules.iter().map(|(name, _)| *name).collect();
        available.sort_unstable();
        return Err((
            unknown,
            Some(format!("Available modules: {}", available.join(", "))),
        ));
    }
    let mut selected: Vec<Module> = Vec::new();
    for name in names {
        let module = *find(name).expect("every name is known");
        if !selected.iter().any(|(known, _)| *known == module.0) {
            selected.push(module);
        }
    }
    Ok(selected)
}

/// The specifications pruned to the properties `filter`'s patterns and exact
/// filters select, less those its `--skip` filters skip, without modules none
/// of whose properties is kept. Without patterns and filters, or with the
/// exact filter [`RUN_NAME`], every property is selected. An error names the
/// patterns and filters that match no property; a `--skip` filter that matches
/// none skips nothing, as libtest's.
pub(super) fn select_properties<'a>(
    specs: Vec<(&'a str, Spec)>,
    filter: &SelectionFilter,
) -> Result<Vec<(&'a str, Spec)>, Vec<String>> {
    let (patterns, exact) = (&filter.select, &filter.exact);
    let whole = exact.iter().any(|item| item == RUN_NAME);
    let names: Vec<&String> =
        exact.iter().filter(|item| *item != RUN_NAME).collect();
    let skipped = |prop: &Prop| {
        filter.skip.iter().any(|skip| {
            if filter.exact_mode {
                prop.desc() == skip.as_str()
            } else {
                prop.desc().contains(skip.as_str())
            }
        })
    };
    let prune = |specs: Vec<(&'a str, Spec)>, keep: &dyn Fn(&Prop) -> bool| {
        specs
            .into_iter()
            .filter_map(|(name, spec)| {
                Some((name, specify::select(&spec, |prop| keep(prop))?))
            })
            .collect()
    };
    if patterns.is_empty() && names.is_empty() {
        return Ok(prune(specs, &|prop| !skipped(prop)));
    }
    let descs: Vec<&str> = specs
        .iter()
        .flat_map(|(_, spec)| specify::collect(spec))
        .map(Prop::desc)
        .collect();
    let mut errors = Vec::new();
    let quoted = |unmatched: Vec<&String>| {
        unmatched
            .iter()
            .map(|text| format!("'{text}'"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let uncontained: Vec<&String> = patterns
        .iter()
        .filter(|pattern| !descs.iter().any(|desc| desc.contains(*pattern)))
        .collect();
    if !uncontained.is_empty() {
        errors.push(format!(
            "No property description contains {} (cargo test passes a \
             filter to every test target: add --lib or --test NAME to run \
             one target)",
            quoted(uncontained)
        ));
    }
    let unnamed: Vec<&String> = names
        .iter()
        .copied()
        .filter(|name| !descs.contains(&name.as_str()))
        .collect();
    if !unnamed.is_empty() {
        errors.push(format!("No property description is {}", quoted(unnamed)));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let selected = |prop: &Prop| {
        whole
            || patterns
                .iter()
                .any(|pattern| prop.desc().contains(pattern.as_str()))
            || names.iter().any(|name| prop.desc() == name.as_str())
    };
    Ok(prune(specs, &|prop| selected(prop) && !skipped(prop)))
}
