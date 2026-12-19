//! Roadmap parsing — exact legacy semantics (SPEC-003).
//!
//! - a `## …` line opens a section (title without the `# `, trimmed);
//! - only the literal shapes `- [ ]` and `- [x]` (`x` LOWERCASE) are
//!   recognized; `- [X]` does not exist in the oracle;
//! - tasks before the first section are ignored (no "(top)" bucket);
//! - no literal checkbox in the file → raw mode: `sections = []`,
//!   `percent = 0`, markdown returned as is (`raw` field);
//! - a section without any task does not appear in the output;
//! - nothing else is parsed (no `###` sub-levels).

/// A counted section: title, done tasks, todo tasks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadmapSectionCounts {
    pub title: String,
    pub done: u32,
    pub todo: u32,
}

/// Parsed roadmap document. `raw` = `Some(markdown)` only in raw mode
/// (legacy inheritance: `rawContent` is `null` when the file has
/// checkboxes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadmapDoc {
    pub sections: Vec<RoadmapSectionCounts>,
    /// Progress percentage: legacy `Math.round` (half toward +∞).
    pub percent: u8,
    pub raw: Option<String>,
}

/// Parses the markdown content of a roadmap.
#[must_use]
pub fn parse(content: &str) -> RoadmapDoc {
    // Legacy gate: checkbox mode is activated only by a literal
    // `- [ ]` / `- [x]` shape at line start. A file containing
    // only `- [X]`s therefore falls into raw mode.
    let has_checkboxes = content.split('\n').any(|line| {
        let line = strip_cr(line);
        line.starts_with("- [x]") || line.starts_with("- [ ]")
    });
    if !has_checkboxes {
        return RoadmapDoc {
            sections: Vec::new(),
            percent: 0,
            raw: Some(content.to_string()),
        };
    }

    let mut sections: Vec<RoadmapSectionCounts> = Vec::new();
    let mut current: Option<RoadmapSectionCounts> = None;
    let mut total_tasks = 0u32;
    let mut done_tasks = 0u32;

    for line in content.split('\n') {
        let line = strip_cr(line);
        if let Some(title) = section_title(line) {
            if let Some(section) = current.take() {
                push_if_not_empty(&mut sections, section);
            }
            current = Some(RoadmapSectionCounts {
                title,
                done: 0,
                todo: 0,
            });
            continue;
        }
        let Some((done, _label)) = parse_task(line) else {
            continue;
        };
        let Some(section) = current.as_mut() else {
            continue; // task before the first section: ignored
        };
        if done {
            section.done += 1;
            done_tasks += 1;
        } else {
            section.todo += 1;
        }
        total_tasks += 1;
    }
    if let Some(section) = current.take() {
        push_if_not_empty(&mut sections, section);
    }

    let percent = if total_tasks > 0 {
        // Legacy Math.round: (done/total)*100 rounded half toward +∞.
        ((f64::from(done_tasks) * 100.0 / f64::from(total_tasks)).round()) as u8
    } else {
        0
    };

    RoadmapDoc {
        sections,
        percent,
        raw: None,
    }
}

