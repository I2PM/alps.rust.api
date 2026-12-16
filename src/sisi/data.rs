//! Durations and costs as SiSi describes them, and the SimpleSim values the ALPS ontology defines (ports of
//! Distribution, CostDistribution and SimpleSimData).

use crate::kinds::TransitionKind;
use crate::sisi::java;
use crate::sisi::results::{CostStats, TimeStats};
use crate::snapshot::{ElementSnapshot, TransitionSnapshot};

/// A duration as SiSi describes it, in fractions of a day as in the Visio add-in (1.0 = 24 hours). Mutable: the
/// simulation builds results by adding to them. Not `Copy`, so that every copy is visible: [`Distribution::copy`] is
/// the Java `copy()`, which leaves out the state of a mixture.
#[derive(Debug, Clone, Default)]
pub(crate) struct Distribution {
    pub(crate) mean: f64,
    pub(crate) sd: f64,
    pub(crate) max: f64,
    pub(crate) min: f64,
    pub(crate) known: bool,
    base_variance: f64,
    weighted_mean: f64,
    weighted_second_moment: f64,
}

impl Distribution {
    pub(crate) fn known_zero() -> Self {
        Distribution { known: true, ..Default::default() }
    }

    pub(crate) fn exactly(days: f64) -> Self {
        Distribution { mean: days, min: days, max: days, known: true, ..Default::default() }
    }

    /// Sequence: this, then other.
    pub(crate) fn add(&mut self, other: &Distribution) {
        self.mean += other.mean;
        self.sd = (self.sd * self.sd + other.sd * other.sd).sqrt();
        self.max += other.max;
        self.min += other.min;
        if self.known {
            self.known = other.known;
        }
    }

    /// Adds weight times other (e.g. the usable share of a waiting time).
    pub(crate) fn add_weighted(&mut self, other: &Distribution, weight: f64) {
        self.mean += other.mean * weight;
        self.sd = (self.sd * self.sd + other.sd * weight * other.sd * weight).sqrt();
        self.max += other.max * weight;
        self.min += other.min * weight;
        if self.known {
            self.known = other.known;
        }
    }

    /// Subtracts a duration; no value becomes negative. The deviation stays 0, the result is not known.
    pub(crate) fn minus(&self, other: &Distribution) -> Distribution {
        Distribution {
            mean: java::max(0.0, self.mean - other.mean),
            min: java::max(0.0, self.min - other.min),
            max: java::max(0.0, self.max - other.max),
            ..Default::default()
        }
    }

    pub(crate) fn subtract(&mut self, other: &Distribution) {
        self.mean = java::max(0.0, self.mean - other.mean);
        self.min = java::max(0.0, self.min - other.min);
        self.max = java::max(0.0, self.max - other.max);
    }

    /// Starts combining alternatives (the child paths of a state); the current deviation is kept as base.
    pub(crate) fn begin_alternatives(&mut self) {
        self.base_variance = self.sd * self.sd;
        self.weighted_mean = 0.0;
        self.weighted_second_moment = 0.0;
    }

    /// Adds one alternative with its chance (mixture).
    pub(crate) fn add_alternative(&mut self, other: &Distribution, chance: f64) {
        self.mean += other.mean * chance;
        self.max += other.max * chance;
        self.min += other.min * chance;
        self.weighted_mean += chance * other.mean;
        self.weighted_second_moment += chance * (other.sd * other.sd + other.mean * other.mean);
        let mixture_variance = java::max(0.0, self.weighted_second_moment - self.weighted_mean * self.weighted_mean);
        self.sd = (self.base_variance + mixture_variance).sqrt();
        if self.known {
            self.known = other.known;
        }
    }

    /// Java's copy(): the values, not the state of a mixture.
    pub(crate) fn copy(&self) -> Distribution {
        Distribution {
            mean: self.mean,
            sd: self.sd,
            min: self.min,
            max: self.max,
            known: self.known,
            ..Default::default()
        }
    }

