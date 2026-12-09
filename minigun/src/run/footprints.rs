//! Footprint recording and change-based selection lifecycle for a run.

use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead as _;
use std::path::{Path, PathBuf};

use crate::changes;
use crate::footprint::{self, Footprint};
use crate::process::{FootprintRecorder, ProcessSummary};
use crate::report::ChangesReport;
use crate::specify::{self, Spec};

use super::cli::{
    ExecutionPlan, FootprintPlan, FootprintSelect, FootprintSource,
};

/// Active footprint state for a run.
pub(super) enum FootprintState {
    Inactive,
    Record {
        path: PathBuf,
        root: PathBuf,
        existing: BTreeMap<String, Footprint>,
        recorder: Option<FootprintRecorder>,
    },
    Select {
        path: PathBuf,
        root: PathBuf,
        existing: BTreeMap<String, Footprint>,
        recorder: Option<FootprintRecorder>,
        changes_report: Box<ChangesReport>,
    },
}

impl FootprintState {
    pub(super) fn take_recorder(&mut self) -> Option<FootprintRecorder> {
        match self {
            FootprintState::Inactive => None,
            FootprintState::Record { recorder, .. }
            | FootprintState::Select { recorder, .. } => recorder.take(),
        }
    }

    pub(super) fn changes_report(&self) -> Option<&ChangesReport> {
        match self {
            FootprintState::Select { changes_report, .. } => {
                Some(changes_report)
            }
            FootprintState::Inactive | FootprintState::Record { .. } => None,
        }
    }

    pub(super) fn into_changes_report(self) -> Option<ChangesReport> {
        match self {
            FootprintState::Select { changes_report, .. } => {
                Some(*changes_report)
            }
            FootprintState::Inactive | FootprintState::Record { .. } => None,
        }
    }
}

fn expand_changed_paths(raw: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for item in raw {
        if item == "-" {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let line = line.map_err(|error| {
                    format!(
                        "Could not read --changed paths from stdin: {error}"
                    )
                })?;
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    paths.push(PathBuf::from(trimmed));
                }
            }
        } else {
            paths.push(PathBuf::from(item));
        }
    }
    Ok(paths)
}

pub(super) type PreparedFootprints<'a> = (Vec<(&'a str, Spec)>, FootprintState);

pub(super) fn prepare_footprints<'a>(
    specs: Vec<(&'a str, Spec)>,
    execution: &ExecutionPlan,
) -> Result<PreparedFootprints<'a>, String> {
    let (select, record_path, can_refresh) = match execution {
        ExecutionPlan::Threads { footprints: None }
        | ExecutionPlan::Processes {
            footprints: None, ..
        } => return Ok((specs, FootprintState::Inactive)),
        ExecutionPlan::Threads {
            footprints: Some(select),
        } => (Some(select), None, false),
        ExecutionPlan::Processes {
            footprints: Some(FootprintPlan::Record(path)),
            ..
        } => (None, Some(path.as_path()), true),
        ExecutionPlan::Processes {
            footprints: Some(FootprintPlan::Select(select)),
            ..
        } => (Some(select), None, true),
    };

    let fp_path = select.map_or_else(
        || record_path.expect("record or select").to_path_buf(),
        |s| s.path.clone(),
    );
    let root = std::env::current_dir().map_err(|error| {
        format!(
            "Could not determine current directory for --footprints: {error}"
        )
    })?;
    let existing =
        footprint::load(&fp_path).map_err(|error| error.to_string())?;

    if let Some(select) = select {
        let recorder = can_refresh
            .then(|| footprint::find_llvm_tools().ok())
            .flatten()
            .map(|tools| FootprintRecorder {
                tools,
                project_root: root.clone(),
            });
        return prepare_selection(
            specs, fp_path, root, existing, recorder, select,
        );
    }

    let tools =
        footprint::find_llvm_tools().map_err(|error| error.to_string())?;
    let recorder = Some(FootprintRecorder {
        tools,
        project_root: root.clone(),
    });
    Ok((
        specs,
        FootprintState::Record {
            path: fp_path,
            root,
            existing,
            recorder,
        },
    ))
}

