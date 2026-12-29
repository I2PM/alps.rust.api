//! The element views: [`PassElement`] for any element, and one type per kind of element ([`Subject`], [`State`],
//! ...) that dereferences to it.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;

use crate::document::PassDocument;
use crate::error::{Error, Result};
use crate::kinds::{
    AlpsTransitionType, BehaviorKind, ConditionKind, LayerKind, StateKind, SubjectKind, TransitionKind,
};
use crate::state::{State as DocState, ViewType, is_container};
use crate::term::RdfTerm;

mod sealed {
    pub trait Sealed {}
}

/// A view of an element: [`PassElement`] or one of the typed views ([`Subject`], [`State`], ...). Used to ask for
/// elements of a kind, as in `doc.elements_of::<Subject>()` or `element.cast::<State>()`.
pub trait ElementView: sealed::Sealed + Clone + fmt::Debug + fmt::Display + Sized {
    /// Whether an element with this view type can be seen through this view.
    fn accepts(view: ViewType) -> bool;

    /// The view of an element (the library only wraps elements the view accepts).
    #[doc(hidden)]
    fn wrap(element: PassElement) -> Self;

    /// The generic element behind the view.
    fn as_element(&self) -> &PassElement;
}

/// Any element of a PASS document. The typed views ([`Subject`], [`State`], ...) dereference to it, so everything
/// here works on them, too.
///
/// An element is a cheap handle (the document and the IRI): every method reads the document, so changes are visible
/// at once through all handles. Reads go through the inferred graph, so links can be read from both ends and types
/// respect the class hierarchy. Lists are new lists, sorted by IRI; missing values are `None`.
#[derive(Clone)]
pub struct PassElement {
    doc: PassDocument,
    node: RdfTerm,
}

impl PassElement {
    pub(crate) fn new(doc: PassDocument, node: RdfTerm) -> Self {
        PassElement { doc, node }
    }

    pub(crate) fn read<R>(&self, f: impl FnOnce(&DocState, &RdfTerm) -> R) -> R {
        let state = self.doc.lock();
        f(&state, &self.node)
    }

    pub(crate) fn write<R>(&self, f: impl FnOnce(&mut DocState, &RdfTerm) -> R) -> R {
        let mut state = self.doc.lock();
        f(&mut state, &self.node)
    }

    pub(crate) fn wrap_all<T: ElementView>(&self, nodes: Vec<RdfTerm>) -> Vec<T> {
        nodes.into_iter().map(|n| T::wrap(PassElement::new(self.doc.clone(), n))).collect()
    }

    pub(crate) fn wrap_one<T: ElementView>(&self, node: Option<RdfTerm>) -> Option<T> {
        node.map(|n| T::wrap(PassElement::new(self.doc.clone(), n)))
    }

