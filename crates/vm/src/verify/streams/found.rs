//! The problems of a stream, each kind told once with how often it is.

use super::super::{Out, Severity};

struct Kind {
    severity: Severity,
    kind: &'static str,
    /// What tells one from another.
    key: &'static str,
    /// The first one's place and message.
    object: String,
    message: String,
    times: usize,
}

#[derive(Default)]
pub(super) struct Found {
    kinds: Vec<Kind>,
}

impl Found {
    /// One more problem `key` at `object`; its message is the first one's.
    pub(super) fn add(
        &mut self,
        severity: Severity,
        (kind, key): (&'static str, &'static str),
        object: impl FnOnce() -> String,
        message: impl FnOnce() -> String,
    ) {
        if let Some(known) = self.kinds.iter_mut().find(|known| known.key == key) {
            known.times += 1;
            return;
        }
        self.kinds.push(Kind {
            severity,
            kind,
            key,
            object: object(),
            message: message(),
            times: 1,
        });
    }

    pub(super) fn report(self, file: &str, out: &mut Out) {
        for found in self.kinds {
            let more = if found.times > 1 {
                format!(" ({} like it in all)", found.times)
            } else {
                String::new()
            };
            out.push(
                found.severity,
                found.kind,
                file,
                &found.object,
                found.message + &more,
            );
        }
    }
}
