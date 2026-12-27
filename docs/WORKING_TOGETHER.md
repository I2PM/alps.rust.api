# Working together on a model

This tutorial shows how several people, or several programs, work on one PASS model without losing each other's
changes: with files, with git, and with a model on a server. It takes about 10 minutes and builds on
[Getting started](GETTING_STARTED.md). The complete program is [working_together.rs](../examples/working_together.rs); a
test runs it with every `cargo test`.

The same tutorial exists for the other PASS libraries, with the same model and the same output:
[Java](https://github.com/I2PM/alps.java.api/blob/master/docs/WORKING_TOGETHER.md),
[Python](https://github.com/I2PM/alps.python.api/blob/main/docs/WORKING_TOGETHER.md),
[TypeScript](https://github.com/I2PM/alps.typescript.api/blob/main/docs/WORKING_TOGETHER.md) and
[C#](https://github.com/I2PM/alps.net.api/blob/main/v2/docs/WORKING_TOGETHER.md).

To run the program, take the project of [Getting started](GETTING_STARTED.md#1-get-the-library), or make a new one the
same way. Put the program into `src/main.rs` and start it with `cargo run`. It uses these parts of the library:

```rust,ignore
use alps_api::{
    Error, FileLocation, LayerKind, PassDocument, StateKind, Subject, SubjectBehavior, SubjectKind, Transition,
};
```

## 1. A model to share

A customer sends an order and is done. `save_as` stores the document at a **location**, here a file:

<!-- snippet: setup -->
```rust,ignore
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
```

A `.ttl` file is written in *canonical Turtle*: one statement per line, sorted. Every PASS library writes exactly the
same text for the same model, so changes stay small and easy to compare.

## 2. Two people open it

Anna and Ben open the same file. Ben adds a German label and saves; `save_back()` writes the model back to where it was
opened:

<!-- snippet: open -->
```rust,ignore
let mut anna = PassDocument::open(&file)?;
let ben = PassDocument::open(&file)?;

let customer = ben.element_by_id_of::<Subject>("Customer").expect("no subject Customer");
customer.set_label(Some("Kunde"), "de");
ben.save_back()?;
println!("Ben: saved");
```

```text
Ben: saved
```

## 3. Nobody's work is overwritten

Anna doesn't know about Ben's change. She adds a state *Pay* between sending the order and the end, and saves too:

<!-- snippet: conflict -->
```rust,ignore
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
```

```text
Anna: not saved, someone else was faster
```

`save_back()` noticed that the file is no longer the one Anna opened. It wrote nothing and returned the error
`ConcurrentChange`, and Anna's document still has her changes. (`other => other?` passes on every other error.)

## 4. Merge both changes

`merge_with_stored()` combines Anna's changes with what is stored now. What either of them added or removed is added or
removed. There is no conflict, because they changed different things, so Anna can save the merged document:

<!-- snippet: merge -->
```rust,ignore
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
```

```text
Anna: merged, conflicts: 0
labels: [Kunde, Customer]
states: [Done, Pay, SendOrder]
```

Continue with the merged document afterwards: it knows the state that is stored now. `clone()` does not copy the
model; it is a second handle to the same document.

## 5. When both change the same thing

Now both change the English label, each in their own way. That needs a decision:

<!-- snippet: collision -->
```rust,ignore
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
```

```text
VALUE: base: "Customer"@en | ours: "Client"@en | theirs: "Buyer"@en
now: Client
```

The conflict shows what the label was before (`base`), what Anna made of it (`ours`) and what is stored (`theirs`).
The merged document holds both labels until someone decides; setting the label replaces them.

There are three kinds of conflicts:

- `VALUE`: both changed something that can only have one value: a label in one language, the target of a transition,
  the initial state of a behavior, a duration.
- `DELETED`: one deleted an element that the other changed.
- `INVALID`: the merged model breaks a rule of PASS that neither version broke.

In code they are `ConflictKind::Value`, `Deleted` and `Invalid`, in the module `alps_api::merge`.

## 6. The same model in another format

A model keeps its **content hash**, whatever format it is saved in. Two files with the same hash hold the same model:

<!-- snippet: hash -->
```rust,ignore
anna.save(folder.join("order-process.owl"))?;
let copy = PassDocument::load(folder.join("order-process.owl"))?;
println!("same content: {}", copy.content_hash()? == anna.content_hash()?);
```

```text
same content: true
```

`save` writes a copy to another file. The document still belongs to the file it was opened from.

## 7. With git

Keep the model as a `.ttl` file in a git repository: then you have its whole history, and every change is a few
readable lines. The library also has a command line, `alps`, that is git's merge driver for PASS models. Install it once
on each computer:

```sh
cargo install --locked --git https://github.com/I2PM/alps.rust.api --tag v1.2.0 alps-api
```

Cargo puts it into its `bin` folder (`.cargo/bin` in your home folder), which rustup has added to your `PATH`:
`alps --help` shows what it can do. Tell git to use it, also once on each computer:

```sh
git config --global merge.pass.driver "alps merge %O %A %B --path %P"
```

and add this line to the file `.gitattributes` in the repository:

```text
*.ttl text eol=lf merge=pass
```

From then on, `git merge` and `git pull` merge models as in steps 4 and 5. If there is a conflict, git marks the file
as usual; the conflicts are listed in comments at its top. Fix the model in any tool, save it, and `git add` it. The
merge button on GitHub or GitLab does not use merge drivers, so merge such branches on your computer.

The same command converts models that are not in Turtle yet:

```sh
alps convert model.owl model.ttl --format canonical
```

## 8. On a server

A model can also live on a server that everyone works with: a *triple store* such as
[Apache Jena Fuseki](https://jena.apache.org/documentation/fuseki2/) or
[Oxigraph](https://github.com/oxigraph/oxigraph). For that, the library needs its cargo feature `http`. Change its line
in `Cargo.toml`:

```toml
[dependencies]
alps-api = { git = "https://github.com/I2PM/alps.rust.api", tag = "v1.2.0", features = ["http"] }
```

(On Linux, this also needs the development files of OpenSSL and `pkg-config`; on Debian and Ubuntu:
`sudo apt install libssl-dev pkg-config`.)

Only the location changes; opening, saving, noticing changes and merging work as with the file above:

<!-- snippet: server -->
```rust,ignore
let location = HttpLocation::graph("https://example.org/models/data", "http://example.org/order")?
    .with_credentials(Login::basic(&user, &password)?);
doc.save_as(location.clone())?; // put the model there
let shared = PassDocument::open_at(location, &LoadOptions::default())?; // and from now on work as with a file
shared.save_back()?;
```

This part is a program of its own, [on_a_server.rs](../examples/on_a_server.rs). Without a login, the address alone is
enough, for example from a configuration file:
`PassDocument::open("https://example.org/models/data?graph=http%3A%2F%2Fexample.org%2Forder")`. To try it on your own
computer, start Oxigraph with `oxigraph serve` and use `http://localhost:7878/store`.

## The complete output

<!-- output -->
```text
Ben: saved
Anna: not saved, someone else was faster
Anna: merged, conflicts: 0
labels: [Kunde, Customer]
states: [Done, Pay, SendOrder]
VALUE: base: "Customer"@en | ours: "Client"@en | theirs: "Buyer"@en
now: Client
same content: true
```

## Where to go next

- [Checking and simulating a model](CHECK_AND_SIMULATE.md): find the mistakes in a model from another tool, and how long
  the process takes.
- The README on [files and servers](../README.md#files-and-other-places) and on
  [merging](../README.md#merging-models-and-git).
