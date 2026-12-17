use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;

use crate::checks::core::placement::common::{base_name, finding, parent_parts};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::path_roles::{VENDORED_DIRECTORIES, holds_test_material};
use crate::imports::paths::{dirname, splitext};
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "STR-7";
const MOVE_HINT: &str = "move it into the component's assets/ folder, under a type or feature subfolder";
const ASSET_SUFFIXES: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico", ".woff", ".woff2", ".ttf", ".otf", ".eot", ".mp3",
    ".wav", ".mp4", ".webm",
];
const DOCUMENTATION_SUFFIXES: &[&str] = &[".md", ".mdx", ".rst", ".adoc"];
const EXEMPT_FOLDER_NAMES: &[&str] = &[
    "public",
    "static",
    "_static",
    "res",
    "resources",
    "wwwroot",
    "fastlane",
    "src-tauri",
    "docs",
    "doc",
    "documentation",
    "screenshots",
    "dist",
    "build",
];
const FRAMEWORK_FOLDER_SUFFIXES: &[&str] = &[".xcassets", ".lproj", ".bundle"];

static GOLDEN_FOLDER_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A.*(snapshots|goldens)\z").expect("golden folder regex"));
static NEXT_APP_FILE_STEMS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(?:favicon|icon|apple-icon|opengraph-image|twitter-image)\d*\z").expect("Next app icon regex")
});

fn is_exempt_folder(name: &str) -> bool {
    EXEMPT_FOLDER_NAMES.contains(&name)
        || VENDORED_DIRECTORIES.contains(name)
        || name.starts_with('.')
        || FRAMEWORK_FOLDER_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
        || holds_test_material(name)
        || GOLDEN_FOLDER_PATTERN.is_match(name)
}

fn asset_finding(path: &str, documented_folders: &FxHashSet<String>) -> Option<Finding> {
    let parent = dirname(path);
    let parent = if parent.is_empty() { "." } else { parent };
    if documented_folders.contains(parent) {
        return None;
    }
    let folders: Vec<String> = parent_parts(path).into_iter().map(str::to_lowercase).collect();
    let name = base_name(path);
    let stem = splitext(name).0;
    if folders.iter().any(|folder| is_exempt_folder(folder))
        || (folders.iter().any(|folder| folder == "app") && NEXT_APP_FILE_STEMS.is_match(stem))
    {
        return None;
    }
    if !folders
        .iter()
        .any(|folder| matches!(folder.as_str(), "assets" | "_assets") || folder.ends_with(".assets"))
    {
        return Some(finding(
            path,
            1,
            CHECK_ID,
            Severity::Error,
            format!(
                "static asset sits outside an assets/ folder; {MOVE_HINT}, or out of the repository if it is generated"
            ),
        ));
    }
    if folders
        .last()
        .is_some_and(|folder| matches!(folder.as_str(), "assets" | "_assets"))
    {
        return Some(finding(
            path,
            1,
            CHECK_ID,
            Severity::Warning,
            format!("loose file at the root of assets/; {MOVE_HINT}"),
        ));
    }
    None
}

pub(crate) fn check_asset_location(ctx: &PathCheckContext) -> Vec<Finding> {
    let mut assets = Vec::new();
    let mut documented = FxHashSet::default();
    for raw in ctx.files {
        let suffix = splitext(raw).1.to_lowercase();
        if ASSET_SUFFIXES.contains(&suffix.as_str()) {
            assets.push(raw.as_str());
        } else if DOCUMENTATION_SUFFIXES.contains(&suffix.as_str()) {
            let parent = dirname(raw);
            documented.insert(if parent.is_empty() {
                ".".to_string()
            } else {
                parent.to_string()
            });
        }
    }
    assets
        .into_iter()
        .filter_map(|path| asset_finding(path, &documented))
        .collect()
}

pub(crate) const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Asset Placement",
    summary: "Images, icons, fonts, audio, and video outside an assets/ folder, or loose at the root of assets/. Framework locations (public/, static/, Android res/, *.xcassets, Next.js app icons), documentation, test fixtures, and dot folders such as .github/ are exempt.",
    run: check_asset_location,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::core::placement::common::test_support::{context, no_outcomes};

    fn run(paths: &[&str]) -> Vec<Finding> {
        let files: Vec<String> = paths.iter().map(|path| (*path).to_string()).collect();
        let outcomes = no_outcomes();
        check_asset_location(&context(&files, &outcomes))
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
        assert_eq!(findings[2].severity, Severity::Warning);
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