    /// Checks that another element belongs to the same document.
    pub(crate) fn own<'a>(&self, other: &'a PassElement) -> Result<&'a RdfTerm> {
        if other.doc.same_document(&self.doc) {
            Ok(&other.node)
        } else {
            Err(Error::InvalidArgument(format!("{other} belongs to another document")))
        }
    }

    pub(crate) fn own_opt<'a>(&self, other: Option<&'a PassElement>) -> Result<Option<&'a RdfTerm>> {
        other.map(|o| self.own(o)).transpose()
    }

    /// The document the element belongs to.
    pub fn document(&self) -> &PassDocument {
        &self.doc
    }

    /// The element's IRI.
    pub fn iri(&self) -> &str {
        self.node.value()
    }

    /// The element's node, for direct work with the graph.
    pub fn node(&self) -> &RdfTerm {
        &self.node
    }

    /// Which typed view the element has (from its most specific type).
    pub fn view_type(&self) -> ViewType {
        self.read(|s, n| s.view(n))
    }

    /// The element as a typed view, if it is of that kind: `element.cast::<Subject>()`.
    pub fn cast<T: ElementView>(&self) -> Option<T> {
        T::accepts(self.view_type()).then(|| T::wrap(self.clone()))
    }

    // ---------------------------------------------------------------- basic data

    /// The model component ID (hasModelComponentID).
    pub fn id(&self) -> Option<String> {
        self.read(|s, n| s.string_of(n, crate::standard_pass::hasModelComponentID))
    }

    /// Sets the model component ID; `None` removes it. The IRI does not change.
    pub fn set_id(&self, id: Option<&str>) {
        self.write(|s, n| s.set_string(n, crate::standard_pass::hasModelComponentID, id));
    }

    /// All labels (hasModelComponentLabel) as (language tag, text), "" for untagged; per language the smallest
    /// text; sorted by language.
    pub fn labels(&self) -> Vec<(String, String)> {
        self.read(|s, n| s.labels(n))
    }

    /// The label to show: English if present, else untagged, else any; empty if the element has no label
    /// ([`labels`](Self::labels) is then empty).
    pub fn label(&self) -> String {
        self.read(|s, n| s.label(n)).unwrap_or_default()
    }

    /// Sets the label for one language ("" for untagged), replacing any previous label in that language; `None`
    /// only removes it.
    pub fn set_label(&self, text: Option<&str>, language: &str) {
        self.write(|s, n| s.set_label(n, text, language));
    }

    /// The hasModelComponentComment value.
    pub fn comment(&self) -> Option<String> {
        self.read(|s, n| s.string_of(n, crate::standard_pass::hasModelComponentComment))
    }

    /// Sets the hasModelComponentComment value; `None` removes it.
    pub fn set_comment(&self, text: Option<&str>) {
        self.write(|s, n| s.set_string(n, crate::standard_pass::hasModelComponentComment, text));
    }

    /// The IRIs of the types stated for this element in the document (not inferred ones; see
    /// [`has_type`](Self::has_type)), sorted.
    pub fn type_iris(&self) -> Vec<String> {
        self.read(|s, n| s.type_iris(n))
    }

    /// Whether the element has this type, directly or through the ontologies' class hierarchy.
    pub fn has_type(&self, type_iri: &str) -> bool {
        self.read(|s, n| s.is(n, type_iri))
    }

    /// The elements that contain this one directly (contains, belongsTo, containsBehavior).
    pub fn containers(&self) -> Vec<PassElement> {
        let nodes = self.read(|s, n| s.containers(n));
        self.wrap_all(nodes)
    }

    // ---------------------------------------------------------------- generic property access

    /// The lexical forms of all literal values of a property, e.g. a SimpleSim duration, sorted.
    pub fn values(&self, property_iri: &str) -> Vec<String> {
        self.read(|s, n| s.values(n, &RdfTerm::iri(property_iri)))
    }

    /// The first (smallest) literal value of a property.
    pub fn value(&self, property_iri: &str) -> Option<String> {
        self.values(property_iri).into_iter().next()
    }

    /// All literal values the document states for this element, as (property IRI, values), both sorted.
    pub fn literals(&self) -> Vec<(String, Vec<String>)> {
        self.read(|s, n| s.literals(n))
    }

    /// The elements this element points to with a property (in either stated direction).
    pub fn related(&self, property_iri: &str) -> Vec<PassElement> {
        let nodes = self.read(|s, n| s.objects_of(n, &RdfTerm::iri(property_iri), crate::state::any));
        self.wrap_all(nodes)
    }

    // ---------------------------------------------------------------- generic editing

    /// Replaces all values of a property with one literal (without a datatype a plain string); `None` removes the
    /// values.
    pub fn set_value(&self, property_iri: &str, value: Option<&str>, datatype_iri: Option<&str>) {
        self.write(|s, n| s.set_value(n, property_iri, value, datatype_iri));
    }

    /// Adds a link to another element of the same document; the reverse of an inverse property is read
    /// automatically.
    pub fn add_related(&self, property_iri: &str, target: &PassElement) -> Result<()> {
        let target = self.own(target)?;
        self.write(|s, n| s.add(n, &RdfTerm::iri(property_iri), target));
        Ok(())
    }

    /// Removes the link to target, in whichever direction or sub-property the document states it.
    pub fn remove_related(&self, property_iri: &str, target: &PassElement) -> Result<()> {
        let target = self.own(target)?;
        self.write(|s, n| s.remove_links(Some(n), property_iri, Some(target)));
        Ok(())
    }

    /// Adds a type (rdf:type).
    pub fn add_type(&self, type_iri: &str) {
        self.write(|s, n| s.add(n, &RdfTerm::iri(crate::internal::inference::RDF_TYPE), &RdfTerm::iri(type_iri)));
    }

    /// Removes a type the document states; inferred types cannot be removed.
    pub fn remove_type(&self, type_iri: &str) {
        self.write(|s, n| s.remove(n, &RdfTerm::iri(crate::internal::inference::RDF_TYPE), &RdfTerm::iri(type_iri)));
    }

    /// Removes this element from the document, with the parts that only exist for it, and every statement that
    /// refers to any of them: a subject takes its behaviors and message exchanges, a behavior its states,
    /// transitions and conditions, a state its transitions, a message its exchanges and payload descriptions.
    /// Handles of deleted elements must not be used afterwards.
    pub fn delete(&self) {
        self.write(|s, n| s.delete(n));
    }
}

impl sealed::Sealed for PassElement {}

impl ElementView for PassElement {
    fn accepts(_: ViewType) -> bool {
        true
    }

