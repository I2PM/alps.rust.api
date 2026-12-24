//! Opening a model from a location and saving it back (alps.conformance design/remote-storage.md, section 4); a port of
//! alps.java.api's ModelLocationTest, and what is particular to Rust: documents shared between threads.

use std::io::ErrorKind;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use alps_api::*;

/// A fresh folder with `model.ttl`, removed at the end of the test.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("alps-location-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp folder");
        let folder = Folder(dir);
        let doc = PassDocument::create("http://example.org/m");
        let layer = doc.create_process_model("M").unwrap().create_layer("L", LayerKind::Standard).unwrap();
        layer.create_subject("Customer", SubjectKind::FullySpecified).unwrap().set_label(Some("Customer"), "en");
        doc.save_as(FileLocation::new(folder.model())).expect("saved");
        folder
    }

    fn model(&self) -> PathBuf {
        self.join("model.ttl")
    }

    fn open(&self) -> PassDocument {
        PassDocument::open(text(&self.model())).expect("opened")
    }
}

impl Deref for Folder {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 path")
}

fn customer(doc: &PassDocument) -> Subject {
    doc.element_by_id_of("Customer").expect("Customer")
}

fn label(doc: &PassDocument, language: &str) -> Option<String> {
    customer(doc).labels().into_iter().find(|(l, _)| l == language).map(|(_, text)| text)
}

fn assert_concurrent_change(result: Result<()>) {
    assert!(matches!(result, Err(Error::ConcurrentChange { .. })), "{result:?}");
}

fn assert_not_found<T>(result: Result<T>) {
    assert!(matches!(result, Err(Error::Io(e)) if e.kind() == ErrorKind::NotFound));
}

#[test]
fn opens_edits_and_saves_back() -> Result<()> {
    let dir = Folder::new("edits");
    let file = dir.model();
    let doc = dir.open();
    assert_eq!(doc.location().expect("a location").name(), text(&file));
    assert!(!doc.has_unsaved_changes());
    customer(&doc).set_label(Some("Client"), "en");
    assert!(doc.has_unsaved_changes());
    doc.save_back()?;
    assert!(!doc.has_unsaved_changes());
    customer(&doc).set_label(Some("Kunde"), "de");
    doc.save_back()?; // a second save knows its own first one
    let path = text(&file).replace('\\', "/").replace(' ', "%20");
    let again = PassDocument::open(&format!("file:///{}", path.trim_start_matches('/')))?;
    assert_eq!(customer(&again).label(), "Client");
    assert_eq!(label(&again, "de").as_deref(), Some("Kunde"));
    let stored = std::fs::read_to_string(&file)?;
    assert!(stored.starts_with("@prefix : <http://example.org/m#> ."), ".ttl is canonical Turtle");
    Ok(())
}

#[test]
fn saving_without_changes_leaves_the_file_alone() -> Result<()> {
    let dir = Folder::new("unchanged");
    let file = dir.model();
    // written by another tool: not the text this library would write
    let foreign = format!("# a comment\n{}", std::fs::read_to_string(&file)?);
    std::fs::write(&file, &foreign)?;
    let doc = dir.open();
    doc.validate();
    doc.save_back()?;
    assert_eq!(std::fs::read_to_string(&file)?, foreign);
    // not even a change by someone else is a problem then
    let more = format!("{foreign}# more\n");
    std::fs::write(&file, &more)?;
    doc.save_back()?;
    assert_eq!(std::fs::read_to_string(&file)?, more);
    Ok(())
}

#[test]
fn a_statement_replaced_directly_is_saved() -> Result<()> {
    let dir = Folder::new("direct");
    let doc = dir.open();
    let count = doc.len();
    let old =
        doc.raw_graph().triples().into_iter().find(|t| t.object.value() == "Customer" && t.object.language() == "en");
    let old = old.expect("the label");
    assert!(doc.remove_statement(&old.subject, &old.predicate, &old.object));
    assert!(doc.add_statement(&old.subject, &old.predicate, &RdfTerm::lang_literal("Client", "en")));
    assert_eq!(doc.len(), count, "as many statements as before");
    assert!(doc.has_unsaved_changes());
    doc.save_back()?;
    assert_eq!(customer(&dir.open()).label(), "Client");
    Ok(())
}

