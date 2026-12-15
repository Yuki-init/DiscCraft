//! M6.1132: the files a command reads or writes that no parameter of it names: a build's transcodes beside the
//! project, the folder a disc image is made in, the pictures an image script lists, what an SVG drawing links to, the
//! files of a disc's folder. `disccraft-cli mcp` checks them against its read and write roots before the command runs
//! (`crates/automation/src/roots.rs`), so a command that uses such a file belongs in [`UNNAMED`].
//!
//! Each path comes from the code that uses it ([`disccraft_build::output_files`], [`crate::subtitle_folder_of`], …), so
//! the two do not part. Nothing is written here. What is read is what the command reads first too.

use crate::metadata_edit;
use crate::params::{opt_bool, opt_str, req_str, req_u64};
use disccraft_build::{BuildOptions, OutputKind};
use disccraft_project::{AssetId, Project};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The project the commands run on. Asked only for what a command needs: a window answers over its control channel.
pub trait OpenProject {
    /// The project's file, when it has one.
    ///
    /// # Errors
    /// Why it cannot be told.
    fn file(&mut self) -> Result<Option<PathBuf>, String>;

    /// Where the transcodes of a project without a file are, which its first save takes along.
    ///
    /// # Errors
    /// Why it cannot be told.
    fn unsaved_cache(&mut self) -> Result<Option<PathBuf>, String>;

    /// The project as it is now.
    ///
    /// # Errors
    /// Why it cannot be read.
    fn project(&mut self) -> Result<Rc<Project>, String>;
}

/// A file or folder a command uses without a parameter that names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileUse {
    /// Where it is.
    pub path: PathBuf,
    /// Whether it is written (made, changed, moved or taken away), else only read.
    pub write: bool,
    /// Whether all that is in this folder is used: the links in it lead to other places ([`each_link`]).
    pub contents: bool,
    /// What it is, for a message.
    pub what: &'static str,
    /// What to do when it may not be used, for a message.
    pub hint: &'static str,
    /// The parameter which, when it is `false`, has the command do without it.
    pub without: Option<&'static str>,
}

impl FileUse {
    fn read(path: impl Into<PathBuf>, what: &'static str, hint: &'static str) -> Self {
        Self {
            path: path.into(),
            write: false,
            contents: false,
            what,
            hint,
            without: None,
        }
    }

    fn write(path: impl Into<PathBuf>, what: &'static str, hint: &'static str) -> Self {
        Self {
            write: true,
            ..Self::read(path, what, hint)
        }
    }

    fn with_contents(mut self) -> Self {
        self.contents = true;
        self
    }

    fn or_without(mut self, parameter: &'static str) -> Self {
        self.without = Some(parameter);
        self
    }
}

type Uses = Result<Vec<FileUse>, String>;

/// The commands that use files their parameters do not name, and which. (A command that names none and uses none is in
/// the list `NO_FILES` of `roots.rs`; a test there finds one in neither.)
const UNNAMED: &[(&str, fn(&Value, &mut dyn OpenProject) -> Uses)] = &[
    ("file.open", of_open),
    ("file.save", of_save),
    ("file.saveAs", of_save),
    ("build.start", of_build),
    ("build.transcode", of_transcode),
    ("build.revert", of_transcode),
    ("asset.transcodeStatus", of_transcode_status),
    ("asset.setMetadata", of_metadata),
    ("subtitle.readImageScript", of_image_script),
    ("subtitle.importImageScript", of_image_script),
    ("disc.setRomContent", of_rom_content),
    ("timeline.import", of_taking_out),
    ("timeline.create", of_taking_out),
    ("timeline.importSourceSubtitles", of_taking_out),
    ("bluray.playlists", of_bluray_folder),
    ("timeline.importBluray", of_bluray_import),
    ("menu.importBluray", of_bluray_import),
    ("preview.open", of_built_disc),
];

/// Whether [`unnamed_files`] knows `command`.
#[must_use]
pub fn has_unnamed_files(command: &str) -> bool {
    UNNAMED.iter().any(|(id, _)| *id == command)
}