    fn wrap(element: PassElement) -> Self {
        element
    }

    fn as_element(&self) -> &PassElement {
        self
    }
}

/// Handles are equal when they show the same IRI of the same document.
impl PartialEq for PassElement {
    fn eq(&self, other: &Self) -> bool {
        self.node == other.node && self.doc.same_document(&other.doc)
    }
}

impl Eq for PassElement {}

impl Hash for PassElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.node.hash(state);
    }
}

/// `ViewType(iri)`, e.g. `Subject(http://example.org/m#Clerk)`.
impl fmt::Display for PassElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({})", self.view_type().name(), self.iri())
    }
}

impl fmt::Debug for PassElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

macro_rules! view {
    ($(#[$m:meta])* $name:ident($inner:ty), $accepts:expr, |$e:ident| $wrap:expr) => {
        $(#[$m])*
        #[derive(Clone, PartialEq, Eq, Hash)]
        pub struct $name($inner);

        impl Deref for $name {
            type Target = $inner;

            fn deref(&self) -> &$inner {
                &self.0
            }
        }

        impl sealed::Sealed for $name {}

        impl ElementView for $name {
            fn accepts(view: ViewType) -> bool {
                let accepts: fn(ViewType) -> bool = $accepts;
                accepts(view)
            }

            fn wrap($e: PassElement) -> Self {
                $wrap
            }

            fn as_element(&self) -> &PassElement {
                self
            }
        }

        impl From<$name> for PassElement {
            fn from(view: $name) -> PassElement {
                view.as_element().clone()
            }
        }

        impl AsRef<PassElement> for $name {
            fn as_ref(&self) -> &PassElement {
                self.as_element()
            }
        }

        /// `Type(iri)`, e.g. `Subject(http://example.org/m#Clerk)`.
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.iri())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(self, f)
            }
        }
    };
}

// ---------------------------------------------------------------- containers

view! {
    /// A process model or a layer: holds subjects, message specifications and message exchanges.
    /// [`ProcessModel`] and [`ModelLayer`] dereference to it.
    InteractionContainer(PassElement), is_container, |e| InteractionContainer(e)
}

impl InteractionContainer {
    /// The elements the container lists directly (contains).
    pub fn contents(&self) -> Vec<PassElement> {
        let nodes = self.read(|s, n| s.contents(n));
        self.wrap_all(nodes)
    }

    /// The subjects of the container: those a layer lists directly; all of a process model's (see
    /// [`ProcessModel::subjects`]).
    pub fn subjects(&self) -> Vec<Subject> {
        let nodes = self.read(|s, n| s.container_subjects(n));
        self.wrap_all(nodes)
    }

    /// The message specifications (message types) of the container (a model's: all of them).
    pub fn message_specifications(&self) -> Vec<MessageSpecification> {
        let nodes = self.read(|s, n| s.container_message_specifications(n));
        self.wrap_all(nodes)
    }

    /// The message exchanges of the container (a model's: all of them).
    pub fn message_exchanges(&self) -> Vec<MessageExchange> {
        let nodes = self.read(|s, n| s.container_message_exchanges(n));
        self.wrap_all(nodes)
    }

    /// Adds a new subject of a kind ([`SubjectKind::FullySpecified`] for an ordinary subject).
    pub fn create_subject(&self, id: &str, kind: SubjectKind) -> Result<Subject> {
        let node = self.write(|s, n| s.create_subject(n, id, kind))?;
        Ok(Subject::wrap(PassElement::new(self.document().clone(), node)))
    }

    /// Adds a new message specification (a message type).
    pub fn create_message_specification(&self, id: &str) -> Result<MessageSpecification> {
        let node = self.write(|s, n| s.create_message_specification(n, id))?;
        Ok(MessageSpecification::wrap(PassElement::new(self.document().clone(), node)))
    }

    /// Adds a new message exchange: sender may send message to receiver.
    pub fn create_message_exchange(
        &self,
        id: &str,
        sender: &Subject,
        receiver: &Subject,
        message: &MessageSpecification,
    ) -> Result<MessageExchange> {
        let (sender, receiver, message) = (self.own(sender)?, self.own(receiver)?, self.own(message)?);
        let node = self.write(|s, n| s.create_message_exchange(n, id, sender, receiver, message))?;
        Ok(MessageExchange::wrap(PassElement::new(self.document().clone(), node)))
    }
}

view! {
    /// A PASS process model (pass:PASSProcessModel).
    ProcessModel(InteractionContainer), |v| v == ViewType::ProcessModel, |e| ProcessModel(InteractionContainer(e))
}

