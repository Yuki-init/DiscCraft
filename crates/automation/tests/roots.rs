//! M6.1132: the files a command uses that none of its parameters names stay inside the roots of `disccraft-cli mcp` too:
//! what is made beside a project or a disc image, what a project, an image script or a drawing refers to, and what a link
//! in a folder leads to. (The parameters themselves: the tests in `src/roots.rs`.)

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use disccraft_automation::{McpServer, PathGuard};
use disccraft_test_support::{TempDir, link_file};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A folder with one that may only be read, one that may be read and written, and one outside both.
struct Places {
    top: TempDir,
    read: PathBuf,
    write: PathBuf,
    outside: PathBuf,
}

impl Places {
    fn new(name: &str) -> Self {
        let top = TempDir::new(name).unwrap();
        let folder = |name: &str| {
            let folder = top.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            folder
        };
        let (read, write, outside) = (folder("read"), folder("write"), folder("outside"));
        Self {
            top,
            read,
            write,
            outside,
        }
    }

    /// An agent's tools with these roots.
    fn tools(&self) -> Tools {
        Tools::new(
            &[self.read.clone(), self.write.clone()],
            std::slice::from_ref(&self.write),
        )
    }

    /// Tools that may use every folder here, to make what a test starts from.
    fn all(&self) -> Tools {
        let top = [self.top.to_path_buf()];
        Tools::new(&top, &top)
    }

    /// A project of one short slideshow at `file` (its slide is in the read root).
    fn project(&self, file: &Path) {
        let slide = self.read.join("slide.svg");
        drawing(&slide, "");
        let mut tools = self.all();
        let slide = tools.run("asset.import", json!({ "path": slide })).unwrap()["asset"].clone();
        let show = tools
            .run("slideshow.create", json!({ "slideSeconds": 1 }))
            .unwrap()["slideshow"]
            .clone();
        tools
            .run(
                "slideshow.addSlide",
                json!({ "slideshow": show, "asset": slide }),
            )
            .unwrap();
        let first = disccraft_project::Link::Slideshow {
            id: show.as_u64().unwrap(),
        };
        tools
            .run("nav.setFirstPlay", json!({ "target": first }))
            .unwrap();
        tools.run("file.saveAs", json!({ "path": file })).unwrap();
    }
}

struct Tools(McpServer);

impl Tools {
    fn new(read: &[PathBuf], write: &[PathBuf]) -> Self {
        Self(McpServer::new(PathGuard::new(read, write).unwrap()))
    }

    /// The command's result, or the message of its refusal.
    fn run(&mut self, command: &str, params: Value) -> Result<Value, String> {
        let line = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "disccraft_execute", "arguments": { "command": command, "params": params } },
        });
        let reply: Value =
            serde_json::from_str(&self.0.handle_line(&line.to_string()).unwrap()).unwrap();
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}"));
        if reply["result"]["isError"] == json!(false) {
            Ok(serde_json::from_str(text).unwrap())
        } else {
            Err(text.to_owned())
        }
    }

    /// The command is refused with a message that names `file`, the kind of root and what to do.
    #[track_caller]
    fn refused(&mut self, command: &str, params: Value, (file, root): (&str, &str)) {
        match self.run(command, params) {
            Ok(value) => panic!("{command} ran: {value}"),
            Err(message) => {
                println!("{message}");
                assert!(message.contains(file), "{message}");
                assert!(message.contains(root), "{message}");
            }
        }
    }
}

const READ: &str = "read root";
const WRITE: &str = "write root";

/// A drawing 40 × 30 at `path` with `more` in it.
fn drawing(path: &Path, more: &str) {
    let text = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="#36c"/>{more}</svg>"##
    );
    std::fs::write(path, text).unwrap();
}

