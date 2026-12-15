//! The folders `disccraft-cli mcp` may read and write (M9.79), as the Craft apps' rule for agent entry points asks:
//! the server does not start without `--automation-read-root` and `--automation-write-root`, and a command that would
//! read or write a file outside them is refused before it runs.
//!
//! The roots are craft-libs' `craft_mcp::roots::Roots` (paths made absolute, `..` and links resolved, compared
//! folder by folder; Windows device names, streams and other shares refused). One check ([`PathGuard`]) sees every file
//! a command uses (M6.1132):
//!
//! - those its parameters name: each such parameter is in [`RULES`] with the access it needs, and is handed on as the
//!   path the check resolved, so a path relative to the server's folder means the same file to the window behind
//!   `--bridge`;
//! - those it uses without naming them ([`disccraft_engine::files::unnamed_files`]): what is made beside a project or a
//!   disc image, what a project or an image script refers to, and what the links in a folder lead to;
//! - those read together with one it names ([`disccraft_engine::files::read_along`]): a VobSub's pictures, what an SVG
//!   drawing links to, the media of an EffectCraft project.
//!
//! A command that uses no file is in [`NO_FILES`]. One in none of the three lists is not run, and a test finds it. Of a
//! file the command can do without (the transcodes beside a project that may only be read), it is told so. Besides:
//!
//! - `asset.setPath` is refused with `others`: the files it finds by itself are named by no parameter;
//! - `flowchart.link` runs another command with that command's parameters, which are checked the same way.
//!
//! What lies outside: the program's own files (settings, caches, the temporary folder).

use craft_mcp::roots::{Access, Roots, display_path};
use disccraft_engine::files::{self, FileUse, OpenProject};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The option that names a folder the tools may read from (given once or more).
pub const READ_ROOT_OPTION: &str = "--automation-read-root";
/// The option that names a folder the tools may write to (given once or more).
pub const WRITE_ROOT_OPTION: &str = "--automation-write-root";

/// How a parameter holds its paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// A string (`null` or left out: no file).
    One,
    /// An array of strings.
    Many,
    /// A Blu-ray subtitle job: its `.sup` (`file`) and the clips it is taken from (`parts[].file`).
    Job,
}

/// A command parameter that names a file or folder, and the access the command needs to it.
#[derive(Clone, Copy, Debug)]
struct Rule {
    command: &'static str,
    key: &'static str,
    access: Access,
    shape: Shape,
}

const fn read(command: &'static str, key: &'static str) -> Rule {
    Rule {
        command,
        key,
        access: Access::Read,
        shape: Shape::One,
    }
}

const fn write(command: &'static str, key: &'static str) -> Rule {
    Rule {
        command,
        key,
        access: Access::Write,
        shape: Shape::One,
    }
}

/// Every command parameter that names a file or folder. A test checks that each command's parameters that look
/// like paths are here or in [`NOT_PATHS`].
const RULES: &[Rule] = &[
    // Projects.
    read("file.open", "path"),
    write("file.save", "path"),
    write("file.saveAs", "path"),
    // Media.
    read("asset.import", "path"),
    read("asset.setPath", "path"),
    read("asset.locateTranscoded", "video"),
    read("asset.locateTranscoded", "audio"),
    write("asset.saveFrame", "path"),
    read("asset.transcodeStatus", "path"),
    Rule {
        command: "timeline.import",
        key: "paths",
        access: Access::Read,
        shape: Shape::Many,
    },
    Rule {
        command: "slideshow.import",
        key: "paths",
        access: Access::Read,
        shape: Shape::Many,
    },
    // Other programs' and discs' files.
    read("timeline.importFilmCraftMarkers", "path"),
    read("filmcraft.sequences", "path"),
    read("bluray.playlists", "path"),
    read("timeline.importBluray", "path"),
    read("menu.importBluray", "path"),
    Rule {
        command: "timeline.addBluraySubtitle",
        key: "job",
        access: Access::Read,
        shape: Shape::Job,
    },
    // Colour sets.
    read("colorset.import", "path"),
    write("colorset.export", "path"),
    read("menucolorset.read", "path"),
    write("menucolorset.export", "path"),
    // The disc.
    read("disc.setRomContent", "path"),
    read("disc.setLabel", "path"),
    // Menus.
    read("menu.replace", "path"),
    read("menu.import", "path"),
    read("menu.applyPsd", "path"),
    read("menu.applyMotion", "path"),
    read("menu.placePsdButton", "path"),
    read("button.setSubpicture", "path"),
    // Subtitles.
    read("subtitle.readImageScript", "path"),
    read("subtitle.readImageScript", "folder"),
    read("subtitle.importImageScript", "path"),
    read("subtitle.importImageScript", "folder"),
    write("subtitle.exportSrt", "path"),
    // Preview and building.
    read("preview.open", "path"),
    write("build.start", "path"),
    write("build.start", "cache"),
    write("build.transcode", "path"),
    write("build.transcode", "cache"),
    write("build.revert", "path"),
    write("build.revert", "cache"),
];