impl ProcessModel {
    /// All elements in this model, directly or through layers and behaviors, sorted by IRI.
    pub fn elements(&self) -> Vec<PassElement> {
        self.elements_of::<PassElement>()
    }

    /// All elements of a kind in this model, directly or through layers and behaviors, sorted by IRI:
    /// `model.elements_of::<State>()`.
    pub fn elements_of<T: ElementView>(&self) -> Vec<T> {
        let nodes = self.read(|s, n| s.model_elements(n, T::accepts));
        self.wrap_all(nodes)
    }

    /// The model's layers.
    pub fn layers(&self) -> Vec<ModelLayer> {
        let nodes = self.read(|s, n| s.layers(n));
        self.wrap_all(nodes)
    }

    /// All subjects of the model, directly or through layers.
    pub fn subjects(&self) -> Vec<Subject> {
        self.elements_of::<Subject>()
    }

    /// All message specifications of the model, directly or through layers.
    pub fn message_specifications(&self) -> Vec<MessageSpecification> {
        self.elements_of::<MessageSpecification>()
    }

    /// All message exchanges of the model, directly or through layers.
    pub fn message_exchanges(&self) -> Vec<MessageExchange> {
        self.elements_of::<MessageExchange>()
    }

    /// The start subjects: named by hasStartSubject or typed StartSubject.
    pub fn start_subjects(&self) -> Vec<Subject> {
        let nodes = self.read(|s, n| s.start_subjects(n));
        self.wrap_all(nodes)
    }

    /// An immutable plain copy of the model for fast runtime use (see [`ProcessSnapshot`](crate::ProcessSnapshot)).
    pub fn snapshot(&self) -> crate::ProcessSnapshot {
        self.read(crate::snapshot::ProcessSnapshot::build)
    }

    /// Adds a new layer to this model ([`LayerKind::Standard`] for a plain one).
    pub fn create_layer(&self, id: &str, kind: LayerKind) -> Result<ModelLayer> {
        let node = self.write(|s, n| s.create_layer(n, id, kind))?;
        Ok(ModelLayer::wrap(PassElement::new(self.document().clone(), node)))
    }
}

view! {
    /// An ALPS model layer (alps:ModelLayer).
    ModelLayer(InteractionContainer), |v| v == ViewType::ModelLayer, |e| ModelLayer(InteractionContainer(e))
}

impl ModelLayer {
    /// The layer's kind.
    pub fn kind(&self) -> LayerKind {
        self.read(|s, n| s.layer_kind(n))
    }

    /// The process model the layer belongs to.
    pub fn process_model(&self) -> Option<ProcessModel> {
        let node = self.read(|s, n| s.enclosing_model(n));
        self.wrap_one(node)
    }

    /// The priority number (hasPriorityNumber). A new layer gets the next number in its process model (1 for the
    /// first), as the PASS tools write it.
    pub fn priority(&self) -> Option<i32> {
        self.read(|s, n| s.priority(n))
    }

    /// Sets the priority number, as an xsd:positiveInteger, replacing the previous one; `None` removes it.
    pub fn set_priority(&self, priority: Option<i32>) {
        self.write(|s, n| s.set_priority(n, priority));
    }

    /// The layers this one extends (alps:extends).
    pub fn extended_layers(&self) -> Vec<ModelLayer> {
        let nodes = self.read(|s, n| s.extended_layers(n));
        self.wrap_all(nodes)
    }

    /// The layers this one guards (alps:guardsLayer).
    pub fn guarded_layers(&self) -> Vec<ModelLayer> {
        let nodes = self.read(|s, n| s.guarded_layers(n));
        self.wrap_all(nodes)
    }
}

// ---------------------------------------------------------------- subjects and behaviors

view! {
    /// A subject (pass:Subject).
    Subject(PassElement), |v| v == ViewType::Subject, |e| Subject(e)
}

impl Subject {
    /// The subject's kind.
    pub fn kind(&self) -> SubjectKind {
        self.read(|s, n| s.subject_kind(n))
    }

    /// Whether it is a FullySpecifiedSubject.
    pub fn is_fully_specified(&self) -> bool {
        self.has_type(crate::standard_pass::FullySpecifiedSubject)
    }

    /// Whether it is a start subject (typed StartSubject or named by its model's hasStartSubject).
    pub fn is_start_subject(&self) -> bool {
        self.read(|s, n| s.is_start_subject(n))
    }

    /// Makes it a start subject (writing both the StartSubject type and the model's hasStartSubject), or not
    /// (removing both).
    pub fn set_start_subject(&self, value: bool) {
        self.write(|s, n| s.set_start_subject(n, value));
    }

    /// Whether it is a MultiSubject.
    pub fn is_multi_subject(&self) -> bool {
        self.has_type(crate::standard_pass::MultiSubject)
    }

