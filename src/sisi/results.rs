//! What SiSi computes: settings, times, costs, findings and the results per subject.

use std::fmt;

use crate::sisi::java;

/// Settings of a SiSi run, with the defaults of the Visio add-in. The `with_...` methods return changed copies.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SiSiSettings {
    /// How often one state may occur on one path before the path is cut off (loops).
    pub max_recursion_depth: i32,
    /// Without min or max, they are mean -/+ this many standard deviations.
    pub sigmas_for_min_max: f64,
    /// Min and max of a state are those of its shortest and longest path, instead of chance-weighted averages.
    pub use_absolute_min_max: bool,
    /// Report a subject whose chances to reach an end state add up to less.
    pub warning_level_for_path_chances: f64,
    /// How many steps (states as visited on one path) all paths of a run may have together. Their number can double
    /// with every choice, so without a limit a small model could use up the memory; a behavior beyond the limit is
    /// reported and not simulated.
    pub max_path_steps: usize,
}

impl SiSiSettings {
    /// The default of [`max_path_steps`](Self::max_path_steps); the largest real models known need about 16,000 at
    /// depth 5.
    pub const DEFAULT_MAX_PATH_STEPS: usize = 200_000;

    /// The add-in's defaults: recursion depth 3, 6 sigmas, absolute min/max, warning below 90%.
    pub fn defaults() -> Self {
        SiSiSettings {
            max_recursion_depth: 3,
            sigmas_for_min_max: 6.0,
            use_absolute_min_max: true,
            warning_level_for_path_chances: 0.9,
            max_path_steps: Self::DEFAULT_MAX_PATH_STEPS,
        }
    }

    /// The settings of the Visio add-in's Model Check button: depth 2, 1 sigma, absolute min/max, warning below 90%.
    /// Its times are not meant to be read, only its findings (see [`model_check`](crate::sisi::model_check)).
    pub fn model_check() -> Self {
        SiSiSettings { max_recursion_depth: 2, sigmas_for_min_max: 1.0, ..Self::defaults() }
    }

    /// These settings with another recursion depth.
    pub fn with_max_recursion_depth(self, depth: i32) -> Self {
        SiSiSettings { max_recursion_depth: depth, ..self }
    }

    /// These settings with absolute (true) or chance-weighted (false) min/max.
    pub fn with_absolute_min_max(self, absolute: bool) -> Self {
        SiSiSettings { use_absolute_min_max: absolute, ..self }
    }

    /// These settings with another number of standard deviations for missing min and max.
    pub fn with_sigmas_for_min_max(self, sigmas: f64) -> Self {
        SiSiSettings { sigmas_for_min_max: sigmas, ..self }
    }

    /// These settings with another warning level for the sum of the end state chances.
    pub fn with_warning_level_for_path_chances(self, level: f64) -> Self {
        SiSiSettings { warning_level_for_path_chances: level, ..self }
    }

    /// These settings with another limit of path steps; more need more memory (roughly 4 GB per million).
    pub fn with_max_path_steps(self, steps: usize) -> Self {
        SiSiSettings { max_path_steps: steps, ..self }
    }
}

impl Default for SiSiSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// `SiSiSettings[maxRecursionDepth=3, sigmasForMinMax=6.0, useAbsoluteMinMax=true, warningLevelForPathChances=0.9,
/// maxPathSteps=200000]`.
impl fmt::Display for SiSiSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "SiSiSettings[maxRecursionDepth={}, sigmasForMinMax={}, useAbsoluteMinMax={}, \
             warningLevelForPathChances={}, maxPathSteps={}]",
            self.max_recursion_depth,
            java::double_to_string(self.sigmas_for_min_max),
            self.use_absolute_min_max,
            java::double_to_string(self.warning_level_for_path_chances),
            self.max_path_steps
        )
    }
}

const NANOS_PER_DAY: f64 = 24.0 * 60.0 * 60.0 * 1_000_000_000.0;

/// A simulated time: mean, standard deviation, minimum and maximum, and whether SiSi could determine it fully
/// ([`known`](Self::known) is false while a part, such as the waiting time for an answer, is still unknown). The
/// values are kept in nanoseconds, as in the Java port, so all ports report the same numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimeStats {
    mean: i64,
    sd: i64,
    min: i64,
    max: i64,
    known: bool,
}