/// Parameters whose names look like paths but are not (for the test that keeps [`RULES`] complete).
#[cfg(test)]
const NOT_PATHS: &[(&str, &str)] = &[
    // A project folder's id.
    ("project.renameFolder", "folder"),
    ("project.removeFolder", "folder"),
    ("project.moveToFolder", "folder"),
    // A video format, an asset id or a sound format.
    ("asset.fitsBluray", "video"),
    ("asset.setBlurayTranscode", "video"),
    ("disc.setBlurayVideo", "video"),
    ("menu.setBackground", "video"),
    ("asset.setTranscode", "audio"),
    // A stream number.
    ("button.setStreams", "audio"),
    ("preview.streams", "audio"),
];

/// The commands that read and write no files but the program's own and those the project has already (its assets, whose
/// files were checked when they were imported or the project was opened). One that begins to use another file belongs in
/// [`RULES`] when a parameter names it, else in `disccraft_engine::files`.
const NO_FILES: &[&str] = &[
    "asset.compositions",
    "asset.fitsBluray",
    "asset.frame",
    "asset.getMetadata",
    "asset.list",
    "asset.pending",
    "asset.pixelAspect",
    "asset.probe",
    "asset.setBlurayTranscode",
    "asset.setComposition",
    "asset.setIgnoreAlpha",
    "asset.setPixelAspect",
    "asset.setRendering",
    "asset.setTranscode",
    "asset.thumbnail",
    "button.createSubpicture",
    "button.pasteSubpicture",
    "button.setAutoActivate",
    "button.setHighlightGroup",
    "button.setKind",
    "button.setLabel",
    "button.setLabelFormat",
    "button.setLabelOffset",
    "button.setLink",
    "button.setName",
    "button.setNameOptions",
    "button.setOverride",
    "button.setRect",
    "button.setRects",
    "button.setRoutes",
    "button.setStreams",
    "button.setTextSubpicture",
    "button.setThumbnailArea",
    "button.setThumbnailOffset",
    "button.setTransition",
    "chapterplaylist.addChapter",
    "chapterplaylist.create",
    "chapterplaylist.list",
    "chapterplaylist.moveEntry",
    "chapterplaylist.removeEntry",
    "chapterplaylist.setEndAction",
    "chapterplaylist.setOrder",
    "chapterplaylist.setOverride",
    "chapterplaylist.setParentalLevel",
    "chapterplaylist.setUserOps",
    "colorset.apply",
    "colorset.delete",
    "colorset.save",
    "disc.matchSourceFrameRate",
    "disc.setAspect",
    "disc.setAudio",
    "disc.setAudioLanguage",
    "disc.setBlurayCodec",
    "disc.setBlurayRejectAudioTail",
    "disc.setBlurayRequireFlacLpcm",
    "disc.setBluraySourceVideoOnly",
    "disc.setBlurayVideo",
    "disc.setCapacity",
    "disc.setDescription",
    "disc.setKind",
    "disc.setLayerBreak",
    "disc.setMenuOptions",
    "disc.setName",
    "disc.setParentalLevel",
    "disc.setRegions",
    "disc.setStandard",
    "disc.setSubtitle",
    "disc.setUserOps",
    "disc.usage",
    "edit.redo",
    "edit.undo",
    "file.new",
    "flowchart.arrange",
    "flowchart.moveNode",
    "library.chapterIndex",
    "library.list",
    "library.newMenu",
    "library.place",
    "library.setBackground",
    "menu.addButton",
    "menu.addGuide",
    "menu.addImage",
    "menu.addPage",
    "menu.addShape",
    "menu.addText",
    "menu.alignButtons",
    "menu.applyStyle",
    "menu.arrangeButtons",
    "menu.clearGuides",
    "menu.convertToButton",
    "menu.convertToObject",
    "menu.create",
    "menu.distributeButtons",
    "menu.fillChapterIndex",
    "menu.fillChapterIndexPages",
    "menu.list",
    "menu.moveGraphic",
    "menu.moveGuide",
    "menu.orient",
    "menu.pasteButtons",
    "menu.placeLayers",
    "menu.placeText",
    "menu.removeButton",
    "menu.removeButtons",
    "menu.removeGraphic",
    "menu.removeGuide",
    "menu.removeText",
    "menu.reorderButtons",
    "menu.replaceColorSet",
    "menu.setAngle",
    "menu.setAnimateButtons",
    "menu.setAspect",
    "menu.setAudio",
    "menu.setAutoRoute",
    "menu.setBackground",
    "menu.setButtonOffset",
    "menu.setColorSet",
    "menu.setColors",
    "menu.setDefaultButton",
    "menu.setDuration",
    "menu.setEffects",
    "menu.setEndAction",
    "menu.setGraphic",
    "menu.setLabelFont",
    "menu.setLayer",
    "menu.setLoopPoint",
    "menu.setLoops",
    "menu.setOverride",
    "menu.setPopup",
    "menu.setPopupBackground",
    "menu.setRichHighlights",
    "menu.setShadow",
    "menu.setText",
    "menu.setUserOps",
    "menu.styleOf",
    "menu.threadText",
    "menu.unthreadText",
    "menucolorset.delete",
    "menucolorset.save",
    "nav.setFirstPlay",
    "nav.setFirstPlayOverride",
    "nav.setTitleRemote",
    "playlist.addItem",
    "playlist.create",
    "playlist.list",
    "playlist.moveItem",
    "playlist.removeItem",
    "playlist.setEndAction",
    "preview.chapter",
    "preview.close",
    "preview.key",
    "preview.state",
    "preview.streams",
    "project.check",
    "project.createFolder",
    "project.duplicate",
    "project.inspect",
    "project.moveToFolder",
    "project.remove",
    "project.removeFolder",
    "project.rename",
    "project.renameFolder",
    "project.setDescription",
    "slideshow.addAudioClip",
    "slideshow.addSlide",
    "slideshow.create",
    "slideshow.list",
    "slideshow.removeAudioClip",
    "slideshow.removeSlide",
    "slideshow.setAudio",
    "slideshow.setAudioOptions",
    "slideshow.setDefaultDuration",
    "slideshow.setEndAction",
    "slideshow.setManualAdvance",
    "slideshow.setMenuRemote",
    "slideshow.setOverride",
    "slideshow.setParentalLevel",
    "slideshow.setRandomPanZoom",
    "slideshow.setSlideDuration",
    "slideshow.setSlideEffect",
    "slideshow.setSlideScale",
    "slideshow.setSlideSubtitle",
    "slideshow.setSlideText",
    "slideshow.setSlideTransition",
    "slideshow.setSubtitleColors",
    "slideshow.setTransition",
    "slideshow.setUserOps",
    "subtitle.addCue",
    "subtitle.cues",
    "subtitle.removeCue",
    "subtitle.setCue",
    "timeline.addAudioClip",
    "timeline.addAudioTrack",
    "timeline.addChapter",
    "timeline.addSubtitleTrack",
    "timeline.appendVideo",
    "timeline.clips",
    "timeline.importSourceChapters",
    "timeline.list",
    "timeline.moveAudio",
    "timeline.moveChapter",
    "timeline.moveVideo",
    "timeline.removeAudioClip",
    "timeline.removeAudioTrack",
    "timeline.removeChapter",
    "timeline.removeSubtitleTrack",
    "timeline.removeVideo",
    "timeline.renameChapter",
    "timeline.setAspect",
    "timeline.setAudioStream",
    "timeline.setEndAction",
    "timeline.setMenuRemote",
    "timeline.setOverride",
    "timeline.setParentalAlternative",
    "timeline.setParentalChapter",
    "timeline.setParentalLevel",
    "timeline.setPopupMenu",
    "timeline.setPosterFrame",
    "timeline.setSubtitleColors",
    "timeline.setSubtitleGroup",
    "timeline.setTrackLanguage",
    "timeline.setUserOps",
    "timeline.trimAudio",
    "timeline.trimVideo",
];