    pub(crate) fn to_stats(&self) -> TimeStats {
        TimeStats::from_days(self.mean, self.sd, self.min, self.max, self.known)
    }
}

/// Costs per execution as SiSi describes them.
#[derive(Debug, Clone, Default)]
pub(crate) struct CostDistribution {
    pub(crate) mean: f64,
    pub(crate) sd: f64,
    pub(crate) max: f64,
    pub(crate) min: f64,
    pub(crate) known: bool,
    base_variance: f64,
    weighted_mean: f64,
    weighted_second_moment: f64,
}

impl CostDistribution {
    pub(crate) fn of(cost: f64) -> Self {
        CostDistribution { mean: cost, min: cost, max: cost, known: true, ..Default::default() }
    }

    pub(crate) fn add(&mut self, other: &CostDistribution) {
        self.mean += other.mean;
        self.sd = (self.sd * self.sd + other.sd * other.sd).sqrt();
        self.max += other.max;
        self.min += other.min;
        if self.known {
            self.known = other.known;
        }
    }

    pub(crate) fn begin_alternatives(&mut self) {
        self.base_variance = self.sd * self.sd;
        self.weighted_mean = 0.0;
        self.weighted_second_moment = 0.0;
    }

    pub(crate) fn add_alternative(&mut self, other: &CostDistribution, chance: f64) {
        self.mean += other.mean * chance;
        self.max += other.max * chance;
        self.min += other.min * chance;
        self.weighted_mean += chance * other.mean;
        self.weighted_second_moment += chance * (other.sd * other.sd + other.mean * other.mean);
        let mixture_variance = java::max(0.0, self.weighted_second_moment - self.weighted_mean * self.weighted_mean);
        self.sd = (self.base_variance + mixture_variance).sqrt();
        if self.known {
            self.known = other.known;
        }
    }

    pub(crate) fn to_stats(&self) -> CostStats {
        CostStats { mean: self.mean, standard_deviation: self.sd, min: self.min, max: self.max }
    }
}

// ---------------------------------------------------------------- SimpleSim values

macro_rules! alps_iri {
    ($name:ident, $local:literal) => {
        pub(crate) const $name: &str = concat!("http://www.imi.kit.edu/abstract-pass-ont#", $local);
    };
}

alps_iri!(DURATION_MEAN, "hasSimpleSimDurationMeanValue");
alps_iri!(DURATION_DEVIATION, "hasSimpleSimDurationDeviation");
alps_iri!(DURATION_MIN, "hasSimpleSimDurationMinValue");
alps_iri!(DURATION_MAX, "hasSimpleSimDurationMaxValue");
alps_iri!(TRANSMISSION_MEAN, "hasSimpleSimTransmissionDurationMeanValue");
alps_iri!(TRANSMISSION_DEVIATION, "hasSimpleSimTransmissionDurationDeviation");
alps_iri!(TRANSMISSION_MIN, "hasSimpleSimTransmissionDurationMinValue");
alps_iri!(TRANSMISSION_MAX, "hasSimpleSimTransmissionDurationMaxValue");
alps_iri!(CHOICE_CHANCE, "hasSimpleSimChoiceChance");
alps_iri!(END_STAY_CHANCE, "hasSimpleSimEndStayChance");
alps_iri!(BILLED_WAITING_TIME, "hasSimpleSimBilledWaitingTime");
alps_iri!(COST_PER_EXECUTION, "hasSimpleSimCostPerExecution");
alps_iri!(VSM_TIME_CATEGORY, "hasSimpleSimVSMTimeCategory");
alps_iri!(VSM_MESSAGE_TYPE, "hasSimpleSimVSMMessageType");
alps_iri!(VSM_SUBJECT_TYPE, "hasSimpleSimVSMSubjectType");
alps_iri!(VSM_QUALITY_RATE, "hasSimpleSimVSMQualityRate");
alps_iri!(VSM_PROCESS_QUANTITY, "hasSimpleSimVSMProcessQuantity");
alps_iri!(VSM_AVAILABILITY, "hasSimpleSimVSMAvailability");
alps_iri!(VSM_INVENTORY, "hasSimpleSimVSMInventory");
alps_iri!(INTERFACE_RESPONSES, "hasSimpleSimInterfaceSubjectResponseDefinition");
pub(crate) const OPTIONAL_TO_START: &str = "http://www.i2pm.net/standard-pass-ont#isOptionalToStartChoiceSegmentPath";

