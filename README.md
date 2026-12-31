# alps-api (alps.rust.api)

A Rust library to load, inspect, edit and save **subject-oriented process models** in the PASS standard: the
[Standard PASS ontology](https://github.com/I2PM/Standard-PASS-Ontology), extended by the
[Abstract Layered PASS ontology (ALPS_ONT)](https://github.com/MatthesElstermann/ALPS_ONT). It is the Rust counterpart
of [alps.java.api](https://github.com/I2PM/alps.java.api) (the reference),
[alps.python.api](https://github.com/I2PM/alps.python.api),
[alps.typescript.api](https://github.com/I2PM/alps.typescript.api) and
[alps.net.api](https://github.com/I2PM/alps.net.api) (.NET), and reads models exactly as they do. It is built
on the [oxigraph](https://github.com/oxigraph/oxigraph) parsers (oxttl, oxrdfxml, oxjsonld).

**New to the library?** Three short tutorials:

1. [Getting started](https://github.com/I2PM/alps.rust.api/blob/main/docs/GETTING_STARTED.md): build, save, open,
   check and walk through a small model (15 minutes)
2. [Working together](https://github.com/I2PM/alps.rust.api/blob/main/docs/WORKING_TOGETHER.md): several people on
   one model, with files, git or a server (10 minutes)
3. [Checking and simulating](https://github.com/I2PM/alps.rust.api/blob/main/docs/CHECK_AND_SIMULATE.md): find the
   mistakes in a model from another tool, and how long the process takes (10 minutes)

## Installation

You need Rust 1.88 or later ([rustup](https://rustup.rs)). Add the library to your project's `Cargo.toml`:

```toml
[dependencies]
alps-api = { git = "https://github.com/I2PM/alps.rust.api", tag = "v1.2.0" }
```

(Once the crate is on crates.io, `alps-api = "1.2.0"` is enough.) The crate is called `alps-api`; in code it is
`alps_api`. The cargo feature `http` (`features = ["http"]`), off by default, adds [models on a server](#on-a-server).

On Windows, use Rust's default toolchain (MSVC); rustup offers to install the Microsoft C++ build tools it needs. The
GNU toolchain (`x86_64-pc-windows-gnu`) without a MinGW installation stops with *error calling dlltool*, because it
cannot build the crate `getrandom`, which the RDF parsers use. Then put this into the file `.cargo/config.toml` in your
home folder:

```toml
[target.x86_64-pc-windows-gnu]
rustflags = ["--cfg", 'getrandom_backend="windows_legacy"']
```

With the feature `http`, this toolchain also needs older versions of two crates in your project:
`cargo update native-tls --precise 0.2.15`, then `cargo update schannel --precise 0.1.27`.

Version 1.2.0 has feature parity with alps.java.api 1.2.0: loading, IRI repair, the literal check, load issues,
inference, the typed views, editing, saving, the canonical form, merging, validation, snapshots, SiSi and the model
check give exactly the results of the reference on the shared
[conformance suite](#same-results-as-the-other-libraries). See the
[changelog](https://github.com/I2PM/alps.rust.api/blob/main/CHANGELOG.md) for what is new.

## Quick start

`PassDocument::open` opens a model, and `save_back()` writes it back to where it came from:

```rust,no_run
use alps_api::{PassDocument, Subject};

fn main() -> alps_api::Result<()> {
    let doc = PassDocument::open("order-process.owl")?; // RDF/XML, JSON-LD, Turtle, N-Triples
    if let Some(customer) = doc.element_by_id_of::<Subject>("Customer") {
        customer.set_label(Some("Kunde"), "de");
    }
    doc.save_back()
}
```

Reading everything in a model, creating elements, and saving to other files:

```rust,no_run
use alps_api::{LayerKind, Links, PassDocument, RdfFormat, StateKind, SubjectKind, alps};

fn main() -> alps_api::Result<()> {
    let doc = PassDocument::open("order-process.owl")?;

    for model in doc.process_models() {
        for subject in model.subjects() {
            println!("{} {:?} {}", subject.label(), subject.kind(), subject.is_start_subject());
            for state in subject.base_behavior().map(|b| b.states()).unwrap_or_default() {
                for t in state.outgoing_transitions() {
                    let target = t.target().map(|s| s.label()).unwrap_or_default();
                    let message = t.message_type().map(|m| m.label()).unwrap_or_default();
                    println!("  {} {:?} -> {target} {message}", state.label(), t.kind());
                }
            }
        }
    }

    // editing: elements are created by what contains them
    let layer = doc.process_models()[0].create_layer("Extra", LayerKind::Standard)?;
    let clerk = layer.create_subject("Clerk", SubjectKind::FullySpecified)?;
    let sbd = clerk.create_base_behavior("SBD_Clerk")?;
    let work = sbd.create_state("Work", StateKind::Do)?; // the first state becomes the initial state
    work.set_end_state(true)?;
    work.set_value(
        alps::hasSimpleSimDurationMeanValue,
        Some("PT10M"),
        Some("http://www.w3.org/2001/XMLSchema#dayTimeDuration"),
    );

    doc.save("out.owl")?; // a copy in another file; the format comes from the extension
    println!("{}", doc.serialize(RdfFormat::Turtle, Links::AsStated)?); // exactly the statements, as text
    Ok(())
}
```

Names follow Rust conventions (`subject.base_behavior()`, `state.outgoing_transitions()`, `state.set_end_state(true)`,
`StateKind::ChoiceSegmentPath`), but the concepts, kinds and messages are those of the other libraries; where they
write a kind as a constant (`FULLY_SPECIFIED`, `IRI_REPAIRED`), `kind.constant_name()` (and `Display`) gives the same
text, and `"FULLY_SPECIFIED".parse::<SubjectKind>()` reads it.

## Validation

`doc.validate()` checks a document against the rules of PASS and ALPS and returns a `ValidationReport`; it never
changes the document. The checks come in groups (`Check`): `Structure` (the SHACL shapes derived from the ontologies'
restrictions, evaluated by the library itself), `Contradictions` (disjoint types), `LinkTypes`, `Behavior` and
`Interaction`. Each finding has a severity (`Info`, `Warning`, `Error`), a stable rule name, the element and a
message, identical to the other libraries'.

```rust,no_run
use alps_api::{Check, LoadOptions, PassDocument, Severity, ValidationOptions};

fn main() -> alps_api::Result<()> {
    let doc = PassDocument::load("order-process.owl")?;
    let report = doc.validate();
    println!("{report}"); // a summary line and one line per finding
    if !report.conforms() {
        for issue in report.errors() {
            println!("{} {} {}", issue.rule(), issue.element_iri(), issue.message());
        }
    }
    println!("{:?}", report.count_by_rule());

    // fewer checks, a higher minimum severity, a rule switched off
    let quick = ValidationOptions::defaults()
        .without(&[Check::Interaction])
        .with_minimum_severity(Severity::Warning)
        .disable(&["behavior-priority"]);
    println!("{}", doc.validate_with(&quick));

    // validate on load and refuse to save a document with errors (save then fails with Error::ValidationFailed)
    let options = ValidationOptions::defaults()
        .with_validate_on_load(true)
        .with_reject_save_with_errors(true)
        .with_on_report(|r| eprintln!("{r}"));
    let doc = PassDocument::load_with("order-process.owl", &LoadOptions::new().validation(options))?;
    doc.save("checked.owl")?;
    Ok(())
}
```

While a document is unchanged (`doc.revision()`), validating again with the same checks returns the previous report;
`doc.current_validation()` gives it without validating.

## Snapshots

`model.snapshot()` copies a process model into a `ProcessSnapshot`: plain, immutable data whose elements point to each
other directly (no RDF, no inference, no locking), for programs that read a model many times, such as a workflow
engine or a simulator. Its element views (`SubjectSnapshot`, `StateSnapshot`, `TransitionSnapshot`, ...) borrow the
snapshot and are `Copy`; a snapshot is `Send` and `Sync`. Timeouts are read as `DayTimeDuration`s, exactly (in
nanoseconds) and written like Java's `Duration.toString`.

```rust,no_run
use alps_api::PassDocument;

fn main() -> alps_api::Result<()> {
    let doc = PassDocument::load("order-process.owl")?;
    let snap = doc.process_models()[0].snapshot();
    for subject in snap.subjects() {
        let Some(behavior) = subject.base_behavior() else { continue };
        for state in behavior.states() {
            for t in state.outgoing_transitions() {
                let target = t.target().map(|s| s.name()).unwrap_or("-");
                let timeout = t.timeout_duration().map(|d| d.to_string()).unwrap_or_default();
                println!("{} {} -> {target} {timeout}", subject.name(), state.name());
                if t.is_send() {
                    println!("  received by {:?}", snap.matching_receives(&t));
                }
            }
        }
    }
    Ok(())
}
```

## SiSi and the model check

`alps_api::sisi` is SiSi (SimpleSim), the simulation and model check of the ALPS Visio add-in, ported from alps-sisi
(Java) like in the other libraries, with identical results. It computes for each subject the time of one run of its
behavior (with waiting for messages), waiting and billed times, costs, the chances to end in each end state, value
stream (VSM) times and times per element category, from the SimpleSim values of the model; and it reports the
modelling problems it finds, in the sections of the add-in's model check report.

```rust,no_run
use alps_api::PassDocument;
use alps_api::sisi::{self, ModelCheckOptions, Section, SiSiSettings};

fn main() -> alps_api::Result<()> {
    let doc = PassDocument::load("order-process.owl")?;
    let model = &doc.process_models()[0];

    let result = sisi::run(model); // the add-in's defaults; sisi::run_with(model, &settings) for others
    for s in result.subjects() {
        println!("{}: {} (end states: {:?})", s.name(), s.active_duration(), s.end_state_chances());
    }
    println!("{}", result.report()); // or result.subjects_csv(), end_states_csv(), findings_csv(), html(title)
    let deeper = sisi::run_with(model, &SiSiSettings::defaults().with_max_recursion_depth(4));
    println!("{}", deeper.findings().len());

    // the Model Check button: depth 2, findings by section, advice
    let check = sisi::model_check(model, &ModelCheckOptions::defaults());
    for f in check.findings_in(Section::Construction) {
        println!("fix first: {f}");
    }
    println!("{}", check.advice());

    // validation first (a still current validation is reused), SiSi only if it finds no errors
    let check = sisi::model_check(model, &ModelCheckOptions::defaults().with_depth(3)?.with_validation());
    println!("{check}"); // text for people
    println!("{}", check.to_json()); // the same for programs and agents (format: FORMAT.md of alps.conformance)
    Ok(())
}
```

SiSi runs on a thread of its own with a large stack (path trees are built recursively). It also runs on a snapshot
(`sisi::run_snapshot`, `sisi::model_check_snapshot`); element categories are then named by their IDs, as a snapshot
does not hold the labels of the category classes.

## Does a model keep the rules of its specification?

`alps_api::verification` checks whether a model keeps the rules of the abstract model (the specification) it
implements: subjects, messages, behavior, guards, macros and extensions. What implements what is taken only from
`abstract-pass-ont:implements`. It is ported from alps-verification (Java, 0.1.0-SNAPSHOT), with the same findings and
reports, and is **experimental** like it: rules, texts and the API can still change.

```rust,no_run
use alps_api::PassDocument;
use alps_api::verification::{self, Mode};

fn main() -> alps_api::Result<()> {
    let spec = verification::choose(&PassDocument::load("specification.owl")?, None)?; // or Some(IRI, ID or label)
    let implementation = verification::choose(&PassDocument::load("implementation.owl")?, None)?;
    let report = verification::verify(&spec, &implementation, Mode::OpenWorld)?;
    println!("{report}"); // or report.to_json(), report.result(), report.findings()
    Ok(())
}
```

Every finding names its rule, the elements in both models and, for behavior, an example run. The result is `valid`,
`not valid` or `not fully checked`; it is never `valid` if something was skipped. With `Mode::Strict`, links to
something that is in neither model are errors. `verification::verify_all` checks against several specifications (one
report for each pair) and can leave out layers. On the command line it is `alps verify`, see below.

## Canonical Turtle for git, content hash and command line

`RdfFormat::CanonicalTurtle` writes a model as Turtle in a fixed form: one statement per line, sorted, with fixed
prefixes and names for blank nodes computed from their content. Every PASS library writes exactly the same text for
the same model, whatever format and statement order it was loaded from. A change to a model is a change of single
lines, so git shows readable diffs and merges rarely conflict for no reason. The form is ordinary Turtle: every tool
reads it, and so does `PassDocument::load` (as `.ttl`).

```rust,no_run
use alps_api::{PassDocument, RdfFormat};

fn main() -> alps_api::Result<()> {
    let doc = PassDocument::load("order.owl")?;
    doc.save_in("order.ttl", RdfFormat::CanonicalTurtle)?; // or save_with(path, &SaveOptions::new().format(...))
    println!("{}", doc.content_hash()?); // SHA-256 of the canonical form: equal models, equal hashes, in every library
    Ok(())
}
```

The rules are specified in alps.conformance's [FORMAT.md](https://github.com/I2PM/alps.conformance/blob/main/FORMAT.md).
Blank nodes must form trees (each is used at most once), as in all models seen so far, and language tags must be
ones Turtle can write (`en-US`, not `en_US`, which RDF/XML can hold); otherwise the canonical form and the hash are
refused (`Error::Unwritable`).

The crate also has a command line, `alps`. Install it (or run it in a clone of the repository with
`cargo run --release --bin alps -- ...`):

```sh
cargo install --locked --git https://github.com/I2PM/alps.rust.api --tag v1.2.0 alps-api
```

```text
alps convert order.owl order.ttl --format canonical
alps convert order.ttl order.owl          # format from the extension
alps convert order.owl - --format nt      # to the console; --links-as-stated writes exactly the statements
alps hash order.owl order.ttl             # the same hash for both
alps merge base.ttl ours.ttl theirs.ttl   # three-way merge into ours.ttl (see below)
alps verify spec.owl impl.owl             # does impl.owl keep the rules of spec.owl? --strict, --json (not in 1.2.0)
```

The exit code is 0 on success, 1 if a file could not be read or written (or a merge has conflicts), 2 for wrong
arguments. `alps verify` differs: 0 valid, 1 not valid, 3 not fully checked, 2 wrong arguments or an unreadable file.

## Files, and other places

`PassDocument::open` opens a model from the place where it is stored, and `save_back()` writes it back there. (`load`
and `save` only read and write a file, without remembering it.)

```rust,no_run
use alps_api::PassDocument;

fn main() -> alps_api::Result<()> {
    let doc = PassDocument::open("order.ttl")?; // a file path or file: URI, e.g. from a configuration file
    // ... edit ...
    doc.save_back()
}
```

`save_back()` never overwrites the work of others. If the stored model has changed since it was opened, it writes
nothing and fails with `Error::ConcurrentChange`; `merge_with_stored()` then combines both versions (see
[below](#merging-models-and-git)):

```rust,no_run
use alps_api::{Error, PassDocument};

fn save(doc: &PassDocument) -> alps_api::Result<()> {
    match doc.save_back() {
        Err(Error::ConcurrentChange { .. }) => {
            let result = doc.merge_with_stored()?; // my changes + what is stored now
            if result.is_clean() {
                result.merged().save_back()?; // otherwise look at result.conflicts() first
            }
            Ok(())
        }
        other => other,
    }
}
```

Without unsaved changes (`has_unsaved_changes()`), `save_back()` leaves the file alone. `.ttl` files are written in canonical
Turtle, the form made for git. `doc.save_as(FileLocation::new(path))` moves a document to another place, replacing
what is there; `doc.save(path)` writes a copy. For files, the check and the writing are two steps, so a change in the
very moment between them goes unnoticed.

### On a server

With the cargo feature `http`, the location can also be the address of a model on a server; nothing else in the program
changes. In `Cargo.toml`:

```toml
[dependencies]
alps-api = { git = "https://github.com/I2PM/alps.rust.api", tag = "v1.2.0", features = ["http"] }
```

```rust,no_run
use alps_api::PassDocument;

fn main() -> alps_api::Result<()> {
    let doc = PassDocument::open("https://server/dataset/data?graph=http%3A%2F%2Fexample.org%2Forder")?;
    // ... edit ...
    doc.save_back()
}
```

This is a named graph of a triple store that speaks the SPARQL 1.1 Graph Store Protocol, such as
[Apache Jena Fuseki](https://jena.apache.org/documentation/fuseki2/) or [Oxigraph](https://github.com/oxigraph/oxigraph)
(both are tested). `HttpLocation::graph` builds the address, and takes a login if the server wants one:

```rust,no_run
use alps_api::{HttpLocation, LoadOptions, Login, PassDocument};

fn open(user: &str, password: &str) -> alps_api::Result<PassDocument> {
    let order = HttpLocation::graph("https://server/dataset/data", "http://example.org/order")?
        .with_credentials(Login::basic(user, password)?); // or Login::bearer(token)
    PassDocument::open_at(order, &LoadOptions::default())
}
```

Any other web address of a model file works too; saving needs a server that accepts `PUT` there.

- **Changes of others** are noticed as with files: the library compares the model's content before writing. If the
  server sends an `ETag`, the write is bound to exactly that state; Fuseki and Oxigraph send none, so a change in the
  very moment between the check and the writing goes unnoticed.
- **Logins** are sent over HTTPS only, or to your own computer, and never to another address the server points to. They
  do not belong into the address. A closure or an own implementation of `Credentials` can ask the user or renew a token.
- **Values** may come back written differently: Fuseki's database and Oxigraph store `007` as `7`; Oxigraph also stores
  `PT0H30M` as `PT30M` and `xsd:positiveInteger` as `xsd:integer`. The library does not take that for a change.
- **Dependencies**: the feature adds the HTTP client [ureq](https://crates.io/crates/ureq) with the operating system's
  TLS and certificates (on Linux that is OpenSSL: building needs its development files, such as `libssl-dev`, and
  `pkg-config`). Without the feature, a web address gives an error that names it.

Other kinds of storage, such as a database, are added by implementing the trait `ModelLocation`: a name, a format, and
methods that read (`StoredModel::new(...)`) and write a model as bytes with a revision; `PassDocument::open_at` opens a
model there. The rest of the program stays the same.

## Merging models, and git

`merge::three_way(&base, &ours, &theirs)` combines two edits of one model: what either side added or removed is added
or removed, compared statement by statement (the direction of a link, the file format and the statement order do not
matter). Where the edits collide, it reports conflicts:

- `VALUE`: both sides changed a value that can only have one, differently (a label in one language, a transition's
  target, a behavior's initial state, a duration, ...);
- `DELETED`: one side deleted an element the other side changed;
- `INVALID`: the merged model has a validation error neither side had.

```rust,no_run
use alps_api::{merge, PassDocument, RdfFormat};

fn main() -> alps_api::Result<()> {
    let base = PassDocument::load("base.ttl")?;
    let (ours, theirs) = (PassDocument::load("ours.ttl")?, PassDocument::load("theirs.ttl")?);
    let result = merge::three_way(&base, &ours, &theirs)?;
    for conflict in result.conflicts() {
        println!("{conflict}"); // VALUE <...#Customer> <...#hasModelComponentLabel> @en | base: ... | ours: ... | theirs: ...
    }
    result.merged().save_in("model.ttl", RdfFormat::CanonicalTurtle)?;
    Ok(())
}
```

The `alps merge` command makes this git's merge driver for PASS models. Keep the models in canonical Turtle (`.ttl`)
and tell git about the driver:

```text
# .gitattributes in the repository
*.ttl text eol=lf merge=pass

# once per clone (or in ~/.gitconfig)
git config merge.pass.name "PASS model merge"
git config merge.pass.driver "alps merge %O %A %B --path %P"
```

`git merge` and `git pull` then merge models statement by statement. With conflicts, git marks the file as
conflicted; the file holds the merged model with both values and lists the conflicts in comments at the top. Fix it in
any tool, save, and `git add` it. Merge buttons on GitHub or GitLab do not run merge drivers: merge such branches
locally. The rules are specified in alps.conformance's
[FORMAT.md](https://github.com/I2PM/alps.conformance/blob/main/FORMAT.md), the same in every PASS library.

## Design

- A `PassDocument` is a cheap handle (an `Arc` around the document and a lock); clone it freely. Documents are `Send`
  and `Sync`: every operation locks the document for its duration and never calls user code while it holds the lock.
- Element views are cheap handles too: the document and the element's IRI. `PassElement` is any element; the typed
  views (`ProcessModel`, `ModelLayer`, `Subject`, `SubjectBehavior`, `State`, `Transition`, `TransitionCondition`,
  `MessageSpecification`, `MessageExchange`) dereference to it, and `ProcessModel` and `ModelLayer` to
  `InteractionContainer` first. `element.cast::<Subject>()`, `doc.elements_of::<State>()` and
  `doc.element_by_id_of::<Subject>("Customer")` ask for a kind.
- Every view reads the document, so changes are visible at once through all handles. Lists are sorted by IRI.
- Enums that may grow in later versions (`Error`, `RdfFormat`, `Check`, `LoadIssueKind`, `ConflictKind`, `ViewType`)
  are `#[non_exhaustive]`: a `match` over them needs an arm `_ => ...`.
- One error type, `alps_api::Error`, and `alps_api::Result`. Bad input files never panic: they give load issues or
  `Error::Unreadable`, exactly where the reference does.
- Reports, options and results are plain values: `ValidationReport` (cheap to clone), `ValidationOptions`,
  `SimulationResult`, `ModelCheckReport`, `ModelCheckOptions`, `SiSiSettings`. Options are built with `with_...`
  methods.
- SiSi's engine keeps its path trees, subject runs and response paths in arenas and refers to them by index; the
  order of every calculation follows the other ports, so the floating-point results are the same to the last bit.
  Java's number formatting (`Double.toString`, `String.format`), `Math.round` and `DoubleStream.sum` are reproduced.

## Features

- Load RDF/XML, JSON-LD, Turtle and N-Triples; RDF/XML and JSON-LD are told apart by content. Save in any of them.
- Save in the canonical Turtle form shared by all PASS libraries, for git; the content hash; the `alps` command line.
- Open a model from where it is stored and save it back, never over a change by someone else; own kinds of storage.
- Models on a server (cargo feature `http`): triple stores such as Fuseki and Oxigraph, or any web address.
- Three-way merge of models with conflicts, also as git's merge driver (`alps merge`).
- Typed views for process models, layers, subjects, behaviors, states, transitions, conditions, message
  specifications and message exchanges, with kinds (enums) instead of a type per ontology class.
- Reading through inference over the Standard PASS 1.1.0 and ALPS 0.9.1 ontologies (class and property
  hierarchies, inverse properties), so links read from both ends. The hierarchies are closed in advance, so every
  conclusion follows from one statement: editing adds the conclusions of a new statement and withdraws those of a
  removed one that nothing else supports, instead of recomputing (creating and deleting 1,000 states takes well under
  a second).
- Editing that keeps the model consistent and writes what the PASS tools write; cascading delete.
- Tolerant loading: invalid IRIs are repaired the same way as in the other libraries and reported, or refused with
  `IriHandling::Strict`; values that do not match their datatype are kept and reported (`doc.load_issues()`).
- Read as the reference (Apache Jena) reads: the encodings Java decodes (UTF-8, UTF-16 and all 48 single-byte
  charsets of Java: ISO-8859-x, windows-125x, KOI8-R/U, the IBM and Mac code pages, ...), any language tag, in Jena's
  case (`de-DE`; JSON-LD leaves out values whose tag is not well-formed), XML literals in Jena's canonical form with
  their comments, IRIs split into namespace and local name as Jena splits them, only the default graph of JSON-LD,
  Turtle IRIs with characters such as `|` or `{`, and the line numbers of invalid literals from where Jena's parser
  reports them.
- Written as the reference writes: IRIs and strings in N-Triples and Turtle escaped as Jena escapes them (`\u007C`,
  `\uFFFD`), and RDF/XML refused (`Error::Unwritable`) where Jena cannot write it either, such as a property
  `http://example.org/props/9` that has no XML name, or an IRI or literal with a character XML 1.0 does not allow
  (U+0000–U+001F other than tab, line feed and carriage return, U+FFFE, U+FFFF); `doc.serialize` therefore returns a
  `Result`.
- `standard_pass` and `alps`: the IRIs of all ontology terms, named as in the other libraries
  (`standard_pass::hasModelComponentID`).
- Safe with models from other people: files made to use up memory or to contact other computers are refused, see
  [SECURITY.md](https://github.com/I2PM/alps.rust.api/blob/main/SECURITY.md).
- What the library needs from the ontologies is generated into the code (`tools/generate.mjs`), so nothing is parsed
  at startup.
- Validation with the rules and messages of the other libraries, on demand, on load or before saving.
- Snapshots: immutable plain copies of a model for fast runtime use.
- SiSi and the model check (`alps_api::sisi`), with CSV, HTML, text and JSON reports.
- Checking a model against the specifications it implements (`alps_api::verification`, experimental).
- Logging through the [`log`](https://docs.rs/log) facade: loading with issues gives a warning (target
  `alps_api::document`); validating logs its time and number of findings, or that it reused the previous report, at
  Debug; SiSi (target `alps_api::sisi`) logs a summary of every run and the model check's validation step at Info,
  and each subject, finding and the number of iterations at Debug.

## Same results as the other libraries

`tests/conformance.rs` checks the library against the shared conformance suite,
[alps.conformance](https://github.com/I2PM/alps.conformance) (found next to this repository or through
`ALPS_CONFORMANCE`): for each of its 83 models every file of the suite (load issues, reading, snapshot, validation,
and SiSi's subjects, end states, findings and both model checks, the canonical form and the content hash), the
statements and canonical form every editing scenario saves, and the result and conflicts of every merge case.
Every file is compared byte for byte. `tests/real_models.rs` does the same for folders of real models (see the
comment in the file); on 2026-12-24 all files of all 30 real models were the same as in Java.

`tests/verification.rs` compares the findings and the report of every case in the suite's folder `verification`.

Known differences from the reference:

- Multi-byte charsets named in an XML declaration (Shift_JIS, EUC-JP, EUC-KR, GBK, GB18030, Big5 and the like) are
  read as UTF-8; Java decodes them.
- When several invalid literals have the same value and line but different datatypes, their order can differ (Jena's
  order is that of its hash tables).
- Saved files (other than the canonical form, which is the same byte for byte) hold the same statements, each written
  the same way in N-Triples, but the layout differs: the order of statements (sorted here, Jena's hash order there),
  prefixes and pretty-printing in Turtle and RDF/XML, and JSON-LD in expanded form (the reference writes compacted
  JSON-LD with a context).
- JSON-LD that refers to an external context is always refused; Java has an option to load it.
- RDF/XML with more than 128 namespace declarations in scope of one element is refused (a limit of the XML parser).
- The writers do not nest blank nodes, so blank nodes nested thousands of levels deep can be saved in every format;
  Java refuses that.
- RDF/XML is refused for the IRIs Jena refuses that matter in practice (characters never allowed in an IRI,
  incomplete %-escapes, `http:` without an authority, `urn:` without a valid namespace identifier, property IRIs
  without an XML name); Jena checks IRIs more thoroughly, and its messages for characters name a position.

## Development

The toolchain needs nothing but Rust (edition 2024, Rust 1.88 or later); on Linux the feature `http` also needs
OpenSSL's development files.

```sh
cargo build
cargo test                       # unit tests, the API, validation, snapshots, SiSi, the command line, tutorials, suite
cargo test --features http       # also models on a server, against an imitation, and the examples of this README
ALPS_SERVERS="<address>;<address>|<user>|<password>" cargo test --features http --test real_servers   # triple stores
cargo test --release --lib       # also checks that editing 1,000 states takes well under a second
ALPS_COMPARE="<models>=<expected>;..." cargo test --test real_models   # real models, see tests/real_models.rs
cargo clippy --all-targets --features http && cargo fmt --check
node tools/generate.mjs          # after replacing an ontology or the shapes in resources/
java tools/CharsetTables.java    # writes src/generated/charsets.rs from Java's charsets
```

`.cargo/config.toml` selects getrandom's legacy Windows backend for the `x86_64-pc-windows-gnu` target, because a
self-contained GNU toolchain cannot build the default one (it has no assembler for dlltool). It does not apply to
programs that use the library: see [Installation](#installation). For the same reason `Cargo.lock` holds back `native-tls` (0.2.15) and `schannel`
(0.1.27): newer versions of `schannel` need the assembler too.

## Related projects

- [alps.java.api](https://github.com/I2PM/alps.java.api), the reference implementation, with alps-sisi
- [alps.python.api](https://github.com/I2PM/alps.python.api), [alps.typescript.api](https://github.com/I2PM/alps.typescript.api)
  and [alps.net.api](https://github.com/I2PM/alps.net.api) (folder `v2`), the Python, TypeScript and C# counterparts
- [alps.conformance](https://github.com/I2PM/alps.conformance), the shared conformance suite
- [Standard PASS ontology](https://github.com/I2PM/Standard-PASS-Ontology),
  [ALPS_ONT](https://github.com/MatthesElstermann/ALPS_ONT)

## License

MIT, see [LICENSE](https://github.com/I2PM/alps.rust.api/blob/main/LICENSE).
