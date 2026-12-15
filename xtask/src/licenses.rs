//! `cargo xtask licenses` (M9.166): the license and notice files of the crates in the programs, as one text file that
//! every package carries beside NOTICE. MIT, BSD, ISC, Apache and the like ask that their notice goes with the binaries;
//! NOTICE names by hand what the Crafting Apps' crates bring along, this file has the rest.
//!
//! - Which crates: `cargo tree`, with the features and targets the release builds have; normal dependencies only, and no
//!   procedural macros (they run while building and are not in the programs). `cargo metadata` says where each one's
//!   files are.
//! - Their texts: every license and notice file in the crate's own folder, and, for a crate in a git repository, beside
//!   it up to the repository's root; and the notices inside the data files some are made from (Wayland's protocols, the
//!   Adobe Glyph List). Equal texts are written once.
//! - A crate that comes without a license file gets the standard text of the license its Cargo.toml names. The check
//!   fails when there is none here, when a crate leaves no choice that AGENTS.md rule 4 allows, and when a file in it is
//!   under a license that rule does not allow.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::Result;
use crate::assets::ALLOWED_LICENSES;

/// The name of the file in the packages.
pub const FILE_NAME: &str = "THIRD-PARTY-LICENSES.txt";

/// What .github/workflows/release.yml builds for.
const RELEASE_TARGETS: &[&str] = &[
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "riscv64gc-unknown-linux-gnu",
];

const PROGRAMS: &[&str] = &["disccraft", "disccraft-cli"];

/// The standard texts, for crates that come without a license file. The first that a crate offers is taken: Apache-2.0
/// asks for no copyright line of the crate's own.
const STANDARD_TEXTS: &[(&str, &str)] = &[
    ("Apache-2.0", include_str!("../../LICENSE-APACHE")),
    ("BSD-3-Clause", include_str!("licenses/BSD-3-Clause.txt")),
    ("BSL-1.0", include_str!("licenses/BSL-1.0.txt")),
    ("MIT", include_str!("licenses/MIT.txt")),
    ("MPL-2.0", include_str!("licenses/MPL-2.0.txt")),
];

/// Files in crates under a license that AGENTS.md rule 4 does not allow, which are not in the programs: the crate and the
/// file in it.
const NOT_IN_THE_PROGRAMS: &[(&str, &str)] = &[
    // KDE's protocol for who draws a window's frame (LGPL-2.1-or-later). Of this crate's protocols smithay-client-toolkit,
    // its only user here, takes the input method's alone.
    ("wayland-protocols-misc", "protocols/server-decoration.xml"),
];

/// A shorter text is no license but says where the licenses are (ISC's, the shortest, has about 700 characters).
const SHORTEST_LICENSE: usize = 400;

/// Folders of a crate that are not in the program.
const SKIPPED_FOLDERS: &[&str] = &[
    "target",
    "test",
    "tests",
    "testdata",
    "test_data",
    "test-data",
    "fixtures",
    "bench",
    "benches",
    "example",
    "examples",
    "fuzz",
    "doc",
    "docs",
    "node_modules",
];

/// Endings of files that are about licenses but hold none (`license.rs`, `license-check.sh`).
const CODE_EXTENSIONS: &[&str] = &[
    "rs",
    "toml",
    "lock",
    "json",
    "yml",
    "yaml",
    "py",
    "sh",
    "ps1",
    "js",
    "ts",
    "c",
    "h",
    "cc",
    "cpp",
    "hpp",
    "html",
    "css",
    "svg",
    "png",
    "hbs",
    "in",
    "attribution",
];

/// One crate that is in the programs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Package {
    name: String,
    version: String,
    /// cargo's source (`registry+https://...`, `git+https://...?rev=...#<commit>`).
    source: String,
    folder: PathBuf,
    /// The license expression of its Cargo.toml.
    license: String,
    /// The license file its Cargo.toml names.
    license_file: Option<PathBuf>,
    authors: Vec<String>,
}

impl Package {
    /// Where its source code is (MPL-2.0 asks to say so).
    fn place(&self) -> String {
        match self.source.strip_prefix("git+") {
            Some(git) => {
                let (address, commit) = git.split_once('#').unwrap_or((git, ""));
                let address = address.split('?').next().unwrap_or(address);
                format!("{address} at {commit}")
            }
            None => format!("https://crates.io/crates/{}/{}", self.name, self.version),
        }
    }
}