pub(crate) const VSM_STANDARD: i32 = 0;
pub(crate) const VSM_MAIN: i32 = 1;
pub(crate) const VSM_SECONDARY: i32 = 2;
pub(crate) const VSM_WAITING: i32 = 3;

/// The chance SiSi uses for a transition without a choice chance: almost 0, to avoid a true 0.
pub(crate) const DEFAULT_CHOICE_CHANCE: f64 = 0.0000001;

/// The duration of a state as SiSi reads it: mean and deviation; without them but with a max, a uniform distribution
/// between min and max; else min and max default to mean -/+ sigmas deviations (min not below 0).
pub(crate) fn state_duration(e: &ElementSnapshot<'_>, sigmas: f64) -> Distribution {
    duration(e, DURATION_MEAN, DURATION_DEVIATION, DURATION_MIN, DURATION_MAX, sigmas)
}

pub(crate) fn transmission_duration(e: &ElementSnapshot<'_>, sigmas: f64) -> Distribution {
    duration(e, TRANSMISSION_MEAN, TRANSMISSION_DEVIATION, TRANSMISSION_MIN, TRANSMISSION_MAX, sigmas)
}

#[allow(clippy::neg_cmp_op_on_partial_ord)] // as in SiSi, NaN counts as not positive
fn duration(e: &ElementSnapshot<'_>, mean: &str, deviation: &str, min: &str, max: &str, sigmas: f64) -> Distribution {
    let mut d = Distribution { mean: days(e, mean), sd: days(e, deviation), ..Default::default() };
    if d.mean <= 0.0 && d.sd <= 0.0 {
        let uniform_max = days(e, max);
        let uniform_min = java::max(0.0, days(e, min));
        if uniform_max > 0.0 && uniform_max >= uniform_min {
            d.min = uniform_min;
            d.max = uniform_max;
            d.mean = (uniform_min + uniform_max) / 2.0;
            d.sd = (uniform_max - uniform_min) / 12f64.sqrt();
            d.known = true;
            return d;
        }
    }
    d.max = days(e, max);
    if !(d.max > 0.0) {
        d.max = d.mean + d.sd * sigmas;
    }
    d.min = days(e, min);
    if !(d.min > 0.0) {
        d.min = java::max(0.0, d.mean - d.sd * sigmas);
    }
    d.known = true;
    d
}

pub(crate) fn time_category(e: &ElementSnapshot<'_>) -> i32 {
    let value = java::lower(java::trim(e.value(VSM_TIME_CATEGORY).unwrap_or("")));
    if value.starts_with("main") {
        return VSM_MAIN;
    }
    if value.starts_with("secondary") {
        return VSM_SECONDARY;
    }
    if value.contains("waiting") {
        return VSM_WAITING;
    }
    if value.len() == 1 && (b'0'..=b'3').contains(&value.as_bytes()[0]) {
        return i32::from(value.as_bytes()[0] - b'0');
    }
    VSM_STANDARD
}

/// A chance (0..1) or number stated for the element, if any.
pub(crate) fn chance(e: &ElementSnapshot<'_>, property_iri: &str) -> Option<f64> {
    e.value(property_iri).and_then(number)
}

pub(crate) fn cost_per_execution(e: &ElementSnapshot<'_>) -> f64 {
    chance(e, COST_PER_EXECUTION).unwrap_or(0.0)
}

