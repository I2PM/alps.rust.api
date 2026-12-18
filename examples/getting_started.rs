//! The program of docs/GETTING_STARTED.md, complete. Run it with a folder for its files (default: the current folder):
//! `cargo run --example getting_started -- [folder]`. The parts between the "// [name]" and "// [/name]" lines are
//! shown in the tutorial; tests/getting_started.rs checks that they match, and that the output is the tutorial's.

use std::path::PathBuf;

use alps_api::{LayerKind, PassDocument, StateKind, Subject, SubjectBehavior, SubjectKind, Transition};

fn main() -> alps_api::Result<()> {
    let folder = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".to_string()));

    // [create]
    let doc = PassDocument::create("http://example.org/order");
    let model = doc.create_process_model("OrderProcess")?;
    let layer = model.create_layer("BaseLayer", LayerKind::Standard)?;
    layer.set_priority(Some(1));

    let customer = layer.create_subject("Customer", SubjectKind::FullySpecified)?;
    customer.set_label(Some("Customer"), "en");
    customer.set_label(Some("Kunde"), "de");
    customer.set_start_subject(true);
    let shop = layer.create_subject("Shop", SubjectKind::FullySpecified)?;
    shop.set_label(Some("Shop"), "en");

    let order = layer.create_message_specification("Order")?;
    order.set_label(Some("Order"), "en");
    let delivery = layer.create_message_specification("Delivery")?;
    delivery.set_label(Some("Delivery"), "en");
    // [/create]

    // [behaviors]
    let customer_behavior = customer.create_base_behavior("SBD_Customer")?;
    let send_order = customer_behavior.create_state("SendOrder", StateKind::Send)?; // the first state is the initial state
    let await_delivery = customer_behavior.create_state("AwaitDelivery", StateKind::Receive)?;
    let enjoy = customer_behavior.create_state("Enjoy", StateKind::Do)?;
    enjoy.set_end_state(true)?;
    customer_behavior
        .create_transition("OrderSent", &send_order, &await_delivery, None)?
        .set_message(Some(&shop), Some(&order))?;
    customer_behavior
        .create_transition("DeliveryReceived", &await_delivery, &enjoy, None)?
        .set_message(Some(&shop), Some(&delivery))?;

    let shop_behavior = shop.create_base_behavior("SBD_Shop")?;
    let await_order = shop_behavior.create_state("AwaitOrder", StateKind::Receive)?;
    let send_delivery = shop_behavior.create_state("SendDelivery", StateKind::Send)?;
    let done = shop_behavior.create_state("Done", StateKind::Do)?;
    done.set_end_state(true)?;
    shop_behavior
        .create_transition("OrderReceived", &await_order, &send_delivery, None)?
        .set_message(Some(&customer), Some(&order))?;
    shop_behavior
        .create_transition("DeliverySent", &send_delivery, &done, None)?
        .set_message(Some(&customer), Some(&delivery))?;
    // [/behaviors]

    // [save]
    doc.save(folder.join("order-process.owl"))?; // RDF/XML, as the PASS tools write it
    doc.save(folder.join("order-process.ttl"))?; // the same model in Turtle
    // [/save]

    // [read]
    let loaded = PassDocument::load(folder.join("order-process.owl"))?;
    for m in loaded.process_models() {
        for subject in m.subjects() {
            let start = if subject.is_start_subject() { " (start subject)" } else { "" };
            println!("Subject {}{start}", subject.label());
            for state in subject.base_behavior().map(|b| b.states()).unwrap_or_default() {
                let initial = if state.is_initial_state() { " [initial]" } else { "" };
                let end = if state.is_end_state() { " [end]" } else { "" };
                println!("  {} state {}{initial}{end}", state.kind(), state.id().unwrap_or_default());
                for t in state.outgoing_transitions() {
                    let target = t.target().and_then(|s| s.id()).unwrap_or_default();
                    let message = t.message_type().map(|m| format!(", message {}", m.label())).unwrap_or_default();
                    let partner = t.partner().map(|p| format!(", partner {}", p.label())).unwrap_or_default();
                    println!("    {} -> {target}{message}{partner}", t.kind());
                }
            }
        }
    }
    // [/read]

    // [find]
    let found = loaded.element_by_id("Customer").and_then(|e| e.cast::<Subject>()).expect("no subject Customer");
    for (language, text) in found.labels() {
        println!("{language}: {text}");
    }
    for exchange in loaded.process_models()[0].message_exchanges() {
        let message = exchange.message_type().map(|m| m.label()).unwrap_or_default();
        let sender = exchange.sender().map(|s| s.label()).unwrap_or_default();
        let receiver = exchange.receiver().map(|s| s.label()).unwrap_or_default();
        println!("{message} from {sender} to {receiver}");
    }
    // [/find]

    // [validate]
    let shop_sbd =
        loaded.element_by_id("SBD_Shop").and_then(|e| e.cast::<SubjectBehavior>()).expect("no behavior SBD_Shop");
    let check_stock = shop_sbd.create_state("CheckStock", StateKind::Do)?; // not connected yet
    let report = loaded.validate();
    println!("conforms: {}", report.conforms());
    for issue in report.issues() {
        println!("{} {}: {}", issue.severity(), issue.rule(), issue.message());
    }
    // [/validate]

    // [fix]
    let order_received =
        loaded.element_by_id("OrderReceived").and_then(|e| e.cast::<Transition>()).expect("no transition");
    let send_delivery_state = order_received.target().expect("no target");
    order_received.set_target(Some(&check_stock))?;
    shop_sbd.create_transition("StockChecked", &check_stock, &send_delivery_state, None)?;
    let report = loaded.validate();
    println!("conforms: {}, issues: {}", report.conforms(), report.issues().len());
    loaded.save(folder.join("order-process.owl"))?;
    // [/fix]

    // [snapshot]
    let snapshot = loaded.process_models()[0].snapshot();
    for subject in snapshot.subjects() {
        let mut state = subject.base_behavior().and_then(|b| b.initial_state()).expect("no initial state");
        let mut path = format!("{}: {}", subject.name(), state.name());
        while !state.is_end_state() {
            let t = state.outgoing_transitions()[0];
            if t.is_send() {
                for receive in snapshot.matching_receives(&t) {
                    println!(
                        "{} is received by {} in {}",
                        t.message_type().expect("no message").name(),
                        receive.behavior().and_then(|b| b.subject()).expect("no subject").name(),
                        receive.source().expect("no source").name()
                    );
                }
            }
            state = t.target().expect("no target");
            path.push_str(" -> ");
            path.push_str(state.name());
        }
        println!("{path}");
    }
    // [/snapshot]
    Ok(())
}