#[test]
fn never_overwrites_the_changes_of_others() -> Result<()> {
    let dir = Folder::new("others");
    let file = dir.model();
    let (mine, other) = (dir.open(), dir.open());
    customer(&other).set_label(Some("Kunde"), "de");
    other.save_back()?;
    let stored = std::fs::read_to_string(&file)?;

    customer(&mine).set_label(Some("Client"), "en");
    assert_concurrent_change(mine.save_back());
    assert_eq!(std::fs::read_to_string(&file)?, stored, "nothing written");
    assert!(mine.has_unsaved_changes());

    // merge both, and save the result
    let r = mine.merge_with_stored()?;
    assert!(r.is_clean(), "{:?}", r.conflicts());
    assert_eq!(customer(&PassDocument::load(&file)?).label(), "Customer", "merging does not save");
    assert!(r.merged().has_unsaved_changes());
    r.merged().save_back()?;
    let again = dir.open();
    assert_eq!(label(&again, "en").as_deref(), Some("Client"));
    assert_eq!(label(&again, "de").as_deref(), Some("Kunde"));
    assert_concurrent_change(mine.save_back()); // mine itself still has the old base
    Ok(())
}

#[test]
fn the_base_of_a_merge_is_the_last_saved_state() -> Result<()> {
    let dir = Folder::new("base");
    let mine = dir.open();
    customer(&mine).set_label(Some("Client"), "en");
    mine.save_back()?;
    let other = dir.open();
    customer(&other).set_label(Some("Buyer"), "en");
    other.save_back()?;
    customer(&mine).set_label(Some("Kunde"), "de");
    let r = mine.merge_with_stored()?;
    assert!(r.is_clean(), "{:?}", r.conflicts());
    // mine changed the English label before its last save
    assert_eq!(label(r.merged(), "en").as_deref(), Some("Buyer"));
    Ok(())
}

#[test]
fn colliding_changes_are_reported() -> Result<()> {
    let dir = Folder::new("collide");
    let (mine, other) = (dir.open(), dir.open());
    customer(&other).set_label(Some("Buyer"), "en");
    other.save_back()?;
    customer(&mine).set_label(Some("Client"), "en");
    let r = mine.merge_with_stored()?;
    assert_eq!(r.conflicts().len(), 1, "{:?}", r.conflicts());
    let conflict = r.conflicts()[0].text();
    assert!(conflict.ends_with("| ours: \"Client\"@en | theirs: \"Buyer\"@en"), "{conflict}");
    // or overwrite on purpose
    mine.save_as(mine.location().expect("a location"))?;
    assert_eq!(customer(&PassDocument::load(dir.model())?).label(), "Client");
    Ok(())
}

#[test]
fn a_deleted_model_is_a_change_too() -> Result<()> {
    let dir = Folder::new("deleted");
    let file = dir.model();
    let doc = dir.open();
    customer(&doc).set_label(Some("Client"), "en");
    std::fs::remove_file(&file)?;
    assert_concurrent_change(doc.save_back());
    assert_not_found(doc.merge_with_stored());
    assert!(!file.exists());
    doc.save_as(doc.location().expect("a location"))?;
    assert!(file.exists());
    assert_not_found(PassDocument::open(text(&dir.join("missing.ttl"))));
    Ok(())
}

#[test]
fn save_as_moves_the_document() -> Result<()> {
    let dir = Folder::new("moves");
    let file = dir.model();
    let doc = dir.open();
    let owl = dir.join("model.owl");
    doc.save_as(FileLocation::new(&owl))?;
    assert_eq!(doc.location().expect("a location").name(), text(&owl));
    let before = std::fs::read_to_string(&file)?;
    customer(&doc).set_label(Some("Client"), "en");
    doc.save_back()?;
    assert_eq!(std::fs::read_to_string(&file)?, before);
    assert!(std::fs::read_to_string(&owl)?.contains("Client"));
    // a named format wins over the extension, also for files without one
    let plain = FileLocation::new(dir.join("model")).with_format(RdfFormat::NTriples);
    doc.save_as(plain.clone())?;
    let again = PassDocument::open_at(plain.clone(), &LoadOptions::default())?;
    assert_eq!(again.content_hash()?, doc.content_hash()?);
    let misnamed = FileLocation::new(dir.join("turtle.owl")).with_format(RdfFormat::Turtle);
    doc.save_as(misnamed.clone())?;
    let again = PassDocument::open_at(misnamed, &LoadOptions::default())?;
    assert_eq!(again.content_hash()?, doc.content_hash()?);
    // only RDF/XML and JSON-LD are told apart by content
    let json = FileLocation::new(dir.join("json"));
    doc.save_as(json.clone().with_format(RdfFormat::JsonLd))?;
    assert_eq!(json.clone().with_format(RdfFormat::RdfXml).read()?.format, RdfFormat::JsonLd);
    doc.save_as(plain.clone())?;
    assert!(matches!(doc.save_as(FileLocation::new(dir.join("other"))), Err(Error::InvalidArgument(_))));
    assert_eq!(doc.location().expect("a location").name(), text(plain.path()), "a failed save_as changes nothing");
    Ok(())
}

