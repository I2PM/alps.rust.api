# Changelog

## 1.1.1 (unreleased)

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
- Editing that keeps the model consistent, and cascading delete. Saving writes links in both directions, or exactly
  the statements (`Links::AsStated`).
- Tolerant loading: invalid IRIs are repaired and reported (or refused with `IriHandling::Strict`); literals that do
  not match their datatype are kept and reported, with the line the reference names.
- Validation (`doc.validate()`): structure (the SHACL shapes, evaluated by the library), contradictions, link types,
  behavior and interaction checks; switchable, and optionally run on load or before saving.
- Snapshots (`model.snapshot()`): immutable plain copies for fast runtime use.
- SiSi and the model check of the ALPS Visio add-in (`alps_api::sisi`), with CSV, HTML, text and JSON reports.
- Logging through the `log` facade.

Read as the reference (Apache Jena) reads, found with the conformance suite:

- Encodings as Java decodes them: UTF-8, UTF-16 and the single-byte charsets ISO-8859-1 to -16 (those Java has),
  windows-1250 to -1258, KOI8-R, KOI8-U, IBM437, IBM850 and US-ASCII, by Java's names and aliases; bytes Java has no
  character for become U+FFFD. The tables are generated from Java (`tools/CharsetTables.java`).
- XML literals in the form Jena gives them, taken from the source text, so comments and processing instructions are
  kept (the RDF/XML parser drops them); empty XML literals are read.
- IRIs are split into namespace and local name as Jena does (XML 1.1 names), in validation messages and in the
  property names of invalid-literal issues.
- Validation findings that tie in severity, rule and element are ordered by their message.
- Durations: Jena's limits of duration literals; timeouts beyond the range of a Java `long` of seconds are not read.
- Language tags in Jena's case, only the default graph of JSON-LD, Turtle IRIs with characters such as `|` or `{`,
  and the lines of invalid literals where Jena's parsers report them (searched in the text for N-Triples).
