# Changelog

## Unreleased

- New: `RdfFormat::CanonicalTurtle`, a Turtle form that every PASS library writes byte for byte the same (one
  statement per line, sorted, fixed prefixes, blank node names from their content), for git diffs and merges; and
  `doc.content_hash()`, the SHA-256 of that form (the library's own SHA-256, no new dependency). `doc.save_in(path,
  format)` saves to a file in a named format. A document whose blank nodes are not trees, or with a language tag
  Turtle cannot write (such as `en_US` from RDF/XML), has no canonical form: `Error::Unwritable`. `RdfFormat` gains a variant, so a `match` over it needs the new arm.
- Saving in RDF/XML is refused (`Error::Unwritable`, nothing written), as by the reference, if an IRI or a literal
  contains a character XML 1.0 does not allow (U+0000–U+0008, U+000B, U+000C, U+000E–U+001F, U+FFFE, U+FFFF).
- New: the `alps` command line (binary target of the crate): `convert` between all formats including the canonical
  one, and `hash`.
- New: `PassDocument::open(location)` opens a model from where it is stored and `doc.save_back()` writes it back, but
  never over a change by someone else (`Error::ConcurrentChange`); `doc.merge_with_stored()` combines both versions.
  `ModelLocation` stands for the place: files (`FileLocation`), servers, or own kinds of storage by implementing it.
  `PassDocument::open_at` opens a location with load options, `doc.save_as(location)` moves a document.
- New: models on a server, with the cargo feature `http` (off by default; it adds the HTTP client `ureq` with the
  operating system's TLS). `PassDocument::open("https://...")` works with triple stores that speak the SPARQL 1.1 Graph
  Store Protocol (tested with Apache Jena Fuseki and Oxigraph) and with model files at any web address; `HttpLocation`
  takes `Credentials`, such as a `Login`, for servers with a login.
- New: `merge::three_way(&base, &ours, &theirs)`, a three-way merge of PASS models with conflicts
  (`ConflictKind::Value`, `Deleted`, `Invalid`), and the command `alps merge`, usable as git's merge driver (see the
  README).
- New: [Getting started](docs/GETTING_STARTED.md), a tutorial whose program and output a test keeps up to date.
- New: `doc.element_by_id_of::<Subject>(id)` finds an element of a given kind by its ID, without
  `and_then(|e| e.cast::<...>())`.
- New layers and behaviors get a priority number, as the PASS tools write it: layers 1, 2, ... in the order they are
  created in a process model (the highest existing number + 1), behaviors 1. Validation no longer reports
  `layer-priority` and `behavior-priority` for models built with the library. New: `set_priority` on behaviors and
  transitions.

## 1.1.1 (2026-12-16)

The first release of `alps-api`, the Rust counterpart of [alps.java.api](https://github.com/I2PM/alps.java.api) 1.1.1
(the reference). The version follows the reference: on the shared conformance suite,
[alps.conformance](https://github.com/I2PM/alps.conformance), every file of every model and scenario is the same as
the reference's, byte for byte, and so are the statements, load issues, validation and SiSi results of 30 real models.

- Load and save RDF/XML, JSON-LD, Turtle and N-Triples (on the oxigraph parsers oxttl, oxrdfxml and oxjsonld); RDF/XML
  and JSON-LD are told apart by content.
- Typed views for process models, layers, subjects, behaviors, states, transitions, conditions, message
  specifications and message exchanges, with kinds (enums) for their variants; `standard_pass` and `alps` with the
  IRIs of all ontology terms.
- Reading through inference over the bundled Standard PASS 1.1.0 and ALPS 0.9.0 ontologies (class and property
  hierarchies, inverse properties), kept up to date edit by edit.
- `label()` as in all PASS libraries: labels sorted by language tag (Jena's case), per tag the smallest text; the
  first English one (`en`, `en-*`), else the untagged one, else the first. The same in snapshots.
- Editing that keeps the model consistent, and cascading delete. Saving writes links in both directions, or exactly
  the statements (`Links::AsStated`).
- Tolerant loading: invalid IRIs are repaired and reported (or refused with `IriHandling::Strict`); literals that do
  not match their datatype are kept and reported, with the line the reference names.
- Validation (`doc.validate()`): structure (the SHACL shapes, evaluated by the library), contradictions, link types,
  behavior and interaction checks; switchable, and optionally run on load or before saving.
- Snapshots (`model.snapshot()`): immutable plain copies for fast runtime use.
- SiSi and the model check of the ALPS Visio add-in (`alps_api::sisi`), with CSV, HTML, text and JSON reports.
- Logging through the `log` facade.

Read and written as the reference (Apache Jena) reads and writes, found with the conformance suite:

- Encodings as Java decodes them: UTF-8, UTF-16 and all 48 single-byte charsets of Java (US-ASCII, ISO-8859-1 to
  -16 as far as Java has them, windows-874 and -1250 to -1258, TIS-620, KOI8-R, KOI8-U, the IBM code pages 437 to 869
  and 00858, and the Mac charsets), by Java's names and aliases; bytes Java has no character for become U+FFFD. The
  tables are generated from Java (`tools/CharsetTables.java`), the same set as in the other libraries.
- XML literals in the form Jena gives them, taken from the source text, so comments and processing instructions are
  kept (the RDF/XML parser drops them); empty XML literals are read.
- IRIs are split into namespace and local name as Jena does (XML 1.1 names), in validation messages and in the
  property names of invalid-literal issues.
- Validation findings that tie in severity, rule and element are ordered by their message.
- Durations: Jena's limits of duration literals; timeouts beyond the range of a Java `long` of seconds are not read.
- Any language tag is readable, in Jena's case (`EN-us` becomes `en-US`, `a-DE` stays, `EN_us` stays as written);
  JSON-LD leaves out values whose tag is not a well-formed RFC 5646 tag, as the reference's JSON-LD processor does.
- Only the default graph of JSON-LD, Turtle IRIs with characters such as `|` or `{`,
  and the lines of invalid literals where Jena's parsers report them (searched in the text for N-Triples).
- IRIs and strings in N-Triples and Turtle are escaped as Jena escapes them (`\u007C` for `|` in an IRI, `\f` and
  `\uFFFD` in a string, other control characters as they are), so each statement is written as the reference writes
  it.
- RDF/XML that Jena cannot write is refused instead of written unreadable: `doc.serialize` returns a `Result`, and
  saving fails with `Error::Unwritable`, for example for a property `http://example.org/props/9` (no XML name) or
  `urn:x-props:limit-5` (whose namespace `urn:x-props:` is no IRI Jena accepts), or an IRI with a `|`.