impl TimeStats {
    /// No time, known.
    pub const ZERO: TimeStats = TimeStats { mean: 0, sd: 0, min: 0, max: 0, known: true };

    /// A time from its values in nanoseconds.
    pub fn new(mean_nanos: i64, standard_deviation_nanos: i64, min_nanos: i64, max_nanos: i64, known: bool) -> Self {
        TimeStats { mean: mean_nanos, sd: standard_deviation_nanos, min: min_nanos, max: max_nanos, known }
    }

    pub(crate) fn from_days(mean: f64, sd: f64, min: f64, max: f64, known: bool) -> Self {
        TimeStats::new(Self::nanos(mean), Self::nanos(sd), Self::nanos(min), Self::nanos(max), known)
    }

    pub(crate) fn nanos(days: f64) -> i64 {
        java::round(days * NANOS_PER_DAY)
    }

    /// The expected time in nanoseconds.
    pub fn mean_nanos(&self) -> i64 {
        self.mean
    }

    /// Its spread in nanoseconds.
    pub fn standard_deviation_nanos(&self) -> i64 {
        self.sd
    }

    /// The shortest time in nanoseconds (with absolute min/max: the shortest path).
    pub fn min_nanos(&self) -> i64 {
        self.min
    }

    /// The longest time in nanoseconds.
    pub fn max_nanos(&self) -> i64 {
        self.max
    }

    /// Whether all parts of the time are known.
    pub fn known(&self) -> bool {
        self.known
    }

    /// The mean in hours, as a number (convenient for reports and comparisons).
    pub fn mean_hours(&self) -> f64 {
        self.mean as f64 / 3_600_000_000_000.0
    }

    /// The mean in milliseconds.
    pub fn mean_milliseconds(&self) -> f64 {
        self.mean as f64 / 1_000_000.0
    }

    /// The mean as a [`std::time::Duration`] (`None` if it is negative).
    pub fn mean(&self) -> Option<std::time::Duration> {
        u64::try_from(self.mean).ok().map(std::time::Duration::from_nanos)
    }

    /// Like SiSi's hour format: hours and minutes, e.g. `26:05 h`.
    pub fn format_hours(nanoseconds: i64) -> String {
        let minutes = java::round(nanoseconds as f64 / 60_000_000_000.0);
        let hours = minutes / 60; // truncates toward zero, as in Java
        format!("{hours}:{:02} h", (minutes - hours * 60).abs())
    }
}

/// `mean 2:30 h, sd 0:00 h, min 2:30 h, max 2:30 h`, with ` (not fully known)` if it is not.
impl fmt::Display for TimeStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "mean {}, sd {}, min {}, max {}{}",
            Self::format_hours(self.mean),
            Self::format_hours(self.sd),
            Self::format_hours(self.min),
            Self::format_hours(self.max),
            if self.known { "" } else { " (not fully known)" }
        )
    }
}

/// Simulated costs per execution, in the currency of the model.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CostStats {
    pub(crate) mean: f64,
    pub(crate) standard_deviation: f64,
    pub(crate) min: f64,
    pub(crate) max: f64,
}

impl CostStats {
    /// No costs.
    pub const ZERO: CostStats = CostStats { mean: 0.0, standard_deviation: 0.0, min: 0.0, max: 0.0 };

    /// Costs from their values.
    pub fn new(mean: f64, standard_deviation: f64, min: f64, max: f64) -> Self {
        CostStats { mean, standard_deviation, min, max }
    }

    /// The expected costs.
    pub fn mean(&self) -> f64 {
        self.mean
    }

    /// Their spread.
    pub fn standard_deviation(&self) -> f64 {
        self.standard_deviation
    }

    /// The lowest costs.
    pub fn min(&self) -> f64 {
        self.min
    }

    /// The highest costs.
    pub fn max(&self) -> f64 {
        self.max
    }
}

/// The simulated time spent in states of one element category, in total and by kind of state.
#[derive(Debug, Clone, PartialEq)]
pub struct CategoryTime {
    pub(crate) name: String,
    pub(crate) total: TimeStats,
    pub(crate) do_states: TimeStats,
    pub(crate) send_states: TimeStats,
    pub(crate) receive_states: TimeStats,
}