/// `cargo xtask licenses [--target <triple>]... [--out <file>]`: without a target for all the release builds have.
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    let mut targets = Vec::new();
    let mut out = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let value = rest.next();
        match (arg.as_str(), value) {
            ("--target", Some(target)) => targets.push(target.clone()),
            ("--out", Some(path)) => out = Some(PathBuf::from(path)),
            _ => {
                return Err(
                    "usage: cargo xtask licenses [--target <triple>]... [--out <file>]".to_string(),
                );
            }
        }
    }
    if targets.is_empty() {
        targets = RELEASE_TARGETS.iter().map(|t| (*t).to_string()).collect();
    }
    let out = match out {
        Some(path) => path,
        None => root.join("target").join("licenses").join(FILE_NAME),
    };
    let packages = packages(root, &targets)?;
    let (text, texts) = document(&packages, &targets)?;
    if let Some(folder) = out.parent().filter(|folder| !folder.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder)
            .map_err(|error| format!("failed to make {}: {error}", folder.display()))?;
    }
    std::fs::write(&out, &text)
        .map_err(|error| format!("failed to write {}: {error}", out.display()))?;
    println!(
        "licenses: {} crates, {texts} texts, {} KB: {}",
        packages.len(),
        text.len() / 1000,
        out.display()
    );
    Ok(())
}

/// The crates in the programs for `targets`, without DiscCraft's own, in the order of their names.
fn packages(root: &Path, targets: &[String]) -> Result<Vec<Package>> {
    let mut args = vec![
        "tree",
        "--locked",
        "--edges",
        "normal,no-proc-macro",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ];
    for program in PROGRAMS {
        args.extend(["--package", program]);
    }
    for target in targets {
        args.extend(["--target", target]);
    }
    let tree = cargo_output(root, &args)?;

    let mut args = vec!["metadata", "--locked", "--format-version", "1"];
    for target in targets {
        args.extend(["--filter-platform", target]);
    }
    let metadata: serde_json::Value = serde_json::from_str(&cargo_output(root, &args)?)
        .map_err(|error| format!("cargo metadata is not JSON: {error}"))?;
    let known: Vec<Package> = metadata
        .get("packages")
        .and_then(|packages| packages.as_array())
        .map(|packages| packages.iter().filter_map(package_of).collect())
        .unwrap_or_default();

    let mut found = Vec::new();
    for line in tree_packages(&tree) {
        let package = known
            .iter()
            .find(|package| is_line_of(&line, package))
            .ok_or_else(|| format!("licenses: cargo metadata does not have \"{line}\""))?;
        // DiscCraft's own crates have no source.
        if !package.source.is_empty() {
            found.push(package.clone());
        }
    }
    Ok(found)
}

/// The packages in the lines of `cargo tree --prefix none --format {p}`, once each: without the " (*)" that marks a
/// package listed before, nor the escape codes of colour, should cargo colour them after all (M9.171).
fn tree_packages(tree: &str) -> BTreeSet<String> {
    tree.lines()
        .map(|line| {
            without_escapes(line)
                .trim_end()
                .trim_end_matches(" (*)")
                .to_string()
        })
        .filter(|line| !line.is_empty())
        .collect()
}

/// `text` without the terminal's escape codes (`ESC [ … m` for colour).
fn without_escapes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            plain.push(c);
        } else if chars.next() == Some('[') {
            // A control sequence ends at its first character from '@' to '~'.
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }
    plain
}

/// The standard output of `cargo <args>`, never coloured: the release workflow sets `CARGO_TERM_COLOR=always`, and
/// `cargo tree` then wrapped its " (*)" in escape codes (M9.171).
fn cargo_output(root: &Path, args: &[&str]) -> Result<String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let command = format!("cargo {}", args.first().copied().unwrap_or_default());
    let output = crate::without_xtask_env(&mut Command::new(cargo))
        .args(["--color", "never"])
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|error| format!("failed to run {command}: {error}"))?;
    if !output.status.success() {
        return Err(format!("{command} failed"));
    }
    String::from_utf8(output.stdout).map_err(|error| format!("{command}: {error}"))
}

