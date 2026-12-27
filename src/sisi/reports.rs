//! SiSi's results as CSV tables and as a self-contained HTML page (the format of the Java port's Reports and of
//! FORMAT.md of alps.conformance). Numbers are written with a decimal point.

use crate::sisi::java;
use crate::sisi::results::{CategoryTime, SimulationResult, TimeStats};

impl SimulationResult {
    /// One row per subject: all times (hours), costs, chances and whether the times are known.
    pub fn subjects_csv(&self) -> String {
        let mut header: Vec<String> =
            ["subject", "simulated", "activeKnown", "responsesKnown", "firstSendsKnown"].map(String::from).to_vec();
        for t in ["active", "waiting", "untilActivation", "billed", "vsmMain", "vsmSecondary", "vsmWaiting"] {
            for suffix in ["MeanH", "SdH", "MinH", "MaxH"] {
                header.push(format!("{t}{suffix}"));
            }
        }
        header.extend(["costMean", "costMin", "costMax", "sumOfEndStateChances", "category"].map(String::from));
        let mut lines = vec![header.join(";")];
        for s in &self.subjects {
            let mut row = vec![
                csv(&s.name),
                s.simulated.to_string(),
                s.active_duration.known().to_string(),
                s.response_paths_known.to_string(),
                s.first_send_paths_known.to_string(),
            ];
            for t in [
                s.active_duration,
                s.waiting_duration,
                s.waiting_until_activation,
                s.billed_duration,
                s.vsm_main_processing,
                s.vsm_secondary_processing,
                s.vsm_waiting,
            ] {
                row.extend([
                    hours(t.mean_nanos()),
                    hours(t.standard_deviation_nanos()),
                    hours(t.min_nanos()),
                    hours(t.max_nanos()),
                ]);
            }
            row.extend([
                number(s.costs.mean),
                number(s.costs.min),
                number(s.costs.max),
                number(s.sum_of_end_state_chances),
                csv(&s.category),
            ]);
            lines.push(row.join(";"));
        }
        lines.join("\n") + "\n"
    }

    /// One row per end state of each subject with its chance (end states sorted by name).
    pub fn end_states_csv(&self) -> String {
        let mut lines = vec!["subject;endState;chance".to_string()];
        for s in &self.subjects {
            for (name, chance) in sorted_chances(&s.end_state_chances) {
                lines.push(format!("{};{};{}", csv(&s.name), csv(name), number(*chance)));
            }
        }
        lines.join("\n") + "\n"
    }

    /// One row per finding of the model check.
    pub fn findings_csv(&self) -> String {
        let mut lines = vec!["section;severity;subject;element;message".to_string()];
        for f in &self.findings {
            lines.push(format!(
                "{};{};{};{};{}",
                f.section.constant_name(),
                f.severity.constant_name(),
                csv(&f.subject),
                csv(&f.element_iri),
                csv(&f.message)
            ));
        }
        lines.join("\n") + "\n"
    }

