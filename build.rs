//! Records facts about the build for the About page: when it was built (`SOURCE_DATE_EPOCH` when set, so packaged builds are
//! reproducible), the git commit when building from a checkout, and the target, profile and compiler.

use std::process::Command;

fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok().filter(|out| out.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|text| !text.is_empty())
}

fn main() {
    // naming any input turns off Cargo's "rerun when any file changes", so name everything a build of new code touches
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    // (a path that does not exist would rerun this on every build, so the git files are named only in a checkout)
    let git = [".git/HEAD", ".git/index"].into_iter().filter(|path| std::path::Path::new(path).exists());
    for input in ["src", "locales", "share", "Cargo.toml", "Cargo.lock"].into_iter().chain(git) { println!("cargo:rerun-if-changed={input}"); }
    let epoch = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_secs()).unwrap_or(0));
    println!("cargo:rustc-env=F76_BUILD_EPOCH={epoch}");
    // a tarball build (the AUR package) has no .git; the commit is then left out
    let commit = std::path::Path::new(".git").exists().then(|| output("git", &["rev-parse", "--short=10", "HEAD"])).flatten()
        .map(|hash| if output("git", &["status", "--porcelain", "--untracked-files=no"]).is_some() { format!("{hash}-dirty") } else { hash });
    println!("cargo:rustc-env=F76_GIT_COMMIT={}", commit.unwrap_or_default());
    println!("cargo:rustc-env=F76_TARGET={}", std::env::var("TARGET").unwrap_or_default());
    println!("cargo:rustc-env=F76_PROFILE={}", std::env::var("PROFILE").unwrap_or_default());
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    println!("cargo:rustc-env=F76_RUSTC={}", output(&rustc, &["--version"]).unwrap_or_default());
}