#[test]
fn documents_without_location() -> Result<()> {
    let dir = Folder::new("without");
    for doc in [PassDocument::create("http://example.org/m"), PassDocument::load(dir.model())?] {
        assert!(doc.location().is_none());
        assert!(doc.has_unsaved_changes());
        assert!(matches!(doc.save_back(), Err(Error::InvalidOperation(_))));
        assert!(matches!(doc.merge_with_stored(), Err(Error::InvalidOperation(_))));
    }
    let opened = dir.open();
    customer(&opened).set_label(Some("Client"), "en");
    opened.save(dir.join("copy.ttl"))?;
    assert!(opened.has_unsaved_changes(), "save(path) writes a copy; the document stays where it was");
    // models on a server need the feature "http"
    assert_eq!(location_of("https://example.org/model").is_ok(), cfg!(feature = "http"));
    Ok(())
}

#[test]
fn validation_can_refuse_saving() -> Result<()> {
    let dir = Folder::new("validation");
    let file = dir.model();
    let doc = dir.open();
    doc.set_validation_options(ValidationOptions::defaults().with_reject_save_with_errors(true));
    let before = std::fs::read_to_string(&file)?;
    let send = customer(&doc).create_base_behavior("SBD")?.create_state("Send", StateKind::Send)?;
    send.set_end_state(true)?; // a send state must not be an end state
    assert!(matches!(doc.save_back(), Err(Error::ValidationFailed { .. })));
    assert_eq!(std::fs::read_to_string(&file)?, before);
    assert!(doc.has_unsaved_changes());
    Ok(())
}

#[test]
fn strict_handling_is_kept_for_merges() -> Result<()> {
    // loaded strictly, then given a location: a merge refuses invalid IRIs of the stored model as well
    let dir = Folder::new("kept");
    let doc = PassDocument::load_with(dir.model(), &LoadOptions::new().iri_handling(IriHandling::Strict))?;
    let owl = dir.join("model.owl");
    doc.save_as(FileLocation::new(&owl))?;
    let valid = std::fs::read_to_string(&owl)?;
    let invalid = valid.replace("#Customer\"", "#My Customer\"");
    assert_ne!(invalid, valid);
    std::fs::write(&owl, invalid)?;
    assert!(matches!(doc.merge_with_stored(), Err(Error::InvalidIris { .. })));
    PassDocument::open(text(&owl))?; // repaired by default
    Ok(())
}

#[test]
fn a_relative_path_stays_the_same_file() -> Result<()> {
    // the other tests of this file use absolute paths only, so they do not notice the change of the directory
    let dir = Folder::new("relative");
    let before = std::env::current_dir()?;
    std::env::set_current_dir(&*dir)?;
    let doc = PassDocument::open("model.ttl");
    std::env::set_current_dir(before)?;
    let doc = doc?;
    assert_eq!(doc.location().expect("a location").name(), "model.ttl");
    customer(&doc).set_label(Some("Client"), "en");
    doc.save_back()?;
    assert_eq!(customer(&dir.open()).label(), "Client");
    Ok(())
}

/// A storage that gives no revision, once told so.
struct Careless(FileLocation, AtomicBool);

impl ModelLocation for Careless {
    fn name(&self) -> String {
        "careless".to_string()
    }

    fn format(&self) -> Result<RdfFormat> {
        self.0.format()
    }

    fn read(&self) -> Result<StoredModel> {
        let mut stored = self.0.read()?;
        if self.1.load(Ordering::Relaxed) {
            stored.revision.clear();
        }
        Ok(stored)
    }

    fn write(&self, content: &[u8], expected_revision: Option<&str>) -> Result<String> {
        let revision = self.0.write(content, expected_revision)?;
        Ok(if self.1.load(Ordering::Relaxed) { String::new() } else { revision })
    }
}

#[test]
fn a_location_must_give_a_revision() -> Result<()> {
    let dir = Folder::new("careless");
    let location = Arc::new(Careless(FileLocation::new(dir.model()), AtomicBool::new(false)));
    let doc = PassDocument::open_at(location.clone(), &LoadOptions::default())?;
    location.1.store(true, Ordering::Relaxed);
    let refused =
        |e: Option<Error>| matches!(e, Some(Error::InvalidOperation(m)) if m.contains("no revision: careless"));
    assert!(refused(PassDocument::open_at(location.clone(), &LoadOptions::default()).err()));
    assert!(refused(doc.merge_with_stored().err()));
    let other = dir.open();
    assert!(refused(other.save_as(location).err()));
    assert_eq!(other.location().expect("a location").name(), text(&dir.model()), "unchanged");
    Ok(())
}

/// A program's own storage: here a variable with a counter.
#[derive(Default)]
struct Memory {
    stored: Mutex<(Vec<u8>, u32)>,
    /// Edited by `write`, as another thread could do during a save.
    edited_meanwhile: OnceLock<PassDocument>,
}

