//! Git worktree operations. Only invoked on workers after the user opts in.
use std::collections::HashMap;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const MISSING: &str = "git.missing";
pub const FAILED: &str = "git.failed";
const LIMIT: usize = 24 * 1024 * 1024;
pub type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    New,
    Modified,
    Deleted,
    Renamed,
    Conflict,
    Staged,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Change {
    pub name: String,
    pub original: Option<String>,
    pub xy: [u8; 2],
    pub status: Status,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
}

#[derive(Debug, Default)]
pub struct Snapshot {
    pub root: PathBuf,
    pub branch: String,
    pub upstream: String,
    pub ahead: u64,
    pub behind: u64,
    pub changes: Vec<Change>,
    pub staged: Vec<usize>,
    pub unstaged: Vec<usize>,
    pub can_stage: bool,
    pub conflicts: bool,
    pub marks: HashMap<PathBuf, Status>,
    oid: String,
    index_ids: Vec<String>,
}

impl Snapshot {
    pub fn unborn(&self) -> bool {
        self.oid == "(initial)"
    }
    pub fn detached(&self) -> bool {
        self.branch == "(detached)"
    }
    pub fn branch_label(&self) -> &str {
        if self.detached() {
            self.oid.get(..8).unwrap_or(&self.oid)
        } else {
            &self.branch
        }
    }

    fn add(&mut self, name: &str, xy: &[u8], conflict: bool) -> Result<()> {
        let path = Path::new(name);
        if name.is_empty()
            || !path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(FAILED.into());
        }
        let untracked = xy[0] == b'?';
        let staged = !untracked && !conflict && xy[0] != b'.';
        let unstaged = untracked || xy[1] != b'.';
        let status = if conflict {
            Status::Conflict
        } else if xy.contains(&b'D') {
            Status::Deleted
        } else if xy.contains(&b'R') || xy.contains(&b'C') {
            Status::Renamed
        } else if untracked || xy.contains(&b'A') {
            Status::New
        } else if staged && !unstaged {
            Status::Staged
        } else {
            Status::Modified
        };
        let absolute = self.root.join(path);
        self.marks.insert(absolute.clone(), status);
        for parent in absolute.ancestors().skip(1).take_while(|p| *p != self.root) {
            let aggregate = if conflict {
                Status::Conflict
            } else {
                Status::Modified
            };
            if self
                .marks
                .get(parent)
                .is_some_and(|existing| *existing == aggregate || *existing == Status::Conflict)
            {
                break;
            }
            self.marks.insert(parent.to_owned(), aggregate);
        }
        if staged {
            self.staged.push(self.changes.len());
        }
        if unstaged {
            self.unstaged.push(self.changes.len());
        }
        self.can_stage |= unstaged && !conflict;
        self.conflicts |= conflict;
        self.changes.push(Change {
            name: name.to_owned(),
            original: None,
            xy: [xy[0], xy[1]],
            status,
            staged,
            unstaged,
            untracked,
        });
        Ok(())
    }
}

