use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;

use crate::checks::core::placement::common::{base_name, directory_of, parent_parts};
use crate::checks::definitions::{FindingScope, PathCheck, PathCheckContext};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::files::path_roles::{VENDORED_DIRECTORIES, holds_test_material};
use crate::imports::paths::splitext;
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "STR-7";
const MOVE_HINT: &str = "move it into the component's assets/ folder, under a type or feature subfolder";
const ASSET_SUFFIXES: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico", ".woff", ".woff2", ".ttf", ".otf", ".eot", ".mp3",
    ".wav", ".mp4", ".webm",
];
const DOCUMENTATION_SUFFIXES: &[&str] = &[".md", ".mdx", ".rst", ".adoc"];
const EXEMPT_FOLDER_NAMES: &str =
    "public static _static res resources wwwroot fastlane src-tauri docs doc documentation screenshots dist build";
const FRAMEWORK_FOLDER_SUFFIXES: &[&str] = &[".xcassets", ".lproj", ".bundle"];

pub const CHECK: PathCheck = PathCheck {
    languages: &[],
    check_id: CHECK_ID,
    anchor: FindingScope::File,
    uses_graph: false,
    title: "Asset Placement",
    summary: concat!(
        "Images, icons, fonts, audio, and video outside an assets/ folder, or loose at the root of assets/. ",
        "Framework locations (public/, static/, Android res/, *.xcassets, Next.js app icons), documentation, ",
        "test fixtures, and dot folders such as .github/ are exempt."
    ),
    run: check_asset_location,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

static GOLDEN_FOLDER_PATTERN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\A.*(snapshots|goldens)\z").ok());
static NEXT_APP_FILE_STEMS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\A(?:favicon|icon|apple-icon|opengraph-image|twitter-image)\d*\z").ok());

fn lower_folders(path: &str) -> Vec<String> {
    parent_parts(path).into_iter().map(str::to_lowercase).collect()
}

fn is_exempt_folder(name: &str) -> bool {
    EXEMPT_FOLDER_NAMES.split_whitespace().any(|exempt| exempt == name)
        || VENDORED_DIRECTORIES.contains(name)
        || name.starts_with('.')
        || FRAMEWORK_FOLDER_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
        || holds_test_material(name)
        || GOLDEN_FOLDER_PATTERN
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(name))
}

fn is_next_app_icon(folders: &[String], stem: &str) -> bool {
    folders.iter().any(|folder| folder == "app")
        && NEXT_APP_FILE_STEMS
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(stem))
}

fn has_assets_folder(folders: &[String]) -> bool {
    folders
        .iter()
        .any(|folder| matches!(folder.as_str(), "assets" | "_assets") || folder.ends_with(".assets"))
}

fn excluded_asset(path: &str, documented: &FxHashSet<String>) -> bool {
    if documented.contains(directory_of(path)) {
        return true;
    }
    let folders = lower_folders(path);
    folders.iter().any(|folder| is_exempt_folder(folder)) || is_next_app_icon(&folders, splitext(base_name(path)).0)
}

fn asset_finding(path: &str, documented: &FxHashSet<String>) -> Option<Finding> {
    if excluded_asset(path, documented) {
        return None;
    }
    let folders = lower_folders(path);
    if !has_assets_folder(&folders) {
        return Some(Finding::code(
            path,
            1,
            CHECK_ID,
            Severity::Error,
            format!(
                "static asset sits outside an assets/ folder; {MOVE_HINT}, or out of the repository if it is generated"
            ),
        ));
    }
    let loose = folders
        .last()
        .is_some_and(|folder| matches!(folder.as_str(), "assets" | "_assets"));
    loose.then(|| {
        Finding::code(
            path,
            1,
            CHECK_ID,
            Severity::Error,
            format!("loose file at the root of assets/; {MOVE_HINT}"),
        )
    })
}

fn asset_extension(path: &str) -> String {
    splitext(path).1.to_lowercase()
}

pub(crate) fn check_asset_location(ctx: &PathCheckContext) -> Vec<Finding> {
    let documented: FxHashSet<String> = ctx
        .files
        .iter()
        .filter(|path| DOCUMENTATION_SUFFIXES.contains(&asset_extension(path).as_str()))
        .map(|path| directory_of(path).to_string())
        .collect();
    ctx.files
        .iter()
        .filter(|path| ASSET_SUFFIXES.contains(&asset_extension(path).as_str()))
        .filter_map(|path| asset_finding(path, &documented))
        .collect()
}

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashMap;

    use super::*;

    fn run(paths: &[&str]) -> Vec<Finding> {
        let files: Vec<String> = paths.iter().map(|path| (*path).to_string()).collect();
        let outcomes = FxHashMap::default();
        check_asset_location(&PathCheckContext {
            files: &files,
            outcomes: &outcomes,
            graph_files: None,
        })
    }

    #[test]
    fn reports_assets_outside_or_loose_in_assets() {
        let findings = run(&[
            "frontend/src/components/acme_logo.png",
            "frontend/Inter-Regular.ttf",
            "frontend/assets/images/acme_logo.png",
            "frontend/assets/acme_logo.png",
        ]);
        assert_eq!(findings.len(), 3);
        assert_eq!(findings[0].severity, Severity::Error);
        assert_eq!(findings[1].severity, Severity::Error);
        assert_eq!(findings[2].severity, Severity::Error);
        assert_eq!(findings[2].path, "frontend/assets/acme_logo.png");
    }

    #[test]
    fn exempts_framework_tests_documentation_and_next_icons() {
        assert!(
            run(&[
                "frontend/public/favicon.ico",
                "frontend/static/acme_logo.svg",
                "android/app/src/main/res/mipmap-hdpi/ic_launcher.png",
                "ios/Billing/Assets.xcassets/AppIcon.appiconset/icon.png",
                "frontend/src/app/favicon.ico",
                "backend/tests/fixtures/scanned_invoice.png",
                "docs/images/architecture.png",
                "billing/README.md",
                "billing/invoice_flow.png",
            ])
            .is_empty()
        );
    }
}
