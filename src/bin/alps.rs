//! The command line of the library: `alps <command> ...` (installed with `cargo install alps-api`).
//!
//! ```text
//! convert IN OUT [--format F] [--links-as-stated]   converts a model; F: rdfxml, turtle, canonical, ntriples, jsonld
//!                                                    (default: from OUT's extension); OUT "-" writes to the console
//! hash FILE...                                      prints each file's content hash and name
//! merge BASE OURS THEIRS [--output OUT] [--path P] [--format F]
//!                                                    three-way merge; writes OURS (or OUT), conflicts on stderr
//! verify SPEC... IMPL [--spec-model NAME] [--impl-model NAME] [--without-layer NAME] [--strict] [--json]
//!                                                    checks whether IMPL keeps the rules of its specifications
//! ```
//!
//! The exit code is 0 on success, 1 if a file could not be read or written (or a merge has conflicts), and 2 for
//! wrong arguments. `verify` has those of alps-verification (Java): 0 valid, 1 not valid, 3 not fully checked, 2 wrong
//! arguments or an unreadable file. Lines end with a line feed on every system, as in the other PASS libraries' command lines.

use std::io::Write;
use std::process::ExitCode;

use std::path::Path;

use alps_api::verification::{self, Mode, VerificationReport, VerificationResult};
use alps_api::{Error, Links, ParseOptions, PassDocument, ProcessModel, RdfFormat, SaveOptions, merge};

