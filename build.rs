use std::path::Path;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    // An unpacked source tree may itself be inside an unrelated repository.
    let output = Command::new("git")
        .args(["--git-dir=.git", "--work-tree=.", "--no-optional-locks"])
        .args(args)
        .output()
        .ok()?;
    output.status.success().then(|| {
        String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned()
    })
}

fn stable(tag: &str) -> bool {
    let Some(version) = tag.strip_prefix('v') else {
        return false;
    };
    version.split('.').count() == 3
        && version.split('.').all(|n| {
            !n.is_empty()
                && (n == "0" || !n.starts_with('0'))
                && n.bytes().all(|b| b.is_ascii_digit())
        })
}

fn describe(dev: &str, release: Option<&str>) -> Option<String> {
    // In a linked worktree HEAD and the index are local, but refs are shared.
    let mut paths = vec!["rev-parse"];
    for file in ["HEAD", "index", "refs", "packed-refs", "shallow"] {
        paths.extend(["--git-path", file]);
    }
    for path in git(&paths)?.lines().filter(|p| Path::new(p).exists()) {
        println!("cargo:rerun-if-changed={path}");
    }
    // --dirty includes staged and unstaged changes to tracked files.
    for path in git(&["ls-files"])?.lines() {
        println!("cargo:rerun-if-changed={path}");
    }

    // Git's --match accepts globs, so pass only validated names. An empty
    // pattern leaves --always to report the commit when no stable tags exist.
    let tags = git(&["tag", "--list", "v*"])?;
    let mut args = vec![
        "describe",
        "--tags",
        "--abbrev=7",
        "--always",
        "--dirty",
        "--match=",
    ];
    for tag in tags
        .lines()
        .filter(|t| stable(t) && release.is_none_or(|r| r == *t))
    {
        args.extend(["--match", tag]);
    }
    let description = git(&args)?;
    if description.starts_with('v') {
        Some(description)
    } else {
        Some(format!("{dev}-g{description}"))
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=PATH");
    println!("cargo:rerun-if-env-changed=GITHUB_REF_TYPE");
    println!("cargo:rerun-if-env-changed=GITHUB_REF_NAME");
    let release = (std::env::var("GITHUB_REF_TYPE").as_deref() == Ok("tag"))
        .then(|| std::env::var("GITHUB_REF_NAME").expect("missing release tag"));
    let dev = concat!("v", env!("CARGO_PKG_VERSION"), "-dev");
    let version = describe(dev, release.as_deref()).unwrap_or_else(|| {
        // Retry discovery if an unpacked tree becomes a checkout.
        println!("cargo:rerun-if-changed=.git/HEAD");
        dev.to_owned()
    });
    if let Some(tag) = release {
        assert!(
            stable(&tag) && version == tag,
            "expected stable tag {tag} on clean HEAD, got {version}"
        );
    }
    println!("cargo:rustc-env=CULT_VERSION={version}");
}
