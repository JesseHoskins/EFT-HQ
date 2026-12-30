use std::fs;
use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=.git/HEAD");
    if let Ok(head) = fs::read_to_string(".git/HEAD") {
        let trimmed = head.trim();
        if let Some(rel) = trimmed.strip_prefix("ref: ") {
            let ref_path = Path::new(".git").join(rel);
            if ref_path.exists() {
                println!("cargo:rerun-if-changed=.git/{rel}");
            } else if Path::new(".git/packed-refs").exists() {
                println!("cargo:rerun-if-changed=.git/packed-refs");
            }
        }
    }

    let sha = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()));

    if let Some(sha) = sha {
        println!("cargo:rustc-env=EFT_HQ_BUILD_SHA={sha}");
    }
}
