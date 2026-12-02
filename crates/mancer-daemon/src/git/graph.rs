//! Commit graph rows with lane columns computed once per response.

use std::path::Path;

use mancer_protocol::{GitGraph, GitGraphCommit, GitGraphEdge, MAX_GIT_COMMITS, valid_git_ref};

use super::{git_text, local_wait};

struct RawCommit {
    sha: String,
    parents: Vec<String>,
    author: String,
    time: i64,
    subject: String,
    refs: Vec<String>,
}

pub(super) fn graph(repo: &Path, key: &str, filter: &str) -> Result<GitGraph, String> {
    let mut args = vec![
        "log".to_string(),
        "-n".to_string(),
        MAX_GIT_COMMITS.to_string(),
        "--date-order".to_string(),
        "-z".to_string(),
        "--pretty=format:%H%x00%P%x00%an%x00%at%x00%D%x00%s".to_string(),
    ];
    match filter {
        "all" => args.push("--all".to_string()),
        "auto" => {
            args.push("HEAD".to_string());
            if let Some(upstream) = upstream(repo) {
                args.push(upstream);
            }
            for name in ["main", "master"] {
                if ref_exists(repo, name) {
                    args.push(name.to_string());
                }
            }
        }
        other => {
            let Some(name) = other.strip_prefix("branch:") else {
                return Err("invalid graph filter".to_string());
            };
            if !valid_git_ref(name) || !ref_exists(repo, name) {
                return Err("invalid graph filter".to_string());
            }
            args.push(name.to_string());
        }
    }
    let text = match git_text(
        repo,
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
        local_wait(),
    ) {
        Ok(text) => text,
        Err(error) if error.contains("does not have any commits") => String::new(),
        Err(error) => return Err(error),
    };
    let raw = parse_log(&text);
    let (commits, lane_count) = layout(raw);
    Ok(GitGraph {
        repo: key.to_string(),
        commits,
        lane_count,
    })
}

fn upstream(repo: &Path) -> Option<String> {
    let text = git_text(
        repo,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
        local_wait(),
    )
    .ok()?;
    let name = text.trim();
    valid_git_ref(name).then(|| name.to_string())
}

fn ref_exists(repo: &Path, name: &str) -> bool {
    let spec = format!("{name}^{{commit}}");
    git_text(
        repo,
        &["rev-parse", "--verify", "--quiet", &spec],
        local_wait(),
    )
    .is_ok()
}

fn parse_log(text: &str) -> Vec<RawCommit> {
    let fields: Vec<&str> = text.split('\0').collect();
    let mut commits = Vec::new();
    let mut index = 0;
    while index + 5 < fields.len() && commits.len() < MAX_GIT_COMMITS {
        let sha = fields[index];
        if sha.is_empty() {
            index += 1;
            continue;
        }
        if sha.len() < 4 || !sha.chars().all(|ch| ch.is_ascii_hexdigit()) {
            break;
        }
        let parents = fields[index + 1]
            .split_whitespace()
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect();
        let author = fields[index + 2].to_string();
        let time = fields[index + 3].parse().unwrap_or(0);
        let refs = fields[index + 4]
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect();
        let subject = fields[index + 5].to_string();
        commits.push(RawCommit {
            sha: sha.to_string(),
            parents,
            author,
            time,
            subject,
            refs,
        });
        index += 6;
    }
    commits
}

fn layout(commits: Vec<RawCommit>) -> (Vec<GitGraphCommit>, u16) {
    let mut columns: Vec<Option<String>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    for commit in commits {
        let column = if let Some(index) = columns
            .iter()
            .position(|slot| slot.as_deref() == Some(commit.sha.as_str()))
        {
            index
        } else {
            columns.push(Some(commit.sha.clone()));
            columns.len() - 1
        };
        let rails = columns
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| slot.as_ref().map(|_| u16::try_from(index).unwrap_or(0)))
            .collect::<Vec<_>>();
        if let Some(slot) = columns.get_mut(column) {
            *slot = None;
        }
        let mut edges = Vec::new();
        for (nth, parent) in commit.parents.iter().enumerate() {
            let preferred = (nth == 0).then_some(column);
            let target = place_parent(&mut columns, parent, preferred);
            edges.push(GitGraphEdge {
                from_column: u16::try_from(column).unwrap_or(0),
                to_column: u16::try_from(target).unwrap_or(0),
            });
        }
        rows.push(GitGraphCommit {
            sha: commit.sha,
            parents: commit.parents,
            author: commit.author,
            time: commit.time,
            subject: commit.subject,
            refs: commit.refs,
            column: u16::try_from(column).unwrap_or(0),
            rails,
            edges,
        });
    }
    let lane_count = u16::try_from(columns.len()).unwrap_or(u16::MAX);
    (rows, lane_count)
}

fn place_parent(
    columns: &mut Vec<Option<String>>,
    parent: &str,
    preferred: Option<usize>,
) -> usize {
    if let Some(index) = columns
        .iter()
        .position(|slot| slot.as_deref() == Some(parent))
    {
        return index;
    }
    if let Some(preferred) = preferred
        && columns.get(preferred).is_some_and(|slot| slot.is_none())
    {
        columns[preferred] = Some(parent.to_string());
        return preferred;
    }
    if let Some(index) = columns.iter().position(|slot| slot.is_none()) {
        columns[index] = Some(parent.to_string());
        return index;
    }
    columns.push(Some(parent.to_string()));
    columns.len() - 1
}

#[cfg(test)]
mod tests {
    use super::{RawCommit, layout};

    fn raw(sha: &str, parents: &[&str]) -> RawCommit {
        RawCommit {
            sha: sha.to_string(),
            parents: parents.iter().map(|item| (*item).to_string()).collect(),
            author: "ada".to_string(),
            time: 1,
            subject: sha.to_string(),
            refs: Vec::new(),
        }
    }

    #[test]
    fn a_merge_uses_two_lanes() -> Result<(), String> {
        let (rows, lanes) = layout(vec![
            raw("c4", &["c2", "c3"]),
            raw("c2", &["c1"]),
            raw("c3", &["c1"]),
            raw("c1", &[]),
        ]);
        if lanes < 2 {
            return Err(format!("expected two lanes, got {lanes}"));
        }
        if rows[0].column != 0 || rows[0].edges.len() != 2 {
            return Err("the merge commit did not keep both parents".to_string());
        }
        if rows[0].edges[0].to_column == rows[0].edges[1].to_column {
            return Err("both parents landed in the same column".to_string());
        }
        let c1 = rows
            .iter()
            .find(|row| row.sha == "c1")
            .ok_or_else(|| "c1 is missing".to_string())?;
        if c1.column != 0 {
            return Err("the root commit left column 0".to_string());
        }
        Ok(())
    }
}