    /// Whether it is an ALPS AbstractSubject.
    pub fn is_abstract(&self) -> bool {
        self.has_type(crate::alps::AbstractSubject)
    }

    /// Whether it is an ALPS FinalizedSubject.
    pub fn is_finalized(&self) -> bool {
        self.has_type(crate::alps::FinalizedSubject)
    }

    /// hasMaximumSubjectInstanceRestriction.
    pub fn maximum_instances(&self) -> Option<i32> {
        self.read(|s, n| s.maximum_instances(n))
    }

    /// Sets hasMaximumSubjectInstanceRestriction, as an xsd:nonNegativeInteger; `None` removes it.
    pub fn set_maximum_instances(&self, value: Option<i32>) {
        self.write(|s, n| s.set_maximum_instances(n, value));
    }

    /// All behaviors of the subject.
    pub fn behaviors(&self) -> Vec<SubjectBehavior> {
        let nodes = self.read(|s, n| s.behaviors(n));
        self.wrap_all(nodes)
    }

    /// The base behavior (containsBaseBehavior).
    pub fn base_behavior(&self) -> Option<SubjectBehavior> {
        let node = self.read(|s, n| s.base_behavior(n));
        self.wrap_one(node)
    }

    /// Adds the subject's base behavior. Fails if it already has one.
    pub fn create_base_behavior(&self, id: &str) -> Result<SubjectBehavior> {
        self.create_behavior(id, BehaviorKind::Base)
    }

    /// Adds a behavior of the given kind ([`BehaviorKind::Base`] is the same as
    /// [`create_base_behavior`](Self::create_base_behavior)).
    pub fn create_behavior(&self, id: &str, kind: BehaviorKind) -> Result<SubjectBehavior> {
        let name = self.to_string();
        let node = self.write(|s, n| s.create_behavior(n, id, kind, &name))?;
        Ok(SubjectBehavior::wrap(PassElement::new(self.document().clone(), node)))
    }

    /// The message exchanges the subject receives.
    pub fn incoming_message_exchanges(&self) -> Vec<MessageExchange> {
        let nodes = self.read(|s, n| s.incoming_exchanges(n));
        self.wrap_all(nodes)
    }

    /// The message exchanges the subject sends.
    pub fn outgoing_message_exchanges(&self) -> Vec<MessageExchange> {
        let nodes = self.read(|s, n| s.outgoing_exchanges(n));
        self.wrap_all(nodes)
    }

    /// The subject this one extends (alps:extends).
    pub fn extended_subject(&self) -> Option<Subject> {
        let node = self.read(|s, n| s.extended_subject(n));
        self.wrap_one(node)
    }

    /// Sets the subject this one extends; `None` removes it.
    pub fn set_extended_subject(&self, target: Option<&Subject>) -> Result<()> {
        let target = self.own_opt(target.map(|t| t.as_element()))?;
        self.write(|s, n| s.set_extended_subject(n, target));
        Ok(())
    }

    /// The subjects this one implements (alps:implements).
    pub fn implemented_subjects(&self) -> Vec<Subject> {
        let nodes = self.read(|s, n| s.implemented_subjects(n));
        self.wrap_all(nodes)
    }

    /// The subject this interface subject references (references).
    pub fn referenced_subject(&self) -> Option<Subject> {
        let node = self.read(|s, n| s.referenced_subject(n));
        self.wrap_one(node)
    }

    /// Sets the subject this interface subject references; `None` removes it.
    pub fn set_referenced_subject(&self, target: Option<&Subject>) -> Result<()> {
        let target = self.own_opt(target.map(|t| t.as_element()))?;
        self.write(|s, n| s.set_referenced_subject(n, target));
        Ok(())
    }

    /// The member subjects of a subject group.
    pub fn members(&self) -> Vec<Subject> {
        let nodes = self.read(|s, n| s.members(n));
        self.wrap_all(nodes)
    }
}

view! {
    /// A subject behavior (pass:SubjectBehavior).
    SubjectBehavior(PassElement), |v| v == ViewType::SubjectBehavior, |e| SubjectBehavior(e)
}

impl SubjectBehavior {
    /// The behavior's kind; a behavior its subject names with containsBaseBehavior is [`BehaviorKind::Base`].
    pub fn kind(&self) -> BehaviorKind {
        self.read(|s, n| s.behavior_kind(n))
    }

    /// The subject the behavior belongs to. Tools also list the behavior of an extension in the subject it extends, for
    /// tools that only know standard PASS: it belongs to the extension then.
    pub fn subject(&self) -> Option<Subject> {
        let node = self.read(|s, n| s.behavior_subject(n));
        self.wrap_one(node)
    }