/// Whether it is known which files `command` uses.
fn is_known(command: &str) -> bool {
    // (The command it runs is checked in its place.)
    command == "flowchart.link"
        || NO_FILES.contains(&command)
        || RULES.iter().any(|rule| rule.command == command)
        || files::has_unnamed_files(command)
}

/// The read and write roots, and the checks of commands against them.
#[derive(Clone, Debug)]
pub struct PathGuard {
    roots: Roots,
}

impl PathGuard {
    /// Roots from the folders given, both kinds required (each folder must exist).
    ///
    /// # Errors
    /// No read root or no write root, or a folder that does not exist or may not be used.
    pub fn new(read: &[PathBuf], write: &[PathBuf]) -> Result<Self, String> {
        let missing = |option: &str| {
            format!(
                "{option} <FOLDER> is required (once or more): the folders the tools may read or write"
            )
        };
        if read.is_empty() {
            return Err(missing(READ_ROOT_OPTION));
        }
        if write.is_empty() {
            return Err(missing(WRITE_ROOT_OPTION));
        }
        Roots::required(read, write)
            .map(|roots| Self { roots })
            .map_err(|error| error.to_string())
    }

    /// One line naming the roots, for the server's instructions.
    #[must_use]
    pub fn describe(&self) -> String {
        self.roots.describe()
    }

