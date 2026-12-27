//! Keeps the tutorials in docs/ true: their code is that of the programs in examples/, every output they show is what
//! the program prints, and their links to files of the repository lead somewhere.
//!
//! The output checks run the examples' binaries, which `cargo test` builds together with the tests. Run alone
//! (`cargo test --test tutorials`), cargo does not build examples: the test then says so instead of running a missing
//! or outdated binary. The program of the section on servers, examples/on_a_server.rs, needs a server: it is only
//! compiled, by `cargo test --features http`.

use std::path::{Path, PathBuf};
use std::process::Command;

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
fn output_block(tutorial: &str) -> &str {
    let (_, rest) = tutorial.split_once("<!-- output -->\n```text\n").expect("the tutorial has an output block");
    rest.split_once("\n```").expect("the output block is closed").0
}

/// The text blocks that directly follow a rust block: the output of that part of the program.
fn output_pieces(tutorial: &str) -> Vec<&str> {
    tutorial
        .split("\n```rust")
        .skip(1)
        .filter_map(|after| after.split_once("\n```\n")?.1.strip_prefix("\n```text\n")?.split_once("\n```"))
        .map(|(piece, _)| piece)
        .collect()
}

/// An example's binary, `<target dir>/<profile>/examples/<example>`. This test's binary is somewhere below
/// `<build dir>/<profile>/` (in `deps/`, or deeper with newer cargo), and the target dir is the parent of
/// `CARGO_TARGET_TMPDIR`; the build dir usually is the target dir.
fn example_binary(example: &str) -> PathBuf {
    let program = format!("examples/{example}.rs");
    let name = format!("{example}{}", std::env::consts::EXE_SUFFIX);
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
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(&program);
    let changed = std::fs::metadata(&source).and_then(|m| m.modified()).expect("the example's source");
    let found = candidates.iter().find(|c| c.is_file()).unwrap_or_else(|| {
        panic!("examples/{name} was not found next to {}: run plain `cargo test`, which builds it", exe.display())
    });
    let built = std::fs::metadata(found).and_then(|m| m.modified()).expect("the example's binary");
    assert!(
        built >= changed,
        "{} is older than {program}: run plain `cargo test`, which builds it again",
        found.display()
    );
    found.clone()
}

/// The page's snippets are the programs' `// [name]` parts, all of them, in the same order.
fn shows_the_code(page: &str, programs: &[&str]) {
    let parts: Vec<_> = programs.iter().flat_map(|p| regions(&read(&format!("examples/{p}.rs")))).collect();
    let snippets = snippets(&read(page));
    assert!(!parts.is_empty());
    let names = |list: &[(String, String)]| list.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&parts), names(&snippets), "{page} shows every part of the program, in order");
    for ((name, code), (_, snippet)) in parts.iter().zip(&snippets) {
        assert_eq!(code, snippet, "{page}: snippet {name}");
    }
}

/// The complete output, and every piece shown after a snippet ("..." stands for left out lines at its end), are what
/// the program prints.
fn shows_the_output(page: &str, program: &str, argument: &Path) {
    let run = Command::new(example_binary(program)).arg(argument).output().expect("the example runs");
    assert!(run.status.success(), "{program} failed: {}", String::from_utf8_lossy(&run.stderr));
    let output = String::from_utf8(run.stdout).expect("UTF-8 output").replace("\r\n", "\n");
    let text = read(page);
    assert_eq!(output.trim_end_matches('\n'), output_block(&text), "{page}");
    let pieces = output_pieces(&text);
    assert!(!pieces.is_empty());
    for piece in pieces {
        let shown = piece.strip_suffix("\n  ...").unwrap_or(piece);
        assert!(format!("\n{output}").contains(&format!("\n{shown}\n")), "{page} shows other output:\n{shown}");
    }
}

/// Links to files of the repository lead somewhere.
fn has_working_links(page: &str) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs");
    for link in read(page).split("](").skip(1).filter_map(|rest| rest.split([')', '#']).next()) {
        if !link.is_empty() && !link.starts_with("http:") && !link.starts_with("https:") {
            assert!(folder.join(link).exists(), "{page}: {link}");
        }
    }
}

fn temp_folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("alps-tutorial-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("temp folder");
    folder
}

#[test]
fn getting_started() {
    let page = "docs/GETTING_STARTED.md";
    shows_the_code(page, &["getting_started"]);
    has_working_links(page);
    let folder = temp_folder("getting-started");
    shows_the_output(page, "getting_started", &folder);
    assert!(folder.join("order-process.owl").is_file() && folder.join("order-process.ttl").is_file());
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn working_together() {
    let page = "docs/WORKING_TOGETHER.md";
    shows_the_code(page, &["working_together", "on_a_server"]);
    has_working_links(page);
    let folder = temp_folder("working-together");
    shows_the_output(page, "working_together", &folder);
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn check_and_simulate() {
    let page = "docs/CHECK_AND_SIMULATE.md";
    shows_the_code(page, &["check_and_simulate"]);
    has_working_links(page);
    let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/holiday-request.owl");
    shows_the_output(page, "check_and_simulate", &model);
}
