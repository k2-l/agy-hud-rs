use std::fs;
use std::path::{Path, PathBuf};

/// Reads the git branch by inspecting `.git/HEAD` directly (up to 8 parent directories),
/// supporting both regular repositories and worktrees (`gitdir:` file).
pub fn git_branch(cwd: &str) -> String {
    if cwd.is_empty() {
        return String::new();
    }
    let start = PathBuf::from(cwd);
    let mut dir = fs::canonicalize(&start).unwrap_or(start);

    for _ in 0..8 {
        if let Some(raw) = read_head(&dir) {
            return parse_head(raw.trim());
        }
        match dir.parent() {
            Some(parent) if parent != dir => dir = parent.to_path_buf(),
            _ => break,
        }
    }
    String::new()
}

fn read_head(dir: &Path) -> Option<String> {
    let git_path = dir.join(".git");
    let meta = fs::metadata(&git_path).ok()?;
    if meta.is_dir() {
        return fs::read_to_string(git_path.join("HEAD")).ok();
    }

    let raw = fs::read_to_string(&git_path).ok()?;
    let git_dir_str = raw.trim().strip_prefix("gitdir:")?.trim();
    if git_dir_str.is_empty() {
        return None;
    }
    let git_dir = PathBuf::from(git_dir_str);
    let resolved = if git_dir.is_absolute() {
        git_dir
    } else {
        dir.join(git_dir)
    };
    fs::read_to_string(resolved.join("HEAD")).ok()
}

fn parse_head(head: &str) -> String {
    if let Some(rest) = head.strip_prefix("ref:") {
        let r = rest.trim();
        if let Some(branch) = r.strip_prefix("refs/heads/") {
            return branch.to_string();
        }
        return Path::new(r)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
    }
    if head.len() > 7 {
        head[..7].to_string()
    } else {
        head.to_string()
    }
}

pub fn sanitized_branch(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 80 {
        return String::new();
    }
    if trimmed.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.')
    }) {
        trimmed.to_string()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("agy-hud-rs-git-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_regular_repo_branch_and_subdir() {
        let root = tmp_dir("regular");
        let sub = root.join("a/b");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(&sub).unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/feat/rust-hud\n").unwrap();

        assert_eq!(git_branch(sub.to_str().unwrap()), "feat/rust-hud");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn test_worktree_and_detached_head() {
        let root = tmp_dir("worktree");
        let real_git = root.join("real-git");
        let wt = root.join("wt");
        fs::create_dir_all(&real_git).unwrap();
        fs::create_dir_all(&wt).unwrap();
        fs::write(
            real_git.join("HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();
        fs::write(wt.join(".git"), format!("gitdir: {}\n", real_git.display())).unwrap();

        assert_eq!(git_branch(wt.to_str().unwrap()), "0123456");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn test_sanitized_branch() {
        assert_eq!(sanitized_branch("main"), "main");
        assert_eq!(sanitized_branch("feat/foo_1.2-bar"), "feat/foo_1.2-bar");
        assert_eq!(sanitized_branch("bad branch;rm"), "");
        assert_eq!(sanitized_branch(""), "");
    }
}
