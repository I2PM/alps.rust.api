//! The entry points of the verification.

use std::collections::{HashMap, HashSet, VecDeque};

use super::context::{Context, implemented};
use super::extensions::{self, Combined, is_named};
use super::finding::{FindingElement, Mode};
use super::linked_set::LinkedSet;
use super::names::quoted;
use super::report::VerificationReport;
use super::subject_check;
use crate::document::PassDocument;
use crate::element::ProcessModel;
use crate::error::{Error, Result};
use crate::sisi::java::OrderedMap;

/// The stack of the thread a check runs on: nested macros and choice segments are followed recursively. Only what is
/// used needs memory.
const STACK_SIZE: usize = if cfg!(target_pointer_width = "64") { 256 * 1024 * 1024 } else { 64 * 1024 * 1024 };

/// Checks whether a model keeps the rules of the abstract model (specification) it implements.
///
/// # Errors
///
/// As [`verify_all`].
pub fn verify(specification: &ProcessModel, implementation: &ProcessModel, mode: Mode) -> Result<VerificationReport> {
    let mut reports = verify_all(std::slice::from_ref(specification), implementation, mode, &[])?;
    Ok(reports.remove(0))
}

/// Checks a model against one or several specifications, which may implement each other (rule C1). Links count through
/// the models between: if I implements C, and C implements B, then I is checked against B as well.
///
/// `without` names layers to leave out, in any of the models, by their IRI, ID or label. Normally all extension layers of
/// a model apply together; this is for variants that are never used at the same time.
///
/// Returns the reports of the implementing model, one per specification in the given order, and then those of every
/// specification that implements another one of them.
///
/// # Errors
///
/// [`Error::InvalidArgument`] if no specification is given, a model is given twice or no longer in its document, or no
/// model has a layer to leave out.
pub fn verify_all(
    specifications: &[ProcessModel],
    implementation: &ProcessModel,
    mode: Mode,
    without: &[&str],
) -> Result<Vec<VerificationReport>> {
    let mut given = specifications.to_vec();
    given.push(implementation.clone());
    if let Some((_, twice)) = given.iter().enumerate().find(|(i, m)| given[..*i].contains(m)) {
        return Err(Error::InvalidArgument(format!("The same model is given twice: {}", twice.iri())));
    }
    if specifications.is_empty() {
        return Err(Error::InvalidArgument("No specification is given".to_string()));
    }
    if let Some(gone) = given.iter().find(|m| !m.document().process_models().contains(m)) {
        return Err(Error::InvalidArgument(format!("The model is no longer in its document: {}", gone.iri())));
    }
    for name in without {
        if !given.iter().flat_map(|m| m.layers()).any(|l| is_named(&l, [*name])) {
            return Err(Error::InvalidArgument(format!("No such layer: {name}")));
        }
    }
    let result = std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("verification".to_string())
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, || check(&given, mode, without))
            .expect("the thread of the verification can be started");
        worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    });
    Ok(result)
}

/// A document with those of the given models that are in it, by their place.
struct Source {
    document: PassDocument,
    models: Vec<usize>,
}

