use super::parse_porcelain;
use mancer_protocol::GitChangeKind;

#[test]
fn porcelain_v2_keeps_spaces_renames_and_conflicts() -> Result<(), String> {
    let text = "\
# branch.oid abc\0\
# branch.head main\0\
# branch.upstream origin/main\0\
# branch.ab +1 -2\0\
1 M. N... 100644 100644 100644 abc src/lib.rs\0\
1 .M N... 100644 100644 100644 abc README.md\0\
2 R. N... 100644 100644 100644 abc def R100 new file.txt\0old file.txt\0\
? brand new.txt\0\
u UU N... 100644 100644 100644 100644 abc def ghi conflict.txt\0";
    let status = parse_porcelain(text)?;
    if status.branch != "main" || status.upstream != "origin/main" {
        return Err(format!(
            "branch headers: {} {}",
            status.branch, status.upstream
        ));
    }
    if status.ahead != 1 || status.behind != 2 {
        return Err("ahead/behind was not parsed".to_string());
    }
    let staged = status
        .files
        .iter()
        .find(|file| file.path == "src/lib.rs")
        .ok_or_else(|| "staged file is missing".to_string())?;
    if !staged.staged || staged.kind != GitChangeKind::Modified {
        return Err("src/lib.rs was not staged".to_string());
    }
    let unstaged = status
        .files
        .iter()
        .any(|file| file.path == "README.md" && !file.staged);
    if !unstaged {
        return Err("README.md was not unstaged".to_string());
    }
    let renamed = status
        .files
        .iter()
        .find(|file| file.path == "new file.txt")
        .ok_or_else(|| "rename is missing".to_string())?;
    if renamed.old_path.as_deref() != Some("old file.txt") || renamed.kind != GitChangeKind::Renamed
    {
        return Err("rename paths were lost".to_string());
    }
    if !status
        .files
        .iter()
        .any(|file| file.path == "brand new.txt" && file.kind == GitChangeKind::Untracked)
    {
        return Err("untracked file is missing".to_string());
    }
    if !status
        .files
        .iter()
        .any(|file| file.path == "conflict.txt" && file.kind == GitChangeKind::Conflict)
    {
        return Err("conflict is missing".to_string());
    }
    Ok(())
}