fn package_of(package: &serde_json::Value) -> Option<Package> {
    let text = |key: &str| {
        package
            .get(key)
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_string()
    };
    Some(Package {
        name: package.get("name")?.as_str()?.to_string(),
        version: package.get("version")?.as_str()?.to_string(),
        source: text("source"),
        folder: Path::new(package.get("manifest_path")?.as_str()?)
            .parent()?
            .to_path_buf(),
        license: text("license"),
        license_file: package
            .get("license_file")
            .and_then(|file| file.as_str())
            .map(PathBuf::from),
        authors: package
            .get("authors")
            .and_then(|authors| authors.as_array())
            .map(|authors| {
                authors
                    .iter()
                    .filter_map(|author| author.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// Whether `line` of `cargo tree` is `package`: `<name> v<version>`, for a crate of a git repository with its address and
/// the start of its commit after it in brackets, for one of DiscCraft's own with its folder.
fn is_line_of(line: &str, package: &Package) -> bool {
    let Some(rest) = line
        .strip_prefix(package.name.as_str())
        .and_then(|rest| rest.strip_prefix(" v"))
        .and_then(|rest| rest.strip_prefix(package.version.as_str()))
    else {
        return false;
    };
    match rest
        .strip_prefix(" (")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        Some(place) if place.contains("://") => package
            .source
            .strip_prefix("git+")
            .is_some_and(|source| source.starts_with(place)),
        Some(_) => package.source.is_empty(),
        None => rest.is_empty() && package.source.starts_with("registry+"),
    }
}

/// A text of one or more crates: its words (equal texts differ in line ends and wrapping at most), and where it is from.
struct Text {
    body: String,
    title: String,
    used: usize,
}

/// The whole file, and how many texts are in it. An error lists every crate that cannot be in it.
fn document(packages: &[Package], targets: &[String]) -> Result<(String, usize)> {
    let mut texts: Vec<Text> = Vec::new();
    let mut numbers: BTreeMap<String, usize> = BTreeMap::new();
    let mut problems = Vec::new();
    let mut list = String::new();
    for package in packages {
        let name = format!("{} {}", package.name, package.version);
        let choices = choices(&package.license);
        let allowed: Vec<&Vec<String>> = choices
            .iter()
            .filter(|choice| {
                !choice.is_empty()
                    && choice
                        .iter()
                        .all(|id| ALLOWED_LICENSES.contains(&id.as_str()))
            })
            .collect();
        let own_text = package.license.is_empty() && package.license_file.is_some();
        if allowed.is_empty() && !own_text {
            problems.push(format!(
                "{name}: \"{}\" has no choice that AGENTS.md rule 4 allows",
                package.license
            ));
            continue;
        }
        let mut found = files_of(package);
        // The text of a choice that is not taken.
        if choices.iter().flatten().any(|id| id.contains("GPL")) {
            found.retain(|file| !is_gnu(&file.text));
        }
        for file in &found {
            if let Some(license) = other_license(file) {
                problems.push(format!(
                    "{name}: {} is under {license}, which AGENTS.md rule 4 does not allow. If the programs do not have \
                     it, name it in NOT_IN_THE_PROGRAMS (xtask/src/licenses.rs)",
                    file.name
                ));
            }
        }
        let mut note = String::new();
        if allowed.len() < choices.len() {
            let ids: Vec<String> = allowed.iter().map(|choice| choice.join(" and ")).collect();
            let _ = write!(note, "used under {}", ids.join(" or "));
        }
        if !found.iter().any(|file| file.kind == Kind::License) {
            match standard_texts(&allowed) {
                Some(standard) => {
                    let ids: Vec<&str> = standard.iter().map(|(id, _)| *id).collect();
                    note = format!(
                        "used under {}; comes without a license file, so the standard text is here",
                        ids.join(" and ")
                    );
                    if !package.authors.is_empty() {
                        let _ = write!(note, ". Its authors: {}", package.authors.join(", "));
                    }
                    found.extend(standard.iter().map(|(id, text)| NoticeFile {
                        name: format!("The standard text of {id}"),
                        text: tidy(text),
                        kind: Kind::License,
                    }));
                }
                None => {
                    problems.push(format!(
                        "{name}: no license file in {}, and xtask/src/licenses.rs has no standard text of \"{}\"",
                        package.folder.display(),
                        package.license
                    ));
                    continue;
                }
            }
        }
        let mut used = BTreeSet::new();
        for file in found {
            let words = file.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let next = texts.len();
            let number = *numbers.entry(words).or_insert(next);
            if number == next {
                texts.push(Text {
                    body: file.text,
                    title: if file.name.starts_with("The standard") {
                        file.name
                    } else {
                        format!("{} of {name}", file.name)
                    },
                    used: 0,
                });
            }
            if used.insert(number)
                && let Some(text) = texts.get_mut(number)
            {
                text.used = text.used.saturating_add(1);
            }
        }
        let used: Vec<String> = used
            .iter()
            .map(|number| format!("[{}]", number.saturating_add(1)))
            .collect();
        let _ = writeln!(list, "{name}  ({})  {}", package.license, used.join(" "));
        let _ = writeln!(list, "    {}", package.place());
        if !note.is_empty() {
            let _ = writeln!(list, "    {note}");
        }
    }
    if !problems.is_empty() {
        return Err(format!("licenses:\n{}", problems.join("\n")));
    }

    let mut out = String::from(
        "Licenses of the software in DiscCraft\n\
         =====================================\n\n\
         DiscCraft's own license is in LICENSE-MIT and LICENSE-APACHE. Its programs, disccraft and disccraft-cli, also\n\
         contain the Rust crates listed here. Under each one's name is where the source code of that version is, and this\n\
         file has the license and notice files it comes with. NOTICE says more about the parts that are not crates (fonts,\n\
         icons, themes, tables) and about the Crafting Apps' crates. A license file may name more than the programs\n\
         contain, such as a crate's test data.\n\n\
         Made by \"cargo xtask licenses\" for:\n",
    );
    for target in targets {
        let _ = writeln!(out, "    {target}");
    }
    let _ = write!(
        out,
        "\nThe programs also contain the Rust standard library, Copyright (c) The Rust Project Developers\n\
         (https://thanks.rust-lang.org), offered under the Apache License, Version 2.0 (LICENSE-APACHE beside this file) or\n\
         the MIT License, with tables of Unicode, Inc. under the Unicode License V3 (NOTICE has it). The file\n\
         COPYRIGHT-library.html of the Rust toolchain has the notices of every part of it.\n\n\n\
         {} crates, with the numbers of their texts\n\
         ------------------------------------------\n\n{list}",
        packages.len()
    );
    for (index, text) in texts.iter().enumerate() {
        let more = text.used.saturating_sub(1);
        let _ = write!(
            out,
            "\n\n{}\n[{}] {}{}\n{}\n\n{}\n",
            "=".repeat(100),
            index.saturating_add(1),
            text.title,
            match more {
                0 => String::new(),
                _ if text.title.starts_with("The standard") => String::new(),
                1 => ", and of one more crate".to_string(),
                _ => format!(", and of {more} more crates"),
            },
            "=".repeat(100),
            text.body
        );
    }
    Ok((out, texts.len()))
}

/// A license or notice file of a crate.
#[derive(Debug, PartialEq, Eq)]
struct NoticeFile {
    /// Its path in the crate.
    name: String,
    text: String,
    kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// It holds a license.
    License,
    /// A notice or a list of authors alone.
    Notice,
    /// The notice inside a data file ([`notice_in`]).
    Data,
}

/// The license of `file` that AGENTS.md rule 4 does not allow, if it has one.
fn other_license(file: &NoticeFile) -> Option<String> {
    if is_gnu(&file.text) {
        return Some("a GNU license".to_string());
    }
    if file.kind != Kind::Data {
        return None;
    }
    let (_, id) = file
        .text
        .lines()
        .find_map(|line| line.split_once("SPDX-License-Identifier:"))?;
    let allowed = choices(id).iter().any(|choice| {
        choice
            .iter()
            .all(|id| ALLOWED_LICENSES.contains(&id.as_str()))
    });
    (!allowed).then(|| id.trim().to_string())
}

/// Whether `text` is one of the GNU General Public Licenses (the Lesser and the Affero ones too).
fn is_gnu(text: &str) -> bool {
    let start: String = text.chars().take(400).collect();
    let start = start.to_ascii_uppercase();
    start.contains("GNU ") && start.contains("GENERAL PUBLIC LICENSE")
}

fn files_of(package: &Package) -> Vec<NoticeFile> {
    let mut paths = Vec::new();
    let mut notices = Vec::new();
    collect(&package.folder, false, 0, &mut paths, &mut notices);
    // A crate of a git repository with several has its license beside it, at the root.
    if package.source.starts_with("git+") {
        paths.extend(files_above(&package.folder));
    }
    if let Some(file) = &package.license_file {
        paths.push(package.folder.join(file));
    }
    // Its path in the crate; a file beside the crate goes by its name.
    let name_of = |path: &Path| {
        path.strip_prefix(&package.folder).map_or_else(
            |_| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            },
            |inside| inside.to_string_lossy().replace('\\', "/"),
        )
    };
    let in_programs = |name: &str| {
        !NOT_IN_THE_PROGRAMS
            .iter()
            .any(|(of, file)| *of == package.name && *file == name)
    };
    let mut seen = BTreeSet::new();
    let mut files = Vec::new();
    for path in paths {
        let name = name_of(&path);
        let Some(text) = read_text(&path).filter(|_| in_programs(&name)) else {
            continue;
        };
        let named = package
            .license_file
            .as_ref()
            .is_some_and(|file| path.ends_with(file));
        if !text.is_empty() && seen.insert(path) {
            files.push(NoticeFile {
                kind: if named || (text.len() >= SHORTEST_LICENSE && holds_license(&name)) {
                    Kind::License
                } else {
                    Kind::Notice
                },
                name,
                text,
            });
        }
    }
    for path in notices {
        let name = name_of(&path);
        if let Some(text) = notice_in(&path).filter(|_| in_programs(&name)) {
            files.push(NoticeFile {
                name: format!("The notice in {name}"),
                text,
                kind: Kind::Data,
            });
        }
    }
    files
}

/// The notice inside a data file that code is made from: the `<copyright>` of a Wayland protocol, the comment a table
/// begins with.
fn notice_in(path: &Path) -> Option<String> {
    let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
    let notice = if path.extension().is_some_and(|extension| extension == "xml") {
        let (_, rest) = text.split_once("<copyright>")?;
        let (inside, _) = rest.split_once("</copyright>")?;
        tidy(
            &inside
                .replace("<![CDATA[", "")
                .replace("]]>", "")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&"),
        )
    } else {
        let comment: Vec<&str> = text
            .lines()
            .take_while(|line| line.starts_with('#'))
            .collect();
        tidy(&comment.join("\n"))
    };
    notice.contains("Copyright").then_some(notice)
}

/// Whether a file of this name, which [`is_notice_name`] took, is a license: not a NOTICE or a list of authors alone.
fn holds_license(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let file = name.rsplit('/').next().unwrap_or(&name);
    !["notice", "authors", "copyright", "patents"]
        .iter()
        .any(|start| file.starts_with(start))
}

/// The license files in `folder` and the folders in it, without other crates' and without what is no part of the program;
/// and in `data` the data files, which may have a notice inside ([`notice_in`]).
fn collect(
    folder: &Path,
    in_licenses: bool,
    depth: usize,
    found: &mut Vec<PathBuf>,
    data: &mut Vec<PathBuf>,
) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if path.is_dir() {
            if depth < 12
                && !name.starts_with('.')
                && !SKIPPED_FOLDERS.contains(&name.as_str())
                && !path.join("Cargo.toml").exists()
            {
                // A folder of nothing but licenses (REUSE's LICENSES/MIT.txt).
                let licenses = matches!(name.as_str(), "licenses" | "licences");
                collect(&path, licenses, depth.saturating_add(1), found, data);
            }
        } else if is_notice_name(&name) || (in_licenses && !is_code(&name)) {
            found.push(path);
        } else if name.ends_with(".xml") || name.ends_with(".txt") {
            data.push(path);
        }
    }
}

/// The license files beside a crate of a git repository, in each folder from the crate's up to the repository's root.
fn files_above(folder: &Path) -> Vec<PathBuf> {
    let is_root = |folder: &Path| folder.join(".cargo-ok").exists() || folder.join(".git").exists();
    let mut found = Vec::new();
    let mut inside = folder;
    for _ in 0..8 {
        if is_root(inside) {
            return found;
        }
        let Some(above) = inside.parent() else {
            break;
        };
        if let Ok(entries) = std::fs::read_dir(above) {
            let mut files: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file()
                        && path.file_name().is_some_and(|name| {
                            is_notice_name(&name.to_string_lossy().to_ascii_lowercase())
                        })
                })
                .collect();
            files.sort();
            found.extend(files);
        }
        inside = above;
    }
    // No repository's root: not this crate's files.
    Vec::new()
}