impl CategoryTime {
    /// The category's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The time in all states of the category.
    pub fn total(&self) -> TimeStats {
        self.total
    }

    /// The time in its do states.
    pub fn do_states(&self) -> TimeStats {
        self.do_states
    }

    /// The time in its send states.
    pub fn send_states(&self) -> TimeStats {
        self.send_states
    }

    /// The time in its receive states.
    pub fn receive_states(&self) -> TimeStats {
        self.receive_states
    }
}

named_enum! {
    /// How serious a finding of SiSi is.
    Severity {
        /// A hint.
        Note = "NOTE",
        /// Probably a modelling mistake.
        Warning = "WARNING",
        /// The model is broken.
        Error = "ERROR",
    }
}

named_enum! {
    /// The sections of the Visio add-in's model check report, in the order of a run. Construction problems come first
    /// and should be fixed first: the findings of the later sections are often consequences of them.
    Section {
        /// Found while setting up the subjects and building their paths: the structure of the model is broken.
        Construction = "CONSTRUCTION",
        /// Found while working out the communication between the subjects (responses, triggers, guards).
        Additional = "ADDITIONAL",
        /// Found while calculating each subject's runtime: chances of paths and end states.
        RuntimeChance = "RUNTIME_CHANCE",
    }
}

/// One finding of SiSi's model check, as the Visio add-in reports it while building the paths.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Finding {
    pub(crate) section: Section,
    pub(crate) severity: Severity,
    pub(crate) subject: String,
    pub(crate) element_iri: String,
    pub(crate) message: String,
}

impl Finding {
    /// Where the Visio add-in lists it: the phase of the run in which SiSi found it.
    pub fn section(&self) -> Section {
        self.section
    }

    /// How serious it is.
    pub fn severity(&self) -> Severity {
        self.severity
    }

    /// The subject whose behavior the finding is in (its name), or empty.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// The element it is about, or empty.
    pub fn element_iri(&self) -> &str {
        &self.element_iri
    }

    /// What was found.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// `SEVERITY [subject] message`.
impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}] {}", self.severity.constant_name(), self.subject, self.message)
    }
}

/// What SiSi computed for one subject (what the add-in writes into the subject shape and its Excel report).
#[derive(Debug, Clone, PartialEq)]
pub struct SubjectResult {
    pub(crate) name: String,
    pub(crate) iri: String,
    pub(crate) simulated: bool,
    pub(crate) active_duration: TimeStats,
    pub(crate) waiting_duration: TimeStats,
    pub(crate) waiting_until_activation: TimeStats,
    pub(crate) billed_duration: TimeStats,
    pub(crate) costs: CostStats,
    pub(crate) vsm_main_processing: TimeStats,
    pub(crate) vsm_secondary_processing: TimeStats,
    pub(crate) vsm_waiting: TimeStats,
    pub(crate) category: String,
    pub(crate) category_times: Vec<CategoryTime>,
    pub(crate) vsm_properties: Vec<(String, String)>,
    pub(crate) response_paths_known: bool,
    pub(crate) first_send_paths_known: bool,
    pub(crate) end_state_chances: Vec<(String, f64)>,
    pub(crate) sum_of_end_state_chances: f64,
    pub(crate) path_tree_size: usize,
    pub(crate) path_tree_depth: usize,
}

impl SubjectResult {
    /// SiSi's name of the subject: its label (whitespace collapsed), else its ID.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The subject's IRI.
    pub fn iri(&self) -> &str {
        &self.iri
    }

    /// Whether a path tree could be built (a start state exists and a path ends).
    pub fn simulated(&self) -> bool {
        self.simulated
    }

    /// The time of one run of the subject's behavior, including waiting for messages.
    pub fn active_duration(&self) -> TimeStats {
        self.active_duration
    }

    /// The part of it spent waiting for messages (inactive time).
    pub fn waiting_duration(&self) -> TimeStats {
        self.waiting_duration
    }

    /// For a subject that starts by receiving: the time until its first message arrives.
    pub fn waiting_until_activation(&self) -> TimeStats {
        self.waiting_until_activation
    }

    /// The billed time.
    pub fn billed_duration(&self) -> TimeStats {
        self.billed_duration
    }