fn prepare_selection<'a>(
    specs: Vec<(&'a str, Spec)>,
    path: PathBuf,
    root: PathBuf,
    existing: BTreeMap<String, Footprint>,
    recorder: Option<FootprintRecorder>,
    select: &FootprintSelect,
) -> Result<PreparedFootprints<'a>, String> {
    let changes = match &select.source {
        FootprintSource::Since(reference) => {
            changes::since(&root, reference)
                .map_err(|error| error.to_string())?
        }
        FootprintSource::Changed(raw) => {
            let paths = expand_changed_paths(raw)?;
            changes::listed(&root, paths).map_err(|error| error.to_string())?
        }
    };
    let descs: Vec<String> = specs
        .iter()
        .flat_map(|(_, spec)| specify::collect(spec))
        .map(|p| p.desc().to_string())
        .collect();
    let considered = descs.len();
    let selection = footprint::affected(
        &existing,
        &root,
        &changes,
        descs.iter().map(String::as_str),
    );
    let pruned: Vec<(&'a str, Spec)> = specs
        .into_iter()
        .filter_map(|(name, spec)| {
            Some((
                name,
                specify::select(&spec, |prop| {
                    selection.selected.contains(prop.desc())
                })?,
            ))
        })
        .collect();
    let changes_report = ChangesReport {
        changes,
        selection,
        considered,
        note: None,
    };
    Ok((
        pruned,
        FootprintState::Select {
            path,
            root,
            existing,
            recorder,
            changes_report: Box::new(changes_report),
        },
    ))
}

fn save_updated_footprints(
    path: &Path,
    root: &Path,
    existing: &BTreeMap<String, Footprint>,
    recorded: &BTreeMap<String, (String, Vec<String>)>,
    all_module_props: &BTreeMap<String, BTreeSet<String>>,
    errors: &mut Vec<String>,
) {
    let updated = footprint::update(existing, root, recorded, all_module_props);
    if let Err(error) = footprint::save(path, &updated) {
        errors.push(error.to_string());
    }
}

pub(super) fn finalize_footprints(
    state: FootprintState,
    summary: &ProcessSummary,
    prop_modules: &BTreeMap<String, String>,
    all_module_props: &BTreeMap<String, BTreeSet<String>>,
    ran_any: bool,
    errors: &mut Vec<String>,
) -> Option<ChangesReport> {
    if matches!(state, FootprintState::Inactive) {
        return None;
    }
    let recorded: BTreeMap<String, (String, Vec<String>)> = summary
        .recorded_files
        .iter()
        .filter_map(|(desc, files)| {
            let module = prop_modules.get(desc)?.clone();
            Some((desc.clone(), (module, files.clone())))
        })
        .collect();
    match state {
        FootprintState::Inactive => None,
        FootprintState::Record {
            path,
            root,
            existing,
            ..
        } => {
            errors.extend(summary.footprint_errors.iter().cloned());
            if ran_any && !summary.any_profraw && summary.any_no_profraw {
                errors.push(
                    "No coverage profiles were written: build with \
                     LLVM_PROFILE_FILE=/dev/null RUSTFLAGS=\"-C \
                     instrument-coverage\" to record footprints"
                        .to_string(),
                );
            }
            if errors.is_empty() {
                save_updated_footprints(
                    &path,
                    &root,
                    &existing,
                    &recorded,
                    all_module_props,
                    errors,
                );
            }
            None
        }
        FootprintState::Select {
            path,
            root,
            existing,
            mut changes_report,
            ..
        } => {
            if summary.any_profraw {
                errors.extend(summary.footprint_errors.iter().cloned());
                if summary.footprint_errors.is_empty() {
                    save_updated_footprints(
                        &path,
                        &root,
                        &existing,
                        &recorded,
                        all_module_props,
                        errors,
                    );
                }
            } else if ran_any {
                changes_report.note = Some(
                    "Footprints not updated (build with -C \
                     instrument-coverage and llvm-tools to refresh)"
                        .to_string(),
                );
            }
            Some(*changes_report)
        }
    }
}
