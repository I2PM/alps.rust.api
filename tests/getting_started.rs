//! Keeps docs/GETTING_STARTED.md true: its code is that of examples/getting_started.rs, and its output is what the
//! example prints.
//!
//! The output check runs the example's binary, which `cargo test` builds together with the tests. Run alone
//! (`cargo test --test getting_started`), cargo does not build examples: the test then says so instead of running
//! a missing or outdated binary.

use std::path::{Path, PathBuf};
use std::process::Command;

const PROGRAM: &str = "examples/getting_started.rs";
const TUTORIAL: &str = "docs/GETTING_STARTED.md";

fn read(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).replace("\r\n", "\n")
}

/// The program's regions `// [name]` ... `// [/name]`, without their indentation, in order.
fn regions(program: &str) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let mut open: Option<(String, usize, Vec<&str>)> = None;
    for line in program.lines() {
        let trimmed = line.trim_start();
        match open.take() {
            Some((name, _, lines)) if trimmed == format!("// [/{name}]") => {
                result.push((name, lines.join("\n")));
            }
            Some((name, indent, mut lines)) => {
                lines.push(line.get(indent..).unwrap_or(trimmed));
                open = Some((name, indent, lines));
            }
            None => {
                if let Some(name) = trimmed.strip_prefix("// [").and_then(|r| r.strip_suffix(']')) {
                    assert!(!name.starts_with('/'), "{name} closes no region");
                    open = Some((name.to_string(), line.len() - trimmed.len(), Vec::new()));
                }
            }
        }
    }
    assert!(open.is_none(), "a region is not closed");
    result
}

/// The code blocks after `<!-- snippet: name -->` lines, in order.
fn snippets(tutorial: &str) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let mut lines = tutorial.lines();
    while let Some(line) = lines.next() {
        let Some(name) = line.strip_prefix("<!-- snippet: ").and_then(|r| r.strip_suffix(" -->")) else { continue };
        let fence = lines.next().unwrap_or_default();
        assert!(fence.starts_with("```rust"), "snippet {name} is not followed by a rust code block");
        let code: Vec<&str> = lines.by_ref().take_while(|l| *l != "```").collect();
        result.push((name.to_string(), code.join("\n")));
    }
    result
}

/// The text block after the `<!-- output -->` line.
fn output_block(tutorial: &str) -> String {
    let (_, rest) = tutorial.split_once("<!-- output -->\n```text\n").expect("the tutorial has an output block");
    let (block, _) = rest.split_once("\n```").expect("the output block is closed");
    block.to_string()
}

/// The example's binary, `<target dir>/<profile>/examples/getting_started`. This test's binary is somewhere below
/// `<build dir>/<profile>/` (in `deps/`, or deeper with newer cargo), and the target dir is the parent of
/// `CARGO_TARGET_TMPDIR`; the build dir usually is the target dir.
fn example_binary() -> PathBuf {
    let name = format!("getting_started{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().expect("the test's own path");
    let target_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).parent().expect("<target dir>/tmp");
    let candidates: Vec<PathBuf> = exe
        .ancestors()
        .skip(1)
        .flat_map(|dir| {
            let profile = dir.file_name().map(|p| target_dir.join(p));
            [Some(dir.to_path_buf()), profile].into_iter().flatten()
        })
        .map(|dir| dir.join("examples").join(&name))
        .collect();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(PROGRAM);
    let changed = std::fs::metadata(&source).and_then(|m| m.modified()).expect("the example's source");
    let found = candidates.iter().find(|c| c.is_file()).unwrap_or_else(|| {
        panic!("examples/{name} was not found next to {}: run plain `cargo test`, which builds it", exe.display())
    });
    let built = std::fs::metadata(found).and_then(|m| m.modified()).expect("the example's binary");
    assert!(
        built >= changed,
        "{} is older than {PROGRAM}: run plain `cargo test`, which builds it again",
        found.display()
    );
    found.clone()
}

#[test]
fn tutorial_shows_the_programs_code() {
    let regions = regions(&read(PROGRAM));
    let snippets = snippets(&read(TUTORIAL));
    assert!(!regions.is_empty());
    let names = |list: &[(String, String)]| list.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&regions), names(&snippets), "the tutorial shows every part of the program, in order");
    for ((name, code), (_, snippet)) in regions.iter().zip(&snippets) {
        assert_eq!(code, snippet, "snippet {name}");
    }
}

#[test]
fn tutorial_shows_the_programs_output() {
    let expected = output_block(&read(TUTORIAL));
    let folder = std::env::temp_dir().join(format!("alps-getting-started-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let run = Command::new(example_binary()).arg(&folder).output().expect("the example runs");
    let stdout = String::from_utf8(run.stdout).expect("UTF-8 output").replace("\r\n", "\n");
    let saved = ["order-process.owl", "order-process.ttl"].map(|f| folder.join(f).is_file());
    let _ = std::fs::remove_dir_all(&folder);
    assert!(run.status.success(), "the example failed: {}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(stdout.trim(), expected);
    assert_eq!(saved, [true, true], "the example saves both files");
}
