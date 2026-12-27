# Getting started with alps-api (alps.rust.api)

This tutorial builds a small PASS process model in code, saves it, loads it again, reads and changes it, checks it
for mistakes and walks through it the way a workflow engine would. It takes about 15 minutes. The complete program
is [getting_started.rs](../examples/getting_started.rs). A test runs it with every `cargo test`, so the code and the
output shown here are always up to date.

The same tutorial exists for the other PASS libraries, with the same model and the same output:
[Java](https://github.com/I2PM/alps.java.api/blob/master/docs/GETTING_STARTED.md),
[Python](https://github.com/I2PM/alps.python.api/blob/main/docs/GETTING_STARTED.md),
[TypeScript](https://github.com/I2PM/alps.typescript.api/blob/main/docs/GETTING_STARTED.md) and
[C#](https://github.com/I2PM/alps.net.api/blob/main/v2/docs/GETTING_STARTED.md).

## 1. Get the library

You need Rust 1.88 or later. If you don't have it, install it with [rustup](https://rustup.rs) and its default answers.
Then create a project and add the library to it:

```sh
cargo new pass-tutorial
cd pass-tutorial
cargo add --git https://github.com/I2PM/alps.rust.api --tag v1.2.0 alps-api
```

The last command adds this to the project's `Cargo.toml` (you can also write it there yourself):

```toml
[dependencies]
alps-api = { git = "https://github.com/I2PM/alps.rust.api", tag = "v1.2.0" }
```

Put the complete [program](../examples/getting_started.rs) into `src/main.rs`, in place of what is there, and run it:

```sh
cargo run
```

It saves its files in the current folder; `cargo run -- <folder>` takes another one, which must exist. The crate is
called `alps-api`; in code it is `alps_api`. Everything the program uses from it comes from one `use` line:

```rust,ignore
use alps_api::{LayerKind, PassDocument, StateKind, Subject, SubjectBehavior, SubjectKind, Transition};
```

(If the build on Windows stops with *error calling dlltool*, you have Rust's GNU toolchain without its extra tools: see
[Installation](../README.md#installation).)

In a clone of this repository, the program runs with `cargo run --example getting_started -- <folder>`.

## 2. The parts of a PASS model

A PASS model describes a process as **subjects** (the actors, such as a customer and a shop) that exchange
**messages**. Each subject has a **behavior**: **states** connected by **transitions**. There are three main kinds of
states: in a *send* state the subject sends a message, in a *receive* state it waits for one, and in a *do* state it
does something on its own.

In the library, these parts contain each other:

```text
PassDocument                  a file
└─ ProcessModel               a process
   └─ ModelLayer              a layer of the model (ALPS); simple models have one
      ├─ Subject              an actor
      │  └─ SubjectBehavior   what the subject does
      │     ├─ State
      │     └─ Transition     from one state to another
      ├─ MessageSpecification a kind of message
      └─ MessageExchange      who sends which message to whom
```

Every element is created by the element that contains it, and every element has an ID (`hasModelComponentID`)
that you choose when you create it.

The program runs in `fn main() -> alps_api::Result<()>`. Calls that can fail, such as creating an element or saving
a file, return a `Result`, and `?` passes their errors on. Lookups that may find nothing return an `Option`; where
the program knows the element is there, it takes it with `expect`, which stops the program with a message if not.

## 3. Create a model

A customer orders something from a shop, and the shop delivers it. First the document, the model, its layer, the two
subjects and the two kinds of message:

<!-- snippet: create -->
```rust,ignore
let doc = PassDocument::create("http://example.org/order");
let model = doc.create_process_model("OrderProcess")?;
let layer = model.create_layer("BaseLayer", LayerKind::Standard)?;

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
```

The base IRI (`http://example.org/order`) names the model on the web; each element gets an IRI made of it and the ID.
Labels are the names that people see, in as many languages as you like. The start subject is the one that begins
the process. Values that can be removed are `Option`s: `set_label(None, "de")` removes the German label.

Then the behaviors. The customer sends the order, waits for the delivery and is done; the shop waits for an order,
sends the delivery and is done:

<!-- snippet: behaviors -->
```rust,ignore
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
```

A transition gets its kind from its source state (the last argument, `None`): leaving a send state, it is a send
transition. `set_message(partner, message)` says what is sent or received and with whom. It also creates the
matching message exchange (such as "Customer sends Order to Shop"), so you never write those by hand.

## 4. Save it

<!-- snippet: save -->
```rust,ignore
doc.save(folder.join("order-process.owl"))?; // RDF/XML, as the PASS tools write it
doc.save(folder.join("order-process.ttl"))?; // the same model in Turtle
```

The format is taken from the file extension: `.owl`, `.rdf` and `.xml` for RDF/XML, `.ttl` for Turtle, `.jsonld` for
JSON-LD and `.nt` for N-Triples. The `.owl` file opens in the other PASS tools, such as the
[Visio add-in](https://github.com/MatthesElstermann/ALPS-Visio-Add-In).

## 5. Open a model and read it

`PassDocument::open` reads any of the formats, and remembers where the model came from. This walks through every
subject, its states and their transitions:

<!-- snippet: read -->
```rust,ignore
let loaded = PassDocument::open(folder.join("order-process.owl"))?;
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
```

```text
Subject Customer (start subject)
  RECEIVE state AwaitDelivery
    RECEIVE -> Enjoy, message Delivery, partner Shop
  DO state Enjoy [end]
  SEND state SendOrder [initial]
    SEND -> AwaitDelivery, message Order, partner Shop
Subject Shop
  ...
```

Values that a model may lack are `Option`s: a subject without a base behavior, a transition without a target.
`label()` gives the English label if there is one, else the label without a language, else any other; it gives `""`
if the element has no label. Kinds print as in the other libraries (`SEND`, `RECEIVE`, `DO`).

Lists of elements are sorted by IRI, here by ID: the same order every time and in every PASS library, but not the
order of the process. Sort them yourself if you need another order, for example by label. To follow the process,
start at the initial state and follow the transitions, as in step 9.

## 6. Find elements

Every element can be found by its ID. Give the kind you expect, and you get an element of that type, or `None` if
there is none of that kind:

<!-- snippet: find -->
```rust,ignore
let found = loaded.element_by_id_of::<Subject>("Customer").expect("no subject Customer");
for (language, text) in found.labels() {
    println!("{language}: {text}");
}
for exchange in loaded.process_models()[0].message_exchanges() {
    let message = exchange.message_type().map(|m| m.label()).unwrap_or_default();
    let sender = exchange.sender().map(|s| s.label()).unwrap_or_default();
    let receiver = exchange.receiver().map(|s| s.label()).unwrap_or_default();
    println!("{message} from {sender} to {receiver}");
}
```

```text
de: Kunde
en: Customer
Delivery from Shop to Customer
Order from Customer to Shop
```

The two message exchanges were created by `set_message` in step 3. `loaded.elements_of::<Subject>()` lists all
elements of one kind.

## 7. Check the model for mistakes

Suppose the shop should check its stock before it delivers. Add the new state, but don't connect it yet, and
validate the model:

<!-- snippet: validate -->
```rust,ignore
let shop_sbd = loaded.element_by_id_of::<SubjectBehavior>("SBD_Shop").expect("no behavior SBD_Shop");
let check_stock = shop_sbd.create_state("CheckStock", StateKind::Do)?; // not connected yet
let report = loaded.validate();
println!("conforms: {}", report.conforms());
for issue in report.issues() {
    println!("{} {}: {}", issue.severity(), issue.rule(), issue.message());
}
```

```text
conforms: true
WARNING state-dead-end: State 'CheckStock': has no outgoing transition and is not an end state
WARNING state-unreachable: State 'CheckStock': cannot be reached from the initial state of its behavior
```

Each finding has a severity, a rule name and a message:

- `ERROR`: the model breaks a rule of PASS, for example a state that is both a send state and an end state. A model
  *conforms* if it has no errors.
- `WARNING`: probably a mistake, or something unfinished, like the new state here.
- `INFO`: unusual, but it may be intended.

Validation only reads the model; it never changes it. The [README](../README.md#validation) shows how to choose
checks, switch rules off, and validate automatically on loading or saving.

## 8. Change the model

Now connect the new state: the transition `OrderReceived` leads to it instead, and a new transition leads on to
sending the delivery. Then validate again and save. `save_back()` writes the model back to the file it was opened from:

<!-- snippet: fix -->
```rust,ignore
let order_received = loaded.element_by_id_of::<Transition>("OrderReceived").expect("no transition");
let send_delivery_state = order_received.target().expect("no target");
order_received.set_target(Some(&check_stock))?;
shop_sbd.create_transition("StockChecked", &check_stock, &send_delivery_state, None)?;
let report = loaded.validate();
println!("conforms: {}, issues: {}", report.conforms(), report.issues().len());
loaded.save_back()?; // to the file it was opened from
```

```text
conforms: true, issues: 0
```

The warnings are gone. Changes keep the model consistent: `set_target` replaces the old target in both directions of
the link, and `element.delete()` removes an element with everything that only exists for it (a deleted state takes its
transitions along, a deleted subject its behaviors and message exchanges).

## 9. Walk through the process

A program that reads a model many times, such as a workflow engine or a simulator, takes a **snapshot**: an
immutable copy of the model as plain Rust data whose elements point to each other directly. This starts each subject
at its initial state and follows the transitions to the end. For each message sent on the way, it also finds where
the message is received:

<!-- snippet: snapshot -->
```rust,ignore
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
```

```text
Order is received by Shop in AwaitOrder
Customer: SendOrder -> AwaitDelivery -> Enjoy
Delivery is received by Customer in AwaitDelivery
Shop: AwaitOrder -> CheckStock -> SendDelivery -> Done
```

`name()` is the element's ID. Here every state has one way out, so the walk takes the first transition; a real engine
would choose among them. The snapshot's elements borrow the snapshot and are `Copy`. A snapshot does not follow later
changes to the document: take a new one after editing.

## The complete output

<!-- output -->
```text
Subject Customer (start subject)
  RECEIVE state AwaitDelivery
    RECEIVE -> Enjoy, message Delivery, partner Shop
  DO state Enjoy [end]
  SEND state SendOrder [initial]
    SEND -> AwaitDelivery, message Order, partner Shop
Subject Shop
  RECEIVE state AwaitOrder [initial]
    RECEIVE -> SendDelivery, message Order, partner Customer
  DO state Done [end]
  SEND state SendDelivery
    SEND -> Done, message Delivery, partner Customer
de: Kunde
en: Customer
Delivery from Shop to Customer
Order from Customer to Shop
conforms: true
WARNING state-dead-end: State 'CheckStock': has no outgoing transition and is not an end state
WARNING state-unreachable: State 'CheckStock': cannot be reached from the initial state of its behavior
conforms: true, issues: 0
Order is received by Shop in AwaitOrder
Customer: SendOrder -> AwaitDelivery -> Enjoy
Delivery is received by Customer in AwaitDelivery
Shop: AwaitOrder -> CheckStock -> SendDelivery -> Done
```

## Where to go next

- **[Working together on a model](WORKING_TOGETHER.md)**: several people change one model without losing anything; with
  git, and on a server.
- **[Checking and simulating a model](CHECK_AND_SIMULATE.md)**: what is wrong with a model from another tool, and how
  long the process takes.
- **Your own models.** Open a model from the Visio add-in or another PASS tool with `PassDocument::open(path)` and
  print it as in step 5. Models with several layers, extensions and interface subjects are described in the
  [README](../README.md#features).
- **Everything else in a model.** Properties without a typed method, such as SimpleSim values or the 2D layout, are
  read and written by IRI: `state.value(alps::hasSimpleSimDurationMeanValue)`, `state.set_value(...)`,
  `subject.related(...)`. The [Quick start](../README.md#quick-start) sets such a value.
