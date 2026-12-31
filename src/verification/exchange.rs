//! The message exchanges of a model.

use super::names;
use crate::element::{ElementView, PassElement, ProcessModel};
use crate::state::ViewType;
use crate::vocabulary::{alps, standard_pass as sp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExchangeType {
    Standard,
    Abstract,
    Finalized,
}

/// A message exchange. The message is `None` if the model leaves it out.
#[derive(Debug, Clone)]
pub(super) struct Exchange {
    pub(super) element: PassElement,
    pub(super) kind: ExchangeType,
    pub(super) sender: PassElement,
    pub(super) receiver: PassElement,
    pub(super) message: Option<PassElement>,
}

/// A message exchange as the model states it; it can leave out the sender and the receiver too.
pub(super) struct StatedExchange {
    pub(super) element: PassElement,
    pub(super) kind: ExchangeType,
    pub(super) sender: Option<PassElement>,
    pub(super) receiver: Option<PassElement>,
    pub(super) message: Option<PassElement>,
}

impl Exchange {
    pub(super) fn of(model: &ProcessModel) -> Vec<StatedExchange> {
        let mut result = Vec::new();
        for e in model.elements() {
            let kind = match Self::legacy_type(&e) {
                Some(kind) => kind,
                None if e.view_type() != ViewType::MessageExchange => continue,
                None if e.has_type(alps::FinalizedMessageExchange) => ExchangeType::Finalized,
                None if e.has_type(alps::AbstractMessageExchange) => ExchangeType::Abstract,
                None => ExchangeType::Standard,
            };
            let first = |property| e.related(property).into_iter().next();
            result.push(StatedExchange {
                kind,
                sender: first(sp::hasSender),
                receiver: first(sp::hasReceiver),
                message: first(sp::hasMessageType),
                element: e,
            });
        }
        result
    }

    /// The type of an exchange as older Visio exports wrote it, with names the ontology does not have; else `None`.
    pub(super) fn legacy_type(e: &PassElement) -> Option<ExchangeType> {
        for t in e.type_iris() {
            if let Some(name) = t.strip_prefix(sp::NS) {
                match name {
                    "AbstractMessageExchange" | "AbstractMessageConnector" => return Some(ExchangeType::Abstract),
                    "FinalizedMessageExchange" | "FinalizedMessageConnector" => return Some(ExchangeType::Finalized),
                    _ => {}
                }
            }
            match t.strip_prefix(alps::NS) {
                Some("AbstractMessageConnector") => return Some(ExchangeType::Abstract),
                Some("FinalizedMessageConnector") => return Some(ExchangeType::Finalized),
                _ => {}
            }
        }
        None
    }

    pub(super) fn connects(&self, one: &str, other: &str) -> bool {
        let (from, to) = (self.sender.iri(), self.receiver.iri());
        from == one && to == other || from == other && to == one
    }

    pub(super) fn message_name(&self) -> String {
        self.message.as_ref().map_or("a message".to_string(), names::quoted)
    }
}

/// A typed view as a plain element.
pub(super) fn element(e: &impl ElementView) -> PassElement {
    e.as_element().clone()
}