/// The files `command` with `params` uses that its parameters do not name. What is wrong with the parameters is left for
/// the command to say (then it uses none).
///
/// # Errors
/// When what the project is cannot be told.
pub fn unnamed_files(command: &str, params: &Value, open: &mut dyn OpenProject) -> Uses {
    UNNAMED
        .iter()
        .find(|(id, _)| *id == command)
        .map_or_else(|| Ok(Vec::new()), |(_, uses)| uses(params, open))
}

const ELSEWHERE: &str = "Choose another place inside a write root";
const SAVE_FIRST: &str =
    "The command may write into it: save the project inside a write root first (file.saveAs)";
const READ_TOO: &str = "Give its folder as a read root too";

fn of_open(params: &Value, _: &mut dyn OpenProject) -> Uses {
    const OTHER: &str = "Give its folder as a read root too, or open another project";
    // A project that cannot be read is left for the command to report.
    let Some(project) = req_str(params, "path")
        .ok()
        .and_then(|path| disccraft_project::load(Path::new(&path)).ok())
    else {
        return Ok(Vec::new());
    };
    let mut uses = Vec::new();
    for reference in project.file_references().into_iter().map(Path::new) {
        uses.push(FileUse::read(
            reference,
            "a file the project refers to",
            OTHER,
        ));
        uses.extend(
            read_along(reference)?
                .into_iter()
                .map(|file| FileUse::read(file, "a file read with one of the project's", OTHER)),
        );
    }
    uses.extend(rom_content(&project));
    Ok(uses)
}

/// The ROM content folder of `project`, whose files go on the disc.
fn rom_content(project: &Project) -> Option<FileUse> {
    let folder = project.settings.rom_content.as_deref()?;
    (!folder.is_empty())
        .then(|| FileUse::read(folder, "the disc's ROM content folder", READ_TOO).with_contents())
}

fn of_rom_content(params: &Value, _: &mut dyn OpenProject) -> Uses {
    Ok(named(params, "path")
        .map(|folder| FileUse::read(folder, "the ROM content folder", READ_TOO).with_contents())
        .into_iter()
        .collect())
}

/// Save: the project's own file when none is named, the folders beside it, and the transcodes it takes along.
fn of_save(params: &Value, open: &mut dyn OpenProject) -> Uses {
    let own = open.file()?;
    let Some(target) = named(params, "path").or_else(|| own.clone()) else {
        return Ok(Vec::new());
    };
    let mut uses = vec![FileUse::write(
        &target,
        "the project's file",
        "Save it inside a write root (file.saveAs)",
    )];
    uses.extend(
        [
            crate::own_files::subtitle_folder_of(&target),
            crate::own_files::menu_folder_of(&target),
        ]
        .map(|folder| {
            FileUse::write(folder, "a folder kept beside the project", ELSEWHERE).with_contents()
        }),
    );
    if opt_bool(params, "moveCache") == Ok(Some(false)) {
        return Ok(uses);
    }
    let old = match &own {
        Some(own) if *own == target => None,
        Some(own) => Some(disccraft_build::project_cache_root(own)),
        None => open.unsaved_cache()?,
    };
    if let Some(old) = old.filter(|old| old.exists()) {
        const CACHE: &str = "the project's transcodes";
        uses.push(FileUse::write(old, CACHE, ELSEWHERE).or_without("moveCache"));
        let new = disccraft_build::project_cache_root(&target);
        uses.push(FileUse::write(new, CACHE, ELSEWHERE).or_without("moveCache"));
    }
    Ok(uses)
}

/// The build the parameters ask for (its caches aside); `None` when they ask for none.
fn build_options(params: &Value) -> Option<BuildOptions> {
    let output = match req_str(params, "output").ok()?.as_str() {
        "iso" => OutputKind::Iso,
        "ddp" => OutputKind::Ddp,
        _ => OutputKind::Folder,
    };
    Some(BuildOptions {
        output,
        path: named(params, "path")?,
        cache: named(params, "cache"),
        audio_language: None,
        project_cache: None,
    })
}

/// A folder a build writes its transcodes to; `hint` says what to do when it may not.
fn cache(folder: &Path, hint: &'static str) -> FileUse {
    FileUse::write(folder, "the folder of the build's transcodes", hint).with_contents()
}