impl ModelLocation for Memory {
    fn name(&self) -> String {
        "memory".to_string()
    }

    fn format(&self) -> Result<RdfFormat> {
        Ok(RdfFormat::JsonLd)
    }

    fn read(&self) -> Result<StoredModel> {
        let stored = self.stored.lock().unwrap();
        Ok(StoredModel {
            content: stored.0.clone(),
            format: RdfFormat::JsonLd,
            base_iri: "http://example.org/m".to_string(),
            revision: format!("v{}", stored.1),
        })
    }

    fn write(&self, content: &[u8], expected_revision: Option<&str>) -> Result<String> {
        if let Some(doc) = self.edited_meanwhile.get() {
            let doc = doc.clone();
            std::thread::spawn(move || customer(&doc).set_label(Some("Meanwhile"), "en")).join().unwrap();
        }
        let mut stored = self.stored.lock().unwrap();
        if expected_revision.is_some_and(|e| e != format!("v{}", stored.1)) {
            return Err(Error::ConcurrentChange { location: self.name() });
        }
        *stored = (content.to_vec(), stored.1 + 1);
        Ok(format!("v{}", stored.1))
    }
}

#[test]
fn own_kinds_of_storage() -> Result<()> {
    let dir = Folder::new("own");
    let memory = Arc::new(Memory::default());
    let open = || PassDocument::open_at(memory.clone(), &LoadOptions::default());
    let doc = dir.open();
    let hash = doc.content_hash()?;
    doc.save_as(memory.clone())?;
    assert!(memory.stored.lock().unwrap().0.trim_ascii_start().starts_with(b"["));
    let a = open()?;
    assert_eq!(a.content_hash()?, hash, "the same model, wherever it is stored");
    customer(&a).set_label(Some("Client"), "en");
    a.save_back()?;
    customer(&doc).set_label(Some("Kunde"), "de");
    assert_concurrent_change(doc.save_back());
    doc.merge_with_stored()?.merged().save_back()?;
    assert_eq!(label(&open()?, "en").as_deref(), Some("Client"));
    assert_eq!(label(&open()?, "de").as_deref(), Some("Kunde"));
    Ok(())
}

#[test]
fn edits_during_a_save_are_unsaved_changes() -> Result<()> {
    let dir = Folder::new("during");
    let memory = Arc::new(Memory::default());
    let doc = dir.open();
    assert!(memory.edited_meanwhile.set(doc.clone()).is_ok());
    doc.save_as(memory.clone())?; // would never return if the document were locked during the write
    assert!(doc.has_unsaved_changes());
    let stored = PassDocument::open_at(memory.clone(), &LoadOptions::default())?;
    assert_eq!(customer(&stored).label(), "Customer");
    doc.save_back()?;
    let stored = PassDocument::open_at(memory, &LoadOptions::default())?;
    assert_eq!(customer(&stored).label(), "Meanwhile");
    Ok(())
}

#[test]
fn saves_at_the_same_time_are_no_concurrent_change() -> Result<()> {
    let dir = Folder::new("threads");
    let doc = dir.open();
    std::thread::scope(|scope| {
        for t in 0..4 {
            let doc = doc.clone();
            scope.spawn(move || {
                for i in 0..5 {
                    customer(&doc).set_label(Some(&format!("{t} {i}")), &format!("x-t{t}"));
                    doc.save_back().expect("saved");
                }
            });
        }
    });
    assert!(!doc.has_unsaved_changes());
    assert_eq!(dir.open().content_hash()?, doc.content_hash()?);
    Ok(())
}

#[test]
fn a_merge_reads_as_the_document_was_opened() -> Result<()> {
    let dir = Folder::new("strict");
    let owl = dir.join("model.owl");
    dir.open().save(&owl)?;
    let issues = Arc::new(Mutex::new(0));
    let counter = issues.clone();
    let lenient = LoadOptions::new().on_issue(move |_| *counter.lock().unwrap() += 1);
    let strict = LoadOptions::new().iri_handling(IriHandling::Strict);
    let lenient = PassDocument::open_at(FileLocation::new(&owl), &lenient)?;
    let strict = PassDocument::open_at(FileLocation::new(&owl), &strict)?;
    let invalid = std::fs::read_to_string(&owl)?.replace("http://example.org/m#Customer", "http://example.org/m#A B");
    std::fs::write(&owl, invalid)?;
    assert!(matches!(strict.merge_with_stored(), Err(Error::InvalidIris { .. })));
    lenient.merge_with_stored()?;
    assert_eq!(*issues.lock().unwrap(), 0, "no listener is told");
    Ok(())
}
