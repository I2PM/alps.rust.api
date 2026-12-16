// Generates src/generated/{vocabulary,schema,shapes}.rs from the bundled ontologies (resources/*.owl) and the SHACL
// shapes (resources/pass-shapes.ttl). A port of alps.net.api v2's tools/generate.mjs that writes Rust.
// Run after replacing an ontology file:  node tools/generate.mjs
//
// vocabulary.rs: the IRIs of all ontology terms as constants of the modules standard_pass and alps, named like their
// local names (as in alps.java.api, alps.python.api, alps.typescript.api and alps.net.api). schema.rs: what the
// library needs from the ontologies at run time (class and property hierarchies, inverses, disjoint classes, ranges,
// defined classes and object properties, the subjects the ontologies describe), so that no ontology is parsed at run
// time. shapes.rs: the SHACL shapes as a Turtle string.
//
// The ontologies are read with the RDF/XML parser alps.typescript.api uses (rdfxml-streaming-parser), so the
// generated names, comments and tables are exactly those of the TypeScript and .NET libraries. This project has no npm
// dependencies of its own: the parser is taken from this folder's node_modules if there is one, else from
// ALPS_NODE_MODULES, else from ../alps.typescript.api/node_modules (next to this repository).
// The generated files are checked in, so building the library needs no Node.js.

