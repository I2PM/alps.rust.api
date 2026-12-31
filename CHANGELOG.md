# Changelog

## Unreleased

Added:

- Experimental: `alps_api::verification` checks whether a model keeps the rules of the abstract models (specifications)
  it implements, with a report as text or JSON; `alps verify` does so on the command line. It is ported from
  alps-verification (Java, 0.1.0-SNAPSHOT) and gives the same results on all shared cases of alps.conformance. Rules,
  texts and the API can still change.
- The ALPS ontology has the property `additionalGuardsAllowed` (true or false, default true) for states, behaviors and
  subjects: with false, a specification forbids an implementing model to add guards that can interrupt them. The
  constant is `alps::additionalGuardsAllowed`.
- The bundled ALPS ontology is version 0.9.1 (so far 0.9.0): `implements` also for messages, POL states and POL
  transitions; deadline timer transitions and time values determined at runtime; `hasInactiveGuardTriggerHandling` for guards of
  individual states. The new terms are constants; there are no typed accessors for them yet.
- Validation rule `ignored-number`: a warning when a priority number, a maximum number of instances or a bound of a multi
  send or receive has a value that is not read as a number (such as `1.0` or `many`), so that it does not get lost
  unnoticed. `*` for an unlimited maximum or upper bound is fine.

Changed:

- The descriptions of the trigger transitions in the ALPS ontology no longer say that the origin must come before the
  target; that is the meaning of the precedence transitions, which are no longer called weaker than a trigger.
- The rules for reading models with mistakes are written down (FORMAT.md of alps.conformance, "Faulty elements") and hold in
  all PASS libraries now. This library already followed them:
  - An element with two unrelated types is read as the one that contains the other: process model, layer, subject, behavior,
    state, transition, condition, message exchange, message, in this order.
  - Of several values of a property only literals count, and the smallest text wins.
  - A number is an optional sign and the digits 0-9, within 32 bits.

Fixed:

- A behavior that is listed both in an extension and in the subject it extends (as the Visio add-in writes it, for tools
  that only know standard PASS) belongs to the extension. So far `behavior.subject()` gave whichever subject came first by
  IRI. The extended subject still lists the behavior; validation, `matching_sends`/`matching_receives` and `set_message`
  accept both subjects.
- SiSi notes guard behaviors that belong to a subject directly, as in standard PASS without layers, and warns that the
  calculated times are debatable then, as it does for guard extensions.
- SiSi no longer reports a message as never sent or received in the SBD if an extension sorted after its subject, or a
  guard, a macro or a further behavior of the subject itself sends or receives it.

## 1.2.0 (2026-12-27)

Several people can work on one model now: models are opened from files or servers and saved back without overwriting
the changes of others, merged, and kept in git. Released together with the libraries for Java, Python, TypeScript and
.NET, which give the same results. Without the new cargo feature `http`, the dependencies are those of 1.1.1.

New:

- `PassDocument::open(location)` opens a model from where it is stored and `doc.save_back()` writes it back, but never
  over a change by someone else (`Error::ConcurrentChange`); `doc.merge_with_stored()` combines both versions,
  `doc.save_as(location)` moves the document. `PassDocument::open_at` opens a location with load options;
  `doc.location()` and `doc.has_unsaved_changes()` tell where the document is stored and whether it has changed.
  `ModelLocation` stands for the place: files (`FileLocation`), servers, or own kinds of storage by implementing it.
- Models on a server, with the cargo feature `http` (off by default; it adds the HTTP client `ureq` with the operating
  system's TLS): `PassDocument::open("https://...")` works with triple stores that speak the SPARQL 1.1 Graph Store
  Protocol (tested with Apache Jena Fuseki and Oxigraph) and with model files at any web address. `HttpLocation` takes
  `Credentials`, such as a `Login`, for servers with a login.
- `merge::three_way(&base, &ours, &theirs)`, a three-way merge of PASS models that reports conflicts
  (`ConflictKind::Value`, `Deleted`, `Invalid`).
- `RdfFormat::CanonicalTurtle`, a Turtle form that every PASS library writes byte for byte the same (one statement per
  line, sorted, fixed prefixes, blank node names from their content), for git; and `doc.content_hash()`, the SHA-256 of
  that form. A document whose blank nodes are not trees, or with a language tag Turtle cannot write (such as `en_US`
  from RDF/XML), has no such form: `Error::Unwritable`. `doc.save_in(path, format)` saves to a file in a named format.
- The command line `alps`, a program of the crate: `convert` between all formats, `hash`, and `merge`, which works as
  git's merge driver (see the README).
- `doc.element_by_id_of::<Subject>(id)` finds an element of a given kind by its ID.
- `set_priority` on behaviors and transitions.
- Three tutorials: [Getting started](https://github.com/I2PM/alps.rust.api/blob/main/docs/GETTING_STARTED.md),
  [Working together](https://github.com/I2PM/alps.rust.api/blob/main/docs/WORKING_TOGETHER.md) and
  [Checking and simulating](https://github.com/I2PM/alps.rust.api/blob/main/docs/CHECK_AND_SIMULATE.md).
  Tests keep their code and output up to date.

Changed:

- New layers and behaviors get a priority number, as the PASS tools write it: layers 1, 2, ... in the order they are
  created in a process model (the highest existing number + 1), behaviors 1. Validation no longer reports
  `layer-priority` and `behavior-priority` for models built with the library.
- **Breaking:** the enum `RdfFormat` has the new variant `CanonicalTurtle` and is `#[non_exhaustive]`: later versions
  may add formats. If you `match` over it, add an arm `_ => ...`.
- **Breaking:** the enums `Check` and `ViewType` are `#[non_exhaustive]` too, so that later groups of checks and views
  break nothing. If you `match` over one of them, add an arm `_ => ...`.

Fixed:

- Saving in RDF/XML is refused (`Error::Unwritable`, nothing written), as by the reference, if an IRI or a literal
  contains a character XML 1.0 does not allow (U+0000–U+0008, U+000B, U+000C, U+000E–U+001F, U+FFFE, U+FFFF). The file
  used to be written, but no XML reader accepts it.

Security (see [SECURITY.md](https://github.com/I2PM/alps.rust.api/blob/main/SECURITY.md); the same in all PASS libraries):

- JSON-LD that refers to an external context is refused, because loading it contacts an address the document chooses.
  This library never loaded one; the error now says so, and names the address.
- Limits for files made to do harm: how much XML entities may add, how deep a document may be nested, and how many path
  steps SiSi calculates (`SiSiSettings::max_path_steps`, `with_max_path_steps`). References to external or undefined XML
  entities make a document unreadable.
- Fix: a small RDF/XML file whose entities contain each other could use up the memory, and deeply nested JSON-LD the
  stack, which ended the whole program.
- Fix: RDF/XML that is cut off after a complete element, or has more than one root element, was read as if it were
  complete. It is unreadable now.
- Fix: loading was very slow, or used very much memory, for files with many invalid values, or with thousands of
  subclasses or sub-properties in a row.
- Fix: SiSi ran out of stack, which ended the whole program, for subjects that extend each other in a circle.
- Fix: RDF/XML saved from a document with properties in more than 128 namespaces could not be loaded again.
- SiSi's CSV files: texts that a spreadsheet would run as a formula start with an apostrophe.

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