/// A picture (BMP) of 16 × 16 pixels at `path`, half of it white.
fn picture(path: &Path) {
    let mut bytes = b"BM".to_vec();
    for field in [54_u32 + 16 * 48, 0, 54, 40, 16, 16] {
        bytes.extend(field.to_le_bytes());
    }
    bytes.extend([1, 0, 24, 0]);
    bytes.extend([0; 24]);
    for row in 0..16 {
        bytes.extend([if row < 8 { 0_u8 } else { 255 }; 48]);
    }
    std::fs::write(path, bytes).unwrap();
}

/// A link at `link` to the folder `target`.
fn link_folder(target: &Path, link: &Path) {
    disccraft_test_support::link_folder(target, link).unwrap();
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The transcodes of a saved project go beside it, unless that folder may only be read: then beside the output.
#[test]
fn a_build_writes_no_transcodes_beside_a_project_that_may_only_be_read() {
    let places = Places::new("roots-cache");
    let file = places.read.join("show.dcproj");
    places.project(&file);
    let before = names(&places.read);
    let mut tools = places.tools();
    tools.run("file.open", json!({ "path": file })).unwrap();
    let disc = places.write.join("disc");
    let built = tools.run(
        "build.start",
        json!({ "output": "folder", "path": disc, "audioLanguage": "en" }),
    );
    assert!(built.is_ok(), "{built:?}");
    assert!(disc.join("VIDEO_TS").join("VIDEO_TS.IFO").is_file());
    assert_eq!(names(&places.read), before);
    for command in ["build.transcode", "build.revert"] {
        let ran = tools.run(
            command,
            json!({ "output": "folder", "path": disc, "asset": 1 }),
        );
        assert!(ran.is_ok(), "{command}: {ran:?}");
        assert_eq!(names(&places.read), before, "{command}");
    }
    // The status is that of the folder the build used.
    tools
        .run(
            "build.start",
            json!({ "output": "folder", "path": disc, "audioLanguage": "en" }),
        )
        .unwrap();
    let status = tools
        .run(
            "asset.transcodeStatus",
            json!({ "output": "folder", "path": disc }),
        )
        .unwrap();
    assert_eq!(names(&places.read), before, "{status}");
    // A cache named is still checked as it was.
    tools.refused(
        "build.start",
        json!({ "output": "folder", "path": disc, "cache": places.read.join("show.cache") }),
        ("show.cache", WRITE),
    );
}

/// Ordinary use: a project in a folder that may be read and written, built beside it, saved again under another name.
#[test]
fn a_project_in_a_write_root_keeps_its_transcodes_beside_it() {
    let places = Places::new("roots-ordinary");
    let file = places.write.join("show.dcproj");
    places.project(&file);
    let mut tools = places.tools();
    tools.run("file.open", json!({ "path": file })).unwrap();
    let image = places.write.join("disc.iso");
    let built = tools.run(
        "build.start",
        json!({ "output": "iso", "path": image, "audioLanguage": "en" }),
    );
    assert!(built.is_ok(), "{built:?}");
    assert!(image.is_file());
    assert!(places.write.join("show.cache").is_dir());
    assert!(!places.write.join("disc.files").exists());
    let later = places.write.join("later.dcproj");
    tools.run("file.saveAs", json!({ "path": later })).unwrap();
    assert!(places.write.join("later.cache").is_dir());
    assert!(!places.write.join("show.cache").exists());
    tools.run("file.save", json!({})).unwrap();
}

/// What an image is made in and from is beside it, so a write root itself is no place for a DDP image, and a link there
/// leads nowhere else.
#[test]
fn what_is_made_beside_a_disc_image_stays_in_the_write_roots() {
    let places = Places::new("roots-output");
    let file = places.write.join("show.dcproj");
    places.project(&file);
    let mut tools = places.tools();
    tools.run("file.open", json!({ "path": file })).unwrap();
    let before = names(&places.top);
    tools.refused(
        "build.start",
        json!({ "output": "ddp", "path": places.write }),
        ("write.files", WRITE),
    );
    assert_eq!(names(&places.top), before);

    link_folder(&places.outside, &places.write.join("disc.files"));
    tools.refused(
        "build.start",
        json!({ "output": "iso", "path": places.write.join("disc.iso") }),
        ("outside", WRITE),
    );
    let folder = places.write.join("folder");
    std::fs::create_dir_all(&folder).unwrap();
    link_folder(&places.outside, &folder.join("VIDEO_TS"));
    tools.refused(
        "build.start",
        json!({ "output": "folder", "path": folder }),
        ("outside", WRITE),
    );
    assert!(names(&places.outside).is_empty());

    // The transcodes' folder is a link, or holds one.
    link_folder(&places.outside, &places.write.join("linked"));
    let cache = places.write.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    link_folder(&places.outside, &cache.join("DVD"));
    for cache in ["linked", "cache"] {
        for command in ["build.start", "build.transcode", "build.revert"] {
            tools.refused(
                command,
                json!({ "output": "iso", "path": places.write.join("other.iso"), "asset": 1,
                    "cache": places.write.join(cache) }),
                ("outside", WRITE),
            );
        }
    }
    assert!(names(&places.outside).is_empty());
}

/// Save As takes the transcodes along, but not out of a folder that may only be read.
#[test]
fn saving_elsewhere_leaves_the_transcodes_in_a_folder_that_may_only_be_read() {
    let places = Places::new("roots-save");
    let file = places.read.join("show.dcproj");
    places.project(&file);
    let kept = places.read.join("show.cache").join("DVD").join("a.m2v");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, b"m2v").unwrap();
    let mut tools = places.tools();
    tools.run("file.open", json!({ "path": file })).unwrap();
    let copy = places.write.join("copy.dcproj");
    tools.run("file.saveAs", json!({ "path": copy })).unwrap();
    assert!(copy.is_file());
    assert!(kept.is_file(), "moved out of the read root");
    assert!(!places.write.join("copy.cache").exists());
}