/// Whether a file of this name (in lower case) holds a license or a notice.
fn is_notice_name(name: &str) -> bool {
    const STARTS: &[&str] = &[
        "copying",
        "copyright",
        "notice",
        "unlicense",
        "patents",
        "authors",
        "ofl",
        "ufl",
        "third-party",
        "third_party",
        "thirdparty",
    ];
    !is_code(name)
        && (STARTS.iter().any(|start| name.starts_with(start))
            || name.contains("license")
            || name.contains("licence"))
}

fn is_code(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| CODE_EXTENSIONS.contains(&extension))
}

/// A license file's text. A file that only names another one is a link of the repository, which git checks out as a
/// text file on Windows: the text is the other one's.
fn read_text(path: &Path) -> Option<String> {
    let read = |path: &Path| {
        std::fs::read(path)
            .ok()
            .filter(|bytes| !bytes.contains(&0))
            .map(|bytes| tidy(&String::from_utf8_lossy(&bytes)))
    };
    let text = read(path)?;
    if text.len() < 200 && !text.contains('\n') {
        let linked = path.parent()?.join(&text);
        if linked.is_file() {
            return read(&linked);
        }
    }
    Some(text)
}

/// The text with LF line ends, without spaces at its lines' ends and empty lines at its own.
fn tidy(text: &str) -> String {
    let lines: Vec<&str> = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim_end)
        .collect();
    lines.join("\n").trim_matches('\n').to_string()
}

