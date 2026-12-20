//! The command line (`alps convert`, `alps hash`), run as the built program; a port of alps.java.api's AlpsCliTest.

use std::path::{Path, PathBuf};
use std::process::Command;

use alps_api::*;

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn run(args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_alps")).args(args).output().expect("the alps program runs");
    Run {
        code: output.status.code().expect("an exit code"),
        out: String::from_utf8(output.stdout).expect("UTF-8"),
        err: String::from_utf8(output.stderr).expect("UTF-8"),
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("alps-cli-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp folder");
    dir
}

fn s(p: &Path) -> &str {
    p.to_str().expect("a UTF-8 path")
}

#[test]
fn converts_and_hashes() -> Result<()> {
    let dir = temp_dir("convert");
    let owl = dir.join("m.owl");
    let doc = PassDocument::create("http://example.org/m");
    doc.create_process_model("M")?
        .create_layer("L", LayerKind::Standard)?
        .create_subject("S", SubjectKind::FullySpecified)?
        .set_label(Some("Customer"), "en");
    doc.save(&owl)?;

    let ttl = dir.join("m.ttl");
    let converted = run(&["convert", s(&owl), s(&ttl), "--format", "canonical"]);
    assert_eq!(converted.code, 0, "{}", converted.err);
    let canonical = std::fs::read_to_string(&ttl)?;
    assert!(canonical.starts_with("@prefix : <http://example.org/m#> ."), "{canonical}");
    assert_eq!(run(&["convert", s(&owl), "-", "--format", "canonical"]).out, canonical);
    assert_eq!(canonical, doc.serialize(RdfFormat::CanonicalTurtle, Links::BothDirections)?);

    let jsonld = dir.join("back.jsonld");
    assert_eq!(run(&["convert", s(&ttl), s(&jsonld)]).code, 0);
    let hash = run(&["hash", s(&owl), s(&jsonld)]);
    assert_eq!(hash.code, 0, "{}", hash.err);
    let lines: Vec<&str> = hash.out.lines().collect();
    assert_eq!(lines[0], format!("{}  {}", doc.content_hash()?, s(&owl)));
    assert_eq!(lines[1], format!("{}  {}", doc.content_hash()?, s(&jsonld)), "same model, same hash");

    // exactly the statements of the file
    let stated = run(&["convert", s(&owl), "-", "--format", "nt", "--links-as-stated"]);
    assert_eq!(stated.out, PassDocument::load(&owl)?.serialize(RdfFormat::NTriples, Links::AsStated)?);
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

#[test]
fn reports_wrong_calls_and_missing_files() {
    assert_eq!(run(&[]).code, 2);
    assert_eq!(run(&["convert", "only-one"]).code, 2);
    assert_eq!(run(&["convert", "a.owl", "-"]).code, 2, "the console needs a format");
    assert_eq!(run(&["convert", "a.owl", "b.xyz"]).code, 2);
    assert_eq!(run(&["convert", "a.owl", "b.ttl", "--format", "xyz"]).code, 2);
    assert_eq!(run(&["convert", "a.owl", "b.ttl", "--frobnicate"]).code, 2);
    assert_eq!(run(&["hash"]).code, 2);
    let unknown = run(&["frobnicate"]);
    assert_eq!(unknown.code, 2);
    assert!(unknown.err.starts_with("Error: unknown command: frobnicate"), "{}", unknown.err);
    assert!(unknown.err.contains("Usage:"), "{}", unknown.err);
    let dir = temp_dir("missing");
    let missing = run(&["hash", s(&dir.join("missing.owl"))]);
    assert_eq!(missing.code, 1);
    assert!(missing.err.starts_with("Error: "), "{}", missing.err);
    let help = run(&["--help"]);
    assert_eq!(help.code, 0);
    assert!(help.out.starts_with("Usage:"), "{}", help.out);
}

#[test]
fn refuses_to_hash_a_model_without_a_canonical_form() {
    let dir = temp_dir("refused");
    let file = dir.join("refused.ttl");
    std::fs::write(
        &file,
        "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         <http://example.org/A> rdfs:subClassOf _:x .\n<http://example.org/B> rdfs:subClassOf _:x .\n",
    )
    .expect("written");
    let hash = run(&["hash", s(&file)]);
    assert_eq!(hash.code, 1);
    assert!(hash.err.starts_with("Error: Cannot write canonical Turtle"), "{}", hash.err);
    let _ = std::fs::remove_dir_all(dir);
}