/// The folders kept beside a project are written when it is saved: one that is a link leads nowhere else.
#[test]
fn saving_follows_no_link_out_of_the_write_roots() {
    let places = Places::new("roots-save-link");
    link_folder(&places.outside, &places.write.join("copy.menus"));
    let mut tools = places.tools();
    tools.refused(
        "file.saveAs",
        json!({ "path": places.write.join("copy.dcproj") }),
        ("outside", WRITE),
    );
}

/// An image script says itself where its pictures are.
#[test]
fn an_image_scripts_pictures_are_read_in_the_read_roots_only() {
    let places = Places::new("roots-script");
    let write = |name: &str, directory: &Path| {
        let script = places.read.join(name);
        let text = format!(
            "Directory {}\n1 00;00;01;00 00;00;02;00 one.bmp\n",
            directory.display()
        );
        std::fs::write(&script, text).unwrap();
        script
    };
    picture(&places.outside.join("one.bmp"));
    std::fs::create_dir_all(places.read.join("pictures")).unwrap();
    picture(&places.read.join("pictures").join("one.bmp"));
    let absolute = write("absolute.txt", &places.outside);
    let relative = write("relative.txt", Path::new("../outside"));
    let inside = write("inside.txt", Path::new("pictures"));
    let mut tools = places.tools();
    for script in [&absolute, &relative] {
        for command in ["subtitle.readImageScript", "subtitle.importImageScript"] {
            tools.refused(command, json!({ "path": script }), ("one.bmp", READ));
        }
    }
    let read = tools
        .run("subtitle.readImageScript", json!({ "path": inside }))
        .unwrap();
    assert_eq!(read["cues"], 1, "{read}");
}

