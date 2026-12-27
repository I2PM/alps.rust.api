//! The last part of docs/WORKING_TOGETHER.md: a model on a server. It needs the cargo feature `http` and a server of
//! your own, so no test runs it, but it is compiled with `cargo test --features http`. Put your server's address and
//! your model's IRI into it; the login comes from the environment variables MODELS_USER and MODELS_PASSWORD:
//! `cargo run --features http --example on_a_server -- <model file>`.

use alps_api::{HttpLocation, LoadOptions, Login, PassDocument};

fn main() -> alps_api::Result<()> {
    let file = std::env::args().nth(1).unwrap_or_else(|| "order-process.ttl".to_string());
    let doc = PassDocument::load(file)?;
    let user = std::env::var("MODELS_USER").expect("set MODELS_USER");
    let password = std::env::var("MODELS_PASSWORD").expect("set MODELS_PASSWORD");

    // [server]
    let location = HttpLocation::graph("https://example.org/models/data", "http://example.org/order")?
        .with_credentials(Login::basic(&user, &password)?);
    doc.save_as(location.clone())?; // put the model there
    let shared = PassDocument::open_at(location, &LoadOptions::default())?; // and from now on work as with a file
    shared.save_back()?;
    // [/server]
    Ok(())
}
