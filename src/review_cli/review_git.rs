use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{BufRead, BufReader, Seek, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) struct Git(PathBuf);

impl Git {
    pub(super) fn current() -> Result<Self, String> {
        let cwd = Self(env::current_dir().map_err(|error| error.to_string())?);
        let common = cwd.text(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        Ok(Self(
            Path::new(&common)
                .canonicalize()
                .map_err(|error| error.to_string())?,
        ))
    }

    pub(super) fn identity(&self) -> &Path {
        &self.0
    }

    fn command(&self) -> Command {
        let mut command = Command::new("git");
        command.current_dir(&self.0);
        for (name, _) in env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"GIT_") {
                command.env_remove(name);
            }
        }
        command
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "--no-replace-objects",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.attributesFile=/dev/null",
                "-c",
                "protocol.allow=never",
            ]);
        command
    }

    fn run(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let mut command = self.command();
        command.args(args).stdin(Stdio::null());
        if let Some(input) = input {
            let mut file = tempfile::tempfile().map_err(|error| error.to_string())?;
            file.write_all(input).map_err(|error| error.to_string())?;
            file.rewind().map_err(|error| error.to_string())?;
            command.stdin(file);
        }
        let output = command.output().map_err(|error| format!("git: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "git {}: {}",
                args[0],
                String::from_utf8_lossy(&output.stderr).trim_end()
            ));
        }
        Ok(output.stdout)
    }

    fn text(&self, args: &[&str]) -> Result<String, String> {
        String::from_utf8(self.run(args, None)?)
            .map(|output| output.trim_end_matches('\n').to_owned())
            .map_err(|error| error.to_string())
    }

    pub(super) fn tip(&self, reference: &str) -> Result<String, String> {
        self.run(&["check-ref-format", reference], None)?;
        let symbolic = self
            .command()
            .args(["symbolic-ref", "-q", reference])
            .stdout(Stdio::null())
            .status()
            .map_err(|error| error.to_string())?;
        if symbolic.code() != Some(1) {
            return Err("expected an existing direct publication ref".into());
        }
        let oid = self.text(&["show-ref", "--verify", "--hash", reference])?;
        self.require_commit(&oid)?;
        Ok(oid)
    }

    pub(super) fn require_commit(&self, oid: &str) -> Result<(), String> {
        let format = self.text(&["rev-parse", "--show-object-format"])?;
        let len = if format == "sha256" { 64 } else { 40 };
        if oid.len() != len
            || !oid
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || self.text(&["cat-file", "-t", oid])? != "commit"
        {
            return Err("expected a full Git commit object ID".into());
        }
        Ok(())
    }

    pub(super) fn policy_tip(&self, reference: &str) -> Result<Option<String>, String> {
        let output = self
            .command()
            .args(["show-ref", "--exists", reference])
            .output()
            .map_err(|error| error.to_string())?;
        match output.status.code() {
            Some(0) => self.tip(reference).map(Some),
            Some(2) => Ok(None),
            _ => Err(format!(
                "cannot look up protected review policy ref: {}",
                String::from_utf8_lossy(&output.stderr)
            )),
        }
    }

    pub(super) fn policy_blob(&self, commit: &str, file: &str) -> Result<Vec<u8>, String> {
        self.run(&["cat-file", "blob", &format!("{commit}:{file}")], None)
    }

    pub(super) fn scratch(&self, dir: &Path) -> Result<Self, String> {
        fs::create_dir(dir).map_err(|error| error.to_string())?;
        let scratch = Self(dir.to_owned());
        let format = self.text(&["rev-parse", "--show-object-format"])?;
        scratch.run(
            &[
                "init",
                "--bare",
                "--template=",
                &format!("--object-format={format}"),
            ],
            None,
        )?;
        let objects = self.0.join("objects");
        let alternate = objects
            .to_str()
            .filter(|path| !path.contains('\n'))
            .ok_or("unsupported Git object directory path")?;
        fs::write(
            dir.join("objects/info/alternates"),
            format!("{alternate}\n"),
        )
        .map_err(|error| error.to_string())?;
        Ok(scratch)
    }

    pub(super) fn apply(&self, base: &str, patch: &[u8]) -> Result<String, String> {
        self.run(&["read-tree", base], None)?;
        self.run(
            &["apply", "--cached", "--whitespace=nowarn", "-p1", "-"],
            Some(patch),
        )?;
        self.text(&["write-tree"])
    }

    pub(super) fn publish(
        &self,
        scratch: &Self,
        reference: &str,
        base: &str,
        tree: &str,
        policy: (&str, &str),
        review_id: &str,
    ) -> Result<String, String> {
        let commit = scratch.text(&[
            "-c",
            "user.name=Tessera Review",
            "-c",
            "user.email=tessera-review@localhost",
            "commit-tree",
            tree,
            "-p",
            base,
            "-m",
            "Apply approved Tessera source patch",
            "-m",
            &format!(
                "Tessera-Review: {review_id}\nTessera-Review-Policy: {}",
                policy.1
            ),
        ])?;
        let pack = scratch.run(
            &["pack-objects", "--stdout", "--revs", "--no-reuse-object"],
            Some(format!("{commit}\n^{base}\n").as_bytes()),
        )?;
        self.run(&["unpack-objects"], Some(&pack))?;
        self.compare_and_swap(reference, &commit, base, Some(policy))?;
        Ok(commit)
    }

    fn compare_and_swap(
        &self,
        reference: &str,
        commit: &str,
        base: &str,
        policy: Option<(&str, &str)>,
    ) -> Result<(), String> {
        let mut transaction = self
            .command()
            .args(["update-ref", "--stdin", "--no-deref"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| error.to_string())?;
        let mut input = transaction.stdin.take().unwrap();
        let mut output = BufReader::new(transaction.stdout.take().unwrap());
        let result = (|| {
            writeln!(input, "start\nupdate {reference} {commit} {base}")
                .map_err(|error| error.to_string())?;
            if let Some((name, expected)) = policy {
                writeln!(input, "verify {name} {expected}").map_err(|error| error.to_string())?;
            }
            input
                .write_all(b"prepare\n")
                .map_err(|error| error.to_string())?;
            let mut reply = String::new();
            for expected in ["start: ok\n", "prepare: ok\n"] {
                reply.clear();
                output
                    .read_line(&mut reply)
                    .map_err(|error| error.to_string())?;
                if reply != expected {
                    return Err(
                        "publication or policy ref could not be locked at the reviewed commit"
                            .to_owned(),
                    );
                }
            }
            // Git's no-deref update can otherwise replace a symbolic ref whose
            // target still has the expected OID. The prepared transaction holds
            // the destination lock while we confirm it is still direct.
            if self.tip(reference)? != base {
                return Err("publication ref changed since review".to_owned());
            }
            if let Some((name, expected)) = policy
                && self.tip(name)? != expected
            {
                return Err("policy ref changed since review".to_owned());
            }
            input
                .write_all(b"commit\n")
                .map_err(|error| error.to_string())
        })();
        drop(input); // EOF aborts an uncommitted transaction and releases its lock.
        let outcome = transaction
            .wait_with_output()
            .map_err(|error| error.to_string())?;
        result?;
        if !outcome.status.success() {
            return Err(format!(
                "publication compare-and-swap failed: {}",
                String::from_utf8_lossy(&outcome.stderr).trim()
            ));
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
struct Blob {
    mode: String,
    oid: String,
}

pub(super) struct Tree(BTreeMap<PathBuf, Blob>);

fn language_input(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "tes")
        || path.ends_with("tessera.toml")
        || path.ends_with("tessera.lock")
}

impl Tree {
    pub(super) fn load(git: &Git, tree: &str) -> Result<Self, String> {
        let output = git.run(&["ls-tree", "-r", "-z", tree], None)?;
        let mut files = BTreeMap::new();
        for item in output
            .split(|&byte| byte == 0)
            .filter(|item| !item.is_empty())
        {
            let (meta, path) = std::str::from_utf8(item)
                .map_err(|_| "review requires UTF-8 Git paths")?
                .split_once('\t')
                .ok_or("invalid Git tree entry")?;
            let path = Path::new(path);
            if !path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
            {
                return Err("invalid Git tree path".into());
            }
            let mut fields = meta.split_whitespace();
            let (Some(mode), Some(_kind), Some(oid), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err("invalid Git tree metadata".into());
            };
            files.insert(
                path.to_owned(),
                Blob {
                    mode: mode.into(),
                    oid: oid.into(),
                },
            );
        }
        Ok(Self(files))
    }

    pub(super) fn contains(&self, path: &Path) -> bool {
        self.0.contains_key(path)
    }

    pub(super) fn changed_sources<'a>(
        &'a self,
        new: &'a Self,
        source: &Path,
    ) -> Result<Vec<&'a Path>, String> {
        let mut changes = Vec::new();
        for path in self.0.keys().chain(new.0.keys()).collect::<BTreeSet<_>>() {
            let old_blob = self.0.get(path);
            let new_blob = new.0.get(path);
            if old_blob == new_blob {
                continue;
            }
            if !path.starts_with(source)
                || path.extension().is_none_or(|extension| extension != "tes")
                || old_blob
                    .into_iter()
                    .chain(new_blob)
                    .any(|blob| blob.mode != "100644")
            {
                return Err(format!(
                    "{}: expected an ordinary .tes source edit within the selected package",
                    path.display()
                ));
            }
            changes.push(path.as_path());
        }
        if changes.is_empty() {
            return Err("patch did not change the Git tree".into());
        }
        Ok(changes)
    }

    pub(super) fn materialize(&self, git: &Git, dir: &Path) -> Result<(), String> {
        fs::create_dir(dir).map_err(|error| error.to_string())?;
        for (path, blob) in self.0.iter().filter(|(path, _)| language_input(path)) {
            if !matches!(blob.mode.as_str(), "100644" | "100755") {
                return Err(format!("{}: expected a regular Git input", path.display()));
            }
            let file = dir.join(path);
            fs::create_dir_all(file.parent().unwrap()).map_err(|error| error.to_string())?;
            let data = git.run(&["cat-file", "blob", &blob.oid], None)?;
            fs::write(file, data).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Git;

    #[test]
    fn prepared_publication_rejects_moved_and_symbolic_refs() {
        const REF: &str = "refs/tessera/review/change";
        const TARGET: &str = "refs/tessera/review/target";
        let dir = tempfile::tempdir().unwrap();
        let git = Git(dir.path().to_owned());
        git.text(&["init", "--bare", "--template="]).unwrap();
        let tree = git.text(&["mktree"]).unwrap();
        let commit = |message| {
            git.text(&[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@localhost",
                "commit-tree",
                &tree,
                "-m",
                message,
            ])
            .unwrap()
        };
        let base = commit("reviewed base");
        let newer = commit("new base");
        git.text(&["update-ref", REF, &newer]).unwrap();
        assert!(git.compare_and_swap(REF, &base, &base, None).is_err());
        assert_eq!(git.tip(REF).unwrap(), newer);

        git.text(&["update-ref", TARGET, &base]).unwrap();
        git.text(&["symbolic-ref", REF, TARGET]).unwrap();
        assert!(git.compare_and_swap(REF, &newer, &base, None).is_err());
        assert_eq!(git.text(&["symbolic-ref", REF]).unwrap(), TARGET);
        assert_eq!(git.tip(TARGET).unwrap(), base);

        // Rejection must release the lock.
        git.text(&["update-ref", "--no-deref", REF, &base]).unwrap();
        git.compare_and_swap(REF, &newer, &base, None).unwrap();
        assert_eq!(git.tip(REF).unwrap(), newer);
    }

    #[test]
    fn prepared_publication_also_requires_the_same_direct_policy_ref() {
        const REF: &str = "refs/tessera/review/change";
        const POLICY: &str = "refs/tessera/policy/change";
        const TARGET: &str = "refs/tessera/policy/target";
        let dir = tempfile::tempdir().unwrap();
        let git = Git(dir.path().to_owned());
        git.text(&["init", "--bare", "--template="]).unwrap();
        let tree = git.text(&["mktree"]).unwrap();
        let commit = |message| {
            git.text(&[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@localhost",
                "commit-tree",
                &tree,
                "-m",
                message,
            ])
            .unwrap()
        };
        let base = commit("base");
        let next = commit("next");
        let policy = commit("policy");
        git.text(&["update-ref", REF, &base]).unwrap();
        git.text(&["update-ref", POLICY, &next]).unwrap();
        assert!(
            git.compare_and_swap(REF, &next, &base, Some((POLICY, &policy)))
                .is_err()
        );
        git.text(&["update-ref", TARGET, &policy]).unwrap();
        git.text(&["symbolic-ref", POLICY, TARGET]).unwrap();
        assert!(
            git.compare_and_swap(REF, &next, &base, Some((POLICY, &policy)))
                .is_err()
        );
        assert_eq!(git.tip(REF).unwrap(), base);
        git.text(&["update-ref", "--no-deref", POLICY, &policy])
            .unwrap();
        git.compare_and_swap(REF, &next, &base, Some((POLICY, &policy)))
            .unwrap();
        assert_eq!(git.tip(REF).unwrap(), next);
        assert_eq!(git.tip(POLICY).unwrap(), policy);
    }
}
