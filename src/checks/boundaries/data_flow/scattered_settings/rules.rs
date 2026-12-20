use crate::syntax::ParsedFile;

pub const SETTINGS_FILE_STEMS: &[&str] = &["config", "settings"];
pub const TOOL_CONFIG_PREFIXES: &[&str] = &[
    "astro",
    "babel",
    "capacitor",
    "craco",
    "cypress",
    "docusaurus",
    "drizzle",
    "electron",
    "electron-builder",
    "electron.vite",
    "esbuild",
    "eslint",
    "expo",
    "gatsby",
    "jest",
    "knip",
    "metro",
    "next",
    "nuxt",
    "playwright",
    "postcss",
    "prettier",
    "prisma",
    "remix",
    "rollup",
    "rsbuild",
    "rspack",
    "storybook",
    "svelte",
    "tailwind",
    "tsup",
    "uno",
    "vite",
    "vitest",
    "webpack",
    "windi",
];

pub fn is_settings_file(parsed: &ParsedFile, allow_tool_configs: bool) -> bool {
    let path = parsed.pure_path();
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
    let in_settings_dir = path.parent().is_some_and(|parent| {
        parent
            .components()
            .any(|part| SETTINGS_FILE_STEMS.contains(&part.as_os_str().to_string_lossy().as_ref()))
    });
    in_settings_dir
        || SETTINGS_FILE_STEMS.contains(&stem)
        || (allow_tool_configs
            && stem.ends_with(".config")
            && TOOL_CONFIG_PREFIXES.contains(&stem.trim_end_matches(".config")))
}