    /// `params` of `command` with each path checked and replaced by the path the check resolved, and told to do without
    /// the files it can do without and may not use; `project` is asked when a check needs it.
    ///
    /// # Errors
    /// Why the command may not run: a file it would use lies outside the roots, or what it uses is not known.
    pub(crate) fn check(
        &self,
        command: &str,
        params: &Value,
        project: &mut dyn OpenProject,
    ) -> Result<Value, String> {
        self.check_command(command, params, project, true)
    }

    fn check_command(
        &self,
        command: &str,
        params: &Value,
        project: &mut dyn OpenProject,
        outer: bool,
    ) -> Result<Value, String> {
        let mut params = params.clone();
        if command == "flowchart.link" && outer {
            return self.check_link(params, project);
        }
        if !is_known(command) {
            return Err(if disccraft_engine::find_command(command).is_none() {
                format!("unknown command: {command}")
            } else {
                format!("{command} is not run: which files it uses is not known here")
            });
        }
        if command == "asset.setPath" && params.get("others").and_then(Value::as_bool) == Some(true)
        {
            return Err("asset.setPath looks for no other files here (\"others\"): they may lie outside the read roots. Set each asset's path".to_owned());
        }
        for rule in RULES.iter().filter(|rule| rule.command == command) {
            if let Some(value) = params.get_mut(rule.key) {
                self.check_value(rule, value)?;
            }
        }
        for used in files::unnamed_files(command, &params, project)? {
            let Err(error) = self.check_use(&used) else {
                continue;
            };
            let Some(parameter) = used.without else {
                return Err(error);
            };
            // (No parameters at all: `null`.)
            if params.is_null() {
                params = Value::Object(serde_json::Map::new());
            }
            if let Some(fields) = params.as_object_mut() {
                fields.insert(parameter.to_owned(), Value::Bool(false));
            }
        }
        Ok(params)
    }

    /// A file or folder a command uses without naming it, and what the links in the folder lead to.
    fn check_use(&self, used: &FileUse) -> Result<(), String> {
        let access = if used.write {
            Access::Write
        } else {
            Access::Read
        };
        let told = |error: String| format!("{error}. {}", used.hint);
        let _ = self
            .check_path(&used.path, access, used.what)
            .map_err(told)?;
        if !used.contents {
            return Ok(());
        }
        files::each_link(&used.path, &mut |link| {
            let what = format!("{} holds a link, {}", used.what, link.display());
            self.check_path(link, access, &what).map(|_| ())
        })
        .map_err(told)
    }