/// The standard texts of one of `choices`, the first all of whose licenses have one here, in the order of
/// [`STANDARD_TEXTS`].
fn standard_texts(choices: &[&Vec<String>]) -> Option<Vec<(&'static str, &'static str)>> {
    choices
        .iter()
        .filter_map(|choice| {
            let found: Option<Vec<usize>> = choice
                .iter()
                .map(|id| STANDARD_TEXTS.iter().position(|(known, _)| known == id))
                .collect();
            found.filter(|found| !found.is_empty())
        })
        .min()
        .map(|found| {
            found
                .iter()
                .filter_map(|index| STANDARD_TEXTS.get(*index).copied())
                .collect()
        })
}

/// What a license expression lets one choose from, each choice with all the licenses it asks to keep: `MIT OR Apache-2.0`
/// is two choices of one, `(MIT OR Apache-2.0) AND IJG` two of two. The old `/` reads as OR. None for an expression that
/// does not read.
fn choices(expression: &str) -> Vec<Vec<String>> {
    let spaced = expression
        .replace('(', " ( ")
        .replace(')', " ) ")
        .replace('/', " OR ");
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let mut at = 0;
    match any_of(&words, &mut at, 0) {
        Some(choices) if at == words.len() => choices,
        _ => Vec::new(),
    }
}