    /// A self-contained HTML page: overview, subjects, value stream summary, categories and the model check.
    pub fn html(&self, title: &str) -> String {
        let mut out = String::new();
        out.push_str("<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>");
        out.push_str(&esc(title));
        out.push_str("</title>\n<style>body{font-family:system-ui,sans-serif;margin:2rem;color:#222;max-width:1200px}");
        out.push_str("table{border-collapse:collapse;margin:.5rem 0 1.5rem}");
        out.push_str("th,td{border:1px solid #ccc;padding:.25rem .5rem;text-align:right}");
        out.push_str("th{background:#f2f2f2}td.l,th.l{text-align:left}");
        out.push_str(".unknown{color:#a60}.ERROR{color:#b00}.WARNING{color:#a60}.NOTE{color:#555}");
        out.push_str("</style></head><body>\n<h1>");
        out.push_str(&esc(title));
        out.push_str("</h1>\n");
        let st = &self.settings;
        out.push_str(&format!(
            "<p>SiSi (SimpleSim) for Rust. Recursion depth {}, min/max at {} sigmas, {} min/max. Times in hours; <span \
             class=\"unknown\">orange</span> times are not fully known.</p>\n",
            st.max_recursion_depth,
            java::double_to_string(st.sigmas_for_min_max),
            if st.use_absolute_min_max { "absolute" } else { "weighted" }
        ));
        out.push_str("<h2>Subjects</h2>\n<table><tr><th class=\"l\">Subject</th><th>Active (mean)</th><th>sd</th>");
        out.push_str("<th>min</th><th>max</th><th>Waiting</th><th>Until activation</th><th>Billed</th>");
        out.push_str("<th>Costs</th><th>End state chances</th></tr>\n");
        for s in &self.subjects {
            out.push_str(&format!("<tr><td class=\"l\">{}</td>", esc(&s.name)));
            if !s.simulated {
                out.push_str("<td colspan=\"9\" class=\"l\">not simulated (see the model check)</td></tr>\n");
                continue;
            }
            let a = s.active_duration;
            let cls = if a.known() { "" } else { " class=\"unknown\"" };
            for v in [a.mean_nanos(), a.standard_deviation_nanos(), a.min_nanos(), a.max_nanos()] {
                out.push_str(&format!("<td{cls}>{}</td>", hours(v)));
            }
            out.push_str(&cell(&s.waiting_duration));
            out.push_str(&cell(&s.waiting_until_activation));
            out.push_str(&cell(&s.billed_duration));
            out.push_str(&format!(
                "<td>{}</td><td>{}</td></tr>\n",
                number(s.costs.mean),
                percent(s.sum_of_end_state_chances)
            ));
        }
        out.push_str("</table>\n");
        for s in &self.subjects {
            if !s.simulated {
                continue;
            }
            out.push_str(&format!(
                "<h3>{}</h3>\n<table><tr><th class=\"l\">Time</th><th>mean</th><th>sd</th><th>min</th><th>max</th></tr>\n",
                esc(&s.name)
            ));
            for (label, t) in [
                ("Overall active time", s.active_duration),
                ("Inactive/waiting time", s.waiting_duration),
                ("Time until first activation", s.waiting_until_activation),
                ("Billed time", s.billed_duration),
                ("VSM main processing time", s.vsm_main_processing),
                ("VSM secondary processing time", s.vsm_secondary_processing),
                ("VSM internal waiting time", s.vsm_waiting),
            ] {
                out.push_str(&row(label, &t));
            }
            out.push_str("</table>\n<table><tr><th class=\"l\">End state</th><th>Chance</th></tr>\n");
            for (name, chance) in sorted_chances(&s.end_state_chances) {
                out.push_str(&format!("<tr><td class=\"l\">{}</td><td>{}</td></tr>\n", esc(name), percent(*chance)));
            }
            out.push_str("</table>\n");
            if !s.category_times.is_empty() {
                out.push_str(&categories(&s.category_times));
            }
        }
        if let Some(vs) = &self.value_stream {
            out.push_str(
                "<h2>Value stream summary</h2>\n<table><tr><th class=\"l\">Time</th><th>mean</th><th>min</th><th>max</th></tr>\n",
            );
            for (label, t) in [
                ("Message transmission (all messages)", vs.message_transmission),
                ("Main processing (all subjects)", vs.main_processing),
                ("Secondary processing (all subjects)", vs.secondary_processing),
                ("Waiting (all subjects)", vs.waiting),
            ] {
                out.push_str(&format!(
                    "<tr><td class=\"l\">{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
                    esc(label),
                    hours(t.mean_nanos()),
                    hours(t.min_nanos()),
                    hours(t.max_nanos())
                ));
            }
            for (label, ns) in [
                ("Conveyance (internal)", vs.conveyance_internal),
                ("Conveyance (external)", vs.conveyance_external),
                ("Information flow (internal)", vs.information_flow_internal),
                ("Information flow (external)", vs.information_flow_external),
            ] {
                out.push_str(&format!(
                    "<tr><td class=\"l\">{label}</td><td>{}</td><td></td><td></td></tr>\n",
                    hours(ns)
                ));
            }
            out.push_str("</table>\n");
            if !vs.process_categories.is_empty() {
                out.push_str("<h3>Element categories of the process</h3>\n");
                out.push_str(&categories(&vs.process_categories));
            }
            if !vs.message_categories.is_empty() {
                out.push_str("<h3>Message categories</h3>\n<table><tr><th class=\"l\">Category</th><th>Messages</th>");
                out.push_str("<th>Transmission (mean)</th></tr>\n");
                for m in &vs.message_categories {
                    out.push_str(&format!(
                        "<tr><td class=\"l\">{}</td><td>{}</td><td>{}</td></tr>\n",
                        esc(&m.name),
                        m.messages,
                        hours(m.time.mean_nanos())
                    ));
                }
                out.push_str("</table>\n");
            }
        }
        out.push_str(&format!(
            "<h2>Model check ({})</h2>\n<table><tr><th class=\"l\">Severity</th><th class=\"l\">Subject</th><th \
             class=\"l\">Finding</th></tr>\n",
            self.findings.len()
        ));
        for f in &self.findings {
            let severity = f.severity.constant_name();
            out.push_str(&format!(
                "<tr class=\"{severity}\"><td class=\"l\">{severity}</td><td class=\"l\">{}</td><td class=\"l\">{}</td></tr>\n",
                esc(&f.subject),
                esc(&f.message)
            ));
        }
        out.push_str("</table>\n</body></html>\n");
        out
    }
}

