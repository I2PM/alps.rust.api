//! The program of docs/WORKING_TOGETHER.md, complete (its last part, a model on a server, is on_a_server.rs). Run it
//! with a folder for its files (default: the current folder): `cargo run --example working_together -- [folder]`. The
//! parts between the "// [name]" and "// [/name]" lines are shown in the tutorial; tests/tutorials.rs checks that they
//! match, and that the output is the tutorial's.

use std::path::PathBuf;

use alps_api::{
    Error, FileLocation, LayerKind, PassDocument, StateKind, Subject, SubjectBehavior, SubjectKind, Transition,
};

fn main() -> alps_api::Result<()> {
    let folder = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".to_string()));
    let file = folder.join("order-process.ttl");

    // [setup]
    let doc = PassDocument::create("http://example.org/order");
    let layer = doc.create_process_model("OrderProcess")?.create_layer("BaseLayer", LayerKind::Standard)?;
    let customer = layer.create_subject("Customer", SubjectKind::FullySpecified)?;
    customer.set_label(Some("Customer"), "en");
    let shop = layer.create_subject("Shop", SubjectKind::FullySpecified)?;
    let order = layer.create_message_specification("Order")?;
    let behavior = customer.create_base_behavior("SBD_Customer")?;
    let send_order = behavior.create_state("SendOrder", StateKind::Send)?;
    let done = behavior.create_state("Done", StateKind::Do)?;
    done.set_end_state(true)?;
    behavior.create_transition("OrderSent", &send_order, &done, None)?.set_message(Some(&shop), Some(&order))?;
    doc.save_as(FileLocation::new(&file))?;
    // [/setup]

    // [open]
    let mut anna = PassDocument::open(&file)?;
    let ben = PassDocument::open(&file)?;

    let customer = ben.element_by_id_of::<Subject>("Customer").expect("no subject Customer");
    customer.set_label(Some("Kunde"), "de");
    ben.save_back()?;
    println!("Ben: saved");
    // [/open]

    // [conflict]
    let behavior = anna.element_by_id_of::<SubjectBehavior>("SBD_Customer").expect("no behavior");
    let order_sent = anna.element_by_id_of::<Transition>("OrderSent").expect("no transition");
    let end = order_sent.target().expect("no target");
    let pay = behavior.create_state("Pay", StateKind::Do)?;
    order_sent.set_target(Some(&pay))?;
    behavior.create_transition("Paid", &pay, &end, None)?;
    match anna.save_back() {
        Err(Error::ConcurrentChange { .. }) => println!("Anna: not saved, someone else was faster"),
        other => other?,
    }
    // [/conflict]

    // [merge]
    let merge = anna.merge_with_stored()?;
    println!("Anna: merged, conflicts: {}", merge.conflicts().len());
    anna = merge.merged().clone();
    anna.save_back()?;

    let now = PassDocument::open(&file)?;
    let customer = now.element_by_id_of::<Subject>("Customer").expect("no subject Customer");
    let labels: Vec<String> = customer.labels().into_iter().map(|(_language, text)| text).collect();
    println!("labels: [{}]", labels.join(", "));
    let behavior = now.element_by_id_of::<SubjectBehavior>("SBD_Customer").expect("no behavior");
    let states: Vec<String> = behavior.states().iter().filter_map(|s| s.id()).collect();
    println!("states: [{}]", states.join(", "));
    // [/merge]

    // [collision]
    let ben = PassDocument::open(&file)?;
    let bens_customer = ben.element_by_id_of::<Subject>("Customer").expect("no subject Customer");
    bens_customer.set_label(Some("Buyer"), "en");
    ben.save_back()?;
    let annas_customer = anna.element_by_id_of::<Subject>("Customer").expect("no subject Customer");
    annas_customer.set_label(Some("Client"), "en");

    let merge = anna.merge_with_stored()?;
    for conflict in merge.conflicts() {
        let start = conflict.text().find("base").unwrap_or(0); // leave out which element and property it is
        println!("{}: {}", conflict.kind(), &conflict.text()[start..]);
    }
    anna = merge.merged().clone();
    let customer = anna.element_by_id_of::<Subject>("Customer").expect("no subject Customer");
    customer.set_label(Some("Client"), "en"); // Anna decides
    anna.save_back()?;
    let now = PassDocument::open(&file)?;
    println!("now: {}", now.element_by_id_of::<Subject>("Customer").expect("no subject Customer").label());
    // [/collision]

    // [hash]
    anna.save(folder.join("order-process.owl"))?;
    let copy = PassDocument::load(folder.join("order-process.owl"))?;
    println!("same content: {}", copy.content_hash()? == anna.content_hash()?);
    // [/hash]
    Ok(())
}
