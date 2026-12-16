//! The kinds of elements: enums instead of a type per ontology class.

use std::fmt;
use std::str::FromStr;

use crate::error::Error;
use crate::vocabulary::{alps, standard_pass as sp};

macro_rules! kind_enum {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident = $constant:literal => $class:expr, )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )*
        }

        impl $name {
            /// All kinds, in reading order: when an element has several of the classes, the first kind wins.
            pub const ALL: &'static [$name] = &[$($name::$variant),*];

            /// The name the other PASS libraries and the conformance suite use (e.g. `FULLY_SPECIFIED`).
            pub fn constant_name(self) -> &'static str {
                match self { $($name::$variant => $constant,)* }
            }

            /// The ontology class of the kind (`None` for a kind that stands for "none of them").
            pub fn class_iri(self) -> Option<&'static str> {
                match self { $($name::$variant => $class,)* }
            }
        }

        /// The constant name (e.g. `FULLY_SPECIFIED`).
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.constant_name())
            }
        }

        /// Parses a constant name (e.g. `FULLY_SPECIFIED`) or a Rust name (e.g. `FullySpecified`).
        impl FromStr for $name {
            type Err = Error;

            fn from_str(s: &str) -> Result<Self, Error> {
                $(
                    if s == $constant || s == stringify!($variant) {
                        return Ok($name::$variant);
                    }
                )*
                Err(Error::InvalidArgument(format!("No {} named {}", stringify!($name), s)))
            }
        }
    };
}

kind_enum! {
    /// Kinds of subjects. When a subject has several of the classes, the first kind in this order wins.
    SubjectKind {
        /// alps:GuardExtension
        GuardExtension = "GUARD_EXTENSION" => Some(alps::GuardExtension),
        /// alps:MacroExtension
        MacroExtension = "MACRO_EXTENSION" => Some(alps::MacroExtension),
        /// alps:SubjectExtension
        Extension = "EXTENSION" => Some(alps::SubjectExtension),
        /// pass:InterfaceSubject
        Interface = "INTERFACE" => Some(sp::InterfaceSubject),
        /// alps:SubjectGroup
        Group = "GROUP" => Some(alps::SubjectGroup),
        /// alps:StandAloneMacroSubject
        StandAloneMacro = "STAND_ALONE_MACRO" => Some(alps::StandAloneMacroSubject),
        /// pass:FullySpecifiedSubject
        FullySpecified = "FULLY_SPECIFIED" => Some(sp::FullySpecifiedSubject),
        /// Any other pass:Subject.
        Other = "OTHER" => Some(sp::Subject),
    }
}

kind_enum! {
    /// Kinds of subject behaviors.
    BehaviorKind {
        /// pass:GuardBehavior
        Guard = "GUARD" => Some(sp::GuardBehavior),
        /// pass:MacroBehavior
        Macro = "MACRO" => Some(sp::MacroBehavior),
        /// alps:ExtensionBehavior
        Extension = "EXTENSION" => Some(alps::ExtensionBehavior),
        /// pass:SubjectBaseBehavior (or the behavior a subject names with containsBaseBehavior)
        Base = "BASE" => Some(sp::SubjectBaseBehavior),
        /// Any other pass:SubjectBehavior.
        Other = "OTHER" => Some(sp::SubjectBehavior),
    }
}

kind_enum! {
    /// Kinds of states.
    StateKind {
        /// pass:DoState
        Do = "DO" => Some(sp::DoState),
        /// pass:SendState
        Send = "SEND" => Some(sp::SendState),
        /// pass:ReceiveState
        Receive = "RECEIVE" => Some(sp::ReceiveState),
        /// pass:MacroState
        Macro = "MACRO" => Some(sp::MacroState),
        /// pass:ChoiceSegmentPath
        ChoiceSegmentPath = "CHOICE_SEGMENT_PATH" => Some(sp::ChoiceSegmentPath),
        /// pass:ChoiceSegment
        ChoiceSegment = "CHOICE_SEGMENT" => Some(sp::ChoiceSegment),
        /// pass:GenericReturnToOriginReference
        ReturnToOrigin = "RETURN_TO_ORIGIN" => Some(sp::GenericReturnToOriginReference),
        /// pass:StateReference
        Reference = "REFERENCE" => Some(sp::StateReference),
        /// alps:GroupState
        Group = "GROUP" => Some(alps::GroupState),
        /// alps:StatePlaceHolder
        Placeholder = "PLACEHOLDER" => Some(alps::StatePlaceHolder),
        /// Any other pass:State (cannot be created).
        Other = "OTHER" => Some(sp::State),
    }
}

