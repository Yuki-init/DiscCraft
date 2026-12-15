//! The user's own files kept as JSON in the library's folder (the library's `library.json`, the styles'
//! `styles.json`), M6.747. They are written through a temporary file that then takes the old one's place, so a stop
//! half-way leaves the old file. A file that cannot be read is moved aside (`library.unreadable.json`) instead of
//! being read as empty and written over at the next save. Entries this version cannot read (a newer DiscCraft's) are
//! kept as they are and written back. Before, a damaged file, or one from a newer version, lost every item at the
//! next save.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// The most names tried when the name for an unreadable file is taken (`library.unreadable-2.json`, ...).
const MAX_ASIDE_NAMES: u32 = 100;

/// The JSON object in `path`: `None` when there is no file, or it cannot be read; a file that is not a JSON object
/// is moved aside first.
pub(crate) fn read_object(path: &Path) -> Option<Map<String, Value>> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(object)) => Some(object),
        Ok(_) | Err(_) => {
            move_aside(path);
            None
        }
    }
}

/// The array `key` of `object`, taken out of it: empty when there is none. `None` (after moving the file aside)
/// when it is something other than an array, so that it is not written over.
pub(crate) fn take_array(
    object: &mut Map<String, Value>,
    key: &str,
    path: &Path,
) -> Option<Vec<Value>> {
    match object.remove(key) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(values)) => Some(values),
        Some(_) => {
            move_aside(path);
            None
        }
    }
}

/// `values` read one by one as `T`: the ones that read, and the others as they are.
pub(crate) fn read_entries<T: DeserializeOwned>(values: Vec<Value>) -> (Vec<T>, Vec<Value>) {
    let mut read = Vec::new();
    let mut unread = Vec::new();
    for value in values {
        match serde_json::from_value::<T>(value.clone()) {
            Ok(entry) => read.push(entry),
            Err(_) => unread.push(value),
        }
    }
    (read, unread)
}

/// `value` (an object) with `unread` added after the entries of its array `key`.
pub(crate) fn with_unread(mut value: Value, key: &str, unread: &[Value]) -> Value {
    if !unread.is_empty() {
        if let Some(Value::Array(entries)) = value.get_mut(key) {
            entries.extend(unread.iter().cloned());
        } else if let Value::Object(object) = &mut value {
            object.insert(key.to_owned(), Value::Array(unread.to_vec()));
        }
    }
    value
}

/// Writes `value` to `path` (its folder made if need be) through `<name>.tmp` beside it, which then takes the old
/// file's place.
///
/// # Errors
///
/// When the folder, the temporary file or the replacing fails, as a message for the status bar.
pub(crate) fn write(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(value).map_err(|error| error.to_string())?;
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, text).map_err(|error| error.to_string())?;
    disccraft_project::finish_file(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        error.to_string()
    })
}

/// Moves an unreadable `path` aside, to `<stem>.unreadable.json` (or `-2`, `-3`, ... when that is taken), so that
/// the next save does not write over it. Nothing is lost when it cannot be moved: the save then fails to replace it
/// only if the file system refuses that too.
fn move_aside(path: &Path) {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    for number in 1..=MAX_ASIDE_NAMES {
        let name = if number == 1 {
            format!("{stem}.unreadable.json")
        } else {
            format!("{stem}.unreadable-{number}.json")
        };
        let aside = path.with_file_name(name);
        if !aside.exists() {
            // M6.1189: also while another program reads it for a moment.
            let _ = disccraft_project::rename(path, &aside);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{read_entries, read_object, take_array, with_unread, write};
    use serde_json::json;

    #[test]
    fn a_file_is_replaced_whole_and_an_unreadable_one_is_moved_aside()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = disccraft_test_support::TempDir::new("json-file")?;
        let path = dir.path().join("library.json");
        assert!(read_object(&path).is_none());
        write(&path, &json!({"items": [1]}))?;
        assert_eq!(
            read_object(&path).and_then(|object| object.get("items").cloned()),
            Some(json!([1]))
        );
        assert!(!dir.path().join("library.json.tmp").exists());
        // Cut short (a stop half-way through an old save): moved aside, twice under two names.
        for aside in ["library.unreadable.json", "library.unreadable-2.json"] {
            std::fs::write(&path, b"{\"items\": [1, 2")?;
            assert!(read_object(&path).is_none());
            assert!(!path.exists());
            assert_eq!(std::fs::read(dir.path().join(aside))?, b"{\"items\": [1, 2");
        }
        // Not an object, and an object whose entries are not a list.
        std::fs::write(&path, b"[1, 2]")?;
        assert!(read_object(&path).is_none());
        assert!(dir.path().join("library.unreadable-3.json").exists());
        std::fs::write(&path, b"{\"items\": 5}")?;
        let mut object = read_object(&path).ok_or("object")?;
        assert!(take_array(&mut object, "items", &path).is_none());
        assert!(dir.path().join("library.unreadable-4.json").exists());
        Ok(())
    }

    /// M6.1189: an unreadable file that another program reads for a moment (not letting it be renamed) is moved aside
    /// once it lets go. Before, it stayed, and the next save wrote over it.
    #[cfg(windows)]
    #[test]
    fn an_unreadable_file_held_for_a_moment_is_moved_aside()
    -> Result<(), Box<dyn std::error::Error>> {
        use disccraft_test_support::held::{hold, share};
        let dir = disccraft_test_support::TempDir::new("json-file-held")?;
        let path = dir.path().join("library.json");
        std::fs::write(&path, b"{\"items\": [1, 2")?;
        let held = hold(
            &path,
            share::READ_WRITE,
            std::time::Duration::from_millis(300),
        )?;
        assert!(read_object(&path).is_none());
        assert!(!path.exists());
        assert!(dir.path().join("library.unreadable.json").exists());
        held.release();
        Ok(())
    }

    #[test]
    fn entries_that_do_not_read_are_kept_and_written_back() {
        let values = vec![json!(1), json!("newer kind"), json!(3)];
        let (read, unread) = read_entries::<u32>(values);
        assert_eq!(read, [1, 3]);
        assert_eq!(unread, [json!("newer kind")]);
        assert_eq!(
            with_unread(json!({"items": [1, 3]}), "items", &unread),
            json!({"items": [1, 3, "newer kind"]})
        );
        // A list left out when it was empty comes back with them.
        assert_eq!(
            with_unread(json!({}), "items", &unread),
            json!({"items": ["newer kind"]})
        );
    }
}
