//! Live chat plan-step tracker (`0/N steps`), human-readable action summarizer, and subagent swarm state.

use crate::i18n::{active_lang, tr, UiLang};
use crate::{ActivityEvent, ActivityKind, PlanStep, PlanStepStatus, SubagentStatus, SubagentTrace};

const MAX_PLAN_STEPS: usize = 10;
const MAX_SUBAGENTS: usize = 10;

fn clean_step_title(raw: &str) -> String {
    let mut t = raw
        .trim()
        .trim_matches('*')
        .trim_matches('#')
        .trim()
        .to_string();
    for pfx in [
        "Этап ",
        "этап ",
        "Stage ",
        "stage ",
        "Шаг ",
        "шаг ",
        "Step ",
        "step ",
    ] {
        if let Some(rest) = t.strip_prefix(pfx) {
            let after_num = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            if let Some(stripped) = after_num
                .trim_start()
                .strip_prefix('—')
                .or_else(|| after_num.trim_start().strip_prefix('-'))
                .or_else(|| after_num.trim_start().strip_prefix(':'))
                .or_else(|| after_num.trim_start().strip_prefix('.'))
                .or_else(|| after_num.trim_start().strip_prefix(')'))
            {
                let cand = stripped.trim().trim_matches('*').trim();
                if !cand.is_empty() {
                    t = cand.to_string();
                }
            }
            break;
        }
    }
    let single = t.split_whitespace().collect::<Vec<_>>().join(" ");
    single.chars().take(84).collect()
}

/// Extracts ordered plan steps from an assistant plan message (`**Этап 1 — ...**`, `1) ...`, `- [ ] ...`).
pub fn extract_plan_steps_from_text(text: &str) -> Vec<PlanStep> {
    let mut stages = Vec::new();
    for line in text.lines().map(str::trim) {
        let plain = line.trim_start_matches('#').trim().trim_matches('*').trim();
        let low = plain.to_lowercase();
        let is_stage = (low.starts_with("этап ")
            || low.starts_with("stage ")
            || low.starts_with("шаг ")
            || low.starts_with("step "))
            && plain
                .chars()
                .skip_while(|c| !c.is_whitespace())
                .find(|c| !c.is_whitespace())
                .is_some_and(|c| c.is_ascii_digit());
        if is_stage {
            let title = clean_step_title(plain);
            if !title.is_empty() && !stages.iter().any(|s: &PlanStep| s.title == title) {
                stages.push(PlanStep {
                    title,
                    status: PlanStepStatus::Pending,
                });
            }
        }
    }
    if stages.len() >= 2 {
        stages.truncate(MAX_PLAN_STEPS);
        return stages;
    }

    let mut numbered = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line
            .strip_prefix("- [ ] ")
            .or_else(|| line.strip_prefix("* [ ] "))
        {
            let title = clean_step_title(rest);
            if !title.is_empty() {
                numbered.push(PlanStep {
                    title,
                    status: PlanStepStatus::Pending,
                });
            }
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("- [x] ")
            .or_else(|| line.strip_prefix("- [X] "))
        {
            let title = clean_step_title(rest);
            if !title.is_empty() {
                numbered.push(PlanStep {
                    title,
                    status: PlanStepStatus::Done,
                });
            }
            continue;
        }
        let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 && line.len() > digits + 2 {
            if let Some(rest) = line[digits..]
                .strip_prefix(") ")
                .or_else(|| line[digits..].strip_prefix(". "))
            {
                let title = clean_step_title(rest);
                if !title.is_empty() && !title.contains("://") {
                    numbered.push(PlanStep {
                        title,
                        status: PlanStepStatus::Pending,
                    });
                }
            }
        }
    }
    if numbered.len() >= 2 {
        numbered.truncate(MAX_PLAN_STEPS);
        numbered
    } else {
        Vec::new()
    }
}

/// Returns `true` when `prompt` looks like an approval or continuation of the previous plan.
pub fn is_plan_approval_prompt(prompt: &str) -> bool {
    let low = prompt.trim().to_lowercase();
    if low.is_empty() || low.starts_with('/') {
        return false;
    }
    let words: Vec<&str> = low
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() > 14 {
        return false;
    }
    const APPROVAL_TOKENS: &[&str] = &[
        "да",
        "го",
        "газ",
        "поехали",
        "давай",
        "делаем",
        "делай",
        "ок",
        "окей",
        "стартуем",
        "подтверждаю",
        "согласен",
        "yes",
        "go",
        "ok",
        "proceed",
        "approve",
        "approved",
        "lgtm",
    ];
    words.iter().any(|w| APPROVAL_TOKENS.contains(w))
}