/// The project's own folder of transcodes, which a build does without when told to (`"projectCache": false`).
fn own_cache(params: &Value, open: &mut dyn OpenProject) -> Result<Option<FileUse>, String> {
    if opt_bool(params, "projectCache") == Ok(Some(false)) {
        return Ok(None);
    }
    Ok(open.file()?.map(|own| {
        cache(&disccraft_build::project_cache_root(&own), ELSEWHERE).or_without("projectCache")
    }))
}

/// Where a build's transcodes are written: the cache named, or the project's, or beside the output.
fn caches(params: &Value, options: &BuildOptions, open: &mut dyn OpenProject) -> Uses {
    // (A build takes the one beside the output away when the project has its own.)
    let beside = disccraft_build::output_cache_dir(options);
    let mut uses = vec![cache(&beside, ELSEWHERE)];
    match &options.cache {
        Some(named) => uses.push(cache(named, "Name one inside a write root (\"cache\")")),
        None => uses.extend(own_cache(params, open)?),
    }
    Ok(uses)
}

/// Only looked at: where the builds write, so that the two speak of one folder.
fn of_transcode_status(params: &Value, open: &mut dyn OpenProject) -> Uses {
    Ok(own_cache(params, open)?.into_iter().collect())
}

fn of_transcode(params: &Value, open: &mut dyn OpenProject) -> Uses {
    match build_options(params) {
        Some(options) => caches(params, &options, open),
        None => Ok(Vec::new()),
    }
}

fn of_build(params: &Value, open: &mut dyn OpenProject) -> Uses {
    const OUTPUT: &str = "a file or folder the build makes";
    let Some(options) = build_options(params) else {
        return Ok(Vec::new());
    };
    let project = open.project()?;
    let rom = rom_content(&project);
    let mut output = disccraft_build::output_files(&options);
    // The ROM content goes beside the video in a disc folder: what is there of it is written over.
    if options.output == OutputKind::Folder
        && let Some(entries) = rom
            .as_ref()
            .and_then(|rom| std::fs::read_dir(&rom.path).ok())
    {
        output.extend(
            entries
                .flatten()
                .map(|entry| options.path.join(entry.file_name())),
        );
    }
    let mut uses: Vec<FileUse> = output
        .into_iter()
        .map(|path| {
            let place = FileUse::write(path, OUTPUT, ELSEWHERE);
            // (What else is in the folder chosen is not the build's.)
            if place.path == options.path {
                place
            } else {
                place.with_contents()
            }
        })
        .collect();
    uses.extend(caches(params, &options, open)?);
    uses.extend(rom);
    Ok(uses)
}

/// The asset's file, and the sidecar beside it its metadata may go to.
fn of_metadata(params: &Value, open: &mut dyn OpenProject) -> Uses {
    const FILE: &str = "the file the metadata is written to";
    const COPY: &str = "Metadata is written into the media file or beside it: import a copy of it inside a write root";
    let Ok(id) = req_u64(params, "asset") else {
        return Ok(Vec::new());
    };
    let project = open.project()?;
    let Some(asset) = project.assets.get(&AssetId(id)) else {
        return Ok(Vec::new());
    };
    Ok(metadata_edit::written_files(&asset.media_file())
        .into_iter()
        .map(|file| FileUse::write(file, FILE, COPY))
        .collect())
}

/// The pictures an image script lists, wherever its `Directory` line says they are.
fn of_image_script(params: &Value, open: &mut dyn OpenProject) -> Uses {
    let project = open.project()?;
    let Ok(cues) = crate::commands::image_script_cues(&project.settings, params) else {
        return Ok(Vec::new());
    };
    // (A script may show one picture many times.)
    let pictures: HashSet<PathBuf> = cues.1.into_iter().map(|cue| cue.picture).collect();
    Ok(pictures
        .into_iter()
        .map(|picture| FileUse::read(picture, "a picture the script names", READ_TOO))
        .collect())
}

/// The folders subtitles, sound and menu pictures are taken out into once the project has a file (before that they go to
/// the temporary folder).
fn of_taking_out(_: &Value, open: &mut dyn OpenProject) -> Uses {
    Ok(open.file()?.map_or_else(Vec::new, |own| {
        let folder = crate::own_files::subtitle_folder_of(&own);
        vec![
            FileUse::write(
                folder,
                "the folder subtitles taken out of videos go to",
                SAVE_FIRST,
            )
            .with_contents(),
        ]
    }))
}