fn strip_cr(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

/// `^##\s+(.+)$`: `##` followed by at least one whitespace and a non-empty title.
/// `##Without space` is not a section, `###` neither.
fn section_title(line: &str) -> Option<String> {
    let rest = line.strip_prefix("##")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let title = rest.trim();
    if title.is_empty() {
        None
    } else {
        Some(title.to_string())
    }
}

/// `^-\s+\[([ x])\]\s*(.*)`: dash, at least one whitespace, `[x]` or `[ ]`
/// (lowercase x only), trimmed label. `- [X]` is not a task.
fn parse_task(line: &str) -> Option<(bool, String)> {
    let rest = line.strip_prefix('-')?;
    let after_spaces = rest.trim_start_matches(char::is_whitespace);
    if after_spaces.len() == rest.len() {
        return None; // no whitespace after the dash
    }
    let inside = after_spaces.strip_prefix('[')?;
    let mut chars = inside.chars();
    let marker = chars.next()?;
    if marker != ' ' && marker != 'x' {
        return None;
    }
    let after_marker = inside.strip_prefix(marker)?;
    let label = after_marker.strip_prefix(']')?.trim();
    Some((marker == 'x', label.to_string()))
}

fn push_if_not_empty(sections: &mut Vec<RoadmapSectionCounts>, section: RoadmapSectionCounts) {
    // Legacy inheritance: a section without a task does not appear.
    if section.done + section.todo > 0 {
        sections.push(section);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_before_first_section_are_ignored() {
        let doc = parse("- [ ] orphan\n\n## Dev\n- [x] done\n- [ ] to do\n");
        assert_eq!(doc.sections.len(), 1);
        assert_eq!(doc.sections[0].title, "Dev");
        assert_eq!(doc.sections[0].done, 1);
        assert_eq!(doc.sections[0].todo, 1);
        assert_eq!(doc.percent, 50);
        assert_eq!(doc.raw, None);
    }

    #[test]
    fn checkbox_gate_is_literal_lower_x_or_space() {
        // A file containing ONLY `- [X]` (uppercase) does not trigger
        // checkbox mode: raw mode (exact legacy of the oracle).
        let doc = parse("# Title\n- [X] only\n");
        assert_eq!(doc.sections, Vec::new());
        assert_eq!(doc.percent, 0);
        assert_eq!(doc.raw, Some("# Title\n- [X] only\n".to_string()));

        // A single literal checkbox activates the mode, the `- [X]` is
        // ignored as a task.
        let doc = parse("## S\n- [x] ok\n- [X] ignored\n");
        assert_eq!(doc.sections.len(), 1);
        assert_eq!(doc.sections[0].done, 1);
        assert_eq!(doc.sections[0].todo, 0);
    }

    #[test]
    fn no_checkbox_at_all_is_raw_mode() {
        let doc = parse("# Plan\nsome text,\nnothing checked\n");
        assert_eq!(doc.sections, Vec::new());
        assert_eq!(doc.percent, 0);
        assert_eq!(
            doc.raw,
            Some("# Plan\nsome text,\nnothing checked\n".to_string())
        );
    }

    #[test]
    fn empty_sections_are_dropped() {
        let doc = parse("## Empty\n## Filled\n- [ ] task\n## Empty too\n");
        assert_eq!(doc.sections.len(), 1);
        assert_eq!(doc.sections[0].title, "Filled");
    }

    #[test]
    fn section_regex_needs_whitespace_after_hashes() {
        let doc = parse("##No space\n- [x] outside section\n### Sub-level\n- [ ] same\n");
        assert!(doc.sections.is_empty());
        assert_eq!(doc.percent, 0);
        // no valid checkboxes before a section → but there is a checkbox:
        // they are before the first section → ignored
    }

    #[test]
    fn percent_rounds_half_up_like_js() {
        assert_eq!(parse("## S\n- [x] a\n- [ ] b\n- [ ] c\n").percent, 33); // 1/3
        assert_eq!(parse("## S\n- [x] a\n- [x] b\n- [ ] c\n").percent, 67); // 2/3
        assert_eq!(parse("## S\n- [x] a\n- [ ] b\n").percent, 50); // 1/2
        assert_eq!(parse("## S\n- [x] a\n- [x] b\n").percent, 100);
    }

    #[test]
    fn task_form_variants() {
        // The gate requires a literal form; a file without it is raw.
        assert_eq!(
            parse("## S\n-  [x] two spaces\n-[] nothing\n").raw,
            Some("## S\n-  [x] two spaces\n-[] nothing\n".to_string())
        );

        // With the gate active: `-  [x]` (two spaces) passes the task
        // parser (legacy regex `^-\s+\[([ x])\]`), `-[]` is not one.
        let doc = parse("## S\n- [x] gate\n-  [x] two spaces\n-[] not a task\n");
        assert_eq!(doc.sections[0].done, 2);
        assert_eq!(doc.sections[0].todo, 0);

        // Trimmed labels, free text around.
        let doc = parse("##  Title with spaces  \n- [ ]   label   \n");
        assert_eq!(doc.sections[0].title, "Title with spaces");
        assert_eq!(doc.sections[0].todo, 1);
    }

    #[test]
    fn crlf_lines_are_handled() {
        let doc = parse("## Dev\r\n- [x] done\r\n- [ ] to do\r\n");
        assert_eq!(doc.sections.len(), 1);
        assert_eq!(doc.sections[0].title, "Dev");
        assert_eq!(doc.sections[0].done, 1);
        assert_eq!(doc.sections[0].todo, 1);
    }

    #[test]
    fn checkbox_only_counts_inside_sections() {
        // A literal checkbox anywhere activates checkbox mode, but
        // only tasks under a section are counted.
        let doc = parse("- [x] gate at the top\n## S\n- [ ] sub section\n");
        assert_eq!(doc.sections.len(), 1);
        assert_eq!(doc.sections[0].todo, 1);
        assert_eq!(doc.percent, 0);
    }
}
