//! Deterministic, KV-cache-stable Tier-2 project knowledge prefix builder.

use std::fs;
use std::path::Path;

const MAX_DOC_BYTES: usize = 16_384;

const CONTEXT_FILES: &[&str] = &[
    ".agent-workflow/WORKFLOW.md",
    ".agent-workflow/LOADOUT.md",
    ".project-context/working-context.md",
    ".project-context/code-map.md",
];

const SKILL_DIRS: &[&str] = &[
    ".agents/skills",
    ".claude/skills",
    ".cursor/skills",
    ".zcode/skills",
    "shared/skills_folder",
];

/// Fast deterministic token heuristic (`ceil(bytes / 4)`).
pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.len().div_ceil(4)
    }
}

/// Frozen Tier-2 system knowledge prefix and provenance metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeSnapshot {
    pub immutable_prefix: String,
    pub prefix_tokens: usize,
    pub loaded_sources: Vec<String>,
}

fn truncate_on_line_boundary(raw: &str, max_bytes: usize) -> String {
    if raw.len() <= max_bytes {
        return raw.trim_end().to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    let slice = &raw[..end];
    let cut = slice.rfind('\n').filter(|&idx| idx > 0).unwrap_or(end);
    format!("{}\n... [truncated]", raw[..cut].trim_end())
}

fn strip_quotes(val: &str) -> &str {
    let trimmed = val.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

fn parse_skill_summary(skill_md: &str, fallback_name: &str) -> (String, String) {
    let mut lines = skill_md.lines();
    let mut name = fallback_name.to_string();
    let mut desc = String::new();
    if lines.next().map(str::trim) == Some("---") {
        for line in lines {
            let trimmed = line.trim();
            if trimmed == "---" {
                break;
            }
            if let Some(rest) = trimmed.strip_prefix("name:") {
                let parsed = strip_quotes(rest);
                if !parsed.is_empty() {
                    name = parsed.to_string();
                }
            } else if let Some(rest) = trimmed.strip_prefix("description:") {
                desc = strip_quotes(rest)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        }
    }
    if desc.is_empty() {
        desc = skill_md
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && *l != "---" && !l.starts_with('#'))
            .unwrap_or("Skill procedure")
            .to_string();
    }
    (name, desc)
}

fn collect_skill_catalog(workspace: &Path) -> Option<(String, Vec<String>)> {
    let (rel_dir, full_dir) = SKILL_DIRS
        .iter()
        .map(|rel| (*rel, workspace.join(rel)))
        .find(|(_, path)| path.is_dir())?;
    let Ok(entries) = fs::read_dir(&full_dir) else {
        return None;
    };
    let mut subdirs: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    subdirs.sort();

    let mut catalog = Vec::new();
    for folder in subdirs {
        let skill_path = full_dir.join(&folder).join("SKILL.md");
        if let Ok(raw) = fs::read_to_string(&skill_path) {
            let (name, desc) = parse_skill_summary(&raw, &folder);
            catalog.push(format!("- {name}: {desc}"));
        }
    }
    if catalog.is_empty() {
        None
    } else {
        Some((rel_dir.to_string(), catalog))
    }
}

/// Builds a strictly deterministic, cache-stable Tier-2 prefix from workspace docs and skills.
pub fn build_knowledge_prefix(workspace: &Path) -> KnowledgeSnapshot {
    let mut sections = Vec::new();
    let mut loaded_sources = Vec::new();

    for rel in CONTEXT_FILES {
        let path = workspace.join(rel);
        if let Ok(raw) = fs::read_to_string(&path) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let body = truncate_on_line_boundary(trimmed, MAX_DOC_BYTES);
                sections.push(format!("## Source: {rel}\n{body}"));
                loaded_sources.push((*rel).to_string());
            }
        }
    }

    if let Some((skill_dir, entries)) = collect_skill_catalog(workspace) {
        sections.push(format!(
            "## Active Skill Catalog ({skill_dir})\n{}",
            entries.join("\n")
        ));
        loaded_sources.push(skill_dir);
    }

    let immutable_prefix = if sections.is_empty() {
        "M-AGI Knowledge Core (no workspace knowledge files found).".to_string()
    } else {
        format!(
            "# M-AGI Frozen Workspace Knowledge\n\n{}",
            sections.join("\n\n")
        )
    };
    let prefix_tokens = estimate_tokens(&immutable_prefix);
    KnowledgeSnapshot {
        immutable_prefix,
        prefix_tokens,
        loaded_sources,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn make_temp_ws(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("m_agi_know_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".agent-workflow")).expect("mkdir .agent-workflow");
        fs::create_dir_all(dir.join(".project-context")).expect("mkdir .project-context");
        fs::create_dir_all(dir.join(".agents/skills/zeta")).expect("mkdir zeta");
        fs::create_dir_all(dir.join(".agents/skills/alpha")).expect("mkdir alpha");
        dir
    }

    #[test]
    fn deterministic_prefix_across_repeated_calls() {
        let ws = make_temp_ws("deterministic");
        fs::write(
            ws.join(".agent-workflow/WORKFLOW.md"),
            "# Workflow\nVerify before claiming.\n",
        )
        .expect("write WORKFLOW");
        fs::write(
            ws.join(".project-context/working-context.md"),
            "Active task: build m-agi.\n",
        )
        .expect("write working-context");
        fs::write(
            ws.join(".agents/skills/zeta/SKILL.md"),
            "---\nname: zeta\ndescription: \"Last alphabetically\"\n---\n",
        )
        .expect("write zeta");
        fs::write(
            ws.join(".agents/skills/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: \"First alphabetically\"\n---\n",
        )
        .expect("write alpha");

        let first = build_knowledge_prefix(&ws);
        let second = build_knowledge_prefix(&ws);
        assert_eq!(first, second);
        assert_eq!(first.immutable_prefix, second.immutable_prefix);
        assert_eq!(
            first.loaded_sources,
            vec![
                ".agent-workflow/WORKFLOW.md",
                ".project-context/working-context.md",
                ".agents/skills",
            ]
        );
        let alpha_pos = first
            .immutable_prefix
            .find("- alpha: First alphabetically")
            .expect("alpha");
        let zeta_pos = first
            .immutable_prefix
            .find("- zeta: Last alphabetically")
            .expect("zeta");
        assert!(alpha_pos < zeta_pos);
        assert_eq!(
            first.prefix_tokens,
            estimate_tokens(&first.immutable_prefix)
        );

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn truncates_oversized_files_on_line_boundary() {
        let ws = make_temp_ws("truncate");
        let line = "0123456789abcdef0123456789abcdef\n";
        let big = line.repeat(700);
        assert!(big.len() > MAX_DOC_BYTES);
        fs::write(ws.join(".agent-workflow/WORKFLOW.md"), big).expect("write oversized doc");

        let snap = build_knowledge_prefix(&ws);
        assert!(snap.immutable_prefix.contains("... [truncated]"));
        assert!(snap.immutable_prefix.len() < MAX_DOC_BYTES + 256);

        let _ = fs::remove_dir_all(&ws);
    }
}