    /// The costs per execution.
    pub fn costs(&self) -> CostStats {
        self.costs
    }

    /// The value stream (VSM) main processing time.
    pub fn vsm_main_processing(&self) -> TimeStats {
        self.vsm_main_processing
    }

    /// The VSM secondary processing time.
    pub fn vsm_secondary_processing(&self) -> TimeStats {
        self.vsm_secondary_processing
    }

    /// The VSM internal waiting time.
    pub fn vsm_waiting(&self) -> TimeStats {
        self.vsm_waiting
    }

    /// The subject's element category, or empty.
    pub fn category(&self) -> &str {
        &self.category
    }

    /// The times per element category of the subject's states.
    pub fn category_times(&self) -> &[CategoryTime] {
        &self.category_times
    }

    /// The subject's VSM values (subjectType, qualityRate, processQuantity, availability, inventory) as stated, in
    /// this order.
    pub fn vsm_properties(&self) -> &[(String, String)] {
        &self.vsm_properties
    }

    /// Whether the times of all response paths of the subject are known.
    pub fn response_paths_known(&self) -> bool {
        self.response_paths_known
    }

    /// Whether the times of all its first-send paths are known.
    pub fn first_send_paths_known(&self) -> bool {
        self.first_send_paths_known
    }

    /// The chance to end in each end state, by state name (ID), in the order SiSi found them.
    pub fn end_state_chances(&self) -> &[(String, f64)] {
        &self.end_state_chances
    }

    /// The chance to end in one end state, by its name (ID).
    pub fn end_state_chance(&self, name: &str) -> Option<f64> {
        self.end_state_chances.iter().find(|(n, _)| n == name).map(|(_, c)| *c)
    }

    /// The sum of the end state chances.
    pub fn sum_of_end_state_chances(&self) -> f64 {
        self.sum_of_end_state_chances
    }

    /// The number of nodes of the subject's path tree.
    pub fn path_tree_size(&self) -> usize {
        self.path_tree_size
    }

    /// The depth of the subject's path tree.
    pub fn path_tree_depth(&self) -> usize {
        self.path_tree_depth
    }
}

/// Transmission times of the messages of one element category.
#[derive(Debug, Clone, PartialEq)]
pub struct MessageCategoryTime {
    pub(crate) name: String,
    pub(crate) messages: usize,
    pub(crate) time: TimeStats,
}

impl MessageCategoryTime {
    /// The category's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The number of message types in the category.
    pub fn messages(&self) -> usize {
        self.messages
    }

    /// Their transmission times added up.
    pub fn time(&self) -> TimeStats {
        self.time
    }
}

/// SiSi's value stream (VSM) summary of a process model.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueStreamSummary {
    pub(crate) message_transmission: TimeStats,
    pub(crate) conveyance_internal: i64,
    pub(crate) conveyance_external: i64,
    pub(crate) information_flow_internal: i64,
    pub(crate) information_flow_external: i64,
    pub(crate) main_processing: TimeStats,
    pub(crate) secondary_processing: TimeStats,
    pub(crate) waiting: TimeStats,
    pub(crate) message_categories: Vec<MessageCategoryTime>,
    pub(crate) process_categories: Vec<CategoryTime>,
}

impl ValueStreamSummary {
    /// The transmission times of all messages added up.
    pub fn message_transmission(&self) -> TimeStats {
        self.message_transmission
    }

    /// Conveyance time (internal) of the messages, in nanoseconds.
    pub fn conveyance_internal_nanos(&self) -> i64 {
        self.conveyance_internal
    }

    /// Conveyance time (external), in nanoseconds.
    pub fn conveyance_external_nanos(&self) -> i64 {
        self.conveyance_external
    }

    /// Information flow (internal), in nanoseconds.
    pub fn information_flow_internal_nanos(&self) -> i64 {
        self.information_flow_internal
    }

    /// Information flow (external), in nanoseconds.
    pub fn information_flow_external_nanos(&self) -> i64 {
        self.information_flow_external
    }

    /// The main processing time of all subjects.
    pub fn main_processing(&self) -> TimeStats {
        self.main_processing
    }

    /// The secondary processing time of all subjects.
    pub fn secondary_processing(&self) -> TimeStats {
        self.secondary_processing
    }

