//! `muxr.v1` codegen: every `.proto` under `proto/` -> `$OUT_DIR/muxr.v1.rs` (included by
//! `src/net/proto.rs`), then `assets/themes/catalog.toml` -> `$OUT_DIR/theme_catalog.rs`
//! (included by `src/ui/themes/catalog.rs`).

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const THEME_CATALOG: &str = "assets/themes/catalog.toml";
const RESERVED_THEME_IDS: [&str; 2] = ["muxr-dark", "muxr-light"];
const ANSI_LEN: usize = 16;
const ACCENT_SLOTS: std::ops::RangeInclusive<i64> = 1..=14;

type BuildResult<T> = Result<T, Box<dyn std::error::Error>>;

fn is_kebab_id(id: &str) -> bool {
    !id.is_empty()
        && id.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn parse_hex(theme: &str, key: &str, value: &str) -> BuildResult<u32> {
    let digits = value
        .strip_prefix('#')
        .filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| {
            format!("theme `{theme}`: key `{key}` is not a #rrggbb colour: {value:?}")
        })?;
    Ok(u32::from_str_radix(digits, 16)?)
}

fn string_key<'a>(table: &'a toml::Table, theme: &str, key: &str) -> BuildResult<&'a str> {
    table
        .get(key)
        .ok_or_else(|| format!("theme `{theme}`: missing key `{key}`"))?
        .as_str()
        .ok_or_else(|| format!("theme `{theme}`: key `{key}` must be a string").into())
}

fn colour_key(table: &toml::Table, theme: &str, key: &str) -> BuildResult<u32> {
    parse_hex(theme, key, string_key(table, theme, key)?)
}

fn theme_entry(
    table: &toml::Table,
    index: usize,
    seen: &mut HashSet<String>,
) -> BuildResult<String> {
    let placeholder = format!("#{}", index + 1);
    let id = string_key(table, &placeholder, "id")?;
    if !is_kebab_id(id) {
        return Err(format!("theme `{id}`: key `id` must be lowercase kebab-case ASCII").into());
    }
    if RESERVED_THEME_IDS.contains(&id) {
        return Err(format!("theme `{id}`: key `id` is reserved for a built-in theme").into());
    }
    if !seen.insert(id.to_owned()) {
        return Err(format!("theme `{id}`: key `id` is a duplicate").into());
    }
    let mode = match string_key(table, id, "mode")? {
        "dark" => "Dark",
        "light" => "Light",
        other => return Err(format!("theme `{id}`: key `mode` is unknown: {other:?}").into()),
    };
    let accent = table
        .get("accent")
        .ok_or_else(|| format!("theme `{id}`: missing key `accent`"))?
        .as_integer()
        .filter(|a| ACCENT_SLOTS.contains(a))
        .ok_or_else(|| format!("theme `{id}`: key `accent` must be an integer in 1..=14"))?;
    let ansi = table
        .get("ansi")
        .ok_or_else(|| format!("theme `{id}`: missing key `ansi`"))?
        .as_array()
        .filter(|a| a.len() == ANSI_LEN)
        .ok_or_else(|| format!("theme `{id}`: key `ansi` must be an array of 16 colours"))?;
    let mut ansi_hex = Vec::with_capacity(ANSI_LEN);
    for value in ansi {
        let value = value
            .as_str()
            .ok_or_else(|| format!("theme `{id}`: key `ansi` must hold strings"))?;
        ansi_hex.push(format!("0x{:06x}", parse_hex(id, "ansi", value)?));
    }

    let mut out = String::new();
    writeln!(out, "    ThemeSpec {{")?;
    writeln!(out, "        id: {id:?},")?;
    for key in ["family", "name"] {
        writeln!(out, "        {key}: {:?},", string_key(table, id, key)?)?;
    }
    writeln!(out, "        mode: ThemeMode::{mode},")?;
    writeln!(out, "        accent: {accent},")?;
    for key in ["license", "source"] {
        writeln!(out, "        {key}: {:?},", string_key(table, id, key)?)?;
    }
    for key in ["background", "foreground", "cursor", "selection"] {
        writeln!(out, "        {key}: 0x{:06x},", colour_key(table, id, key)?)?;
    }
    writeln!(out, "        ansi: [{}],", ansi_hex.join(", "))?;
    writeln!(out, "    }},")?;
    Ok(out)
}

fn theme_catalog(out_dir: &Path) -> BuildResult<()> {
    println!("cargo::rerun-if-changed={THEME_CATALOG}");
    let text = std::fs::read_to_string(THEME_CATALOG)?;
    let root: toml::Table = text.parse().map_err(|e| format!("{THEME_CATALOG}: {e}"))?;
    let themes = root
        .get("theme")
        .and_then(toml::Value::as_array)
        .ok_or_else(|| format!("{THEME_CATALOG}: missing `[[theme]]` tables"))?;

    let mut seen = HashSet::new();
    let mut generated = String::from("pub(crate) static COMMUNITY: &[ThemeSpec] = &[\n");
    for (index, theme) in themes.iter().enumerate() {
        let table = theme
            .as_table()
            .ok_or_else(|| format!("{THEME_CATALOG}: theme #{} is not a table", index + 1))?;
        generated.push_str(&theme_entry(table, index, &mut seen)?);
    }
    generated.push_str("];\n");
    std::fs::write(out_dir.join("theme_catalog.rs"), generated)?;
    Ok(())
}

/// Collects `.proto` files under `dir` recursively, skipping names that start with `.`.
fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        {
            continue;
        }
        if path.is_dir() {
            collect(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "proto") {
            out.push(path);
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let include = Path::new("proto");

    // Without this the vendored protos could change and Cargo would still hand the
    // compiler a stale `$OUT_DIR/muxr.v1.rs`.
    println!("cargo::rerun-if-changed={}", include.display());

    let mut files = Vec::new();
    collect(include, &mut files)?;
    files.sort();

    let mut names = Vec::new();
    for file in &files {
        println!("cargo::rerun-if-changed={}", file.display());
        names.push(file.strip_prefix(include)?.to_path_buf());
    }

    let descriptors = protox::compile(&names, [include])?;

    tonic_prost_build::configure()
        .build_client(true)
        .build_server(true)
        .compile_fds(descriptors)?;

    theme_catalog(Path::new(&std::env::var("OUT_DIR")?))?;

    Ok(())
}
