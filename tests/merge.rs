//! The three-way merge (alps.conformance FORMAT.md, merges); a port of alps.java.api's PassMergeTest. That every merge
//! case of the suite gives the reference's result is checked by the conformance tests.

use alps_api::merge::{self, ConflictKind, MergeResult};
use alps_api::*;

const M: &str = "http://example.org/merge#";

/// A customer who sends an order and is done, in canonical Turtle.
fn base_text() -> String {
    let doc = PassDocument::create("http://example.org/merge");
    let layer = doc.create_process_model("Model").unwrap().create_layer("Layer", LayerKind::Standard).unwrap();
    let customer = layer.create_subject("Customer", SubjectKind::FullySpecified).unwrap();
    customer.set_label(Some("Customer"), "en");
    let shop = layer.create_subject("Shop", SubjectKind::FullySpecified).unwrap();
    let order = layer.create_message_specification("Order").unwrap();
    let sbd = customer.create_base_behavior("SBD").unwrap();
    let send = sbd.create_state("Send", StateKind::Send).unwrap();
    let done = sbd.create_state("Done", StateKind::Do).unwrap();
    done.set_end_state(true).unwrap();
    sbd.create_transition("T", &send, &done, None).unwrap().set_message(Some(&shop), Some(&order)).unwrap();
    canonical(&doc)
}

fn copy() -> PassDocument {
    PassDocument::parse(
        &base_text(),
        &ParseOptions::new().format(RdfFormat::Turtle).base_iri("http://example.org/merge"),
    )
    .expect("Turtle")
}

fn canonical(doc: &PassDocument) -> String {
    doc.serialize(RdfFormat::CanonicalTurtle, Links::default()).expect("canonical Turtle")
}

fn get<T: ElementView>(doc: &PassDocument, id: &str) -> T {
    doc.element_by_id_of::<T>(id).unwrap_or_else(|| panic!("no element {id}"))
}

fn texts(r: &MergeResult) -> Vec<String> {
    r.conflicts().iter().map(|c| c.text().to_string()).collect()
}

fn labels(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(l, t)| (l.to_string(), t.to_string())).collect()
}

#[test]
fn independent_changes_merge_cleanly() -> Result<()> {
    let ours = copy();
    get::<Subject>(&ours, "Customer").set_label(Some("Client"), "en");
    let theirs = copy();
    let sbd: SubjectBehavior = get(&theirs, "SBD");
    let check = sbd.create_state("Check", StateKind::Do)?;
    let t: Transition = get(&theirs, "T");
    let done = t.target().expect("a target");
    t.set_target(Some(&check))?;
    sbd.create_transition("T2", &check, &done, None)?;

    let r = merge::three_way(&copy(), &ours, &theirs)?;
    assert!(r.is_clean(), "{:?}", texts(&r));
    assert_eq!(get::<Subject>(r.merged(), "Customer").label(), "Client");
    assert_eq!(get::<Transition>(r.merged(), "T").target().and_then(|s| s.id()).as_deref(), Some("Check"));
    assert!(r.merged().validate().conforms());
    // Merging is symmetric in its result
    assert_eq!(canonical(r.merged()), canonical(merge::three_way(&copy(), &theirs, &ours)?.merged()));
    Ok(())
}

#[test]
fn both_changing_one_value_conflicts() -> Result<()> {
    let ours = copy();
    get::<Subject>(&ours, "Customer").set_label(Some("Client"), "en");
    let theirs = copy();
    get::<Subject>(&theirs, "Customer").set_label(Some("Buyer"), "en");
    get::<Subject>(&theirs, "Customer").set_label(Some("Kunde"), "de"); // a different key: no conflict

    let r = merge::three_way(&copy(), &ours, &theirs)?;
    assert_eq!(
        texts(&r),
        [format!(
            "VALUE <{M}Customer> <http://www.i2pm.net/standard-pass-ont#hasModelComponentLabel> @en \
             | base: \"Customer\"@en | ours: \"Client\"@en | theirs: \"Buyer\"@en"
        )]
    );
    assert_eq!(r.conflicts()[0].kind(), ConflictKind::Value);
    assert_eq!(r.conflicts()[0].kind().constant_name(), "VALUE");
    // both values are kept; of two English labels, labels() shows the smaller
    assert_eq!(get::<Subject>(r.merged(), "Customer").labels(), labels(&[("de", "Kunde"), ("en", "Buyer")]));
    Ok(())
}