    /// The waiting time of all subjects.
    pub fn waiting(&self) -> TimeStats {
        self.waiting
    }

    /// Transmission times by message category.
    pub fn message_categories(&self) -> &[MessageCategoryTime] {
        &self.message_categories
    }

    /// Times by element category of all subjects' states.
    pub fn process_categories(&self) -> &[CategoryTime] {
        &self.process_categories
    }
}

/// The result of a SiSi run: the times and chances per subject and the findings of the model check. As text:
/// [`report`](Self::report); as tables: [`subjects_csv`](Self::subjects_csv),
/// [`end_states_csv`](Self::end_states_csv), [`findings_csv`](Self::findings_csv); as a page: [`html`](Self::html).
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationResult {
    pub(crate) subjects: Vec<SubjectResult>,
    pub(crate) findings: Vec<Finding>,
    pub(crate) value_stream: Option<ValueStreamSummary>,
    pub(crate) settings: SiSiSettings,
}

impl SimulationResult {
    /// The results per subject, in the order of the model's subjects (by IRI).
    pub fn subjects(&self) -> &[SubjectResult] {
        &self.subjects
    }

    /// All findings, each once, section by section in the order SiSi found them.
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// The value stream summary.
    pub fn value_stream(&self) -> Option<&ValueStreamSummary> {
        self.value_stream.as_ref()
    }

    /// The settings of the run.
    pub fn settings(&self) -> &SiSiSettings {
        &self.settings
    }

    /// The result for a subject, by name (label or ID).
    pub fn subject(&self, name: &str) -> Option<&SubjectResult> {
        self.subjects.iter().find(|s| s.name == name)
    }

    /// The findings of one severity.
    pub fn findings_of(&self, severity: Severity) -> Vec<&Finding> {
        self.findings.iter().filter(|f| f.severity == severity).collect()
    }

    /// The findings of one section of the model check, such as the construction problems.
    pub fn findings_in(&self, section: Section) -> Vec<&Finding> {
        self.findings.iter().filter(|f| f.section == section).collect()
    }

    /// A plain-text report like SiSi's: results per subject, then the model check.
    pub fn report(&self) -> String {
        let mut lines = Vec::new();
        let hours = TimeStats::format_hours;
        for s in &self.subjects {
            lines.push(format!("#### {}", s.name));
            if !s.simulated {
                lines.push("  not simulated".to_string());
                continue;
            }
            lines.push(format!("  active duration:  {}", s.active_duration));
            lines.push(format!("  waiting:          {}", s.waiting_duration));
            lines.push(format!("  until activation: {}", s.waiting_until_activation));
            lines.push(format!("  billed:           {}", s.billed_duration));
            lines.push(format!(
                "  costs:            mean {}, min {}, max {}",
                java::fixed(s.costs.mean, 2),
                java::fixed(s.costs.min, 2),
                java::fixed(s.costs.max, 2)
            ));
            lines.push(format!(
                "  VSM main/secondary/waiting: {} / {} / {}",
                hours(s.vsm_main_processing.mean),
                hours(s.vsm_secondary_processing.mean),
                hours(s.vsm_waiting.mean)
            ));
            for c in &s.category_times {
                lines.push(format!("  category {}: {}", c.name, hours(c.total.mean)));
            }
            for (name, chance) in &s.end_state_chances {
                lines.push(format!("  end state {name}: {}%", java::fixed(chance * 100.0, 2)));
            }
            lines.push(format!("  sum of end state chances: {}%", java::fixed(s.sum_of_end_state_chances * 100.0, 2)));
        }
        if let Some(v) = &self.value_stream {
            lines.push(format!(
                "#### Value stream: messages {}, main processing {}, secondary {}, waiting {}",
                hours(v.message_transmission.mean),
                hours(v.main_processing.mean),
                hours(v.secondary_processing.mean),
                hours(v.waiting.mean)
            ));
        }
        lines.push(format!("#### Model check: {} finding(s)", self.findings.len()));
        let mut out = lines.join("\n");
        out.push('\n');
        out.push_str(&self.findings.iter().map(|f| format!("  {f}")).collect::<Vec<_>>().join("\n"));
        out
    }
}
