# alps-api (alps.rust.api)

A Rust library to load, inspect, edit and save **subject-oriented process models** in the PASS standard: the
[Standard PASS ontology](https://github.com/I2PM/Standard-PASS-Ontology), extended by the
[Abstract Layered PASS ontology (ALPS_ONT)](https://github.com/MatthesElstermann/ALPS_ONT). It is the Rust counterpart
of [alps.java.api](https://github.com/I2PM/alps.java.api) (the reference),
[alps.python.api](https://github.com/I2PM/alps.python.api),
[alps.typescript.api](https://github.com/I2PM/alps.typescript.api) and alps.net.api, and reads models exactly as they
do. It is built on the [oxigraph](https://github.com/oxigraph/oxigraph) parsers (oxttl, oxrdfxml, oxjsonld).

> **Status: in development (0.1.0-dev), not released. Phase 1 of 3.** Loading, IRI repair, the literal check, load
> issues, inference, the typed views, editing and saving work, and give exactly the results of the reference on the
> shared conformance suite and on 30 real models. Validation, snapshots, SiSi and the model check are not ported yet.
> The API may still change.

## Quick start

```rust,no_run
use alps_api::{LayerKind, Links, PassDocument, RdfFormat, StateKind, SubjectKind};

fn main() -> alps_api::Result<()> {
    let doc = PassDocument::load("order-process.owl")?; // RDF/XML, JSON-LD, Turtle, N-Triples

    for model in doc.process_models() {
        for subject in model.subjects() {
            println!("{:?} {:?} {}", subject.label(), subject.kind(), subject.is_start_subject());
            for state in subject.base_behavior().map(|b| b.states()).unwrap_or_default() {
                for t in state.outgoing_transitions() {
                    println!(
                        "  {:?} {:?} -> {:?} {:?} {:?}",
                        state.label(),
                        t.kind(),
                        t.target().and_then(|s| s.label()),
                        t.message_type().and_then(|m| m.label()),
                        t.partner().and_then(|p| p.label())
                    );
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
        "http://www.imi.kit.edu/abstract-pass-ont#hasSimpleSimDurationMeanValue",
        Some("PT10M"),
        Some("http://www.w3.org/2001/XMLSchema#dayTimeDuration"),
    );

    doc.save("out.owl")?; // links in both directions
    println!("{}", doc.serialize(RdfFormat::Turtle, Links::AsStated)); // exactly the statements
    Ok(())
}
```

Names follow Rust conventions (`subject.base_behavior()`, `state.outgoing_transitions()`, `state.set_end_state(true)`,
`StateKind::ChoiceSegmentPath`), but the concepts, kinds and messages are those of the other libraries; where they
write a kind as a constant (`FULLY_SPECIFIED`, `IRI_REPAIRED`), `kind.constant_name()` (and `Display`) gives the same
text, and `"FULLY_SPECIFIED".parse::<SubjectKind>()` reads it.

## Design

- A `PassDocument` is a cheap handle (an `Arc` around the document and a lock); clone it freely. Documents are `Send`
  and `Sync`: every operation locks the document for its duration and never calls user code while it holds the lock.
- Element views are cheap handles too: the document and the element's IRI. `PassElement` is any element; the typed
  views (`ProcessModel`, `ModelLayer`, `Subject`, `SubjectBehavior`, `State`, `Transition`, `TransitionCondition`,
  `MessageSpecification`, `MessageExchange`) dereference to it, and `ProcessModel` and `ModelLayer` to
  `InteractionContainer` first. `element.cast::<Subject>()` and `doc.elements_of::<State>()` ask for a kind.
- Every view reads the document, so changes are visible at once through all handles. Lists are sorted by IRI.
- One error type, `alps_api::Error`, and `alps_api::Result`. Bad input files never panic: they give load issues or
  `Error::Unreadable`, exactly where the reference does.

## Features

- Load RDF/XML, JSON-LD, Turtle and N-Triples; RDF/XML and JSON-LD are told apart by content. Save in any of them.
- Typed views for process models, layers, subjects, behaviors, states, transitions, conditions, message
  specifications and message exchanges, with kinds (enums) instead of a type per ontology class.
- Reading through inference over the Standard PASS 1.1.0 and ALPS 0.9.0 ontologies (class and property
  hierarchies, inverse properties), so links read from both ends. The hierarchies are closed in advance, so every
  conclusion follows from one statement: editing adds the conclusions of a new statement and withdraws those of a
  removed one that nothing else supports, instead of recomputing (creating and deleting 1,000 states takes well under
  a second).
- Editing that keeps the model consistent and writes what the PASS tools write; cascading delete.
- Tolerant loading: invalid IRIs are repaired the same way as in the other libraries and reported, or refused with
  `IriHandling::Strict`; values that do not match their datatype are kept and reported (`doc.load_issues()`).
- Read as the reference (Apache Jena) reads: the encodings Java decodes, language tags in Jena's case (`de-DE`), XML
  literals in exclusive canonical form, only the default graph of JSON-LD, Turtle IRIs with characters such as `|` or
  `{`, and the line numbers of invalid literals from where Jena's parser reports them.
- `standard_pass` and `alps`: the IRIs of all ontology terms, named as in the other libraries
  (`standard_pass::hasModelComponentID`).
- What the library needs from the ontologies is generated into the code (`tools/generate.mjs`), so nothing is parsed
  at startup.
- Logging through the [`log`](https://docs.rs/log) facade: loading with issues gives a warning.

## Same results as the other libraries

`tests/conformance.rs` checks the library against the shared conformance suite,
[alps.conformance](https://github.com/I2PM/alps.conformance) (found next to this repository or through
`ALPS_CONFORMANCE`): for each of its 28 models its load issues and how it reads (`load-issues.txt`, `reading.txt`),
and the statements every editing scenario saves. Every file is compared byte for byte; the files of later phases
(validation, snapshots, SiSi, model check) are added to `tests/common/mod.rs` as they are ported.
`tests/real_models.rs` does the same for folders of real models (see the comment in the file); on 2026-12-16 all 30
real models read the same as in Java.

Known differences from the reference:

- Comments inside XML literals (`rdf:parseType="Literal"`) are lost: the RDF/XML parser drops them, Jena keeps them.
- Encodings other than UTF-8, UTF-16, ISO-8859-1, US-ASCII and windows-1252 in an XML declaration are read as UTF-8.
- When several invalid literals have the same value and line, their order can differ (Jena's order is that of its
  hash tables).

## Development

The toolchain needs nothing but Rust (edition 2024, Rust 1.85 or later).

```sh
cargo build
cargo test                       # unit tests, the API, the conformance suite
cargo test --release --lib       # also checks that editing 1,000 states takes well under a second
ALPS_COMPARE="<models>=<expected>;..." cargo test --test real_models   # real models, see tests/real_models.rs
cargo clippy --all-targets && cargo fmt --check
node tools/generate.mjs          # after replacing an ontology or the shapes in resources/
```

`.cargo/config.toml` selects getrandom's legacy Windows backend for the `x86_64-pc-windows-gnu` target, because a
self-contained GNU toolchain cannot build the default one (it has no assembler for dlltool); it changes nothing for
crates that depend on this one.

## Related projects

- [alps.java.api](https://github.com/I2PM/alps.java.api), the reference implementation, with alps-sisi
- [alps.python.api](https://github.com/I2PM/alps.python.api), [alps.typescript.api](https://github.com/I2PM/alps.typescript.api)
  and alps.net.api, the Python, TypeScript and C# counterparts
- [alps.conformance](https://github.com/I2PM/alps.conformance), the shared conformance suite
- [Standard PASS ontology](https://github.com/I2PM/Standard-PASS-Ontology),
  [ALPS_ONT](https://github.com/MatthesElstermann/ALPS_ONT)

## License

MIT, see [LICENSE](LICENSE).