// -z keeps quotes, whitespace and non-ASCII names literal. A rename consumes a
// second NUL-delimited field, which must never be parsed as another record.
fn parse(root: PathBuf, bytes: &[u8]) -> Result<Snapshot> {
    let mut result = Snapshot {
        root,
        ..Default::default()
    };
    let mut rows = std::str::from_utf8(bytes)
        .map_err(|_| "git.encoding".to_string())?
        .split_terminator('\0');
    while let Some(row) = rows.next() {
        if let Some(x) = row.strip_prefix("# branch.head ") {
            result.branch = x.into();
        } else if let Some(x) = row.strip_prefix("# branch.oid ") {
            result.oid = x.into();
        } else if let Some(x) = row.strip_prefix("# branch.upstream ") {
            result.upstream = x.into();
        } else if let Some(x) = row.strip_prefix("# branch.ab +") {
            if let Some((a, b)) = x.split_once(" -") {
                result.ahead = a.parse().unwrap_or(0);
                result.behind = b.parse().unwrap_or(0);
            }
        } else if let Some(x) = row.strip_prefix("? ") {
            result.add(x, b"??", false)?;
        } else {
            let fields = match row.as_bytes().first() {
                Some(b'1') => 9,
                Some(b'2') => 10,
                Some(b'u') => 11,
                Some(b'#' | b'!') => continue,
                _ => return Err(FAILED.into()),
            };
            let xy = row.as_bytes().get(2..4).ok_or(FAILED)?;
            let name = row.splitn(fields, ' ').nth(fields - 1).ok_or(FAILED)?;
            if fields != 11 && xy[0] != b'.' {
                result
                    .index_ids
                    .push(row.split(' ').nth(7).ok_or(FAILED)?.to_owned());
            }
            result.add(name, xy, fields == 11)?;
            if fields == 10 {
                let original = rows.next().ok_or(FAILED)?;
                if original.is_empty()
                    || !Path::new(original)
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
                {
                    return Err(FAILED.into());
                }
                // A copy does not remove the source from the index.
                if xy[0] == b'R' {
                    result.changes.last_mut().ok_or(FAILED)?.original = Some(original.to_owned());
                }
            }
        }
    }
    if result.oid.is_empty() || result.branch.is_empty() {
        return Err(FAILED.into());
    }
    Ok(result)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitSummary {
    pub oid: String,
    pub short_oid: String,
    pub author: String,
    pub when: String,
    pub subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Write {
    Stage(String),
    Unstage(String),
    StageAll,
    UnstageAll,
    Discard {
        file: String,
        fingerprint: Option<String>,
    },
    Commit(String),
    Switch(String),
    CreateBranch(String),
    Pull,
    Push,
}

fn valid_oid(oid: &str) -> bool {
    (7..=64).contains(&oid.len()) && oid.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_commits(bytes: &[u8]) -> Result<Vec<CommitSummary>> {
    let text = std::str::from_utf8(bytes).map_err(|_| "git.encoding".to_string())?;
    let mut out = Vec::new();
    for rec in text.split('\0') {
        let rec = rec.trim_matches(['\r', '\n']);
        if rec.is_empty() {
            continue;
        }
        let mut fields = rec.splitn(5, '\x1f');
        let (Some(oid), Some(short_oid), Some(author), Some(when), Some(subject)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(FAILED.into());
        };
        if !valid_oid(oid) {
            return Err(FAILED.into());
        }
        out.push(CommitSummary {
            oid: oid.to_owned(),
            short_oid: short_oid.to_owned(),
            author: author.to_owned(),
            when: when.to_owned(),
            subject: subject.to_owned(),
        });
    }
    Ok(out)
}

#[derive(Clone)]
pub struct Git {
    exe: PathBuf,
    root: PathBuf,
}

fn executable() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::env::var_os;
        let preferred = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(var_os)
            .map(|p| PathBuf::from(p).join("Git/cmd/git.exe"))
            .chain(
                var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Programs/Git/cmd/git.exe")),
            );
        preferred
            .chain(
                std::env::split_paths(&var_os("PATH").unwrap_or_default())
                    .filter(|p| p.is_absolute())
                    .map(|p| p.join("git.exe")),
            )
            .find(|p| p.is_absolute() && p.is_file())
    }
    #[cfg(not(windows))]
    {
        Some(PathBuf::from("git"))
    }
}

impl Git {
    pub fn owns(&self, snapshot: &Snapshot) -> bool {
        self.root == snapshot.root
    }

    pub fn discover(folder: &Path) -> Result<Option<Self>> {
        if !folder.is_absolute() {
            return Ok(None);
        }
        #[cfg(windows)]
        if matches!(folder.components().next(),Some(std::path::Component::Prefix(p)) if !matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
        {
            return Ok(None);
        }
        for root in folder.ancestors() {
            if root
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(".git"))
            {
                return Ok(None);
            }
            if root.join(".git").exists() {
                return Ok(Some(Self {
                    exe: executable().ok_or(MISSING)?,
                    root: root.to_owned(),
                }));
            }
        }
        Ok(None)
    }

    fn run(&self, args: &[&str], preview: bool) -> Result<Vec<u8>> {
        self.run_input(args, preview, None)
    }

    fn run_input(&self, args: &[&str], preview: bool, input: Option<Vec<u8>>) -> Result<Vec<u8>> {
        let mut c = Command::new(&self.exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x08000000);
        }
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_PREFIX",
        ] {
            c.env_remove(key);
        }
        c.current_dir(&self.root)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "Never")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .args([
                "--no-pager",
                "--literal-pathspecs",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "color.ui=false",
                "-c",
                "core.quotePath=false",
            ])
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|_| MISSING.to_owned())?;
        let writer = if let Some(bytes) = input {
            let mut stdin = child.stdin.take().ok_or(FAILED)?;
            Some(std::thread::spawn(move || stdin.write_all(&bytes)))
        } else {
            None
        };
        let mut stderr = child.stderr.take().ok_or(FAILED)?;
        let error = std::thread::spawn(move || {
            let mut data = Vec::new();
            let _ = stderr.by_ref().take(8192).read_to_end(&mut data);
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
            data
        });
        let max = if preview { 128 * 1024 } else { LIMIT };
        let mut output = Vec::new();
        let mut pipe = child.stdout.take().ok_or(FAILED)?;
        let read = pipe.by_ref().take(max as u64 + 1).read_to_end(&mut output);
        let overflow = output.len() > max;
        if overflow || read.is_err() {
            let _ = child.kill();
        }
        drop(pipe);
        let status = child.wait().map_err(|_| FAILED)?;
        let error = error.join().unwrap_or_default();
        let sent = writer.is_none_or(|job| matches!(job.join(), Ok(Ok(()))));
        if overflow {
            return Err(if preview {
                "git.diff_large"
            } else {
                "git.too_many"
            }
            .into());
        }
        if read.is_err() || (status.success() && !sent) {
            return Err(FAILED.into());
        }
        if !status.success()
            && !(preview && args.contains(&"--no-index") && status.code() == Some(1))
        {
            let detail = String::from_utf8_lossy(&error);
            // Avoid displaying credentials embedded in remote URLs.
            let msg = detail
                .lines()
                .filter(|s| !s.contains("://") && !s.contains('@'))
                .take(4)
                .collect::<Vec<_>>()
                .join("\n");
            return Err(if msg.trim().is_empty() {
                FAILED.to_owned()
            } else {
                msg
            });
        }
        Ok(output)
    }

    pub fn status(&self, full: bool) -> Result<Snapshot> {
        let files = if full {
            "--untracked-files=all"
        } else {
            "--untracked-files=normal"
        };
        parse(
            self.root.clone(),
            &self.run(
                &[
                    "status",
                    "--porcelain=v2",
                    "-z",
                    "--branch",
                    "--ignore-submodules=dirty",
                    files,
                ],
                false,
            )?,
        )
    }

    pub fn branches(&self) -> Result<Vec<String>> {
        let raw = self.run(
            &["for-each-ref", "--format=%(refname:strip=2)", "refs/heads"],
            false,
        )?;
        Ok(std::str::from_utf8(&raw)
            .map_err(|_| "git.encoding")?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    pub fn recent_commits(&self, limit: usize) -> Result<Vec<CommitSummary>> {
        let limit_str = limit.clamp(1, 100).to_string();
        let raw = self.run(
            &[
                "log",
                "-n",
                &limit_str,
                "-z",
                "--date=format-local:%Y-%m-%d %H:%M",
                "--format=%H%x1f%h%x1f%an%x1f%ad%x1f%s",
            ],
            false,
        )?;
        parse_commits(&raw)
    }

    pub fn commit_diff(&self, oid: &str) -> Result<String> {
        if !valid_oid(oid) {
            return Err(FAILED.into());
        }
        let raw = self.run(
            &[
                "show",
                "--format=%b",
                "--diff-merges=first-parent",
                "--patch",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                oid,
                "--",
            ],
            true,
        )?;
        Ok(String::from_utf8_lossy(&raw).into_owned())
    }

    pub fn diff(&self, change: &Change, cached: bool) -> Result<String> {
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        if change.untracked {
            let file = self.root.join(&change.name);
            let meta = file.symlink_metadata().map_err(|_| FAILED)?;
            if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
                return Err("git.diff_large".into());
            }
            args.extend(["--no-index", "--", "/dev/null", &change.name]);
        } else {
            if cached {
                args.push("--cached");
            }
            args.extend(["--", &change.name]);
            if cached && let Some(original) = &change.original {
                args.push(original);
            }
        }
        Ok(String::from_utf8_lossy(&self.run(&args, true)?).into_owned())
    }

    // Hash raw bytes only when discard is requested. XY can remain unchanged
    // while another application saves a new version of the same file.
    pub fn prepare_discard(&self, item: &Change) -> Result<Write> {
        if !item.unstaged || item.untracked || item.status == Status::Conflict {
            return Err("git.stale".into());
        }
        let fingerprint = match self.root.join(&item.name).symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                let hash = self.run(&["hash-object", "--no-filters", "--", &item.name], false)?;
                let oid = std::str::from_utf8(&hash).map_err(|_| FAILED)?.trim();
                if !valid_oid(oid) {
                    return Err(FAILED.into());
                }
                Some(oid.to_owned())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && item.xy[1] == b'D' => {
                None
            }
            _ => return Err("git.stale".into()),
        };
        Ok(Write::Discard {
            file: item.name.clone(),
            fingerprint,
        })
    }

    fn update_index(&self, now: &Snapshot, write: &Write) -> Result<Vec<u8>> {
        let file = match write {
            Write::Stage(file) | Write::Unstage(file) => Some(file.as_str()),
            _ => None,
        };
        let stage = matches!(write, Write::Stage(_) | Write::StageAll);
        let mut paths = Vec::new();
        for change in &now.changes {
            if change.status == Status::Conflict
                || file.is_some_and(|n| n != change.name)
                || !(if stage {
                    change.unstaged
                } else {
                    change.staged
                })
            {
                continue;
            }
            paths.extend_from_slice(change.name.as_bytes());
            paths.push(0);
            if !stage && let Some(original) = &change.original {
                paths.extend_from_slice(original.as_bytes());
                paths.push(0);
            }
        }
        if paths.is_empty() {
            return Err("git.stale".into());
        }
        // Scope both single and bulk actions to the exact, literal file list.
        // NUL-delimited stdin also avoids the Windows command-line length limit.
        let mut args = if stage {
            vec!["add"]
        } else if now.unborn() {
            vec!["rm", "--quiet", "--cached"]
        } else {
            vec!["restore", "--staged"]
        };
        args.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        self.run_input(&args, false, Some(paths))
    }

    pub fn apply(&self, expected: &Snapshot, write: &Write) -> Result<()> {
        let now = self.status(true)?;
        if self.root != expected.root
            || now.oid != expected.oid
            || now.branch != expected.branch
            || now.upstream != expected.upstream
            || now.index_ids != expected.index_ids
            || now.changes != expected.changes
        {
            return Err("git.stale".into());
        }
        let op = match write {
            Write::Stage(_) | Write::Unstage(_) | Write::StageAll | Write::UnstageAll => {
                self.update_index(&now, write)
            }
            Write::Discard { file, .. } => {
                let item = now
                    .changes
                    .iter()
                    .find(|c| c.name == *file)
                    .ok_or("git.stale")?;
                if self.prepare_discard(item)? != *write {
                    return Err("git.stale".into());
                }
                self.run(&["restore", "--worktree", "--", file], false)
            }
            Write::Commit(message) => {
                if message.trim().is_empty() || now.conflicts || now.staged.is_empty() {
                    return Err("git.no_staged".into());
                }
                self.run(&["commit", "-m", message], false)
            }
            Write::Switch(branch) => {
                if branch.starts_with('-') || !self.branches()?.contains(branch) {
                    return Err("git.stale".into());
                }
                self.run(&["switch", "--no-guess", "--", branch], false)
            }
            Write::CreateBranch(name) => {
                let name = name.trim();
                if name.is_empty()
                    || name.starts_with('-')
                    || name.contains('\0')
                    || name.contains("..")
                    || name.contains("@{")
                    || name == "HEAD"
                    || self
                        .run(&["check-ref-format", "--branch", name], false)
                        .is_err()
                {
                    return Err("git.invalid_branch".into());
                }
                if self.branches()?.iter().any(|b| b == name) {
                    return Err("git.branch_exists".into());
                }
                self.run(&["switch", "-c", name], false)
            }
            Write::Push | Write::Pull => {
                if now.detached() || now.upstream.is_empty() {
                    return Err("git.no_upstream".into());
                }
                let raw=self.run(&["for-each-ref","--format=%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream:short)",&format!("refs/heads/{}",now.branch)],false)?;
                let mut fields = std::str::from_utf8(&raw)
                    .map_err(|_| FAILED)?
                    .trim_end()
                    .split('\0');
                let (remote, target) = (fields.next().ok_or(FAILED)?, fields.next().ok_or(FAILED)?);
                if fields.next() != Some(now.upstream.as_str())
                    || !target.starts_with("refs/heads/")
                    || remote.starts_with('-')
                    || remote.is_empty()
                    || remote == "."
                {
                    return Err("git.no_upstream".into());
                }
                if matches!(write, Write::Pull) {
                    self.run(
                        &[
                            "pull",
                            "--ff-only",
                            "--no-rebase",
                            "--no-autostash",
                            "--",
                            remote,
                            target,
                        ],
                        false,
                    )
                } else {
                    self.run(
                        &[
                            "push",
                            "--no-follow-tags",
                            "--",
                            remote,
                            &format!("HEAD:{target}"),
                        ],
                        false,
                    )
                }
            }
        };
        op.map(|_| ())
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