    /// The priority number (hasPriorityNumber). New behaviors get 1, as the PASS tools write it.
    pub fn priority(&self) -> Option<i32> {
        self.read(|s, n| s.priority(n))
    }

    /// Sets the priority number, as an xsd:positiveInteger, replacing the previous one; `None` removes it.
    pub fn set_priority(&self, priority: Option<i32>) {
        self.write(|s, n| s.set_priority(n, priority));
    }

    /// The states of the behavior.
    pub fn states(&self) -> Vec<State> {
        let nodes = self.read(|s, n| s.states(n));
        self.wrap_all(nodes)
    }

    /// The transitions of the behavior.
    pub fn transitions(&self) -> Vec<Transition> {
        let nodes = self.read(|s, n| s.transitions(n));
        self.wrap_all(nodes)
    }

    /// The initial state (hasInitialState, else a state typed InitialStateOfBehavior).
    pub fn initial_state(&self) -> Option<State> {
        let node = self.read(|s, n| s.initial_state(n));
        self.wrap_one(node)
    }

    /// The end states.
    pub fn end_states(&self) -> Vec<State> {
        let nodes = self.read(|s, n| s.end_states(n));
        self.wrap_all(nodes)
    }

    /// The states a guard behavior guards.
    pub fn guarded_states(&self) -> Vec<State> {
        let nodes = self.read(|s, n| s.guarded_states(n));
        self.wrap_all(nodes)
    }

    /// The behaviors a guard behavior guards.
    pub fn guarded_behaviors(&self) -> Vec<SubjectBehavior> {
        let nodes = self.read(|s, n| s.guarded_behaviors(n));
        self.wrap_all(nodes)
    }

    /// Adds a state. The first state of a behavior becomes its initial state. [`StateKind::Other`] cannot be
    /// created.
    pub fn create_state(&self, id: &str, kind: StateKind) -> Result<State> {
        let node = self.write(|s, n| s.create_state(n, id, kind))?;
        Ok(State::wrap(PassElement::new(self.document().clone(), node)))
    }

    /// Adds a transition. Without a kind, it follows from the source state: send states get send transitions,
    /// receive states receive transitions, all others do transitions. [`TransitionKind::Time`] creates a day-time
    /// timer transition.
    pub fn create_transition(
        &self,
        id: &str,
        source: &State,
        target: &State,
        kind: Option<TransitionKind>,
    ) -> Result<Transition> {
        let (source, target) = (self.own(source)?, self.own(target)?);
        let node = self.write(|s, n| s.create_transition(n, id, source, target, kind))?;
        Ok(Transition::wrap(PassElement::new(self.document().clone(), node)))
    }
}

// ---------------------------------------------------------------- states, transitions, conditions

view! {
    /// A state of a behavior (pass:State).
    State(PassElement), |v| v == ViewType::State, |e| State(e)
}

impl State {
    /// The state's kind.
    pub fn kind(&self) -> StateKind {
        self.read(|s, n| s.state_kind(n))
    }

    /// The behavior the state belongs to.
    pub fn behavior(&self) -> Option<SubjectBehavior> {
        let node = self.read(|s, n| s.enclosing_behavior(n));
        self.wrap_one(node)
    }

    /// Whether it is the initial state of its behavior.
    pub fn is_initial_state(&self) -> bool {
        self.read(|s, n| s.is_initial_state(n))
    }

    /// Makes this state the initial state of its behavior (replacing the previous one), or removes that role. Fails
    /// to set it for a state that belongs to no behavior.
    pub fn set_initial_state(&self, value: bool) -> Result<()> {
        let name = self.to_string();
        self.write(|s, n| s.set_initial_state(n, value, &name))
    }

    /// Whether it is an end state.
    pub fn is_end_state(&self) -> bool {
        self.read(|s, n| s.is_end_state(n))
    }

    /// Makes it an end state (writing the EndState type and the behavior's hasEndState link), or not. Fails to set
    /// it for a state that belongs to no behavior.
    pub fn set_end_state(&self, value: bool) -> Result<()> {
        let name = self.to_string();
        self.write(|s, n| s.set_end_state(n, value, &name))
    }

    /// Whether it is an ALPS AbstractState.
    pub fn is_abstract(&self) -> bool {
        self.has_type(crate::alps::AbstractState)
    }

    /// Whether it is an ALPS FinalizedState.
    pub fn is_finalized(&self) -> bool {
        self.has_type(crate::alps::FinalizedState)
    }

    /// The transitions leaving the state.
    pub fn outgoing_transitions(&self) -> Vec<Transition> {
        let nodes = self.read(|s, n| s.outgoing_transitions(n));
        self.wrap_all(nodes)
    }