/// Returns `(done_steps, total_steps)` for rendering `K/N steps`.
pub fn step_counts(steps: &[PlanStep]) -> (usize, usize) {
    let done = steps
        .iter()
        .filter(|s| s.status == PlanStepStatus::Done)
        .count();
    (done, steps.len())
}

/// Marks the first pending step as `InProgress` (`0/N steps`) when execution begins.
pub fn begin_auto_plan_execution(steps: &mut [PlanStep]) {
    if !steps.is_empty() && !steps.iter().any(|s| s.status == PlanStepStatus::InProgress) {
        if let Some(first) = steps
            .iter_mut()
            .find(|s| s.status == PlanStepStatus::Pending)
        {
            first.status = PlanStepStatus::InProgress;
        }
    }
}

/// Advances auto-extracted plan steps proportionally as write/exec operations complete.
pub fn advance_auto_plan_on_op(steps: &mut [PlanStep], completed_ops: usize) {
    let len = steps.len();
    if len < 2 || completed_ops == 0 {
        return;
    }
    let target_done = (completed_ops / 2).min(len - 1);
    for (idx, step) in steps.iter_mut().enumerate() {
        if idx < target_done {
            step.status = PlanStepStatus::Done;
        } else if idx == target_done && step.status != PlanStepStatus::Done {
            step.status = PlanStepStatus::InProgress;
        }
    }
}

/// Marks all steps `Done` (`N/N steps`) when a turn completes cleanly.
pub fn finish_auto_plan(steps: &mut [PlanStep]) {
    for s in steps.iter_mut() {
        s.status = PlanStepStatus::Done;
    }
}

/// Converts a normalized tool/skill activity into a concise human-readable live status sentence.
pub fn summarize_activity(act: &ActivityEvent) -> String {
    let t = act.target.trim();
    let ru = matches!(active_lang(), UiLang::Ru);
    match act.kind {
        ActivityKind::Search => {
            if t.is_empty() || t == "search_text" || t == "grep_search" {
                tr(
                    "Exploring codebase files for matching patterns...",
                    "Поиск совпадений по файлам проекта...",
                )
                .into()
            } else if ru {
                format!("Поиск файлов с \"{t}\"...")
            } else {
                format!("Exploring files containing \"{t}\"...")
            }
        }
        ActivityKind::Read => {
            if t.is_empty() {
                tr("Reading workspace files...", "Чтение файлов проекта...").into()
            } else if ru {
                format!("Чтение {t}...")
            } else {
                format!("Reading {t}...")
            }
        }
        ActivityKind::Write => {
            if t.is_empty() {
                tr(
                    "Applying edits to project files...",
                    "Применение правок к файлам проекта...",
                )
                .into()
            } else if ru {
                format!("Редактирование {t}...")
            } else {
                format!("Editing {t}...")
            }
        }
        ActivityKind::Exec => {
            if t.is_empty() {
                tr(
                    "Running verification command...",
                    "Выполнение команды проверки...",
                )
                .into()
            } else if ru {
                format!("Запуск `{t}`...")
            } else {
                format!("Running `{t}`...")
            }
        }
        ActivityKind::Skill => {
            if ru {
                format!("Активация скилла `{t}`...")
            } else {
                format!("Activating workflow skill `{t}`...")
            }
        }
        ActivityKind::Subagent => {
            if ru {
                format!("Делегирование части задачи агенту [{t}]...")
            } else {
                format!("Delegating task slice to agent [{t}]...")
            }
        }
        ActivityKind::Tool => {
            if ru {
                format!("Выполнение `{t}`...")
            } else {
                format!("Executing `{t}`...")
            }
        }
    }
}