import { readFileSync, writeFileSync, mkdirSync, existsSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";
import { join } from "node:path";

const ROOT = new URL("..", import.meta.url);
const RDF = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const RDFS = "http://www.w3.org/2000/01/rdf-schema#";
const OWL = "http://www.w3.org/2002/07/owl#";
const OUT = "src/generated/";

async function loadParser() {
  const candidates = [
    join(fileURLToPath(ROOT), "node_modules"),
    process.env.ALPS_NODE_MODULES,
    join(fileURLToPath(ROOT), "..", "alps.typescript.api", "node_modules"),
  ].filter(Boolean);
  for (const dir of candidates) {
    if (!existsSync(join(dir, "rdfxml-streaming-parser"))) continue;
    const require = createRequire(pathToFileURL(join(dir, "_")).href);
    return (await import(pathToFileURL(require.resolve("rdfxml-streaming-parser")).href)).RdfXmlParser;
  }
  throw new Error("rdfxml-streaming-parser not found; set ALPS_NODE_MODULES to a node_modules folder that has it");
}

const RdfXmlParser = await loadParser();

const SPECS = [
  { name: "standard_pass", file: "standard_PASS_ont_v_1.1.0.owl", ns: "http://www.i2pm.net/standard-pass-ont#",
    ontology: "http://www.i2pm.net/standard-pass-ont", title: "Standard PASS ontology" },
  { name: "alps", file: "ALPS_ont_v_0.9.0.owl", ns: "http://www.imi.kit.edu/abstract-pass-ont#",
    ontology: "http://www.imi.kit.edu/abstract-pass-ont", title: "Abstract Layered PASS (ALPS) ontology" },
];

const SECTIONS = [
  ["Classes", OWL + "Class"],
  ["Object properties", OWL + "ObjectProperty"],
  ["Datatype properties", OWL + "DatatypeProperty"],
  ["Annotation properties", OWL + "AnnotationProperty"],
  ["Named individuals", OWL + "NamedIndividual"],
];

// Rust keywords (strict and reserved); a constant with such a name is written as a raw identifier
const KEYWORDS = new Set(("as break const continue crate else enum extern false fn for if impl in let loop match mod "
  + "move mut pub ref return self Self static struct super trait true type unsafe use where while async await dyn "
  + "abstract become box do final macro override priv typeof unsized virtual yield try gen").split(" "));
// keywords that cannot be raw identifiers
const NOT_RAW = new Set(["crate", "self", "Self", "super"]);

async function parse(file, base) {
  const quads = [];
  const parser = new RdfXmlParser({ baseIRI: base });
  await new Promise((resolve, reject) => {
    parser.on("data", (q) => quads.push(q));
    parser.on("error", reject);
    parser.on("end", resolve);
    parser.write(readFileSync(new URL(`resources/${file}`, ROOT), "utf8"));
    parser.end();
  });
  return quads;
}

function comment(quads, iri) {
  let best;
  for (const q of quads) {
    if (q.subject.value !== iri || q.predicate.value !== RDFS + "comment" || q.object.termType !== "Literal") continue;
    if (!q.object.language || q.object.language.startsWith("en")) { best = q.object.value; break; }
    best ??= q.object.value;
  }
  if (best === undefined) return "";
  let text = best.trim().split(/\s+/).join(" ");
  const dot = text.indexOf(". ");
  if (dot > 0) text = text.slice(0, dot + 1);
  if (text.length > 200) text = text.slice(0, 197) + "...";
  return markdown(text);
}

/** Text that rustdoc shows as written (no HTML, links or emphasis). */
function markdown(text) {
  return text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;")
    .replace(/[\\`*_[\]#|~]/g, (c) => "\\" + c)
    .replace(/https?:\/\/[^\s]+/g, (url) => "<" + url.replaceAll("\\", "") + ">");
}

/** A Rust string literal (with escapes, ASCII only). */
function rs(text) {
  let out = '"';
  for (const c of text) {
    const code = c.codePointAt(0);
    if (c === '"') out += '\\"';
    else if (c === "\\") out += "\\\\";
    else if (c === "\n") out += "\\n";
    else if (c === "\r") out += "\\r";
    else if (c === "\t") out += "\\t";
    else if (code < 0x20 || code > 0x7e) out += "\\u{" + code.toString(16).toUpperCase() + "}";
    else out += c;
  }
  return out + '"';
}

const all = [];
let vocab = `// The IRIs of all terms of the bundled ontologies, as plain strings. Each constant is named like the local name
// of its IRI, also where the ontology spells it unusually, so a constant always matches the term in model files.
//
// GENERATED by tools/generate.mjs - do not edit by hand.
`;
for (const spec of SPECS) {
  const quads = await parse(spec.file, spec.ontology);
  all.push(...quads);
  vocab += `\n/// IRIs of the ${spec.title} (${spec.file}), named like their local names.\n`;
  vocab += `#[allow(non_upper_case_globals)]\npub mod ${spec.name} {\n`;
  vocab += `    /// Namespace IRI.\n    pub const NS: &str = ${rs(spec.ns)};\n`;
  const used = new Set(["NS"]);
  for (const [section, type] of SECTIONS) {
    const terms = [...new Set(quads.filter((q) => q.predicate.value === RDF + "type" && q.object.value === type
        && q.subject.termType === "NamedNode" && q.subject.value.startsWith(spec.ns)).map((q) => q.subject.value))]
      .map((iri) => iri.slice(spec.ns.length))
      .sort((a, b) => a.toLowerCase().localeCompare(b.toLowerCase(), "en"));
    if (!terms.length) continue;
    vocab += `\n    // ---------------------------------------------------------------- ${section}\n`;
    for (const local of terms) {
      let ident = local.replace(/[^A-Za-z0-9_]/g, "_");
      if (/^[0-9]/.test(ident)) ident = "_" + ident;
      if (NOT_RAW.has(ident)) ident += "_";
      while (used.has(ident)) ident += "_";
      used.add(ident);
      const doc = comment(quads, spec.ns + local);
      const name = KEYWORDS.has(ident) ? "r#" + ident : ident;
      vocab += `\n    /// ${doc || "`" + local + "`"}\n`;
      vocab += `    pub const ${name}: &str = ${rs(spec.ns + local)};\n`;
    }
  }
  vocab += "}\n";
}

// ---------------------------------------------------------------- schema
const uri = (t) => t.termType === "NamedNode";
const pairs = (p) => all.filter((q) => q.predicate.value === p && uri(q.subject) && uri(q.object))
  .map((q) => [q.subject.value, q.object.value]);
const uniqueSorted = (list) => [...new Map(list.map((x) => [JSON.stringify(x), x])).values()]
  .sort((a, b) => JSON.stringify(a) < JSON.stringify(b) ? -1 : 1);
const typed = (type) => [...new Set(all.filter((q) => q.predicate.value === RDF + "type" && q.object.value === type
  && uri(q.subject)).map((q) => q.subject.value))].sort();

const schema = {
  SUB_CLASS_OF: uniqueSorted(pairs(RDFS + "subClassOf")),
  SUB_PROPERTY_OF: uniqueSorted(pairs(RDFS + "subPropertyOf")),
  INVERSE_OF: uniqueSorted(pairs(OWL + "inverseOf")),
  DISJOINT_WITH: uniqueSorted(pairs(OWL + "disjointWith")),
  RANGE: uniqueSorted(pairs(RDFS + "range")),
  CLASSES: typed(OWL + "Class"),
  OBJECT_PROPERTIES: typed(OWL + "ObjectProperty"),
  DESCRIBED: [...new Set(all.filter((q) => uri(q.subject)).map((q) => q.subject.value))].sort(),
};
const DOCS = {
  SUB_CLASS_OF: "Direct rdfs:subClassOf statements between named classes (sub, super).",
  SUB_PROPERTY_OF: "Direct rdfs:subPropertyOf statements (sub, super).",
  INVERSE_OF: "owl:inverseOf statements as stated (property, inverse).",
  DISJOINT_WITH: "owl:disjointWith statements as stated.",
  RANGE: "rdfs:range statements with a named class or datatype (property, range).",
  CLASSES: "All named owl:Class resources.",
  OBJECT_PROPERTIES: "All named owl:ObjectProperty resources.",
  DESCRIBED: "Every named resource the ontologies make a statement about.",
};
let schemaRs = `// What the library needs from the bundled Standard PASS 1.1.0 and ALPS 0.9.0 ontologies at run time.
//
// GENERATED by tools/generate.mjs - do not edit by hand.

// Not every table is used by every part of the library yet.
#![allow(dead_code)]

/// The IRIs of the bundled ontologies (owl:imports of a new document).
pub(crate) static ONTOLOGY_IRIS: &[&str] = &[${SPECS.map((s) => rs(s.ontology)).join(", ")}];
`;
for (const [key, list] of Object.entries(schema)) {
  schemaRs += `\n/// ${DOCS[key]}\n`;
  if (Array.isArray(list[0])) {
    schemaRs += `pub(crate) static ${key}: &[(&str, &str)] = &[\n`;
    for (const [a, b] of list) schemaRs += `    (${rs(a)}, ${rs(b)}),\n`;
  } else {
    schemaRs += `pub(crate) static ${key}: &[&str] = &[\n`;
    for (const a of list) schemaRs += `    ${rs(a)},\n`;
  }
  schemaRs += "];\n";
}

const shapes = readFileSync(new URL("resources/pass-shapes.ttl", ROOT), "utf8");
const shapesRs = `// The SHACL shapes of the STRUCTURE checks (resources/pass-shapes.ttl), for the validation.
//
// GENERATED by tools/generate.mjs - do not edit by hand.

// Used by the validation, a later part of the library.
#![allow(dead_code)]

/// The shapes as Turtle.
pub(crate) const TURTLE: &str = ${rs(shapes)};
`;

mkdirSync(new URL(OUT, ROOT), { recursive: true });
writeFileSync(new URL(OUT + "vocabulary.rs", ROOT), vocab);
writeFileSync(new URL(OUT + "schema.rs", ROOT), schemaRs);
writeFileSync(new URL(OUT + "shapes.rs", ROOT), shapesRs);
console.log(`schema: ${Object.keys(schema).map((k) => `${k} ${schema[k].length}`).join(", ")}`);
