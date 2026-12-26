//! What a pane's current folder has checked out (spec §15): the branch and the Repository of the
//! git repo it is in, for the pane's card on the canvas.
//!
//! The branch is read from the repo's `HEAD` file each time. `git` is asked for the remotes
//! ([`remotes`]) only when the repo's `config` file isn't the one last read, or has changed
//! since: a pane that keeps printing has its folder looked at every second (spec §6), and a
//! `git` each time would cost something.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use agentdeck_core::RepositoryName;

use crate::suggestions::remotes::{self, Git};

/// The branch and the Repository of the git repo a folder is in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checkout {
    /// The branch checked out; `None` outside a repo and on a detached `HEAD`.
    pub branch: Option<String>,
    /// The Repository its remotes give, as Suggestions reads them; `None` with none on GitHub.
    pub repository: Option<RepositoryName>,
}

/// Reads one pane's checkout, keeping the Repository until its repo's `config` changes.
#[derive(Default)]
pub struct Reader {
    git: Git,
    /// The `config` file last read, when it had last changed, and the Repository it gave.
    kept: Option<(PathBuf, SystemTime, Option<RepositoryName>)>,
}

impl Reader {
    /// What `folder` has checked out now. It reads files and may wait for `git`, so call it where
    /// blocking is fine.
    pub fn read(&mut self, folder: &Path) -> Checkout {
        let Some(repo) = remotes::repo_of(folder) else {
            return Checkout::default();
        };
        Checkout {
            branch: branch(&repo.git_dir),
            repository: self.repository(folder, repo.config),
        }
    }

    fn repository(&mut self, folder: &Path, config: PathBuf) -> Option<RepositoryName> {
        let changed = std::fs::metadata(&config).and_then(|file| file.modified());
        let Ok(changed) = changed else {
            return None;
        };
        if let Some((path, at, repository)) = &self.kept
            && *path == config
            && *at == changed
        {
            return repository.clone();
        }
        let repository = remotes::repository_of(folder, &self.git);
        self.kept = Some((config, changed, repository.clone()));
        repository
    }
}

/// The branch `git_dir`'s `HEAD` is on; `None` when it is detached or can't be read. A repo that
/// keeps its refs in a reftable has a `HEAD` that names `.invalid`, which is no branch.
fn branch(git_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?;
    (branch != ".invalid").then(|| branch.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: &str = "[remote \"origin\"]\n\turl = https://github.com/acme/widgets\n";

    /// A repo at `dir/repo` as `git init` lays one out, on branch `main`, with `config`.
    fn repo(dir: &Path, config: &str) -> PathBuf {
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join(".git/refs/heads")).unwrap();
        std::fs::create_dir_all(repo.join(".git/objects")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(repo.join(".git/config"), config).unwrap();
        repo
    }

    fn read(folder: &Path) -> (Option<String>, Option<String>) {
        named(Reader::default().read(folder))
    }

    fn named(checkout: Checkout) -> (Option<String>, Option<String>) {
        let repository = checkout.repository.map(|name| name.to_string());
        (checkout.branch, repository)
    }

    mod reader {
        use super::*;

        #[test]
        fn should_read_the_branch_and_the_repository_from_a_folder_in_the_repo() {
            let dir = tempfile::tempdir().unwrap();
            let repo = repo(dir.path(), ORIGIN);
            std::fs::create_dir_all(repo.join("src/deep")).unwrap();
            std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/tabs\n").unwrap();

            assert_eq!(
                read(&repo.join("src/deep")),
                (Some("feat/tabs".into()), Some("acme/widgets".into()))
            );
        }

        #[test]
        fn should_read_a_worktrees_own_branch_and_its_repos_remotes() {
            let dir = tempfile::tempdir().unwrap();
            let repo = repo(dir.path(), ORIGIN);
            let git_dir = repo.join(".git/worktrees/fix");
            std::fs::create_dir_all(&git_dir).unwrap();
            std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/fix/ring\n").unwrap();
            std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();
            let worktree = dir.path().join("fix");
            std::fs::create_dir_all(&worktree).unwrap();
            std::fs::write(
                git_dir.join("gitdir"),
                worktree.join(".git").as_os_str().as_encoded_bytes(),
            )
            .unwrap();
            std::fs::write(
                worktree.join(".git"),
                format!("gitdir: {}\n", git_dir.display()),
            )
            .unwrap();

            assert_eq!(
                read(&worktree),
                (Some("fix/ring".into()), Some("acme/widgets".into()))
            );
        }

        #[test]
        fn should_have_no_branch_on_a_detached_head() {
            let dir = tempfile::tempdir().unwrap();
            let repo = repo(dir.path(), ORIGIN);
            let commit = "4c1d9e2f4c1d9e2f4c1d9e2f4c1d9e2f4c1d9e2f\n";
            std::fs::write(repo.join(".git/HEAD"), commit).unwrap();

            assert_eq!(read(&repo), (None, Some("acme/widgets".into())));
        }

        #[test]
        fn should_have_no_repository_without_a_github_remote() {
            let dir = tempfile::tempdir().unwrap();
            let repo = repo(dir.path(), "");

            assert_eq!(read(&repo), (Some("main".into()), None));
        }

        #[test]
        fn should_read_nothing_outside_a_repo() {
            let dir = tempfile::tempdir().unwrap();

            assert_eq!(read(dir.path()), (None, None));
        }

        #[test]
        fn should_ask_for_the_remotes_again_only_once_the_config_changes() {
            let dir = tempfile::tempdir().unwrap();
            let repo = repo(dir.path(), ORIGIN);
            let config = repo.join(".git/config");
            let mut reader = Reader::default();
            reader.read(&repo);
            let read_at = std::fs::metadata(&config).unwrap().modified().unwrap();
            let moved = ORIGIN.replace("acme", "umbrella");
            std::fs::write(&config, moved).unwrap();
            let touch = |at| {
                let file = std::fs::File::options().write(true).open(&config).unwrap();
                file.set_modified(at).unwrap();
            };

            touch(read_at);
            let kept = named(reader.read(&repo));
            touch(read_at + std::time::Duration::from_secs(1));
            let again = named(reader.read(&repo));

            assert_eq!(kept.1.as_deref(), Some("acme/widgets"));
            assert_eq!(again.1.as_deref(), Some("umbrella/widgets"));
        }
    }
}