fn of_bluray_folder(params: &Value, _: &mut dyn OpenProject) -> Uses {
    Ok(named(params, "path")
        .and_then(|path| crate::commands::bluray_folder(&path.to_string_lossy()))
        .map(|bdmv| FileUse::read(bdmv, "the disc's BDMV folder", READ_TOO).with_contents())
        .into_iter()
        .collect())
}

fn of_bluray_import(params: &Value, open: &mut dyn OpenProject) -> Uses {
    let mut uses = of_bluray_folder(params, open)?;
    uses.extend(of_taking_out(params, open)?);
    if let Some(own) = open.file()? {
        let folder = crate::own_files::menu_folder_of(&own);
        uses.push(
            FileUse::write(folder, "the folder of the project's menu files", SAVE_FIRST)
                .with_contents(),
        );
    }
    Ok(uses)
}

/// The folders of a built disc in the folder chosen.
fn of_built_disc(params: &Value, _: &mut dyn OpenProject) -> Uses {
    const DISC: &str = "a folder of the disc";
    let Some(path) = named(params, "path").filter(|path| path.is_dir()) else {
        return Ok(Vec::new());
    };
    Ok(disccraft_vm::DiscFiles::places(&path)
        .into_iter()
        .map(|folder| FileUse::read(folder, DISC, READ_TOO).with_contents())
        .collect())
}

/// The path in the parameter `key`, when it names one.
fn named(params: &Value, key: &str) -> Option<PathBuf> {
    opt_str(params, key)
        .ok()
        .flatten()
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
}

/// The files that are read with the media file, picture or subtitle file at `path`: the pictures of a VobSub's `.idx` (in
/// the `.sub`) and an index kept beside a stream, its XMP sidecars, the pictures an SVG drawing links to, and the files an
/// EffectCraft project or a SoundCraft session names.
///
/// # Errors
/// When such a document is too large to look through.
pub fn read_along(path: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = crate::metadata::sidecars(path);
    files.extend(
        ["sub", "idx"]
            .map(|extension| path.with_extension(extension))
            .into_iter()
            .filter(|beside| beside != path && beside.exists()),
    );
    files.extend(disccraft_photo::linked_pictures(path));
    files.extend(named_in_documents(path)?);
    Ok(files)
}