fn check(given: &[ProcessModel], mode: Mode, without: &[&str]) -> Vec<VerificationReport> {
    let mut sources: Vec<Source> = Vec::new();
    for (i, m) in given.iter().enumerate() {
        match sources.iter_mut().find(|s| s.document.same_document(m.document())) {
            Some(source) => source.models.push(i),
            None => sources.push(Source { document: m.document().clone(), models: vec![i] }),
        }
    }
    let last = given.len() - 1;
    let models_of = |s: &Source| s.models.iter().map(|&i| given[i].clone()).collect::<Vec<_>>();
    let combine =
        |s: &Source, names: &HashMap<String, String>| extensions::combine(&s.document, &models_of(s), without, names);
    let mut combined: Vec<Combined> = sources.iter().map(|s| combine(s, &HashMap::new())).collect();
    // Links may lead to elements that extensions of a model in another document have replaced.
    let all_names: Vec<HashMap<String, String>> = combined.iter().map(|c| c.names.clone()).collect();
    for (d, source) in sources.iter().enumerate() {
        let others = all_names.iter().enumerate().filter(|(other, _)| *other != d);
        let names: HashMap<String, String> = others.flat_map(|(_, names)| names.clone()).collect();
        if !names.is_empty() {
            combined[d] = combine(source, &names);
        }
    }
    let mut ready: Vec<PassDocument> = Vec::new();
    for (source, c) in sources.iter().zip(&combined) {
        let specifications: Vec<ProcessModel> =
            source.models.iter().filter(|&&i| i != last).map(|&i| given[i].clone()).collect();
        ready.push(extensions::with_open_targets(&c.document, &models_of(source), &specifications));
    }
    // The document each model is in.
    let home = |i: usize| sources.iter().position(|s| s.models.contains(&i)).unwrap_or(0);
    let current = |ready: &[PassDocument]| -> Vec<ProcessModel> {
        let find = |(i, m)| extensions::same(&ready[home(i)], std::slice::from_ref(m)).remove(0);
        given.iter().enumerate().map(find).collect()
    };
    let mut all = current(&ready);
    if last > 1 {
        let links = links_through_others(&all);
        if !links.is_empty() {
            for copy in &mut ready {
                let own: Vec<_> = links.entries().filter(|(iri, _)| copy.element(iri).is_some()).collect();
                if !own.is_empty() {
                    *copy = extensions::with_links(copy, &own);
                }
            }
            all = current(&ready);
        }
    }
    let mut result = Vec::new();
    for y in (0..=last).rev() {
        for x in 0..last {
            if x == y || y != last && !implements_part_of(&all[y], &all[x]) {
                continue;
            }
            let others = (0..last).filter(|&i| i != x && i != y).map(|i| all[i].clone()).collect();
            let context = Context::new(all[x].clone(), all[y].clone(), mode, others);
            for (model, spec) in [(x, true), (y, false)] {
                let own = iris(&given[model]);
                for r in combined[home(model)].remarks.iter().filter(|r| own.contains(r.element.iri())) {
                    context.add_remark(r, spec);
                }
            }
            context.check_own_specifications();
            subject_check::run(&context);
            let (x, y) = (FindingElement::of(&given[x]), FindingElement::of(&given[y]));
            result.push(VerificationReport::new(x, y, mode, context.into_findings()));
        }
    }
    result
}

fn iris(m: &ProcessModel) -> HashSet<String> {
    m.elements().iter().map(|e| e.iri().to_string()).collect()
}

fn implements_part_of(y: &ProcessModel, x: &ProcessModel) -> bool {
    let own = iris(x);
    y.elements().iter().any(|e| implemented(e).iter().any(|iri| own.contains(iri)))
}

/// For every element what it implements only through elements of the other models.
fn links_through_others(all: &[ProcessModel]) -> OrderedMap<String, LinkedSet<String>> {
    let mut direct: OrderedMap<String, LinkedSet<String>> = OrderedMap::new();
    for e in all.iter().flat_map(|m| m.elements()) {
        let targets = implemented(&e);
        if !targets.is_empty() {
            direct.get_or_add(e.iri().to_string(), LinkedSet::new).extend(targets);
        }
    }
    let mut result = OrderedMap::new();
    for (iri, targets) in direct.entries() {
        let mut seen: LinkedSet<String> = LinkedSet::new();
        let mut todo: VecDeque<&String> = targets.iter().collect();
        while let Some(next) = todo.pop_front() {
            if seen.insert(next.clone()) {
                todo.extend(direct.get(next).into_iter().flatten());
            }
        }
        seen.retain(|t| !targets.contains(t) && t != iri);
        if !seen.is_empty() {
            result.set(iri.clone(), seen);
        }
    }
    result
}

/// The model of a document with the given IRI, ID or label. The name can be left out if the document holds only one
/// model.
///
/// # Errors
///
/// [`Error::InvalidArgument`] if there is no such model, or if the choice is not clear.
pub fn choose(document: &PassDocument, name: Option<&str>) -> Result<ProcessModel> {
    let all = document.process_models();
    let mut found = all.iter().filter(|m| name.is_none_or(|n| is_named(m, [n])));
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one.clone()),
        (first, _) => {
            let what = if first.is_none() { "No such process model" } else { "Several process models, name one" };
            let names: Vec<String> = all.iter().map(|m| format!("{} <{}>", quoted(m), m.iri())).collect();
            Err(Error::InvalidArgument(format!("{what}; the file holds: [{}]", names.join(", "))))
        }
    }
}