/// What is in the ROM content folder goes on the disc, so a link in it must lead into a read root: when the folder is
/// set, when a project names it, and when the disc is built.
#[test]
fn a_link_in_the_rom_content_leads_to_no_other_folder() {
    let places = Places::new("roots-rom");
    std::fs::write(places.outside.join("secret.txt"), b"secret").unwrap();
    let rom = places.read.join("rom");
    let more = places.read.join("more");
    for folder in [&rom, &more] {
        std::fs::create_dir_all(folder.join("deep")).unwrap();
    }
    std::fs::write(more.join("note.txt"), b"note").unwrap();
    // One that stays in the read roots is followed.
    link_folder(&more, &rom.join("more"));
    let file = places.write.join("show.dcproj");
    places.project(&file);
    let mut tools = places.tools();
    tools.run("file.open", json!({ "path": file })).unwrap();
    tools
        .run("disc.setRomContent", json!({ "path": rom }))
        .unwrap();
    let disc = places.write.join("disc");
    let build = json!({ "output": "folder", "path": disc, "audioLanguage": "en" });
    tools.run("build.start", build.clone()).unwrap();
    assert!(disc.join("more").join("note.txt").is_file());
    tools.run("file.save", json!({})).unwrap();

    // One made after the folder was set, two folders down and behind another link.
    link_folder(&places.outside, &more.join("deep").join("away"));
    tools.refused("build.start", build, ("away", READ));
    assert!(!disc.join("more").join("deep").join("away").exists());
    tools.refused("disc.setRomContent", json!({ "path": rom }), ("away", READ));
    places
        .tools()
        .refused("file.open", json!({ "path": file }), ("away", READ));

    // A link back to the folder itself ends the search, and says nothing against it.
    let round = places.read.join("round");
    std::fs::create_dir_all(&round).unwrap();
    link_folder(&round, &round.join("again"));
    let set = tools.run("disc.setRomContent", json!({ "path": round }));
    assert!(
        set.as_ref().err().is_none_or(|why| !why.contains("root")),
        "{set:?}"
    );

    // A file that is a link.
    let single = places.read.join("single");
    std::fs::create_dir_all(&single).unwrap();
    if link_file(
        &places.outside.join("secret.txt"),
        &single.join("plain.txt"),
    ) {
        tools.refused(
            "disc.setRomContent",
            json!({ "path": single }),
            ("plain.txt", READ),
        );
    }
}

/// The metadata of an asset is written into its file, or beside it.
#[test]
fn metadata_is_not_written_into_a_file_that_may_only_be_read() {
    let places = Places::new("roots-metadata");
    let (kept, copy) = (places.read.join("a.svg"), places.write.join("a.svg"));
    for file in [&kept, &copy] {
        drawing(file, "");
    }
    let before = std::fs::read(&kept).unwrap();
    let mut tools = places.tools();
    let title = |asset: &Value| json!({ "asset": asset, "fields": { "dc:title": "Trip" } });
    let asset = tools.run("asset.import", json!({ "path": kept })).unwrap()["asset"].clone();
    tools.refused("asset.setMetadata", title(&asset), ("a.svg", WRITE));
    assert_eq!(std::fs::read(&kept).unwrap(), before);
    assert_eq!(names(&places.read), ["a.svg"]);
    let asset = tools.run("asset.import", json!({ "path": copy })).unwrap()["asset"].clone();
    tools.run("asset.setMetadata", title(&asset)).unwrap();
}