kind_enum! {
    /// Kinds of transitions.
    TransitionKind {
        /// pass:SendTransition
        Send = "SEND" => Some(sp::SendTransition),
        /// pass:ReceiveTransition
        Receive = "RECEIVE" => Some(sp::ReceiveTransition),
        /// pass:DoTransition
        Do = "DO" => Some(sp::DoTransition),
        /// pass:TimeTransition (created as a pass:DayTimeTimerTransition)
        Time = "TIME" => Some(sp::TimeTransition),
        /// pass:SendingFailedTransition
        SendingFailed = "SENDING_FAILED" => Some(sp::SendingFailedTransition),
        /// pass:UserCancelTransition
        UserCancel = "USER_CANCEL" => Some(sp::UserCancelTransition),
        /// Any other pass:Transition.
        Other = "OTHER" => Some(sp::Transition),
    }
}

kind_enum! {
    /// The ALPS transition types.
    AlpsTransitionType {
        /// alps:AdviceTransitionType
        Advice = "ADVICE" => Some(alps::AdviceTransitionType),
        /// alps:FinalizedTransitionType
        Finalized = "FINALIZED" => Some(alps::FinalizedTransitionType),
        /// alps:PrecedenceTransitionType
        Precedence = "PRECEDENCE" => Some(alps::PrecedenceTransitionType),
        /// alps:TriggerTransitionType
        Trigger = "TRIGGER" => Some(alps::TriggerTransitionType),
        /// alps:FlowRestrictor
        FlowRestrictor = "FLOW_RESTRICTOR" => Some(alps::FlowRestrictor),
        /// None of them.
        None = "NONE" => None,
    }
}

kind_enum! {
    /// Kinds of transition conditions.
    ConditionKind {
        /// pass:SendTransitionCondition
        Send = "SEND" => Some(sp::SendTransitionCondition),
        /// pass:ReceiveTransitionCondition
        Receive = "RECEIVE" => Some(sp::ReceiveTransitionCondition),
        /// pass:DoTransitionCondition
        Do = "DO" => Some(sp::DoTransitionCondition),
        /// pass:SendingFailedCondition
        SendingFailed = "SENDING_FAILED" => Some(sp::SendingFailedCondition),
        /// pass:TimeTransitionCondition
        Time = "TIME" => Some(sp::TimeTransitionCondition),
        /// Any other pass:TransitionCondition.
        Other = "OTHER" => Some(sp::TransitionCondition),
    }
}

kind_enum! {
    /// Kinds of ALPS model layers.
    LayerKind {
        /// alps:GuardLayer
        Guard = "GUARD" => Some(alps::GuardLayer),
        /// alps:MacroLayer
        Macro = "MACRO" => Some(alps::MacroLayer),
        /// alps:ExtensionLayer
        Extension = "EXTENSION" => Some(alps::ExtensionLayer),
        /// alps:AbstractLayer
        Abstract = "ABSTRACT" => Some(alps::AbstractLayer),
        /// alps:BaseLayer
        Base = "BASE" => Some(alps::BaseLayer),
        /// A plain alps:ModelLayer.
        Standard = "STANDARD" => Some(alps::ModelLayer),
    }
}

/// A fully specified subject.
impl Default for SubjectKind {
    fn default() -> Self {
        SubjectKind::FullySpecified
    }
}

/// A plain model layer.
impl Default for LayerKind {
    fn default() -> Self {
        LayerKind::Standard
    }
}

/// The kind with the first class in a kind's table that the element has (see the `ALL` constants), else the
/// fallback.
pub(crate) fn kind_of<K: Copy>(
    all: &[K],
    class: impl Fn(K) -> Option<&'static str>,
    has: impl Fn(&str) -> bool,
    fallback: K,
) -> K {
    for &k in all {
        if let Some(c) = class(k)
            && has(c)
        {
            return k;
        }
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_have_the_names_of_the_other_libraries() {
        assert_eq!("FULLY_SPECIFIED", SubjectKind::FullySpecified.constant_name());
        assert_eq!("CHOICE_SEGMENT_PATH", StateKind::ChoiceSegmentPath.constant_name());
        assert_eq!("STAND_ALONE_MACRO", SubjectKind::StandAloneMacro.constant_name());
        assert_eq!("FLOW_RESTRICTOR", AlpsTransitionType::FlowRestrictor.to_string());
        assert_eq!(StateKind::ReturnToOrigin, "RETURN_TO_ORIGIN".parse().unwrap());
        assert_eq!(StateKind::ReturnToOrigin, "ReturnToOrigin".parse().unwrap());
        assert!("NOPE".parse::<StateKind>().is_err());
    }
}
