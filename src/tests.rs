//! Editing keeps the inferences up to date incrementally: they must equal a full recomputation, and editing stays
//! linear (a port of alps.net.api's IncrementalInferenceTests).

use std::collections::HashSet;
use std::time::{Duration, Instant};

use crate::internal::inference::Hierarchy;
use crate::*;

/// The document's inferred statements, and those a full recomputation from its raw statements gives.
fn inferred_and_recomputed(doc: &PassDocument) -> (HashSet<String>, HashSet<String>) {
    let state = doc.lock();
    let actual = state.inferred().triples().iter().map(ToString::to_string).collect();
    let fresh = Hierarchy::for_graph(state.raw()).materialize(state.raw());
    (actual, fresh.triples().iter().map(ToString::to_string).collect())
}

fn assert_same_inferences(doc: &PassDocument) {
    let (actual, expected) = inferred_and_recomputed(doc);
    let mut missing: Vec<&String> = expected.difference(&actual).collect();
    let mut extra: Vec<&String> = actual.difference(&expected).collect();
    missing.sort();
    extra.sort();
    assert!(missing.is_empty() && extra.is_empty(), "missing: {missing:#?}\nnot expected: {extra:#?}");
}

#[test]
fn incremental_inferences_equal_a_full_recomputation() -> Result<()> {
    let doc = PassDocument::create("http://example.org/incremental");
    let layer = doc.create_process_model("M")?.create_layer("L", LayerKind::Base)?;
    let shop = layer.create_subject("Shop", SubjectKind::FullySpecified)?;
    let clerk = layer.create_subject("Clerk", SubjectKind::FullySpecified)?;
    let order = layer.create_message_specification("Order")?;
    let sbd = shop.create_base_behavior("SBD")?;
    let mut prev: Option<crate::State> = None;
    for i in 0..300 {
        let s = sbd.create_state(&format!("S{i}"), if i % 3 == 0 { StateKind::Send } else { StateKind::Do })?;
        if let Some(p) = &prev {
            let t = sbd.create_transition(&format!("T{i}"), p, &s, None)?;
            if p.kind() == StateKind::Send {
                t.set_message(Some(&clerk), Some(&order))?;
            }
        }
        prev = Some(s);
        let _ = sbd.states(); // read between edits, as building code does
    }
    let last = prev.expect("states");
    last.set_end_state(true)?;
    assert_same_inferences(&doc);
    // removals, each checked against a full recomputation below
    let states = sbd.states();
    for t in sbd.transitions().iter().take(50) {
        t.set_target(Some(&states[0]))?; // re-linking: a removal and an addition
    }
    states[2].set_initial_state(true)?; // the old initial state loses its type, but stays a state
    for i in (3..200).step_by(3) {
        states[i].delete(); // cascading deletes
    }
    last.set_end_state(false)?;
    sbd.create_state("After", StateKind::Do)?;
    assert!(states[0].has_type(standard_pass::State));
    assert_same_inferences(&doc);

    // the generic edits: links in either direction, types, values, hierarchy statements
    let a = sbd.create_state("A", StateKind::Receive)?;
    a.add_related(standard_pass::isEndStateOf, &sbd)?;
    assert!(sbd.end_states().contains(&a));
    sbd.remove_related(standard_pass::hasEndState, &a)?;
    assert!(!sbd.end_states().contains(&a));
    a.add_type(standard_pass::EndState);
    a.remove_type(standard_pass::ReceiveState);
    a.set_value(
        alps::hasSimpleSimDurationMeanValue,
        Some("PT1H"),
        Some("http://www.w3.org/2001/XMLSchema#dayTimeDuration"),
    );
    a.add_type("http://example.org/incremental#Special");
    doc.add_statement(
        &RdfTerm::iri("http://example.org/incremental#Special"),
        &RdfTerm::iri("http://www.w3.org/2000/01/rdf-schema#subClassOf"),
        &RdfTerm::iri(standard_pass::SendState),
    );
    assert_eq!(a.kind(), StateKind::Send);
    assert_same_inferences(&doc);
    clerk.delete();
    shop.delete();
    assert_same_inferences(&doc);
    Ok(())
}

#[test]
fn creating_and_deleting_states_stays_linear() -> Result<()> {
    let doc = PassDocument::create("http://example.org/linear");
    let layer = doc.create_process_model("M")?.create_layer("L", LayerKind::Base)?;
    let shop = layer.create_subject("Shop", SubjectKind::FullySpecified)?;
    let clerk = layer.create_subject("Clerk", SubjectKind::FullySpecified)?;
    let order = layer.create_message_specification("Order")?;
    let sbd = shop.create_base_behavior("SBD")?;
    let started = Instant::now();
    let mut states = Vec::new();
    for i in 0..1000 {
        let s = sbd.create_state(&format!("S{i}"), if i % 3 == 0 { StateKind::Send } else { StateKind::Do })?;
        s.set_label(Some(&format!("State {i}")), "en");
        if let Some(p) = states.last() {
            let t = sbd.create_transition(&format!("T{i}"), p, &s, None)?;
            if i % 3 == 1 {
                t.set_message(Some(&clerk), Some(&order))?;
            }
        }
        states.push(s);
    }
    states[999].set_end_state(true)?;
    assert_eq!(sbd.states().len(), 1000);
    for s in &states {
        s.delete();
    }
    let elapsed = started.elapsed();
    assert!(sbd.states().is_empty() && sbd.transitions().is_empty());
    assert_same_inferences(&doc);
    // well under a second in release mode; debug builds are many times slower
    let limit = if cfg!(debug_assertions) { Duration::from_secs(20) } else { Duration::from_millis(500) };
    eprintln!("1,000 states created and deleted in {} ms", elapsed.as_millis());
    assert!(elapsed < limit, "took {} ms", elapsed.as_millis());
    Ok(())
}

#[test]
fn direct_edits_of_the_raw_graph_are_noticed() -> Result<()> {
    let doc = PassDocument::create("http://example.org/direct");
    let sbd = doc
        .create_process_model("M")?
        .create_layer("L", LayerKind::Base)?
        .create_subject("S", SubjectKind::FullySpecified)?
        .create_base_behavior("B")?;
    let a = sbd.create_state("A", StateKind::Do)?;
    let _ = doc.graph();
    doc.add_statement(a.node(), &RdfTerm::iri(&format!("{}isEndStateOf", standard_pass::NS)), sbd.node());
    assert!(sbd.end_states().contains(&a), "the inverse link of a direct edit is inferred");
    assert_same_inferences(&doc);
    Ok(())
}