#[test]
fn both_retargeting_a_transition_conflicts() -> Result<()> {
    let ours = copy();
    let a = get::<SubjectBehavior>(&ours, "SBD").create_state("A", StateKind::Do)?;
    get::<Transition>(&ours, "T").set_target(Some(&a))?;
    let theirs = copy();
    let b = get::<SubjectBehavior>(&theirs, "SBD").create_state("B", StateKind::Do)?;
    get::<Transition>(&theirs, "T").set_target(Some(&b))?;

    let conflicts = texts(&merge::three_way(&copy(), &ours, &theirs)?);
    let expected = format!(
        "VALUE <{M}T> <http://www.i2pm.net/standard-pass-ont#hasTargetState> | base: <{M}Done> | ours: <{M}A> \
         | theirs: <{M}B>"
    );
    assert!(conflicts.contains(&expected), "{conflicts:?}");
    Ok(())
}

#[test]
fn deleting_what_the_other_side_changed_conflicts() -> Result<()> {
    let ours = copy();
    get::<State>(&ours, "Done").delete();
    let theirs = copy();
    get::<State>(&theirs, "Done").set_label(Some("Finished"), "en");

    let conflicts = texts(&merge::three_way(&copy(), &ours, &theirs)?);
    assert!(conflicts.contains(&format!("DELETED <{M}Done> | deleted in ours, changed in theirs")), "{conflicts:?}");
    // The other way round
    let reverse = texts(&merge::three_way(&copy(), &theirs, &ours)?);
    assert!(reverse.contains(&format!("DELETED <{M}Done> | deleted in theirs, changed in ours")), "{reverse:?}");
    Ok(())
}

#[test]
fn new_validation_errors_conflict() -> Result<()> {
    // Both retarget T: the merged transition has two targets, which neither side had
    let ours = copy();
    let a = get::<SubjectBehavior>(&ours, "SBD").create_state("A", StateKind::Do)?;
    get::<Transition>(&ours, "T").set_target(Some(&a))?;
    let theirs = copy();
    let b = get::<SubjectBehavior>(&theirs, "SBD").create_state("B", StateKind::Do)?;
    get::<Transition>(&theirs, "T").set_target(Some(&b))?;
    assert!(ours.validate().conforms());
    assert!(theirs.validate().conforms());

    let r = merge::three_way(&copy(), &ours, &theirs)?;
    let invalid: Vec<&str> =
        r.conflicts().iter().filter(|c| c.kind() == ConflictKind::Invalid).map(|c| c.text()).collect();
    assert!(!invalid.is_empty(), "{:?}", texts(&r));
    for line in &invalid {
        assert!(line.starts_with("INVALID ") && line.contains(" | "), "{line}");
    }
    assert_eq!(r.merged().validate().errors().len(), invalid.len(), "every error of the merge is new here");
    Ok(())
}

#[test]
fn the_direction_of_a_link_does_not_matter() -> Result<()> {
    // ours is the same model written with links as stated: no change, so theirs' edit is the result
    let as_stated = copy().serialize(RdfFormat::NTriples, Links::AsStated)?;
    let ours = PassDocument::parse(
        &as_stated,
        &ParseOptions::new().format(RdfFormat::NTriples).base_iri("http://example.org/merge"),
    )?;
    let theirs = copy();
    get::<Subject>(&theirs, "Shop").set_label(Some("Shop"), "en");
    let r = merge::three_way(&copy(), &ours, &theirs)?;
    assert!(r.is_clean(), "{:?}", texts(&r));
    assert_eq!(canonical(r.merged()), canonical(&theirs));
    Ok(())
}

#[test]
fn added_on_both_sides_from_nothing() -> Result<()> {
    let empty = PassDocument::create("http://example.org/merge");
    let r = merge::three_way(&empty, &copy(), &copy())?;
    assert!(r.is_clean(), "{:?}", texts(&r));
    assert_eq!(canonical(r.merged()), base_text());
    Ok(())
}

#[test]
fn documents_without_a_canonical_form_are_refused() -> Result<()> {
    let shared = PassDocument::parse(
        "<http://ex.org/A> <http://ex.org/p> _:x .\n<http://ex.org/B> <http://ex.org/p> _:x .\n",
        &ParseOptions::new().format(RdfFormat::NTriples),
    )?;
    let e = merge::three_way(&copy(), &shared, &copy()).unwrap_err();
    assert!(matches!(e, Error::Unwritable { .. }), "{e}");
    Ok(())
}
