//! The name rclone knows each remote by, a new one every time the remote is defined.
//!
//! rclone keeps the file system a call needed, under the remote's name, also when a call that began before the remote was defined
//! again builds it afterwards. Under a name that is used once, what it keeps can never be mistaken for the current definition, however
//! late it comes: a job, a call given up, a call that takes minutes. The rest of the app knows the remotes by their one name.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

/// The keys of an rc call's parameters that hold a file system, as `name:path`.
const FILE_SYSTEMS: [&str; 3] = ["fs", "srcFs", "dstFs"];

/// Which definition each remote is now known by, and the ones that a newer one replaced and that rclone may still have.
#[derive(Default)]
pub(super) struct Names {
    defined: AtomicU64,
    remotes: Mutex<HashMap<String, Remote>>,
}

/// The current definition of one remote, and the earlier ones that were not deleted yet.
struct Remote {
    current: String,
    replaced: Vec<String>,
}

impl Names {
    /// A name for the remote `name` that was never used before.
    pub(super) fn unused(&self, name: &str) -> String {
        format!("{name}-{}", self.defined.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// Makes `unused` the definition that `name` stands for from now on, and returns the one it replaced: the calls that began keep it.
    pub(super) fn define(&self, name: &str, unused: String) -> Option<String> {
        let mut remotes = self.remotes.lock().expect("never held across a panic");
        match remotes.get_mut(name) {
            Some(remote) => {
                let replaced = std::mem::replace(&mut remote.current, unused);
                remote.replaced.push(replaced.clone());
                Some(replaced)
            }
            None => {
                remotes.insert(
                    name.to_string(),
                    Remote {
                        current: unused,
                        replaced: Vec::new(),
                    },
                );
                None
            }
        }
    }

    /// Stops counting `replaced` among the definitions of `name`, and says whether it was there still.
    pub(super) fn retire(&self, name: &str, replaced: &str) -> bool {
        let mut remotes = self.remotes.lock().expect("never held across a panic");
        let Some(remote) = remotes.get_mut(name) else {
            return false;
        };
        let before = remote.replaced.len();
        remote.replaced.retain(|definition| definition != replaced);
        remote.replaced.len() != before
    }

    /// Forgets `name` and returns every definition of it that rclone may have, to be deleted.
    pub(super) fn forget(&self, name: &str) -> Vec<String> {
        self.remotes
            .lock()
            .expect("never held across a panic")
            .remove(name)
            .map(|remote| {
                let mut all = remote.replaced;
                all.push(remote.current);
                all
            })
            .unwrap_or_default()
    }

    /// The definition `name` stands for now, or the name itself when the app defined none.
    pub(super) fn current(&self, name: &str) -> String {
        self.remotes
            .lock()
            .expect("never held across a panic")
            .get(name)
            .map_or_else(|| name.to_string(), |remote| remote.current.clone())
    }

    /// `text` with the remote in front of it, when there is one, under the name it has now: `vault:a/b` becomes `vault-3:a/b`.
    pub(super) fn file_system(&self, text: &str) -> String {
        match text.split_once(':') {
            Some((name, rest)) if !name.is_empty() => format!("{}:{rest}", self.current(name)),
            _ => text.to_string(),
        }
    }

    /// Puts the current names into the parameters of the rc call `method`.
    pub(super) fn parameters(&self, method: &str, params: &mut Value) {
        let Some(params) = params.as_object_mut() else {
            return;
        };
        for (key, value) in params.iter_mut() {
            if let Value::String(text) = value {
                if FILE_SYSTEMS.contains(&key.as_str()) {
                    *text = self.file_system(text);
                } else if key == "name" && method.starts_with("config/") {
                    *text = self.current(text);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn each_definition_has_a_name_of_its_own_and_the_newest_is_the_one_that_counts() {
        let names = Names::default();
        let first = names.unused("vault");
        assert_eq!(names.define("vault", first.clone()), None);
        assert_eq!(names.current("vault"), first);

        let second = names.unused("vault");
        assert_ne!(first, second);
        // Not before it is defined: a call that begins in between belongs to the definition there is.
        assert_eq!(names.current("vault"), first);
        assert_eq!(names.define("vault", second.clone()), Some(first.clone()));

        assert_eq!(names.current("vault"), second);
        assert!(names.retire("vault", &first), "it is there");
        assert!(
            !names.retire("vault", &first),
            "and is gone once it is retired"
        );
    }

    #[test]
    fn a_name_nobody_defined_is_left_as_it_is() {
        let names = Names::default();
        assert_eq!(names.current("vault"), "vault");
        assert_eq!(names.file_system("vault:a"), "vault:a");
        assert_eq!(names.file_system(":local,links:/a:b"), ":local,links:/a:b");
        assert_eq!(names.file_system("/tmp/a"), "/tmp/a");
    }

    #[test]
    fn forgetting_a_remote_returns_every_definition_there_was() {
        let names = Names::default();
        for _ in 0..3 {
            let unused = names.unused("vault");
            names.define("vault", unused);
        }
        assert_eq!(names.forget("vault").len(), 3);
        assert!(names.forget("vault").is_empty());
        assert_eq!(names.current("vault"), "vault");
    }

    #[test]
    fn the_file_systems_of_a_call_are_named_and_nothing_else_is_touched() {
        let names = Names::default();
        names.define("vault", "vault-7".into());
        names.define("store", "store-8".into());
        let mut params = json!({
            "fs": "vault:", "srcFs": "store:shelf/vault", "dstFs": ":local,links:/a", "remote": "vault:x", "name": "vault", "n": 3,
        });
        names.parameters("operations/list", &mut params);
        assert_eq!(
            params,
            json!({
                "fs": "vault-7:", "srcFs": "store-8:shelf/vault", "dstFs": ":local,links:/a", "remote": "vault:x", "name": "vault", "n": 3,
            })
        );
        let mut named = json!({ "name": "vault" });
        names.parameters("config/get", &mut named);
        assert_eq!(named, json!({ "name": "vault-7" }));
    }
}