    /// `flowchart.link`: the link command it runs, with that command's parameters checked.
    fn check_link(
        &self,
        mut params: Value,
        project: &mut dyn OpenProject,
    ) -> Result<Value, String> {
        let Some(inner) = params
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return Ok(params);
        };
        if let Some(inner_params) = params.get_mut("params") {
            *inner_params = self.check_command(&inner, inner_params, project, false)?;
        } else {
            let checked = self.check_command(
                &inner,
                &Value::Object(serde_json::Map::new()),
                project,
                false,
            )?;
            if let Some(fields) = params.as_object_mut()
                && checked.as_object().is_some_and(|fields| !fields.is_empty())
            {
                fields.insert("params".to_owned(), checked);
            }
        }
        Ok(params)
    }

    /// One parameter's paths, checked and replaced in place.
    fn check_value(&self, rule: &Rule, value: &mut Value) -> Result<(), String> {
        let what = format!("{}'s {}", rule.command, rule.key);
        match rule.shape {
            Shape::One => self.replace(value, rule.access, &what),
            Shape::Many => match value {
                Value::Array(items) => items
                    .iter_mut()
                    .try_for_each(|item| self.replace(item, rule.access, &what)),
                _ => Ok(()),
            },
            Shape::Job => {
                if let Some(file) = value.get_mut("file") {
                    self.replace(file, rule.access, &what)?;
                }
                if let Some(Value::Array(parts)) = value.get_mut("parts") {
                    for part in parts {
                        if let Some(file) = part.get_mut("file") {
                            self.replace(file, Access::Read, &what)?;
                        }
                    }
                }
                Ok(())
            }
        }
    }

    /// A string path checked and replaced by its resolved form; anything else is left for the command to refuse.
    fn replace(&self, value: &mut Value, access: Access, what: &str) -> Result<(), String> {
        if let Value::String(text) = value {
            let resolved = self.check_path(Path::new(text.as_str()), access, what)?;
            if access == Access::Read {
                let along = format!("{what}: a file read with {}", resolved.display());
                for file in files::read_along(&resolved)? {
                    let _ = self
                        .check_path(&file, access, &along)
                        .map_err(|error| format!("{error}. Give its folder as a read root too"))?;
                }
            }
            *text = resolved.to_string_lossy().into_owned();
        }
        Ok(())
    }

    /// `path` resolved (without Windows' `\\?\`), when it may be used for `access`.
    fn check_path(&self, path: &Path, access: Access, what: &str) -> Result<PathBuf, String> {
        self.roots
            .check(path, access)
            .map(|resolved| display_path(&resolved))
            .map_err(|error| format!("{what}: {error}{}", leads_to(path)))
    }
}