    /// The transitions entering the state.
    pub fn incoming_transitions(&self) -> Vec<Transition> {
        let nodes = self.read(|s, n| s.incoming_transitions(n));
        self.wrap_all(nodes)
    }

    /// The function specification (hasFunctionSpecification).
    pub fn function_specification(&self) -> Option<PassElement> {
        let node = self.read(|s, n| s.function_specification(n));
        self.wrap_one(node)
    }

    /// The macro behavior a macro state references.
    pub fn macro_behavior(&self) -> Option<SubjectBehavior> {
        let node = self.read(|s, n| s.macro_behavior(n));
        self.wrap_one(node)
    }

    /// The state a state reference references.
    pub fn referenced_state(&self) -> Option<State> {
        let node = self.read(|s, n| s.referenced_state(n));
        self.wrap_one(node)
    }

    /// The states inside a choice segment (path) or group state.
    pub fn inner_states(&self) -> Vec<State> {
        let nodes = self.read(|s, n| s.inner_states(n));
        self.wrap_all(nodes)
    }

    /// The initial inner state of a choice segment path or group state.
    pub fn initial_inner_state(&self) -> Option<State> {
        let node = self.read(|s, n| s.initial_inner_state(n));
        self.wrap_one(node)
    }
}

view! {
    /// A transition condition (pass:TransitionCondition).
    TransitionCondition(PassElement), |v| v == ViewType::TransitionCondition, |e| TransitionCondition(e)
}

impl TransitionCondition {
    /// The condition's kind.
    pub fn kind(&self) -> ConditionKind {
        self.read(|s, n| s.condition_kind(n))
    }

    /// The transition that has this condition.
    pub fn transition(&self) -> Option<Transition> {
        let node = self.read(|s, n| s.condition_transition(n));
        self.wrap_one(node)
    }

    /// The message sent or received.
    pub fn message_type(&self) -> Option<MessageSpecification> {
        let node = self.read(|s, n| s.condition_message_type(n));
        self.wrap_one(node)
    }

    /// The subject the message is sent to or received from.
    pub fn partner(&self) -> Option<Subject> {
        let node = self.read(|s, n| s.condition_partner(n));
        self.wrap_one(node)
    }

    /// The message exchange the condition requires.
    pub fn message_exchange(&self) -> Option<MessageExchange> {
        let node = self.read(|s, n| s.condition_exchange(n));
        self.wrap_one(node)
    }

    /// The timeout as written (the first time value property that has a value).
    pub fn timeout(&self) -> Option<String> {
        self.read(|s, n| s.condition_timeout(n))
    }

    /// The lower bound of a multi send or receive.
    pub fn multi_lower_bound(&self) -> Option<i32> {
        self.read(|s, n| s.multi_lower_bound(n))
    }

    /// The upper bound of a multi send or receive.
    pub fn multi_upper_bound(&self) -> Option<i32> {
        self.read(|s, n| s.multi_upper_bound(n))
    }
}

view! {
    /// A transition between two states (pass:Transition).
    Transition(PassElement), |v| v == ViewType::Transition, |e| Transition(e)
}

impl Transition {
    /// The transition's kind.
    pub fn kind(&self) -> TransitionKind {
        self.read(|s, n| s.transition_kind(n))
    }

    /// The ALPS transition type.
    pub fn alps_type(&self) -> AlpsTransitionType {
        self.read(|s, n| s.alps_type(n))
    }

    /// The behavior the transition belongs to.
    pub fn behavior(&self) -> Option<SubjectBehavior> {
        let node = self.read(|s, n| s.enclosing_behavior(n));
        self.wrap_one(node)
    }

    /// The priority number (hasPriorityNumber).
    pub fn priority(&self) -> Option<i32> {
        self.read(|s, n| s.priority(n))
    }

    /// Sets the priority number, as an xsd:positiveInteger, replacing the previous one; `None` removes it.
    pub fn set_priority(&self, priority: Option<i32>) {
        self.write(|s, n| s.set_priority(n, priority));
    }

    /// The source state.
    pub fn source(&self) -> Option<State> {
        let node = self.read(|s, n| s.source(n));
        self.wrap_one(node)
    }

    /// Sets the source state: removes both directions of the old link and writes hasSourceState; `None` only
    /// removes it.
    pub fn set_source(&self, state: Option<&State>) -> Result<()> {
        let state = self.own_opt(state.map(|s| s.as_element()))?;
        self.write(|s, n| s.set_source(n, state));
        Ok(())
    }

    /// The target state.
    pub fn target(&self) -> Option<State> {
        let node = self.read(|s, n| s.target(n));
        self.wrap_one(node)
    }