/// A drawing may show other pictures, by their paths.
#[test]
fn a_drawing_shows_no_picture_outside_the_read_roots() {
    let places = Places::new("roots-drawing");
    std::fs::write(places.outside.join("private.png"), b"png").unwrap();
    let linked = places.read.join("linked.svg");
    drawing(
        &linked,
        r#"<image href="../outside/private.png" width="9" height="9"/>"#,
    );
    let beside = places.read.join("beside.svg");
    drawing(&beside, r#"<image href="b.png" width="9" height="9"/>"#);
    let mut tools = places.tools();
    tools.refused(
        "asset.import",
        json!({ "path": linked }),
        ("private.png", READ),
    );
    tools
        .run("asset.import", json!({ "path": beside }))
        .unwrap();
    // A project that has such a drawing is not opened.
    let file = places.read.join("show.dcproj");
    let mut all = places.all();
    all.run("asset.import", json!({ "path": linked })).unwrap();
    all.run("file.saveAs", json!({ "path": file })).unwrap();
    tools.refused("file.open", json!({ "path": file }), ("private.png", READ));
}

/// An EffectCraft project is rendered with the media it names, and so is one it names itself.
#[test]
fn a_craft_document_uses_no_media_outside_the_read_roots() {
    let places = Places::new("roots-document");
    for folder in [&places.read, &places.outside] {
        std::fs::write(folder.join("film.mp4"), b"film").unwrap();
    }
    let document = |name: &str, path: &str| {
        let file = places.read.join(name);
        let text =
            json!({ "items": [{ "name": "Film", "source": { "path": path } }], "note": "a/b" });
        std::fs::write(&file, text.to_string()).unwrap();
        file
    };
    let away = places.outside.join("film.mp4");
    let direct = document("direct.ecproj", &away.to_string_lossy());
    let above = document("above.ecproj", "../outside/film.mp4");
    let nested = document("nested.ecproj", "direct.ecproj");
    let sound = document("sound.scraft", &away.to_string_lossy());
    // The same as a `file:` URL, with a letter of the name written as a code.
    let url = format!("file:///{}", away.to_string_lossy().replace('\\', "/"))
        .replace("file:////", "file:///")
        .replace("film.mp4", "f%69lm.mp4");
    let by_url = document("url.ecproj", &url);
    let mut tools = places.tools();
    for file in [direct, above, nested, sound, by_url] {
        tools.refused("asset.import", json!({ "path": file }), ("film.mp4", READ));
    }
    let own = document(
        "own.ecproj",
        &places.read.join("film.mp4").to_string_lossy(),
    );
    let gone = document("gone.ecproj", "../outside/not-rendered-yet.mp4");
    for file in [own, gone] {
        tools.run("asset.import", json!({ "path": file })).unwrap();
    }
}

/// A playlist is read with the disc above it, and a disc's folders may be links.
#[test]
fn a_disc_is_read_in_the_read_roots_only() {
    let places = Places::new("roots-disc");
    for folder in ["PLAYLIST", "STREAM"] {
        std::fs::create_dir_all(places.top.join(folder)).unwrap();
    }
    let mut tools = places.tools();
    // `read` is beside PLAYLIST and STREAM here, so its parent counts as the disc's BDMV.
    for command in [
        "bluray.playlists",
        "timeline.importBluray",
        "menu.importBluray",
    ] {
        tools.refused(
            command,
            json!({ "path": places.read, "playlist": 0, "menu": 0 }),
            ("BDMV", READ),
        );
    }
    let disc = places.read.join("disc");
    for folder in ["BDMV/PLAYLIST", "VIDEO_TS"] {
        std::fs::create_dir_all(disc.join(folder)).unwrap();
    }
    link_folder(&places.outside, &disc.join("BDMV").join("STREAM"));
    tools.refused(
        "bluray.playlists",
        json!({ "path": disc }),
        ("STREAM", READ),
    );
    tools.refused("preview.open", json!({ "path": disc }), ("STREAM", READ));
}

/// The subtitles and menu pictures taken out of videos and discs go beside the project.
#[test]
fn nothing_is_taken_out_beside_a_project_that_may_only_be_read() {
    let places = Places::new("roots-taken");
    let file = places.read.join("show.dcproj");
    places.project(&file);
    let disc = places.read.join("disc");
    for folder in ["BDMV/PLAYLIST", "BDMV/STREAM"] {
        std::fs::create_dir_all(disc.join(folder)).unwrap();
    }
    let mut tools = places.tools();
    tools.run("file.open", json!({ "path": file })).unwrap();
    for command in ["timeline.importBluray", "menu.importBluray"] {
        tools.refused(
            command,
            json!({ "path": disc, "playlist": 0 }),
            ("file.saveAs", WRITE),
        );
    }
}
