//! M6.1140: the AppImage runtime has LGPL-2.1 code in it, so its licences are in NOTICE and its source goes out with
//! each release. `packaging/linux/appimage-runtime.sh` checks all of that when a release is packaged; these tests check
//! on every computer what needs no download, so that another runtime in that script fails here first.

use std::path::Path;

fn repository_file(path: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    std::fs::read_to_string(root.join(path)).unwrap()
}

/// What `name=` is set to in the script.
fn pinned<'a>(script: &'a str, name: &str) -> &'a str {
    let line = script
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix('='));
    line.unwrap()
}

/// The parts of the runtime the script has the sources of, each with its version.
fn parts(script: &str) -> Vec<String> {
    let (_, sources) = script.split_once("\nsources=\"\\\n").unwrap();
    let (sources, _) = sources.split_once('"').unwrap();
    let version = pinned(script, "runtime_version");
    sources
        .lines()
        .map(|line| {
            let (name, rest) = line.split_once(' ').unwrap();
            let part_version = rest.split(' ').next().unwrap();
            format!(
                "{name} {}",
                part_version.replace("$runtime_version", version)
            )
        })
        .collect()
}

#[test]
fn the_notices_are_about_the_runtime_the_appimages_start_with() {
    let script = repository_file("packaging/linux/appimage-runtime.sh");
    let parts = parts(&script);
    assert!(parts.len() >= 7, "{parts:?}");
    assert!(parts.iter().any(|part| part.starts_with("libfuse ")));
    for document in ["NOTICE", "ATTRIBUTION.md"] {
        let text = repository_file(document);
        for part in &parts {
            assert!(text.contains(part.as_str()), "{document}: no {part}");
        }
    }
    let notice = repository_file("NOTICE");
    assert!(notice.contains(pinned(&script, "runtime_commit")));
    assert!(notice.contains("GNU LESSER GENERAL PUBLIC LICENSE"));
    assert!(notice.contains("END OF TERMS AND CONDITIONS"));
}

#[test]
fn no_appimage_is_released_before_its_runtimes_source() {
    let workflow = repository_file(".github/workflows/release.yml");
    let job = |name: &str| {
        let (_, job) = workflow.split_once(&format!("\n  {name}:\n")).unwrap();
        let next = job.lines().skip(1).position(|line| {
            line.starts_with("  ") && !line.starts_with("   ") && line.ends_with(':')
        });
        let lines = next.map_or(usize::MAX, |at| at + 1);
        job.lines().take(lines).collect::<Vec<_>>().join("\n")
    };
    assert!(
        job("linux").contains("\n    needs: [third-party-licenses, appimage-runtime-source]\n")
    );
    let source = job("appimage-runtime-source");
    assert!(source.contains("appimage-runtime.sh source dist"));
    assert!(source.contains("gh release upload \"$TAG\" dist/*"));
    // The runtime comes from that script alone, and package.sh takes no other.
    assert!(!workflow.contains("type2-runtime"));
    assert!(job("linux").contains("appimage-runtime.sh\" program"));
    let package = repository_file("packaging/linux/package.sh");
    assert!(package.contains("appimage-runtime.sh\" check \"$ARCH\" \"$APPIMAGE_RUNTIME\""));
}
