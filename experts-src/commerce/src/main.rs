//! commerce: order lists against a limited stock (moved out of the Core).
//!
//! orders.allocate {"text": "...الطلب 1 ... الطلب 2 ..."}: reads each order's quantity with
//! rules (orders.rs), allocates the stock exactly (first come, first served), and asks the
//! language model, when one is installed, to read every quantity a second time through the
//! Core (text.generate). Impossible readings are rejected; a different reading of a written
//! quantity is a note; an assumed quantity read differently makes the result uncertain.

mod orders;

use acp::{str_field, Component, Core, Result};
use serde_json::{json, Value};
use std::time::Instant;

const QTY_PROMPT: &str = "Customer message: \"{}\"\nHow many units does the customer order? Reply with one number only.";
const ADAPTER: &str = "terraflow-agency";

/// Having the language model re-read every quantity is optional verification, so it gets a
/// bounded slice of the invoke budget instead of all of it (the manifest declares 120 s).
/// A long or mistaken "order list" — a 25 KB file, say — must never consume the whole
/// deadline: the Core kills the process at the deadline and the request ends with no
/// answer at all.
const MODEL_BUDGET_MS: u64 = 30_000;
/// One model call needs this much of the deadline left to be worth starting.
const MIN_MODEL_CALL_MS: u64 = 15_000;
/// Hard cap on model calls, whatever the budget: this Expert reads order lists, not files.
const MAX_MODEL_CHECKS: usize = 200;

/// Whether the model re-read must stop now: the verification slice is spent, the Core's
/// deadline is too close to start another call, or the hard cap is reached.
fn stop_verifying(started: Instant, remaining_ms: Option<u64>, checks: usize) -> bool {
    started.elapsed().as_millis() as u64 >= MODEL_BUDGET_MS
        || remaining_ms.is_some_and(|left| left < MIN_MODEL_CALL_MS)
        || checks >= MAX_MODEL_CHECKS
}

fn first_count(reply: &str) -> Option<u32> {
    let n = acp::text::normalize(reply);
    let digits: String = n.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// The fine-tuned adapter of the active language model, when installed.
fn adapter() -> Option<&'static str> {
    let state = std::env::var("AURIOUN_MODEL_STATE").ok()?;
    let v: Value = serde_json::from_str(&std::fs::read_to_string(state).ok()?).ok()?;
    v["adapters"].as_array()?.iter().any(|a| a["id"] == ADAPTER).then_some(ADAPTER)
}

struct Commerce;

impl Component for Commerce {
    fn id(&self) -> &str {
        "commerce"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["orders.allocate"]
    }
    fn invoke(&mut self, _cap: &str, input: &Value, core: &mut Core) -> Result {
        let text = str_field(input, "text")?;
        let Some(list) = orders::parse(text) else {
            return Ok(json!({"status": "abstained", "reason": "no numbered orders found", "orders": []}));
        };
        let mut model_q: Vec<Option<u32>> = vec![None; list.orders.len()];
        let mut model_error = None;
        let mut model_checks = 0usize;
        let mut stopped = None;
        let started = Instant::now();
        for (i, o) in list.orders.iter().enumerate() {
            // Stop before the deadline, not at it: whatever was read by rules is still a
            // useful answer, a killed process is not.
            if stop_verifying(started, core.remaining_ms(), model_checks) {
                stopped = Some(format!(
                    "the language model re-read {} of {} order(s); the rest were read by rules only, to answer inside the invoke deadline",
                    model_q.iter().filter(|q| q.is_some()).count(),
                    list.orders.len()
                ));
                break;
            }
            model_checks += 1;
            let mut req = json!({"prompt": QTY_PROMPT.replace("{}", &o.text), "max_tokens": 8, "temperature": 0.0});
            if let Some(a) = adapter() {
                req["adapter"] = json!(a);
            }
            match core.call("text.generate", req) {
                Ok(r) => model_q[i] = r["text"].as_str().and_then(first_count),
                Err(e) => {
                    if !e.message.contains("UNKNOWN_CAPABILITY") {
                        model_error = Some(e.message);
                    }
                    break;
                }
            }
        }
        let checked = model_q.iter().any(|q| q.is_some());
        let finals: Vec<Option<u32>> = list.orders.iter().zip(&model_q).map(|(o, m)| if o.cue == "none" { *m } else { o.quantity }).collect();
        let (mut rows, summary) = orders::allocate(&list, &finals);
        let (mut disagreements, mut noted, mut rejected) = (0, 0, 0);
        for ((row, o), m) in rows.iter_mut().zip(&list.orders).zip(&model_q) {
            row["quantity_read_from"] = json!(o.cue);
            row["rules_quantity"] = json!(o.quantity);
            // Only orders the model actually answered are compared; a stop before the
            // deadline leaves the rest as rules-only readings, not as "rejected".
            if m.is_some() {
                row["model_quantity"] = json!(m);
                let verdict = orders::judge_reading(&o.text, o.quantity, *m);
                row["agreement"] = json!(verdict);
                match verdict {
                    "disagree" if ["digit", "word", "dual"].contains(&o.cue.as_str()) => noted += 1,
                    "disagree" => disagreements += 1,
                    "rejected" => rejected += 1,
                    _ => {}
                }
            }
        }
        let assumed = list.orders.iter().filter(|o| o.cue == "assumed" || o.cue == "none").count();
        let mut why = Vec::new();
        if list.stock.is_none() {
            why.push("no stock quantity found in the instructions; quantities are listed, nothing is allocated".to_string());
        }
        if assumed > 0 {
            why.push(format!("{assumed} order(s) state no quantity; one unit was assumed"));
        }
        if disagreements > 0 {
            why.push(format!("the language model read {disagreements} order(s) with no written quantity differently from the one unit assumed"));
        }
        let mut notes = Vec::new();
        if noted > 0 {
            notes.push(format!("the language model read {noted} written quantity(ies) differently; the written quantity was used"));
        }
        if rejected > 0 {
            notes.push(format!("{rejected} reading(s) by the language model were impossible for the text (a model number or a count written nowhere) and were ignored"));
        }
        if let Some(s) = stopped {
            notes.push(s);
        }
        Ok(json!({"status": if why.is_empty() { "ok" } else { "uncertain" }, "reason": if why.is_empty() { Value::Null } else { json!(why.join("; ")) },
                  "notes": notes, "language_model": model_error, "checked_by": if checked { "rules + language model" } else { "rules only" },
                  "model_checks": model_checks, "orders": rows, "summary": summary}))
    }
}

fn main() {
    acp::serve(Commerce)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_stops_before_the_invoke_deadline_not_at_it() {
        let started = Instant::now();
        // Fresh turn, deadline far away, few checks done: keep verifying.
        assert!(!stop_verifying(started, Some(120_000), 0));
        assert!(!stop_verifying(started, None, 3));
        // The Core's deadline is close: stop now, whatever the model budget says.
        assert!(stop_verifying(started, Some(MIN_MODEL_CALL_MS - 1), 0));
        assert!(!stop_verifying(started, Some(MIN_MODEL_CALL_MS), 0));
        // Hard cap: a file full of "order N" cannot run hundreds of model calls.
        assert!(stop_verifying(started, Some(120_000), MAX_MODEL_CHECKS));
        // No deadline declared (unit tests, other hosts): the local slice still bounds it.
        let old = Instant::now() - std::time::Duration::from_millis(MODEL_BUDGET_MS + 1);
        assert!(stop_verifying(old, None, 0));
    }
}