/// The timeout of a time transition in fractions of a day (0 if it has none or it cannot be read).
pub(crate) fn timeout(t: &TransitionSnapshot<'_>) -> f64 {
    t.timeout().and_then(parse_days).unwrap_or(0.0)
}

/// Whether a time transition is a timeout of the duration type, the only type SimpleSim can evaluate.
pub(crate) fn is_duration_timeout(t: &TransitionSnapshot<'_>) -> bool {
    t.kind() == TransitionKind::Time && !t.type_iris().iter().any(|iri| iri.contains("Reminder"))
}

fn days(e: &ElementSnapshot<'_>, property_iri: &str) -> f64 {
    e.value(property_iri).and_then(parse_days).unwrap_or(0.0)
}

/// Reads an xsd duration into fractions of a day. Lenient like the Visio add-in, whose exports can contain a decimal
/// comma (PT5M2,4S). Years count 365 days and months 30.
pub(crate) fn parse_days(lexical: &str) -> Option<f64> {
    let text = java::trim(lexical);
    // ^(-)?P(?:N Y)?(?:N M)?(?:N D)?(?:T(?:N H)?(?:N M)?(?:N S)?)?$ with N = [0-9]+(?:[.,][0-9]+)?
    let b = text.as_bytes();
    let mut i = 0;
    let negative = b.first() == Some(&b'-');
    if negative {
        i += 1;
    }
    if b.get(i) != Some(&b'P') {
        return None;
    }
    i += 1;
    let mut parts: [Option<&str>; 6] = [None; 6]; // Y M D H M S
    let mut next = 0; // the first part that may still come
    let mut in_time = false;
    while i < b.len() {
        if b[i] == b'T' && !in_time {
            in_time = true;
            next = 3;
            i += 1;
            continue;
        }
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return None;
        }
        if matches!(b.get(i), Some(b'.' | b',')) {
            i += 1;
            let frac = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == frac {
                return None;
            }
        }
        let letters: &[u8] = if in_time { b"HMS" } else { b"YMD" };
        let offset = if in_time { 3 } else { 0 };
        let k = letters.iter().position(|&l| Some(&l) == b.get(i))?;
        if offset + k < next {
            return None;
        }
        parts[offset + k] = Some(&text[start..i]);
        next = offset + k + 1;
        i += 1;
    }
    if text == "P" || text.ends_with('T') {
        return None;
    }
    let part = |p: Option<&str>| p.map_or(0.0, |v| java::parse_decimal(&v.replace(',', ".")));
    let result = part(parts[0]) * 365.0
        + part(parts[1]) * 30.0
        + part(parts[2])
        + part(parts[3]) / 24.0
        + part(parts[4]) / (24.0 * 60.0)
        + part(parts[5]) / (24.0 * 60.0 * 60.0);
    Some(if negative { -result } else { result })
}

fn number(lexical: &str) -> Option<f64> {
    java::parse_double(&java::trim(lexical).replace(',', "."))
}

#[cfg(test)]
mod tests {
    use super::parse_days;

    #[test]
    fn reads_durations_as_days() {
        assert_eq!(parse_days("PT12H"), Some(0.5));
        assert_eq!(parse_days(" P1D "), Some(1.0));
        assert_eq!(parse_days("P1Y1M"), Some(395.0));
        assert_eq!(parse_days("PT5M2,4S"), Some(5.0 / 1440.0 + 2.4 / 86400.0));
        assert_eq!(parse_days("-PT1H"), Some(-1.0 / 24.0));
        assert_eq!(parse_days("P"), None);
        assert_eq!(parse_days("PT"), None);
        assert_eq!(parse_days("P1DT"), None);
        assert_eq!(parse_days("PT1S1M"), None);
        assert_eq!(parse_days("P1.S"), None);
        assert_eq!(parse_days("pt1h"), None);
        assert_eq!(parse_days("PT1H1H"), None);
    }
}