/// Where `path` leads, for the message of a refusal: one that looks as if it were inside a root may be a link.
fn leads_to(path: &Path) -> String {
    match (std::path::absolute(path), path.canonicalize()) {
        (Ok(named), Ok(real)) if display_path(&real) != display_path(&named) => {
            format!("; it leads to {}", display_path(&real).display())
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use disccraft_project::Project;
    use serde_json::json;
    use std::rc::Rc;

    /// The parameter names in a command's description (`{"path": string, "cache"?: string}` → path, cache).
    fn keys(params: &str) -> Vec<&str> {
        let mut found = Vec::new();
        let mut rest = params;
        while let Some(start) = rest.find('"') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('"') else {
                break;
            };
            let name = &after[..end];
            let tail = after[end + 1..].trim_start_matches('?').trim_start();
            if tail.starts_with(':') && name.chars().all(|c| c.is_ascii_alphanumeric()) {
                found.push(name);
            }
            rest = &after[end + 1..];
        }
        found
    }

    /// Names that would name a file or folder.
    const PATH_LIKE: &[&str] = &[
        "path",
        "paths",
        "file",
        "files",
        "folder",
        "dir",
        "directory",
        "cache",
        "video",
        "audio",
        "image",
        "job",
        "source",
        "out",
    ];

    #[test]
    fn every_parameter_that_may_name_a_file_is_checked() {
        let mut unlisted = Vec::new();
        for spec in disccraft_engine::commands() {
            for key in keys(spec.params) {
                if !PATH_LIKE.contains(&key) {
                    continue;
                }
                let ruled = RULES
                    .iter()
                    .any(|rule| rule.command == spec.id && rule.key == key);
                let not = NOT_PATHS.contains(&(spec.id, key));
                if !ruled && !not {
                    unlisted.push(format!("{} {key}", spec.id));
                }
            }
        }
        assert!(
            unlisted.is_empty(),
            "add these to RULES or NOT_PATHS: {unlisted:?}"
        );
        for rule in RULES {
            let spec = disccraft_engine::find_command(rule.command)
                .unwrap_or_else(|| panic!("{} is not a command", rule.command));
            assert!(
                keys(spec.params).contains(&rule.key),
                "{} {}",
                rule.command,
                rule.key
            );
        }
    }

    /// M6.1132: it is known of every command which files it uses: those its parameters name, those it uses besides, or
    /// none. (A new command fails here until it is put in its list; until then the tools do not run it.)
    #[test]
    fn it_is_known_which_files_every_command_uses() {
        let unknown: Vec<&str> = disccraft_engine::commands()
            .iter()
            .map(|spec| spec.id)
            .filter(|id| !is_known(id))
            .collect();
        assert!(
            unknown.is_empty(),
            "add these to RULES, to UNNAMED in disccraft_engine::files or, when they use no file, to NO_FILES: \
             {unknown:?}"
        );
        for command in NO_FILES {
            assert!(
                disccraft_engine::find_command(command).is_some(),
                "{command} is not a command"
            );
            assert!(
                !RULES.iter().any(|rule| rule.command == *command)
                    && !files::has_unnamed_files(command),
                "{command} uses files"
            );
        }
        assert!(!is_known("menu.createFromNowhere"));
    }

    /// A scratch folder with `read` and `write` inside it, and a file outside both.
    struct Folders {
        top: PathBuf,
        read: PathBuf,
        write: PathBuf,
        outside: PathBuf,
    }

    impl Folders {
        fn new(name: &str) -> Self {
            let top =
                std::env::temp_dir().join(format!("disccraft-roots-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&top);
            let read = top.join("read");
            let write = top.join("write");
            let outside = top.join("outside");
            for folder in [&read, &write, &outside] {
                std::fs::create_dir_all(folder).unwrap();
            }
            Self {
                read: std::fs::canonicalize(&read)
                    .map(|p| display_path(&p))
                    .unwrap(),
                write: std::fs::canonicalize(&write)
                    .map(|p| display_path(&p))
                    .unwrap(),
                outside: std::fs::canonicalize(&outside)
                    .map(|p| display_path(&p))
                    .unwrap(),
                top,
            }
        }

        fn guard(&self) -> PathGuard {
            PathGuard::new(
                std::slice::from_ref(&self.read),
                std::slice::from_ref(&self.write),
            )
            .unwrap()
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.top);
        }
    }

    /// The project the checked commands run on.
    #[derive(Default)]
    struct Open {
        file: Option<PathBuf>,
        unsaved_cache: Option<PathBuf>,
        project: Project,
    }

    impl Open {
        fn at(file: PathBuf) -> Self {
            Self {
                file: Some(file),
                ..Self::default()
            }
        }
    }

    impl OpenProject for Open {
        fn file(&mut self) -> Result<Option<PathBuf>, String> {
            Ok(self.file.clone())
        }

        fn unsaved_cache(&mut self) -> Result<Option<PathBuf>, String> {
            Ok(self.unsaved_cache.clone())
        }

        fn project(&mut self) -> Result<Rc<Project>, String> {
            Ok(Rc::new(self.project.clone()))
        }
    }

    /// A project nothing is to be asked of.
    struct Never;

    impl OpenProject for Never {
        fn file(&mut self) -> Result<Option<PathBuf>, String> {
            panic!("asked for the file")
        }

        fn unsaved_cache(&mut self) -> Result<Option<PathBuf>, String> {
            panic!("asked for the cache")
        }

        fn project(&mut self) -> Result<Rc<Project>, String> {
            panic!("asked for the project")
        }
    }

    #[test]
    fn both_kinds_of_root_are_required() {
        let folders = Folders::new("required");
        let one = std::slice::from_ref(&folders.read);
        assert!(
            PathGuard::new(&[], one)
                .unwrap_err()
                .contains(READ_ROOT_OPTION)
        );
        assert!(
            PathGuard::new(one, &[])
                .unwrap_err()
                .contains(WRITE_ROOT_OPTION)
        );
        assert!(PathGuard::new(&[folders.top.join("missing")], one).is_err());
        assert!(PathGuard::new(one, one).is_ok());
    }

    #[test]
    fn reads_and_writes_stay_inside_their_roots() {
        let folders = Folders::new("access");
        let guard = folders.guard();
        let inside = folders.read.join("clip.mpg");
        std::fs::write(&inside, b"x").unwrap();
        let checked = guard
            .check(
                "asset.import",
                &json!({ "path": inside }),
                &mut Open::default(),
            )
            .unwrap();
        assert_eq!(checked["path"], json!(inside.to_string_lossy()));
        for (command, params) in [
            (
                "asset.import",
                json!({ "path": folders.outside.join("a.mpg") }),
            ),
            (
                "asset.import",
                json!({ "path": folders.write.join("a.mpg") }),
            ),
            (
                "asset.import",
                json!({ "path": folders.read.join("..").join("outside").join("a.mpg") }),
            ),
            (
                "timeline.import",
                json!({ "paths": [inside, folders.outside.join("b.mpg")] }),
            ),
            (
                "file.saveAs",
                json!({ "path": folders.read.join("p.dcproj") }),
            ),
            (
                "build.start",
                json!({ "output": "folder", "path": folders.write.join("disc"), "cache": folders.outside }),
            ),
            (
                "subtitle.importImageScript",
                json!({ "path": inside, "folder": folders.outside }),
            ),
            (
                "timeline.addBluraySubtitle",
                json!({ "job": { "file": inside, "parts": [{ "file": folders.outside.join("0.m2ts") }] } }),
            ),
            (
                "flowchart.link",
                json!({ "command": "asset.import", "params": { "path": folders.outside.join("c.mpg") }, "node": 1 }),
            ),
        ] {
            assert!(
                guard.check(command, &params, &mut Open::default()).is_err(),
                "{command} {params}"
            );
        }
        for (command, params) in [
            (
                "file.saveAs",
                json!({ "path": folders.write.join("p.dcproj") }),
            ),
            (
                "build.start",
                json!({ "output": "iso", "path": folders.write.join("disc.iso") }),
            ),
            ("disc.setLabel", json!({ "path": null })),
            ("menu.replace", json!({ "menu": 1, "preset": "x" })),
            (
                "timeline.addChapter",
                json!({ "timeline": 1, "path": "/not/a/path/parameter" }),
            ),
            (
                "flowchart.link",
                json!({ "command": "button.setLink", "params": { "menu": 1, "button": 0 }, "node": 1 }),
            ),
        ] {
            assert!(
                guard.check(command, &params, &mut Open::default()).is_ok(),
                "{command} {params}"
            );
        }
    }

    #[test]
    fn a_relative_path_is_handed_on_resolved() {
        let folders = Folders::new("relative");
        let guard = folders.guard();
        let relative = folders.read.join(".").join("x.png");
        let checked = guard
            .check(
                "button.setSubpicture",
                &json!({ "menu": 1, "button": 0, "path": relative }),
                &mut Open::default(),
            )
            .unwrap();
        assert_eq!(
            checked["path"],
            json!(folders.read.join("x.png").to_string_lossy())
        );
    }

    /// M6.1132: the other ways to write a path outside the roots lead out of them too, and Windows' own ways to write one
    /// inside lead in.
    #[test]
    fn no_way_to_write_a_path_leads_out_of_the_roots() {
        let folders = Folders::new("forms");
        let guard = folders.guard();
        let inside = folders.read.join("clip.mpg");
        for file in [&inside, &folders.outside.join("clip.mpg")] {
            std::fs::write(file, b"x").unwrap();
        }
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let (read, write, outside) = (
            text(&folders.read),
            text(&folders.write),
            text(&folders.outside),
        );
        let allowed = |key: &str, path: &str| {
            let command = if key == "read" {
                "asset.import"
            } else {
                "file.saveAs"
            };
            let checked = guard.check(command, &json!({ "path": path }), &mut Open::default());
            println!("{key} {path}: {checked:?}");
            checked.is_ok()
        };
        let mut out = vec![
            ("read", format!("{read}/../outside/clip.mpg")),
            ("read", format!("{read}/none/../../outside/clip.mpg")),
            ("read", format!("{read}/./.././outside/clip.mpg")),
            ("read", format!("file://{read}/clip.mpg")),
            ("write", format!("{write}/new/../../outside/p.dcproj")),
            ("write", format!("{write}/../new/p.dcproj")),
            ("write", "p.dcproj".to_owned()),
        ];
        if cfg!(windows) {
            let share = format!(r"\\localhost\{}", outside.replacen(':', "$", 1));
            out.extend([
                ("read", format!(r"\\?\{outside}\clip.mpg")),
                ("read", format!(r"\\.\{outside}\clip.mpg")),
                ("read", format!(r"{share}\clip.mpg")),
                ("read", format!("{}/clip.mpg", share.replace('\\', "/"))),
                ("read", format!(r"\\?\UNC{}\clip.mpg", &share[1..])),
                ("read", format!(r"{read}\clip.mpg:hidden")),
                ("read", format!(r"{read}\clip.mpg::$DATA")),
                ("read", format!(r"{read}\NUL")),
                ("read", format!(r"{read}\..\outside.\clip.mpg")),
                ("read", r"C:clip.mpg".to_owned()),
                ("read", r"\clip.mpg".to_owned()),
                ("write", format!(r"{write}\p.dcproj:hidden")),
                ("write", format!(r"{write}\.. \outside\p.dcproj")),
                ("write", format!(r"{write}\CON.dcproj")),
            ]);
        }
        let passed: Vec<_> = out
            .iter()
            .filter(|(key, path)| allowed(key, path))
            .collect();
        assert!(passed.is_empty(), "{passed:?}");
        let mut within = vec![
            ("read", format!("{read}/clip.mpg")),
            ("read", format!("{read}/../read/clip.mpg")),
            ("write", format!("{write}/new/p.dcproj")),
        ];
        if cfg!(windows) {
            within.extend([
                ("read", format!(r"\\?\{read}\clip.mpg")),
                ("read", format!(r"{}\CLIP.MPG", read.to_uppercase())),
                ("read", format!("{}/clip.mpg", read.replace('\\', "/"))),
            ]);
        }
        let refused: Vec<_> = within
            .iter()
            .filter(|(key, path)| !allowed(key, path))
            .collect();
        assert!(refused.is_empty(), "{refused:?}");
    }

    /// M6.1132: a link that leads to nothing (yet) is no way out either: what is written there would be made where it
    /// leads.
    #[test]
    fn a_link_to_nothing_is_no_place_to_write() {
        let folders = Folders::new("dangling");
        let guard = folders.guard();
        let link = folders.write.join("later");
        let target = folders.outside.join("later");
        // (Windows makes a junction to a folder that is there only.)
        std::fs::create_dir(&target).unwrap();
        disccraft_test_support::link_folder(&target, &link).unwrap();
        std::fs::remove_dir(&target).unwrap();
        for path in [link.clone(), link.join("p.dcproj")] {
            let checked = guard.check(
                "file.saveAs",
                &json!({ "path": path }),
                &mut Open::default(),
            );
            println!("{checked:?}");
            assert!(checked.is_err(), "{}", path.display());
        }
    }

    /// M6.885: the files found beside the one given are not checked one by one, so they are not looked for.
    #[test]
    fn a_replaced_file_brings_no_others() {
        let folders = Folders::new("others");
        let guard = folders.guard();
        let path = folders.read.join("x.png");
        let check = |others: bool| {
            let params = json!({ "asset": 1, "path": path, "others": others });
            guard.check("asset.setPath", &params, &mut Open::default())
        };
        assert!(check(false).is_ok());
        assert!(check(true).unwrap_err().contains("others"));
    }

    #[test]
    fn saving_without_a_path_writes_the_projects_own_file() {
        let folders = Folders::new("save");
        let guard = folders.guard();
        let mut outside = Open::at(folders.read.join("p.dcproj"));
        assert!(guard.check("file.save", &json!({}), &mut outside).is_err());
        let mut inside = Open::at(folders.write.join("p.dcproj"));
        assert!(guard.check("file.save", &json!({}), &mut inside).is_ok());
        // Not asked when the command does not need it.
        assert!(
            guard
                .check("timeline.addChapter", &json!({}), &mut Never)
                .is_ok()
        );
    }

    #[test]
    fn taking_subtitles_out_needs_the_subtitle_folder_writable() {
        let folders = Folders::new("subtitles");
        let guard = folders.guard();
        let mut read_only = Open::at(folders.read.join("p.dcproj"));
        let refused = guard
            .check(
                "timeline.importSourceSubtitles",
                &json!({ "timeline": 1 }),
                &mut read_only,
            )
            .unwrap_err();
        assert!(refused.contains("file.saveAs"), "{refused}");
        let mut saved = Open::at(folders.write.join("p.dcproj"));
        assert!(
            guard
                .check(
                    "timeline.importSourceSubtitles",
                    &json!({ "timeline": 1 }),
                    &mut saved
                )
                .is_ok()
        );
        assert!(
            guard
                .check(
                    "timeline.importSourceSubtitles",
                    &json!({ "timeline": 1 }),
                    &mut Open::default()
                )
                .is_ok()
        );
    }

    #[test]
    fn a_project_that_refers_outside_the_read_roots_is_not_opened() {
        let folders = Folders::new("project");
        let guard = folders.guard();
        let mut project = disccraft_project::Project::default();
        let _ = project
            .add_asset(&folders.outside.join("secret.mpg"))
            .unwrap();
        let file = folders.read.join("p.dcproj");
        disccraft_project::save(&project, &file).unwrap();
        let refused = guard
            .check("file.open", &json!({ "path": file }), &mut Open::default())
            .unwrap_err();
        assert!(refused.contains("secret.mpg"), "{refused}");

        let mut project = disccraft_project::Project::default();
        let _ = project.add_asset(&folders.read.join("clip.mpg")).unwrap();
        disccraft_project::save(&project, &file).unwrap();
        assert!(
            guard
                .check("file.open", &json!({ "path": file }), &mut Open::default())
                .is_ok()
        );
    }
}