const USAGE: &str = "\
Usage:
  convert IN OUT [--format F] [--links-as-stated]
      Converts a PASS model. F is rdfxml, turtle, canonical, ntriples or jsonld; without --format the
      format comes from OUT's extension (.owl .rdf .xml .ttl .nt .jsonld .json). OUT \"-\" writes to the
      console (then --format is needed). canonical is the Turtle form for git, the same in all PASS
      libraries.
  hash FILE...
      Prints each file's content hash (SHA-256 of its canonical form) and its name.
  merge BASE OURS THEIRS [--output OUT] [--path P] [--format F]
      Merges OURS and THEIRS, two edits of BASE, and writes the result to OURS (or OUT). P is the
      file's real name, to tell the formats of files without extension (git's merge driver:
      merge %O %A %B --path %P). The result is written as F, else in the format of P's, OUT's or
      OURS's extension, where .ttl means canonical Turtle. An empty file is a model without statements.
      Conflicts are listed on stderr and, in Turtle, as comments at the top of the file.
      Exit code 0: merged without conflicts; 1: conflicts (the result is still written) or an error.
  verify SPEC... IMPL [--spec-model NAME] [--impl-model NAME] [--without-layer NAME] [--strict] [--json]
      Checks whether the model in IMPL keeps the rules of the abstract models (specifications) it
      implements. NAME is an IRI, ID or label; model names are needed for files with several models.
      --spec-model and --without-layer can be given several times. --strict: what no model describes is
      an error. Exit codes: 0 valid, 1 not valid, 3 not fully checked, 2 wrong use or unreadable file.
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
        "convert" => convert(&args[1..], out).map(|()| 0),
        "hash" => hash(&args[1..], out).map(|()| 0),
        "merge" => merge(&args[1..], err),
        "verify" => verify(&args[1..], out, err),
        other => Err(Failure::Usage(format!("unknown command: {other}"))),
    };
    let _ = out.flush();
    match result {
        Ok(code) => code,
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

fn merge(args: &[String], err: &mut dyn Write) -> Result<u8, Failure> {
    let mut files: Vec<&str> = Vec::new();
    let (mut output, mut path, mut format): (Option<&str>, Option<&str>, Option<RdfFormat>) = (None, None, None);
    let mut i = 0;
    while i < args.len() {
        let option = args[i].as_str();
        match option {
            "--output" | "--path" | "--format" => {
                i += 1;
                let Some(value) = args.get(i) else { return Err(Failure::Usage(format!("{option} needs a value"))) };
                match option {
                    "--output" => output = Some(value),
                    "--path" => path = Some(value),
                    _ => {
                        format = Some(
                            format_named(value).ok_or_else(|| Failure::Usage(format!("unknown format: {value}")))?,
                        )
                    }
                }
            }
            a if a.starts_with("--") => return Err(Failure::Usage(format!("unknown option: {a}"))),
            a => files.push(a),
        }
        i += 1;
    }
    let [base, ours, theirs] = files[..] else {
        return Err(Failure::Usage("merge needs BASE, OURS and THEIRS".into()));
    };
    let result =
        merge::three_way(&load_for_merge(base, path)?, &load_for_merge(ours, path)?, &load_for_merge(theirs, path)?)?;

    let target = output.unwrap_or(ours);
    let format = match format {
        Some(f) => f,
        None => [path, output, Some(ours)]
            .into_iter()
            .flatten()
            .find_map(RdfFormat::from_file_name)
            .map(|f| if f == RdfFormat::Turtle { RdfFormat::CanonicalTurtle } else { f })
            .ok_or_else(|| Failure::Usage("cannot tell the output format; use --format or --path".into()))?,
    };
    let mut text = String::new();
    if matches!(format, RdfFormat::CanonicalTurtle | RdfFormat::Turtle) {
        for c in result.conflicts() {
            text.push_str(&format!("# merge conflict: {c}\n"));
        }
    }
    text.push_str(&result.merged().serialize(format, Links::BothDirections)?);
    std::fs::write(target, text)?;
    for c in result.conflicts() {
        let _ = writeln!(err, "Conflict: {c}");
    }
    Ok(if result.is_clean() { 0 } else { 1 })
}

/// `verify` with the options and exit codes of alps-verification (Java).
fn verify(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Result<u8, Failure> {
    let (mut files, mut spec_models, mut without): (Vec<&str>, Vec<&str>, Vec<&str>) = Default::default();
    let mut impl_model: Option<&str> = None;
    let (mut mode, mut json) = (Mode::OpenWorld, false);
    let mut i = 0;
    while i < args.len() {
        let option = args[i].as_str();
        match option {
            "--strict" => mode = Mode::Strict,
            "--json" => json = true,
            "--spec-model" | "--impl-model" | "--without-layer" => {
                i += 1;
                let Some(name) = args.get(i) else { return Err(Failure::Usage(format!("{option} needs a name"))) };
                match option {
                    "--spec-model" => spec_models.push(name),
                    "--impl-model" => impl_model = Some(name),
                    _ => without.push(name),
                }
            }
            a if a.starts_with("--") => return Err(Failure::Usage(format!("unknown option: {a}"))),
            a => files.push(a),
        }
        i += 1;
    }
    if files.len() < 2 {
        return Err(Failure::Usage("verify needs SPEC and IMPL".into()));
    }
    let reports = match verify_files(&files, &spec_models, impl_model, mode, &without) {
        Ok(reports) => reports,
        Err(e) => {
            let _ = writeln!(err, "Error: {e}");
            return Ok(2);
        }
    };
    let text = |r: &VerificationReport| if json { r.to_json() } else { r.to_string() }.trim_end().to_string();
    let texts: Vec<String> = reports.iter().map(text).collect();
    match &texts[..] {
        [one] => writeln!(out, "{one}")?,
        _ if json => writeln!(out, "[{}]", texts.join(",\n"))?,
        _ => writeln!(out, "{}", texts.join("\n\n"))?,
    }
    // The worst result counts.
    Ok(if reports.iter().any(|r| r.result() == VerificationResult::NotValid) {
        1
    } else if reports.iter().all(|r| r.result() == VerificationResult::Valid) {
        0
    } else {
        3
    })
}

fn verify_files(
    files: &[&str],
    spec_models: &[&str],
    impl_model: Option<&str>,
    mode: Mode,
    without: &[&str],
) -> alps_api::Result<Vec<VerificationReport>> {
    let mut documents: Vec<(&str, PassDocument)> = Vec::new();
    for &file in files {
        if !documents.iter().any(|(name, _)| *name == file) {
            documents.push((file, PassDocument::open(file)?));
        }
    }
    let (last, specs) = files.split_last().expect("at least two files");
    let of = |file: &str| documents.iter().find(|(name, _)| *name == file).map(|(_, d)| d.clone());
    let implementation = of(last).expect("every file was opened");
    let specs: Vec<PassDocument> =
        documents.iter().filter(|(name, _)| specs.contains(name)).map(|(_, d)| d.clone()).collect();
    let specifications = specifications(&specs, spec_models)?;
    verification::verify_all(&specifications, &verification::choose(&implementation, impl_model)?, mode, without)
}

/// The named models of the files; a file with only one model needs no name.
fn specifications(documents: &[PassDocument], names: &[&str]) -> alps_api::Result<Vec<ProcessModel>> {
    if let ([one], [] | [_]) = (documents, names) {
        return Ok(vec![verification::choose(one, names.first().copied())?]);
    }
    let mut result: Vec<ProcessModel> = Vec::new();
    let mut unused: Vec<&str> = Vec::new();
    for name in names {
        if !unused.contains(name) {
            unused.push(name);
        }
    }
    for document in documents {
        let mut chosen = Vec::new();
        for name in names {
            let has_name = |m: &ProcessModel| {
                m.iri() == *name || m.id().as_deref() == Some(name) || m.labels().iter().any(|(_, l)| l == name)
            };
            if document.process_models().iter().any(has_name) {
                chosen.push(verification::choose(document, Some(name))?);
                unused.retain(|n| n != name);
            }
        }
        if chosen.is_empty() {
            chosen.push(verification::choose(document, None)?);
        }
        for m in chosen {
            if !result.contains(&m) {
                result.push(m);
            }
        }
    }
    if !unused.is_empty() {
        return Err(Error::InvalidArgument(format!("No such process model: [{}]", unused.join(", "))));
    }
    Ok(result)
}

/// Loads a merge input; an empty file is an empty document (no statement at all), a file without a known extension
/// takes P's format.
fn load_for_merge(file: &str, path: Option<&str>) -> Result<PassDocument, Failure> {
    if std::fs::metadata(file)?.len() == 0 {
        // an empty document without any statement: empty N-Triples, with the file's URI as base
        let options = ParseOptions::new().format(RdfFormat::NTriples).base_iri(file_uri(Path::new(file)));
        return Ok(PassDocument::parse("", &options)?);
    }
    let Some(path) = path.filter(|_| RdfFormat::from_file_name(file).is_none()) else {
        return Ok(PassDocument::load(file)?);
    };
    let format = RdfFormat::from_file_name(path)
        .ok_or_else(|| Failure::Error(format!("Cannot tell the RDF format from the name {path}")))?;
    let options = ParseOptions::new().format(format).name(path).base_iri(file_uri(Path::new(path)));
    Ok(PassDocument::parse_bytes(&std::fs::read(file)?, &options)?)
}

/// The file URL of a path made absolute, as Java's `Path.toAbsolutePath().toUri()` writes it (the reference resolves
/// relative IRIs against it): `file:///C:/a%20b/x.ttl`.
fn file_uri(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = absolute.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    let mut out = String::from("file://");
    if !text.starts_with('/') {
        out.push('/');
    }
    for c in text.chars() {
        let keep = c.is_ascii_alphanumeric()
            || "_-!.~'()*,;:$&+=/@".contains(c)
            || (!c.is_ascii() && !c.is_whitespace() && !c.is_control());
        if keep {
            out.push(c);
        } else {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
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