/// Distills a subagent's prompt or description into a crisp one-line summary (`<= 74` chars).
pub fn summarize_subagent_brief(raw_brief: &str, fallback_role: &str) -> String {
    for line in raw_brief.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let stripped = line
            .trim_start_matches('#')
            .trim_start_matches('-')
            .trim_start_matches('*')
            .trim();
        let low = stripped.to_lowercase();
        if stripped.is_empty()
            || low.starts_with("you are ")
            || low.starts_with("strict allowed")
            || low.starts_with("critical guardrails")
        {
            continue;
        }
        let compact = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
        let count = compact.chars().count();
        return if count > 72 {
            let head: String = compact.chars().take(71).collect();
            format!("{head}…")
        } else {
            compact
        };
    }
    if fallback_role.trim().is_empty() {
        tr(
            "Analyzing assigned codebase slice...",
            "Анализ назначенного фрагмента кода...",
        )
        .into()
    } else if matches!(active_lang(), UiLang::Ru) {
        format!("Работа над {fallback_role}...")
    } else {
        format!("Working on {fallback_role}...")
    }
}

/// Inserts or updates a spawned subagent card in the live swarm tree.
pub fn upsert_subagent(list: &mut Vec<SubagentTrace>, incoming: SubagentTrace) {
    let existing = list.iter_mut().rev().find(|s| {
        (!incoming.id.is_empty() && s.id == incoming.id)
            || (s.role == incoming.role && s.status == SubagentStatus::Running)
    });
    if let Some(slot) = existing {
        if !incoming.id.is_empty() {
            slot.id = incoming.id;
        }
        if !incoming.role.is_empty() {
            slot.role = incoming.role;
        }
        if !incoming.summary.trim().is_empty() {
            slot.summary = incoming.summary;
        }
        slot.status = incoming.status;
        return;
    }
    list.push(incoming);
    if list.len() > MAX_SUBAGENTS {
        let drop_n = list.len() - MAX_SUBAGENTS;
        list.drain(0..drop_n);
    }
}

/// Marks any still-running subagents as `Done` when the parent turn finishes cleanly.
pub fn finalize_running_subagents(list: &mut [SubagentTrace], failed: bool) {
    let terminal = if failed {
        SubagentStatus::Failed
    } else {
        SubagentStatus::Done
    };
    for s in list.iter_mut() {
        if s.status == SubagentStatus::Running {
            s.status = terminal;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_stages_and_numbered_steps_and_summarizes_actions() {
        let plan = "Цель: обновить UI.\n\n**Этап 1 — Новая вкладка HARNESS**\n- Собрать группы.\n\n---\n\n**Этап 2 — Прогресс в чате**\n- Показать шаги.\n";
        let mut steps = extract_plan_steps_from_text(plan);
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].title, "Новая вкладка HARNESS");
        assert_eq!(steps[1].title, "Прогресс в чате");
        assert_eq!(step_counts(&steps), (0, 2));

        begin_auto_plan_execution(&mut steps);
        assert_eq!(steps[0].status, PlanStepStatus::InProgress);
        assert_eq!(step_counts(&steps), (0, 2));

        advance_auto_plan_on_op(&mut steps, 2);
        assert_eq!(steps[0].status, PlanStepStatus::Done);
        assert_eq!(steps[1].status, PlanStepStatus::InProgress);
        assert_eq!(step_counts(&steps), (1, 2));

        finish_auto_plan(&mut steps);
        assert_eq!(step_counts(&steps), (2, 2));

        assert!(is_plan_approval_prompt("да"));
        assert!(is_plan_approval_prompt("Давай поехали!"));
        assert!(!is_plan_approval_prompt("/harness"));

        let summary = summarize_activity(&ActivityEvent {
            kind: ActivityKind::Search,
            target: "ForgeTab".into(),
            detail: String::new(),
            finished: false,
        });
        assert_eq!(summary, "Exploring files containing \"ForgeTab\"...");
    }

    #[test]
    fn subagent_brief_and_upsert_lifecycle() {
        let brief = summarize_subagent_brief(
            "You are Scout.\nInspect crates/m-agi/src/tui/forge_view.rs and map 3 sub-tabs.",
            "Forge Scout",
        );
        assert!(brief.contains("Inspect crates/m-agi/src/tui/forge_view.rs"));

        let mut subs = Vec::new();
        upsert_subagent(
            &mut subs,
            SubagentTrace {
                id: "sub-1".into(),
                role: "Forge Scout".into(),
                summary: brief,
                status: SubagentStatus::Running,
            },
        );
        assert_eq!(subs.len(), 1);
        finalize_running_subagents(&mut subs, false);
        assert_eq!(subs[0].status, SubagentStatus::Done);
    }
}
