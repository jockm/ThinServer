use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

const HOOKS_SRC_DIR: &str = "tools/git-hooks";
const HOOKS_TO_INSTALL: &[&str] = &["pre-commit"];

fn files_differ(a: &Path, b: &Path) -> io::Result<bool> {
    let mut fa = File::open(a)?;
    let mut fb = File::open(b)?;
    let mut buf_a = Vec::new();
    let mut buf_b = Vec::new();
    fa.read_to_end(&mut buf_a)?;
    fb.read_to_end(&mut buf_b)?;
    Ok(buf_a != buf_b)
}

fn set_executable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(perms.mode() | 0o111);
        fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn run() -> Result<(), String> {
    // 1. Set global git alias `ac`
    let alias_status = Command::new("git")
        .args([
            "config",
            "--global",
            "alias.ac",
            r#"!f() { msg="$1"; shift; git add "$@" && git commit -m "$msg"; }; f"#,
        ])
        .status()
        .map_err(|e| format!("Failed to invoke git config: {e}"))?;
    if !alias_status.success() {
        return Err("Failed to configure git alias 'ac'".to_string());
    }

    // 2. Verify we are inside a git repository
    let inside = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .output()
        .map_err(|e| format!("Failed to invoke git rev-parse --git-dir: {e}"))?;
    if !inside.status.success() {
        return Err("[FAIL] Not inside a git repository.".to_string());
    }

    // 3. Resolve hooks directory path
    let hooks_out = Command::new("git")
        .args(["rev-parse", "--git-path", "hooks"])
        .output()
        .map_err(|e| format!("Failed to resolve hooks path: {e}"))?;
    if !hooks_out.status.success() {
        return Err("Failed to get git hooks directory".to_string());
    }
    let hooks_str = String::from_utf8_lossy(&hooks_out.stdout)
        .trim()
        .to_string();
    let hooks_dir = PathBuf::from(hooks_str);
    fs::create_dir_all(&hooks_dir)
        .map_err(|e| format!("Failed to create hooks dir '{}': {e}", hooks_dir.display()))?;

    // 4. Back up differing existing hooks, copy new ones, and mark executable
    let src_root = Path::new(HOOKS_SRC_DIR);
    for hook in HOOKS_TO_INSTALL {
        let src = src_root.join(hook);
        let dst = hooks_dir.join(hook);

        if !src.is_file() {
            return Err(format!("Source hook not found: {}", src.display()));
        }

        if dst.is_file() && files_differ(&src, &dst).map_err(|e| e.to_string())? {
            let bak = PathBuf::from(format!("{}.bak", dst.display()));
            fs::copy(&dst, &bak)
                .map_err(|e| format!("Failed to back up '{}': {e}", dst.display()))?;
            println!("==> Kept the existing {hook} hook as {}", bak.display());
        }

        fs::copy(&src, &dst)
            .map_err(|e| format!("Failed to copy hook to '{}': {e}", dst.display()))?;
        set_executable(&dst).map_err(|e| format!("Failed to chmod '{}': {e}", dst.display()))?;
        println!("==> Installed the {hook} hook ({})", dst.display());
    }

    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("{err}");
        std::process::exit(1);
    }
}