/// The files the Craft document at `path` (an EffectCraft project, a SoundCraft session) names in its text, and those the
/// documents among them name: every string in it that is the path of a file there is, so that none is missed whatever
/// the app keeps it as. (A movie it has rendered is among them too.) A path on another computer is not looked up.
fn named_in_documents(path: &Path) -> Result<Vec<PathBuf>, String> {
    const MOST_BYTES: u64 = 256 << 20;
    let is_document = |path: &Path| {
        path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("ecproj") || extension.eq_ignore_ascii_case("scraft")
        })
    };
    let mut named = Vec::new();
    let mut seen = HashSet::new();
    let mut left = vec![path.to_path_buf()];
    while let Some(document) = left.pop() {
        if !is_document(&document) || !seen.insert(document.clone()) {
            continue;
        }
        let Ok(size) = std::fs::metadata(&document).map(|found| found.len()) else {
            continue;
        };
        if size > MOST_BYTES {
            return Err(format!(
                "{} is too large to look through for the files it names",
                document.display()
            ));
        }
        let Some(content) = std::fs::read(&document)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            continue;
        };
        let folder = document.parent().unwrap_or(Path::new(""));
        let mut values = vec![&content];
        while let Some(value) = values.pop() {
            match value {
                Value::Array(items) => values.extend(items),
                Value::Object(fields) => values.extend(fields.values()),
                Value::String(text) if (3..4096).contains(&text.len()) => {
                    let text = path_of_url(text).unwrap_or_else(|| text.clone());
                    let elsewhere = text.starts_with("\\\\") || text.starts_with("//");
                    let file = folder.join(&text);
                    if elsewhere || file.is_file() {
                        left.push(file.clone());
                        named.push(file);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(named)
}

/// The path a `file:` URL names (RFC 8089): its `%XX` read, the slash before a drive letter taken away, and another
/// computer's written `//name/`. `None` for a text that is no such URL.
fn path_of_url(text: &str) -> Option<String> {
    let (scheme, rest) = text.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let mut bytes = Vec::with_capacity(rest.len());
    let mut left = rest.as_bytes();
    while let Some((&first, after)) = left.split_first() {
        let coded = (first == b'%')
            .then(|| after.get(..2))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        bytes.push(coded.unwrap_or(first));
        left = if coded.is_some() {
            after.get(2..).unwrap_or_default()
        } else {
            after
        };
    }
    let path = String::from_utf8_lossy(&bytes).into_owned();
    let local = path
        .strip_prefix("//localhost/")
        .or_else(|| path.strip_prefix("///"))
        .map_or(path.clone(), |rest| format!("/{rest}"));
    let drive = local
        .strip_prefix('/')
        .filter(|rest| cfg!(windows) && rest.as_bytes().get(1) == Some(&b':'));
    Some(drive.map_or(local.clone(), ToOwned::to_owned))
}

/// The most files and folders [`each_link`] looks through.
const MOST_ENTRIES: usize = 500_000;

/// Asks `allow` about each link (a symbolic link, a Windows junction) in `folder`, however deep, and in the folders those
/// lead to. Each folder is looked through once, so links that lead round in a circle end. What cannot be listed cannot be
/// read by the command either.
///
/// # Errors
/// The first that `allow` refuses, or that there is more in the folder than can be looked through.
pub fn each_link(
    folder: &Path,
    allow: &mut dyn FnMut(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let mut seen = HashSet::new();
    let mut left = vec![folder.to_path_buf()];
    let mut entries = 0_usize;
    while let Some(dir) = left.pop() {
        let (Ok(real), Ok(listing)) = (dir.canonicalize(), std::fs::read_dir(&dir)) else {
            continue;
        };
        if !seen.insert(real) {
            continue;
        }
        for entry in listing.flatten() {
            entries = entries.saturating_add(1);
            if entries > MOST_ENTRIES {
                return Err(format!(
                    "{} holds more than {MOST_ENTRIES} files and folders, too many to look through for links",
                    folder.display()
                ));
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_symlink() {
                allow(&path)?;
                if path.is_dir() {
                    left.push(path);
                }
            } else if kind.is_dir() {
                left.push(path);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{FileUse, OpenProject, each_link, unnamed_files};
    use crate::Session;
    use disccraft_project::{Link, Project};
    use disccraft_test_support::{TempDir, link_folder};
    use serde_json::{Value, json};
    use std::error::Error;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    struct Own<'a>(&'a Session);

    impl OpenProject for Own<'_> {
        fn file(&mut self) -> Result<Option<PathBuf>, String> {
            Ok(self.0.path.clone())
        }

        fn unsaved_cache(&mut self) -> Result<Option<PathBuf>, String> {
            Ok(None)
        }

        fn project(&mut self) -> Result<Rc<Project>, String> {
            Ok(Rc::new(self.0.project.clone()))
        }
    }

    fn entries(folder: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect()
    }

    /// M6.1132: whatever a build leaves at its output, beside it and beside the project is among the files
    /// [`unnamed_files`] tells: a build that begins to make another is found here.
    #[test]
    fn a_build_makes_nothing_it_does_not_tell() -> Result<(), Box<dyn Error>> {
        let dir = TempDir::new("engine-unnamed")?;
        let folder = |name: &str| -> std::io::Result<PathBuf> {
            let folder = dir.join(name);
            std::fs::create_dir_all(&folder)?;
            Ok(folder)
        };
        let (media, kept, out, rom) = (
            folder("media")?,
            folder("kept")?,
            folder("out")?,
            folder("rom")?,
        );
        std::fs::write(rom.join("note.txt"), b"note")?;
        let slide = media.join("slide.svg");
        std::fs::write(
            &slide,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="#36c"/></svg>"##,
        )?;
        let mut session = Session::new();
        let id = |value: Value, key: &str| value.get(key).and_then(Value::as_u64).ok_or("no id");
        let slide = id(
            session.execute("asset.import", &json!({ "path": slide }))?,
            "asset",
        )?;
        let show = id(
            session.execute("slideshow.create", &json!({ "slideSeconds": 1 }))?,
            "slideshow",
        )?;
        session.execute(
            "slideshow.addSlide",
            &json!({ "slideshow": show, "asset": slide }),
        )?;
        session.project.settings.first_play = Link::Slideshow { id: show };
        session.execute("disc.setRomContent", &json!({ "path": rom }))?;
        session.execute("file.saveAs", &json!({ "path": kept.join("Trip.dcproj") }))?;
        for (output, name) in [("folder", "disc"), ("iso", "disc.iso"), ("ddp", "image")] {
            let path = out.join(output).join(name);
            std::fs::create_dir_all(out.join(output))?;
            for project_cache in [true, false] {
                let params =
                    json!({ "output": output, "path": path, "projectCache": project_cache });
                let told: Vec<PathBuf> = unnamed_files("build.start", &params, &mut Own(&session))?
                    .into_iter()
                    .filter(|used| used.write)
                    .map(|used| used.path)
                    .collect();
                let before = entries(&kept);
                session.execute("build.start", &params)?;
                // (In a disc's folder each entry is told by itself, not the folder's whole contents.)
                let made = entries(&out.join(output))
                    .into_iter()
                    .chain(entries(&path))
                    .chain(
                        entries(&kept)
                            .into_iter()
                            .filter(|file| !before.contains(file)),
                    );
                for file in made {
                    assert!(
                        told.contains(&file),
                        "{output}: {} is not among {told:?}",
                        file.display()
                    );
                }
            }
        }
        Ok(())
    }

    /// M6.1132: what a command can do without says how, and what it only reads is not asked to be written.
    #[test]
    fn a_saved_project_brings_its_own_folders() -> Result<(), Box<dyn Error>> {
        let mut session = Session::new();
        let own = Path::new("kept").join("Trip.dcproj");
        session.path = Some(own.clone());
        let uses = |command: &str, params: Value| -> Result<Vec<FileUse>, String> {
            unnamed_files(command, &params, &mut Own(&session))
        };
        let build = json!({ "output": "iso", "path": "out/disc.iso" });
        let cache = own.with_file_name("Trip.cache");
        let of =
            |uses: &[FileUse], path: &Path| uses.iter().find(|used| used.path == path).cloned();
        let found =
            of(&uses("build.start", build.clone())?, &cache).ok_or("the project's cache")?;
        assert!(found.write && found.contents);
        assert_eq!(found.without, Some("projectCache"));
        for without in [
            json!({ "output": "iso", "path": "out/disc.iso", "cache": "elsewhere" }),
            json!({ "output": "iso", "path": "out/disc.iso", "projectCache": false }),
        ] {
            assert_eq!(of(&uses("build.start", without)?, &cache), None);
        }
        for name in ["disc.files", "disc.iso.part", "disc.layerbreak.txt"] {
            let found = of(
                &uses("build.start", build.clone())?,
                &Path::new("out").join(name),
            );
            assert!(found.is_some_and(|used| used.write), "{name}");
        }
        for name in ["Trip.dcproj", "Trip.subtitles", "Trip.menus"] {
            let found = of(&uses("file.save", Value::Null)?, &own.with_file_name(name));
            assert!(found.is_some_and(|used| used.write), "{name}");
        }
        assert_eq!(uses("menu.create", Value::Null)?, []);
        Ok(())
    }

    /// M6.1132: every link is asked about once, at any depth, and one that is refused ends the search.
    #[test]
    fn links_are_asked_about_and_followed_once() -> Result<(), Box<dyn Error>> {
        let dir = TempDir::new("engine-links")?;
        let (own, more) = (dir.join("own"), dir.join("more"));
        for folder in [own.join("deep"), more.clone()] {
            std::fs::create_dir_all(folder)?;
        }
        link_folder(&more, &own.join("deep").join("more"))?;
        link_folder(&own, &more.join("round"))?;
        let mut asked = Vec::new();
        each_link(&own, &mut |link| {
            asked.push(link.to_path_buf());
            Ok(())
        })?;
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(each_link(&own, &mut |_| Err("no".to_owned())).is_err());
        Ok(())
    }
}