fn any_of(words: &[&str], at: &mut usize, depth: usize) -> Option<Vec<Vec<String>>> {
    let mut choices = all_of(words, at, depth)?;
    while words.get(*at) == Some(&"OR") {
        *at = at.saturating_add(1);
        choices.extend(all_of(words, at, depth)?);
    }
    Some(choices)
}

fn all_of(words: &[&str], at: &mut usize, depth: usize) -> Option<Vec<Vec<String>>> {
    let mut choices = one(words, at, depth)?;
    while words.get(*at) == Some(&"AND") {
        *at = at.saturating_add(1);
        let others = one(words, at, depth)?;
        choices = choices
            .iter()
            .flat_map(|choice| {
                others.iter().map(move |other| {
                    let mut both = choice.clone();
                    both.extend(other.iter().cloned());
                    both
                })
            })
            .collect();
    }
    Some(choices)
}

fn one(words: &[&str], at: &mut usize, depth: usize) -> Option<Vec<Vec<String>>> {
    let word = *words.get(*at)?;
    *at = at.saturating_add(1);
    match word {
        "(" if depth < 8 => {
            let choices = any_of(words, at, depth.saturating_add(1))?;
            if words.get(*at) != Some(&")") {
                return None;
            }
            *at = at.saturating_add(1);
            Some(choices)
        }
        "(" | ")" | "OR" | "AND" | "WITH" => None,
        id => {
            let mut id = id.to_string();
            if words.get(*at) == Some(&"WITH") {
                *at = at.saturating_add(1);
                let exception = words.get(*at)?;
                *at = at.saturating_add(1);
                let _ = write!(id, " WITH {exception}");
            }
            Some(vec![vec![id]])
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use disccraft_test_support::TempDir;

    use super::{
        FILE_NAME, Kind, NoticeFile, Package, RELEASE_TARGETS, SHORTEST_LICENSE, choices, document,
        files_of, is_line_of, is_notice_name, notice_in, tree_packages,
    };

    fn package(name: &str, license: &str, folder: &Path) -> Package {
        Package {
            name: name.to_string(),
            version: "1.0.0".to_string(),
            source: "registry+https://github.com/rust-lang/crates.io-index".to_string(),
            folder: folder.to_path_buf(),
            license: license.to_string(),
            ..Package::default()
        }
    }

    fn write(folder: &Path, name: &str, text: &str) {
        let path = folder.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        assert!(std::fs::write(path, text).is_ok());
    }

    #[test]
    fn license_expressions_read_as_choices() {
        let one = |id: &str| vec![id.to_string()];
        assert_eq!(choices("MIT"), vec![one("MIT")]);
        assert_eq!(
            choices("MIT/Apache-2.0"),
            vec![one("MIT"), one("Apache-2.0")]
        );
        assert_eq!(
            choices("(MIT OR Apache-2.0) AND IJG"),
            vec![
                vec!["MIT".to_string(), "IJG".to_string()],
                vec!["Apache-2.0".to_string(), "IJG".to_string()],
            ]
        );
        assert_eq!(
            choices("Apache-2.0 WITH LLVM-exception OR MIT"),
            vec![one("Apache-2.0 WITH LLVM-exception"), one("MIT")]
        );
        for broken in ["", "MIT OR", "(MIT", "MIT Apache-2.0", "AND MIT"] {
            assert!(choices(broken).is_empty(), "{broken}");
        }
    }

    #[test]
    fn a_line_of_cargo_tree_is_one_package() {
        let mut crates_io = package("craft", "MIT", Path::new("."));
        crates_io.version = "0.1.0".to_string();
        let mut git = crates_io.clone();
        git.source = "git+https://github.com/a/b?rev=12345678#1234567890abcdef".to_string();
        let mut own = crates_io.clone();
        own.source = String::new();
        let lines = [
            "craft v0.1.0",
            "craft v0.1.0 (https://github.com/a/b?rev=12345678#12345678)",
            "craft v0.1.0 (C:\\work\\craft)",
        ];
        for (line, name) in lines.iter().zip(0..) {
            for (package, other) in [&crates_io, &git, &own].into_iter().zip(0..) {
                assert_eq!(
                    is_line_of(line, package),
                    name == other,
                    "{line} {package:?}"
                );
            }
        }
        assert!(!is_line_of("craft v0.1.01", &crates_io));
        assert!(!is_line_of(
            "craft v0.1.0 (https://github.com/a/b?rev=87654321#87654321)",
            &git
        ));
    }

    #[test]
    fn the_lines_of_cargo_tree_are_plain_packages_even_in_colour() {
        // M9.171: the release workflow sets CARGO_TERM_COLOR=always, and cargo coloured the " (*)".
        let tree = "disccraft v0.1.0 (C:\\work\\DiscCraft)\n\
                    accesskit v0.25.2\n\
                    accesskit v0.25.2 \u{1b}[33m\u{1b}[2m(*)\u{1b}[39m\u{1b}[22m\n\
                    \u{1b}[1mcraft v0.1.0\u{1b}[0m (*)  \n\
                    \n";
        let packages: Vec<String> = tree_packages(tree).into_iter().collect();
        assert_eq!(
            packages,
            [
                "accesskit v0.25.2",
                "craft v0.1.0",
                "disccraft v0.1.0 (C:\\work\\DiscCraft)"
            ]
        );
    }

    #[test]
    fn license_files_go_by_their_names() {
        for name in [
            "license",
            "license-mit",
            "licence.md",
            "copying",
            "notice",
            "unlicense",
            "ofl.txt",
            "emoji-icon-font-mit-license.txt",
        ] {
            assert!(is_notice_name(name), "{name}");
        }
        for name in ["license.rs", "readme.md", "license-check.sh", "cargo.toml"] {
            assert!(!is_notice_name(name), "{name}");
        }
    }

    #[test]
    fn a_crate_in_a_repository_has_the_files_beside_it_too() -> Result<(), String> {
        let temp = TempDir::new("licenses-repository").map_err(|error| error.to_string())?;
        let root = temp.path();
        write(root, ".cargo-ok", "");
        let mit = format!("the MIT text{}", " and more".repeat(SHORTEST_LICENSE / 8));
        write(root, "LICENSE-MIT", &format!("{mit}\r\n"));
        write(root, "other/Cargo.toml", "");
        write(root, "other/LICENSE", "another crate's");
        write(root, "crates/one/NOTICE", "one's notice");
        // A link, as git checks it out on Windows.
        write(root, "crates/one/LICENSE", "../../LICENSE-MIT");
        write(root, "crates/one/tests/LICENSE", "a test file's");
        write(root, "crates/one/nested/Cargo.toml", "");
        write(root, "crates/one/nested/LICENSE", "a crate in it");
        write(root, "crates/one/third_party/x/COPYING", "of x");
        let mut one = package("one", "MIT", &root.join("crates/one"));
        let file = |name: &str, text: &str, kind: Kind| NoticeFile {
            name: name.to_string(),
            text: text.to_string(),
            kind,
        };
        let inside = vec![
            file("LICENSE", &mit, Kind::License),
            file("NOTICE", "one's notice", Kind::Notice),
            // Too short to be a license.
            file("third_party/x/COPYING", "of x", Kind::Notice),
        ];
        // A crate of crates.io is its folder alone.
        assert_eq!(files_of(&one), inside);
        one.source = "git+https://github.com/a/b#1234567890".to_string();
        let mut all = inside;
        all.push(file("LICENSE-MIT", &mit, Kind::License));
        assert_eq!(files_of(&one), all);
        Ok(())
    }

    #[test]
    fn equal_texts_are_written_once_and_crates_without_one_get_the_standard_text()
    -> Result<(), String> {
        let temp = TempDir::new("licenses-document").map_err(|error| error.to_string())?;
        let root = temp.path();
        let rest = "\nand so on".repeat(SHORTEST_LICENSE / 8);
        let first = "Permission is hereby\ngranted to a and b.";
        write(root, "a/LICENSE", &format!("{first}{rest}"));
        let same = format!("Permission is hereby granted\r\nto a and b.{rest}\r\n");
        write(root, "b/LICENSE", &same);
        write(root, "c/NOTICE", "Made by c.");
        let a = package("a", "MIT", &root.join("a"));
        let b = package("b", "MIT", &root.join("b"));
        let mut c = package("c", "MIT OR Apache-2.0", &root.join("c"));
        c.authors = vec!["C <c@example.org>".to_string()];
        let targets = vec!["x86_64-pc-windows-msvc".to_string()];
        let (text, count) = document(&[a.clone(), b, c], &targets)?;
        assert_eq!(count, 3);
        assert_eq!(text.matches("hereby\ngranted to a and b.").count(), 1);
        assert!(text.contains(
            "a 1.0.0  (MIT)  [1]\n    https://crates.io/crates/a/1.0.0\nb 1.0.0  (MIT)  [1]\n"
        ));
        assert!(text.contains("c 1.0.0  (MIT OR Apache-2.0)  [2] [3]\n"));
        assert!(text.contains("[1] LICENSE of a 1.0.0, and of one more crate\n"));
        assert!(text.contains("used under Apache-2.0"));
        assert!(text.contains("Its authors: C <c@example.org>"));
        assert!(text.contains("[3] The standard text of Apache-2.0\n"));
        assert!(text.contains("Made by c."));

        // Neither a file nor a text here, and a license that is not allowed: each named, and no file.
        let empty = package("empty", "0BSD", &root.join("empty"));
        let copyleft = package("copyleft", "GPL-3.0-only", &root.join("a"));
        let nothing = package("nothing", "", &root.join("a"));
        let error = document(&[a, empty, copyleft, nothing], &targets)
            .err()
            .unwrap_or_default();
        assert_eq!(error.lines().count(), 4, "{error}");
        for name in ["empty 1.0.0", "copyleft 1.0.0", "nothing 1.0.0"] {
            assert!(error.contains(name), "{error}");
        }
        Ok(())
    }

    #[test]
    fn a_gnu_license_is_left_out_as_a_choice_and_stops_anywhere_else() -> Result<(), String> {
        let temp = TempDir::new("licenses-gnu").map_err(|error| error.to_string())?;
        let root = temp.path();
        let gnu = "GNU LESSER GENERAL PUBLIC LICENSE\nVersion 2.1";
        write(root, "a/LICENSE-LGPL", gnu);
        let targets = vec!["x86_64-pc-windows-msvc".to_string()];
        let choice = package("a", "Apache-2.0 OR LGPL-2.1-only", &root.join("a"));
        let (text, _) = document(&[choice], &targets)?;
        assert!(text.contains("used under Apache-2.0; comes without a license file"));
        assert!(!text.contains("GNU LESSER"));
        // The crate says MIT, but has a part under another license.
        let part = package("a", "MIT", &root.join("a"));
        assert!(document(&[part], &targets).is_err());

        // The notices inside data files.
        let xml = |license: &str| {
            format!(
                "<protocol>\n<copyright><![CDATA[\n  Copyright A &amp; B\n  {license}\n]]></copyright>"
            )
        };
        write(root, "b/protocols/b.xml", &xml("As you like."));
        assert_eq!(
            notice_in(&root.join("b/protocols/b.xml")).as_deref(),
            Some("  Copyright A & B\n  As you like.")
        );
        write(
            root,
            "b/data/b.txt",
            "# Copyright B\n# A table.\n1;2\n# no more",
        );
        assert_eq!(
            notice_in(&root.join("b/data/b.txt")).as_deref(),
            Some("# Copyright B\n# A table.")
        );
        let mut b = package("b", "MIT", &root.join("b"));
        assert!(document(&[b.clone()], &targets).is_ok());
        let other = xml("SPDX-License-Identifier: LGPL-2.1-or-later");
        write(root, "b/protocols/server-decoration.xml", &other);
        let error = document(&[b.clone()], &targets).err().unwrap_or_default();
        assert!(error.contains("LGPL-2.1-or-later"), "{error}");
        // Known not to be in the programs.
        b.name = "wayland-protocols-misc".to_string();
        let (text, _) = document(&[b], &targets)?;
        assert!(!text.contains("LGPL"));
        Ok(())
    }

    fn repository_file(name: &str) -> String {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        std::fs::read_to_string(root.join(name)).unwrap_or_default()
    }

    /// Every package carries the file: the scripts stop without it, and the release makes it before the packages.
    #[test]
    fn every_package_has_the_licenses() {
        for script in [
            "packaging/linux/package.sh",
            "packaging/macos/package.sh",
            "packaging/windows/package.ps1",
            "packaging/windows/disccraft.wxs",
        ] {
            assert!(repository_file(script).contains(FILE_NAME), "{script}");
        }
        let workflow = repository_file(".github/workflows/release.yml");
        for target in RELEASE_TARGETS {
            assert!(
                workflow.contains(&format!("--target {target}")),
                "release.yml makes no {FILE_NAME} for {target}"
            );
        }
        for system in [
            "windows-${{ matrix.arch }}",
            "macos-universal",
            "linux-${{ matrix.arch }}",
            "linux-riscv64",
        ] {
            assert!(
                workflow.contains(&format!("licenses/{system}/{FILE_NAME}")),
                "release.yml packages {system} without {FILE_NAME}"
            );
        }
    }
}
