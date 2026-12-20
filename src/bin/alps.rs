//! The command line of the library: `alps <command> ...` (installed with `cargo install alps-api`).
//!
//! ```text
//! convert IN OUT [--format F] [--links-as-stated]   converts a model; F: rdfxml, turtle, canonical, ntriples, jsonld
//!                                                    (default: from OUT's extension); OUT "-" writes to the console
//! hash FILE...                                      prints each file's content hash and name
//! ```
//!
//! The exit code is 0 on success, 1 if a file could not be read or written, and 2 for wrong arguments.

use std::io::Write;
use std::process::ExitCode;

use alps_api::{Links, PassDocument, RdfFormat, SaveOptions};

const USAGE: &str = "\
Usage:
  convert IN OUT [--format F] [--links-as-stated]
      Converts a PASS model. F is rdfxml, turtle, canonical, ntriples or jsonld; without --format the
      format comes from OUT's extension (.owl .rdf .xml .ttl .nt .jsonld .json). OUT \"-\" writes to the
      console (then --format is needed). canonical is the Turtle form for git, the same in all PASS
      libraries.
  hash FILE...
      Prints each file's content hash (SHA-256 of its canonical form) and its name.
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let code = run(&args, &mut std::io::stdout().lock(), &mut std::io::stderr().lock());
    ExitCode::from(code)
}

/// The outcome of a command that did not succeed.
enum Failure {
    /// Wrong arguments (exit code 2): the problem; the usage follows it.
    Usage(String),
    /// A file could not be read or written (exit code 1).
    Error(String),
}

impl From<alps_api::Error> for Failure {
    fn from(e: alps_api::Error) -> Self {
        Failure::Error(e.to_string())
    }
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        Failure::Error(e.to_string())
    }
}

/// Runs a command and returns the exit code.
fn run(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let Some(command) = args.first() else {
        let _ = err.write_all(USAGE.as_bytes());
        return 2;
    };
    let result = match command.as_str() {
        "--help" | "-h" => {
            let _ = out.write_all(USAGE.as_bytes());
            return 0;
        }
        "convert" => convert(&args[1..], out),
        "hash" => hash(&args[1..], out),
        other => Err(Failure::Usage(format!("unknown command: {other}"))),
    };
    let _ = out.flush();
    match result {
        Ok(()) => 0,
        Err(Failure::Error(message)) => {
            let _ = writeln!(err, "Error: {message}");
            1
        }
        Err(Failure::Usage(problem)) => {
            let _ = writeln!(err, "Error: {problem}");
            let _ = err.write_all(USAGE.as_bytes());
            2
        }
    }
}

fn convert(args: &[String], out: &mut dyn Write) -> Result<(), Failure> {
    let mut files: Vec<&str> = Vec::new();
    let mut format: Option<RdfFormat> = None;
    let mut links = Links::BothDirections;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                i += 1;
                let Some(name) = args.get(i) else { return Err(Failure::Usage("--format needs a value".into())) };
                format = Some(format_named(name).ok_or_else(|| Failure::Usage(format!("unknown format: {name}")))?);
            }
            "--links-as-stated" => links = Links::AsStated,
            a if a.starts_with("--") => return Err(Failure::Usage(format!("unknown option: {a}"))),
            a => files.push(a),
        }
        i += 1;
    }
    let [input, output] = files[..] else { return Err(Failure::Usage("convert needs IN and OUT".into())) };
    let console = output == "-";
    let format = match format {
        Some(f) => f,
        None if console => return Err(Failure::Usage("writing to the console needs --format".into())),
        None => RdfFormat::from_file_name(output)
            .ok_or_else(|| Failure::Usage(format!("cannot tell the format from the name {output}; use --format")))?,
    };
    let doc = PassDocument::load(input)?;
    if console {
        out.write_all(doc.serialize(format, links)?.as_bytes())?;
    } else {
        doc.save_with(output, &SaveOptions::new().format(format).links(links))?;
    }
    Ok(())
}

fn hash(files: &[String], out: &mut dyn Write) -> Result<(), Failure> {
    if files.is_empty() {
        return Err(Failure::Usage("hash needs at least one file".into()));
    }
    for file in files {
        writeln!(out, "{}  {file}", PassDocument::load(file)?.content_hash()?)?;
    }
    Ok(())
}

fn format_named(name: &str) -> Option<RdfFormat> {
    match name.to_lowercase().as_str() {
        "rdfxml" | "owl" => Some(RdfFormat::RdfXml),
        "turtle" | "ttl" => Some(RdfFormat::Turtle),
        "canonical" => Some(RdfFormat::CanonicalTurtle),
        "ntriples" | "nt" => Some(RdfFormat::NTriples),
        "jsonld" => Some(RdfFormat::JsonLd),
        _ => None,
    }
}
