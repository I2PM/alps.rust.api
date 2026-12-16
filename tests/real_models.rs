//! Real models compared with the reference, for folders that are not part of the conformance suite. Set ALPS_COMPARE
//! to "<models folder>=<expected folder>" pairs separated by ';'; the expected folders are written by the suite's
//! generator: java -cp "<alps-java-api-all.jar>;<alps-sisi.jar>" generator/Generate.java --models <models> <expected>
//! Every file the library implements so far is produced and compared (see common::IMPLEMENTED).

mod common;

use std::path::Path;

#[test]
fn real_models_read_as_the_reference() {
    let compare = std::env::var("ALPS_COMPARE").unwrap_or_default();
    let mut problems = Vec::new();
    let mut count = 0;
    for pair in compare.split(';').filter(|p| !p.is_empty()) {
        let Some((models, expected)) = pair.split_once('=') else {
            panic!("ALPS_COMPARE: not <models>=<expected>: {pair}");
        };
        let (models, expected) = (Path::new(models.trim()), Path::new(expected.trim()));
        // every folder of the reference with a reading.txt is one model, named by its path below the folder
        for file in common::files_below(expected) {
            let Some(relative) = file.strip_suffix("reading.txt") else { continue };
            let relative = relative.trim_end_matches('/');
            let produced = common::model_files(&models.join(relative));
            problems.extend(common::compare(relative, &expected.join(relative), &produced));
            count += 1;
        }
    }
    if compare.is_empty() {
        eprintln!("Set ALPS_COMPARE to compare real models with the reference: skipped");
        return;
    }
    eprintln!("real models: {count} models, {} problem(s)", problems.len());
    assert!(count > 0, "no models found");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