    /// Sets the target state: removes both directions of the old link and writes hasTargetState; `None` only
    /// removes it.
    pub fn set_target(&self, state: Option<&State>) -> Result<()> {
        let state = self.own_opt(state.map(|s| s.as_element()))?;
        self.write(|s, n| s.set_target(n, state));
        Ok(())
    }

    /// The transition condition.
    pub fn condition(&self) -> Option<TransitionCondition> {
        let node = self.read(|s, n| s.condition(n));
        self.wrap_one(node)
    }

    /// The message the condition names.
    pub fn message_type(&self) -> Option<MessageSpecification> {
        let node = self.read(|s, n| s.transition_message_type(n));
        self.wrap_one(node)
    }

    /// The partner subject the condition names.
    pub fn partner(&self) -> Option<Subject> {
        let node = self.read(|s, n| s.transition_partner(n));
        self.wrap_one(node)
    }

    /// The timeout the condition names, as written.
    pub fn timeout(&self) -> Option<String> {
        self.read(|s, n| s.transition_timeout(n))
    }

    /// Sets what a send or receive transition sends or receives, and to or from whom. Writes the transition
    /// condition the PASS tools write, and links it to the matching message exchange (created if there is none).
    /// Fails for other kinds of transition, leaving the model as it was.
    pub fn set_message(&self, partner: Option<&Subject>, message: Option<&MessageSpecification>) -> Result<()> {
        // check the kind and both elements before changing anything, so a rejected call leaves the model as it was
        let kind = self.kind();
        if kind != TransitionKind::Send && kind != TransitionKind::Receive {
            return Err(Error::InvalidOperation(format!(
                "{self} is a {} transition; only send and receive transitions carry messages",
                kind.constant_name()
            )));
        }
        let partner = self.own_opt(partner.map(|p| p.as_element()))?;
        let message = self.own_opt(message.map(|m| m.as_element()))?;
        let name = self.to_string();
        self.write(|s, n| s.set_message(n, partner, message, &name))
    }

    /// Sets the timeout of a time transition, as an ISO 8601 day-time duration (e.g. "PT2H30M"). Fails for other
    /// kinds of transition.
    pub fn set_timeout(&self, duration: &str) -> Result<()> {
        let name = self.to_string();
        self.write(|s, n| s.set_timeout(n, duration, &name))
    }
}

// ---------------------------------------------------------------- messages

view! {
    /// A message specification, a message type (pass:MessageSpecification).
    MessageSpecification(PassElement), |v| v == ViewType::MessageSpecification, |e| MessageSpecification(e)
}

impl MessageSpecification {
    /// The payload descriptions (containsPayloadDescription).
    pub fn payloads(&self) -> Vec<PassElement> {
        let nodes = self.read(|s, n| s.payloads(n));
        self.wrap_all(nodes)
    }

    /// The message exchanges of this message type.
    pub fn exchanges(&self) -> Vec<MessageExchange> {
        let nodes = self.read(|s, n| s.exchanges_of_message(n));
        self.wrap_all(nodes)
    }
}

view! {
    /// A message exchange: a sender may send a message to a receiver (pass:MessageExchange).
    MessageExchange(PassElement), |v| v == ViewType::MessageExchange, |e| MessageExchange(e)
}

impl MessageExchange {
    /// The sending subject.
    pub fn sender(&self) -> Option<Subject> {
        let node = self.read(|s, n| s.exchange_sender(n));
        self.wrap_one(node)
    }

    /// Sets the sending subject, replacing it in both directions; `None` removes it.
    pub fn set_sender(&self, subject: Option<&Subject>) -> Result<()> {
        let subject = self.own_opt(subject.map(|s| s.as_element()))?;
        self.write(|s, n| s.set_sender(n, subject));
        Ok(())
    }

    /// The receiving subject.
    pub fn receiver(&self) -> Option<Subject> {
        let node = self.read(|s, n| s.exchange_receiver(n));
        self.wrap_one(node)
    }

    /// Sets the receiving subject, replacing it in both directions; `None` removes it.
    pub fn set_receiver(&self, subject: Option<&Subject>) -> Result<()> {
        let subject = self.own_opt(subject.map(|s| s.as_element()))?;
        self.write(|s, n| s.set_receiver(n, subject));
        Ok(())
    }

    /// The message type.
    pub fn message_type(&self) -> Option<MessageSpecification> {
        let node = self.read(|s, n| s.exchange_message_type(n));
        self.wrap_one(node)
    }

    /// Sets the message type; `None` removes it.
    pub fn set_message_type(&self, message: Option<&MessageSpecification>) -> Result<()> {
        let message = self.own_opt(message.map(|m| m.as_element()))?;
        self.write(|s, n| s.set_message_type(n, message));
        Ok(())
    }
}