/// The end state chances sorted by state name (ordinal; the names are unique).
fn sorted_chances(chances: &[(String, f64)]) -> Vec<&(String, f64)> {
    let mut v: Vec<&(String, f64)> = chances.iter().collect();
    v.sort_by(|a, b| crate::internal::text::cmp_ordinal(&a.0, &b.0));
    v
}

fn categories(list: &[CategoryTime]) -> String {
    let mut out = String::from(
        "<table><tr><th class=\"l\">Category</th><th>Total (mean)</th><th>Do states</th><th>Send states</th><th>Receive \
         states</th></tr>\n",
    );
    for c in list {
        out.push_str(&format!(
            "<tr><td class=\"l\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
            esc(&c.name),
            hours(c.total.mean_nanos()),
            hours(c.do_states.mean_nanos()),
            hours(c.send_states.mean_nanos()),
            hours(c.receive_states.mean_nanos())
        ));
    }
    out.push_str("</table>\n");
    out
}

fn row(label: &str, t: &TimeStats) -> String {
    let cls = if t.known() { "" } else { " class=\"unknown\"" };
    let cells: String = [t.mean_nanos(), t.standard_deviation_nanos(), t.min_nanos(), t.max_nanos()]
        .iter()
        .map(|&v| format!("<td{cls}>{}</td>", hours(v)))
        .collect();
    format!("<tr><td class=\"l\">{}</td>{cells}</tr>\n", esc(label))
}

fn cell(t: &TimeStats) -> String {
    format!("<td{}>{}</td>", if t.known() { "" } else { " class=\"unknown\"" }, hours(t.mean_nanos()))
}

fn hours(nanoseconds: i64) -> String {
    java::fixed(nanoseconds as f64 / 3_600_000_000_000.0, 2)
}

fn number(v: f64) -> String {
    java::fixed(v, 4)
}

fn percent(v: f64) -> String {
    java::fixed(v * 100.0, 1) + "%"
}

fn csv(s: &str) -> String {
    // a spreadsheet would run a text that starts like this as a formula; the apostrophe makes it a text
    let apostrophe = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { "'" } else { "" };
    if s.contains([';', '"', '\n', '\r']) {
        format!("\"{apostrophe}{}\"", s.replace('"', "\"\""))
    } else {
        format!("{apostrophe}{s}")
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
