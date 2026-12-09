//! Rustup `llvm-tools` discovery and `.profraw` coverage extraction.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::json::{self, Json, get};

use super::{FootprintError, project_files};

/// Toolchain-matched `llvm-profdata` and `llvm-cov` binaries.
#[derive(Clone, Debug)]
pub(crate) struct LlvmTools {
    profdata: PathBuf,
    cov: PathBuf,
}

/// Locate the rustup `llvm-tools` binaries matching the active `rustc`.
pub(crate) fn find_llvm_tools() -> Result<LlvmTools, FootprintError> {
    let rustc = std::env::var_os("RUSTC")
        .unwrap_or_else(|| std::ffi::OsString::from("rustc"));
    let sysroot_out = Command::new(&rustc)
        .args(["--print", "sysroot"])
        .output()
        .map_err(|error| {
            FootprintError::new(format!(
                "Could not run `rustc --print sysroot` to locate llvm-tools: \
                 {error}"
            ))
        })?;
    if !sysroot_out.status.success() {
        return Err(FootprintError::new(
            "`rustc --print sysroot` failed; cannot locate llvm-tools",
        ));
    }
    let sysroot =
        PathBuf::from(String::from_utf8_lossy(&sysroot_out.stdout).trim());
    let version_out = Command::new(&rustc).arg("-vV").output().ok();
    let host = version_out.as_ref().and_then(|out| {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("host: "))
            .map(str::trim)
            .map(ToString::to_string)
    });

    let profdata_name = if cfg!(windows) {
        "llvm-profdata.exe"
    } else {
        "llvm-profdata"
    };
    let cov_name = if cfg!(windows) {
        "llvm-cov.exe"
    } else {
        "llvm-cov"
    };

    let mut candidate_bins = Vec::new();
    if let Some(triple) = host {
        candidate_bins
            .push(sysroot.join("lib").join("rustlib").join(triple).join("bin"));
    }
    if let Ok(entries) = fs::read_dir(sysroot.join("lib").join("rustlib")) {
        for entry in entries.flatten() {
            let bin = entry.path().join("bin");
            if !candidate_bins.contains(&bin) {
                candidate_bins.push(bin);
            }
        }
    }
    for bin in candidate_bins {
        let profdata = bin.join(profdata_name);
        let cov = bin.join(cov_name);
        if profdata.is_file() && cov.is_file() {
            return Ok(LlvmTools { profdata, cov });
        }
    }
    Err(FootprintError::new(
        "Recording footprints requires rustup's llvm-tools component \
         (`llvm-profdata` and `llvm-cov`). Install it with:\n  \
         rustup component add llvm-tools",
    ))
}

/// Extract the covered project files from one worker's `.profraw` profile.
pub(crate) fn extract_covered_files(
    tools: &LlvmTools,
    exe: &Path,
    profraw: &Path,
    root: &Path,
) -> Result<Vec<String>, FootprintError> {
    let profdata = profraw.with_extension("profdata");
    let merge = Command::new(&tools.profdata)
        .args(["merge", "-sparse"])
        .arg(profraw)
        .arg("-o")
        .arg(&profdata)
        .output()
        .map_err(|error| {
            FootprintError::new(format!(
                "Could not run {}: {error}",
                tools.profdata.display()
            ))
        })?;
    if !merge.status.success() {
        let _ = fs::remove_file(&profdata);
        return Err(FootprintError::new(format!(
            "llvm-profdata merge failed: {}",
            String::from_utf8_lossy(&merge.stderr).trim()
        )));
    }
    let export = Command::new(&tools.cov)
        .args(["export", "--summary-only"])
        .arg(exe)
        .arg("--instr-profile")
        .arg(&profdata)
        .output();
    let _ = fs::remove_file(&profdata);
    let export = export.map_err(|error| {
        FootprintError::new(format!(
            "Could not run {}: {error}",
            tools.cov.display()
        ))
    })?;
    if !export.status.success() {
        return Err(FootprintError::new(format!(
            "llvm-cov export failed: {}",
            String::from_utf8_lossy(&export.stderr).trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&export.stdout);
    let filenames = parse_cov_export_files(&stdout)?;
    let kept = project_files(root, &filenames);
    if !filenames.is_empty() && kept.is_empty() {
        return Err(FootprintError::new(format!(
            "No covered source files resolved under {} (check current \
             working directory or --remap-path-prefix)",
            root.display()
        )));
    }
    Ok(kept)
}

/// Parse the filenames with `summary.regions.covered > 0` from `llvm-cov
/// export --summary-only` JSON output.
fn parse_cov_export_files(text: &str) -> Result<Vec<String>, FootprintError> {
    let parsed = json::parse(text).map_err(|error| {
        FootprintError::new(format!(
            "Could not parse llvm-cov export JSON: {error}"
        ))
    })?;
    let Json::Object(top) = &parsed else {
        return Err(FootprintError::new(
            "llvm-cov export JSON was not an object",
        ));
    };
    let Some(Json::Array(data)) = get(top, "data") else {
        return Err(FootprintError::new(
            "llvm-cov export JSON missing `data` array",
        ));
    };
    let mut covered = Vec::new();
    for entry in data {
        let Json::Object(obj) = entry else {
            continue;
        };
        let Some(Json::Array(files)) = get(obj, "files") else {
            continue;
        };
        for file in files {
            let Json::Object(fobj) = file else {
                continue;
            };
            let Some(Json::Str(name)) = get(fobj, "filename") else {
                continue;
            };
            let Some(Json::Object(summary)) = get(fobj, "summary") else {
                continue;
            };
            let Some(Json::Object(regions)) = get(summary, "regions") else {
                continue;
            };
            if matches!(get(regions, "covered"), Some(Json::Int(n)) if *n > 0) {
                covered.push(name.clone());
            }
        }
    }
    Ok(covered)
}

#[cfg(test)]
mod tests {
    use super::parse_cov_export_files;

    #[test]
    fn parse_cov_export_keeps_only_covered_files() {
        let sample = r#"{
            "data": [{
                "files": [
                    {"filename": "/proj/src/hit.rs", "summary": {"regions": {"count": 10, "covered": 3}}},
                    {"filename": "/proj/src/miss.rs", "summary": {"regions": {"count": 5, "covered": 0}}}
                ]
            }]
        }"#;
        assert_eq!(
            parse_cov_export_files(sample).unwrap(),
            vec!["/proj/src/hit.rs"]
        );
    }
}
