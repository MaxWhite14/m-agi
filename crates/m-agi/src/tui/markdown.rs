//! Markdown-to-Ratatui renderer for chat streaming, tables, alerts, and code fences.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::theme::{self, bold, fg};

const KW: &str = " fn let mut pub struct enum impl trait match if else for while loop return use mod async await def class import from func type var const function export true false None Some Ok Err self Self ";

fn sp(s: impl Into<String>, st: Style) -> Span<'static> {
    Span::styled(s.into(), st)
}

fn flush(b: &mut String, out: &mut Vec<Span<'static>>, st: Style) {
    if !b.is_empty() {
        out.push(sp(std::mem::take(b), st));
    }
}

fn pfx_line(pfx: String, pst: Style, body: &str, bst: Style) -> Line<'static> {
    let mut v = if pfx.is_empty() {
        vec![]
    } else {
        vec![sp(pfx, pst)]
    };
    v.extend(parse_inline(body, bst));
    Line::from(v)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Strips ANSI CSI/OSC sequences and `\r`, expands `\t` to 4 spaces, and drops other control chars except `\n`.
pub fn sanitize_terminal_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 < bytes.len() && bytes[i + 1] == b'[' {
                let mut j = i + 2;
                while j < bytes.len()
                    && (bytes[j].is_ascii_digit() || matches!(bytes[j], b';' | b'?'))
                {
                    j += 1;
                }
                if j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                    i = j + 1;
                    continue;
                }
            } else if i + 1 < bytes.len() && bytes[i + 1] == b']' {
                if let Some(rel) = raw[i + 2..].find('\x07') {
                    i = i + 2 + rel + 1;
                    continue;
                }
            }
            i += 1;
            continue;
        }
        let ch = raw[i..].chars().next().expect("valid utf-8 boundary");
        i += ch.len_utf8();
        match ch {
            '\r' => {}
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Renders Markdown `text` into styled Ratatui lines with `indent` and `max_width` bounds.
pub fn render_markdown(text: &str, indent: &str, max_width: usize) -> Vec<Line<'static>> {
    let pal = theme::palette();
    let clean = sanitize_terminal_text(text);
    let raw: Vec<&str> = clean.lines().collect();
    let (mut out, mut i, mut fence, mut blanks) = (Vec::with_capacity(raw.len()), 0, false, 0);
    while i < raw.len() {
        let (line, tr) = (raw[i], raw[i].trim());
        if fence {
            blanks = 0;
            if tr.starts_with("```") && tr.trim_start_matches('`').trim().is_empty() {
                let w = max_width.saturating_sub(indent.len() + 1).clamp(12, 56);
                out.push(Line::styled(
                    format!("{indent}╰{}", "─".repeat(w)),
                    fg(pal.purple),
                ));
                fence = false;
            } else {
                out.push(render_code_line(line, indent));
            }
        } else if let Some(s) = tactical_line(line, indent) {
            blanks = 0;
            out.push(s);
        } else if let Some(lang) = tr.strip_prefix("```") {
            blanks = 0;
            let lbl = if lang.trim().is_empty() {
                "code"
            } else {
                lang.trim()
            };
            let w = max_width
                .saturating_sub(indent.len() + lbl.width() + 4)
                .clamp(6, 48);
            out.push(Line::styled(
                format!("{indent}╭─ {lbl} {}", "─".repeat(w)),
                fg(pal.purple),
            ));
            fence = true;
        } else if tr.starts_with('|') {
            blanks = 0;
            let s = i;
            while i < raw.len() && raw[i].trim().starts_with('|') {
                i += 1;
            }
            render_table(&raw[s..i], indent, max_width, &mut out);
            continue;
        } else if tr.is_empty() {
            blanks += 1;
            if blanks <= 1 {
                out.push(Line::raw(""));
            }
        } else {
            blanks = 0;
            out.push(render_block(line, tr, indent, max_width));
        }
        i += 1;
    }
    out
}

fn tactical_line(line: &str, indent: &str) -> Option<Line<'static>> {
    let p = theme::palette();
    if let Some(rest) = line.strip_prefix("  ▣ ") {
        return Some(Line::styled(format!("  ▣ {rest}"), bold(p.amber)));
    }
    if let Some(rest) = line.strip_prefix("▣ ") {
        return Some(Line::styled(format!("{indent}▣ {rest}"), bold(p.amber)));
    }
    let pairs = [
        ("  ◈ SKILL", p.gold, p.neon_green),
        ("◈ SKILL", p.gold, p.neon_green),
        ("  > READ", p.steel, p.steel),
        ("> READ", p.steel, p.steel),
        ("  + WRITE", p.steel, p.steel),
        ("+ WRITE", p.steel, p.steel),
        ("  ? SEARCH", p.steel, p.steel),
        ("? SEARCH", p.steel, p.steel),
        ("  $ EXEC", p.steel, p.steel),
        ("$ EXEC", p.steel, p.steel),
        ("  ⚙ TOOL", p.steel, p.steel),
        ("⚙ TOOL", p.steel, p.steel),
        ("  ▸ ", p.steel, p.steel),
        ("▸ ", p.steel, p.steel),
        ("  ├─ ❖", p.purple, p.steel),
        ("  └─ ❖", p.purple, p.steel),
    ];
    for (pfx, pc, rc) in pairs {
        if let Some(rest) = line.strip_prefix(pfx) {
            let h = if pfx.starts_with(' ') {
                pfx.into()
            } else {
                format!("{indent}{pfx}")
            };
            return Some(Line::from(vec![sp(h, bold(pc)), sp(rest, fg(rc))]));
        }
    }
    (line.contains("[cleared:") && line.contains("recall_id=")).then(|| {
        let s = if indent.is_empty() || line.starts_with(indent) {
            line
        } else {
            ""
        };
        let txt = if s.is_empty() {
            format!("{indent}{line}")
        } else {
            s.into()
        };
        Line::styled(txt, fg(p.gold).add_modifier(Modifier::ITALIC))
    })
}

fn render_code_line(line: &str, indent: &str) -> Line<'static> {
    let p = theme::palette();
    let cmt = fg(p.steel).bg(p.code_bg).add_modifier(Modifier::ITALIC);
    if line.trim_start().starts_with("//") || line.trim_start().starts_with('#') {
        return Line::from(vec![sp(format!("{indent}│ "), fg(p.purple)), sp(line, cmt)]);
    }
    let base = fg(p.prose_fg).bg(p.code_bg);
    let (mut out, mut buf, mut i) = (
        vec![sp(format!("{indent}│ "), fg(p.purple))],
        String::new(),
        0,
    );
    while let Some(ch) = line.get(i..).and_then(|s| s.chars().next()) {
        let r = &line[i..];
        if r.starts_with("//") {
            flush(&mut buf, &mut out, base);
            out.push(sp(r, cmt));
            break;
        }
        i += if ch == '"' {
            flush(&mut buf, &mut out, base);
            let (mut e, mut esc) = (1, false);
            for c in r[1..].chars() {
                e += c.len_utf8();
                if !esc && c == '"' {
                    break;
                }
                esc = !esc && c == '\\';
            }
            out.push(sp(&r[..e], fg(p.neon_green).bg(p.code_bg)));
            e
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            let e = r
                .find(|c: char| !(c.is_ascii_alphanumeric() || c.is_ascii_digit() || c == '_'))
                .unwrap_or(r.len());
            let w = &r[..e];
            if KW.contains(&format!(" {w} ")) {
                flush(&mut buf, &mut out, base);
                out.push(sp(w, bold(p.amber).bg(p.code_bg)));
            } else {
                buf.push_str(w);
            }
            e
        } else {
            buf.push(ch);
            ch.len_utf8()
        };
    }
    flush(&mut buf, &mut out, base);
    Line::from(out)
}

fn is_sep(r: &[&str]) -> bool {
    !r.is_empty()
        && r.iter()
            .all(|c| c.contains('-') && c.chars().all(|x| x == '-' || x == ':'))
}

fn render_table(rows: &[&str], indent: &str, max_width: usize, out: &mut Vec<Line<'static>>) {
    let p = theme::palette();
    let parsed: Vec<Vec<&str>> = rows
        .iter()
        .map(|r| {
            let t = r.trim();
            let s = t.strip_prefix('|').unwrap_or(t);
            s.strip_suffix('|')
                .unwrap_or(s)
                .split('|')
                .map(str::trim)
                .collect()
        })
        .collect();
    let cols = parsed.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![1usize; cols];
    for r in parsed.iter().filter(|r| !is_sep(r)) {
        for (c, cell) in r.iter().enumerate() {
            let w: usize = parse_inline(cell, fg(p.prose_fg))
                .iter()
                .map(|s| s.content.width())
                .sum();
            widths[c] = widths[c].max(w);
        }
    }
    let budget = max_width
        .saturating_sub(indent.width() + cols * 3 + 1)
        .max(cols * 3);
    while widths.iter().sum::<usize>() > budget {
        let Some(m) = widths.iter_mut().max().filter(|w| **w > 3) else {
            break;
        };
        *m -= 1;
    }
    let has_hdr = parsed.len() >= 2 && is_sep(&parsed[1]);
    for (ri, r) in parsed.iter().enumerate() {
        if is_sep(r) {
            let segs: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
            out.push(Line::styled(
                format!("{indent}├─{}─┤", segs.join("─┼─")),
                fg(p.steel),
            ));
            continue;
        }
        let st = if has_hdr && ri == 0 {
            bold(p.amber)
        } else {
            fg(p.prose_fg)
        };
        let mut row = vec![sp(format!("{indent}│ "), fg(p.steel))];
        for (c, w) in widths.iter().enumerate() {
            let cs = parse_inline(r.get(c).copied().unwrap_or(""), st);
            let dw: usize = cs.iter().map(|s| s.content.width()).sum();
            row.extend(cs);
            if *w > dw {
                row.push(Span::raw(" ".repeat(w - dw)));
            }
            row.push(sp(if c + 1 == cols { " │" } else { " │ " }, fg(p.steel)));
        }
        out.push(Line::from(row));
    }
}

fn render_block(line: &str, tr: &str, indent: &str, max_width: usize) -> Line<'static> {
    let pal = theme::palette();
    let cmp: String = tr.chars().filter(|c| !c.is_whitespace()).collect();
    if cmp.len() >= 3
        && cmp
            .chars()
            .next()
            .is_some_and(|f| matches!(f, '-' | '_' | '*') && cmp.chars().all(|c| c == f))
    {
        let w = max_width.saturating_sub(indent.len()).clamp(12, 56);
        return Line::styled(format!("{indent}{}", "─".repeat(w)), fg(pal.amber));
    }
    for (t, p, col, ul) in [
        ("# ", "█ ", pal.amber, true),
        ("## ", "▍ ", pal.cyan, false),
        ("#### ", "▸ ", pal.gold, false),
        ("### ", "▸ ", pal.gold, false),
    ] {
        if let Some(b) = tr.strip_prefix(t) {
            let st = if ul {
                bold(col).add_modifier(Modifier::UNDERLINED)
            } else {
                bold(col)
            };
            return pfx_line(format!("{indent}{p}"), bold(col), b.trim_start(), st);
        }
    }
    if let Some(q) = tr.strip_prefix('>').map(str::trim_start) {
        let alerts = [
            ("[!NOTE]", "NOTE", pal.cyan),
            ("[!TIP]", "TIP", pal.neon_green),
            ("[!IMPORTANT]", "IMPORTANT", pal.purple),
            ("[!WARNING]", "WARNING", pal.amber),
            ("[!CAUTION]", "CAUTION", pal.crimson),
        ];
        for (t, l, col) in alerts {
            if let Some(r) = q.strip_prefix(t) {
                let mut v = vec![
                    sp(format!("{indent}┃ "), bold(col)),
                    sp(format!("[{l}] "), bold(col)),
                ];
                v.extend(parse_inline(r.trim_start(), fg(pal.prose_fg)));
                return Line::from(v);
            }
        }
        return pfx_line(
            format!("{indent}┃ "),
            fg(pal.cyan),
            q,
            fg(pal.steel).add_modifier(Modifier::ITALIC),
        );
    }
    let lead: usize = line
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 2 } else { 1 })
        .sum();
    let nest = "  ".repeat(lead / 2);
    let chk = tr.strip_prefix("- ").or_else(|| tr.strip_prefix("* "));
    if let Some(r) = chk.and_then(|s| s.strip_prefix("[x] ").or_else(|| s.strip_prefix("[X] "))) {
        return pfx_line(
            format!("{indent}{nest}✓ "),
            bold(pal.neon_green),
            r,
            fg(pal.prose_fg),
        );
    }
    if let Some(r) = chk.and_then(|s| s.strip_prefix("[ ] ")) {
        return pfx_line(
            format!("{indent}{nest}☐ "),
            fg(pal.steel),
            r,
            fg(pal.prose_fg),
        );
    }
    if let Some(r) = chk.or_else(|| tr.strip_prefix("• ")) {
        let (m, st) = if lead < 2 {
            ("• ", bold(pal.amber))
        } else {
            ("◦ ", fg(pal.cyan))
        };
        return pfx_line(format!("{indent}{nest}{m}"), st, r, fg(pal.prose_fg));
    }
    let d = tr.bytes().take_while(|b| b.is_ascii_digit()).count();
    if d > 0 && tr.len() > d + 1 {
        if let Some(r) = tr[d..]
            .strip_prefix(". ")
            .or_else(|| tr[d..].strip_prefix(") "))
        {
            return pfx_line(
                format!("{indent}{nest}{} ", &tr[..d + 1]),
                bold(pal.gold),
                r,
                fg(pal.prose_fg),
            );
        }
    }
    pfx_line(indent.to_string(), Style::default(), line, fg(pal.prose_fg))
}

/// Parses inline Markdown spans (`code`, links, bold, italic, strike) preserving word-internal `_`.
pub fn parse_inline(text: &str, base: Style) -> Vec<Span<'static>> {
    let pal = theme::palette();
    let (mut out, mut buf, mut i) = (Vec::new(), String::new(), 0);
    while let Some(ch) = text.get(i..).and_then(|t| t.chars().next()) {
        let t = &text[i..];
        if let Some(end) = t.strip_prefix('`').and_then(|r| r.find('`')) {
            flush(&mut buf, &mut out, base);
            out.push(sp(&t[1..1 + end], bold(pal.neon_green).bg(pal.code_bg)));
            i += end + 2;
        } else if let Some((lbl, adv)) = parse_link(t) {
            flush(&mut buf, &mut out, base);
            out.push(sp(
                lbl,
                base.fg(pal.cyan).add_modifier(Modifier::UNDERLINED),
            ));
            i += adv;
        } else if let Some((d, m, c)) = match_delim(text, i) {
            if let Some(end) = close_delim(text, i + d.len(), d) {
                let inner = &text[i + d.len()..end];
                if !inner.is_empty() && !inner.starts_with(' ') {
                    flush(&mut buf, &mut out, base);
                    out.extend(parse_inline(
                        inner,
                        c.map_or(base, |col| base.fg(col)).add_modifier(m),
                    ));
                    i = end + d.len();
                    continue;
                }
            }
            buf.push(ch);
            i += ch.len_utf8();
        } else {
            buf.push(ch);
            i += ch.len_utf8();
        }
    }
    flush(&mut buf, &mut out, base);
    out
}

fn parse_link(t: &str) -> Option<(&str, usize)> {
    let br = t.strip_prefix('[')?.find(']')?;
    let lbl = &t[1..1 + br];
    let cp = t[1 + br + 1..].strip_prefix('(')?.find(')')?;
    (!lbl.is_empty() && !lbl.contains('\n')).then_some((lbl, 1 + br + 1 + 1 + cp + 1))
}

fn match_delim(text: &str, i: usize) -> Option<(&'static str, Modifier, Option<Color>)> {
    let pal = theme::palette();
    let (t, prev) = (
        &text[i..],
        i > 0 && text[..i].chars().next_back().is_some_and(is_word),
    );
    let w = Some(Color::Rgb(255, 255, 255));
    let delims = [
        ("***", Modifier::BOLD | Modifier::ITALIC, w),
        ("**", Modifier::BOLD, w),
        ("__", Modifier::BOLD, w),
        ("~~", Modifier::CROSSED_OUT, Some(pal.steel)),
        ("*", Modifier::ITALIC, None),
    ];
    delims
        .into_iter()
        .find(|x| t.starts_with(x.0))
        .or_else(|| (t.starts_with('_') && !prev).then_some(("_", Modifier::ITALIC, None)))
}

fn close_delim(text: &str, mut pos: usize, delim: &str) -> Option<usize> {
    while let Some(rel) = text[pos..].find(delim) {
        let end = pos + rel;
        if delim == "_" && text[end + 1..].chars().next().is_some_and(is_word) {
            pos = end + 1;
            continue;
        }
        return Some(end);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn flat(ls: &[Line<'static>]) -> Vec<String> {
        ls.iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }
    #[test]
    fn renders_markdown_and_streaming_cases() {
        let s = parse_inline(
            "**b** _i_ my_workflow verify_diff.py `c` [l](file:///x) `op",
            fg(theme::palette().prose_fg),
        );
        let j: String = s.iter().map(|x| x.content.as_ref()).collect();
        assert_eq!(j, "b i my_workflow verify_diff.py c l `op");
        let t = flat(&render_markdown(
            "# H\n---\n- [x] ok\n  ◈ SKILL s\n```rs\nlet x = 1;",
            "  ",
            40,
        ));
        assert!(t[0].starts_with("  █ H") && t[1].starts_with("  ────") && t[2] == "  ✓ ok");
        assert!(
            t[3] == "  ◈ SKILL s"
                && t[4].starts_with("  ╭─ rs ")
                && !t.last().unwrap().starts_with("  ╰")
        );
        assert!(flat(&render_markdown("```rs\nfn a(){}\n```", "", 40))
            .last()
            .unwrap()
            .starts_with("╰"));
        let tbl = flat(&render_markdown(
            "| Имя | Статус |\n|---|---|\n| **Ядро** | Готово |\n\n\nend",
            "",
            60,
        ));
        assert_eq!(
            (
                tbl[0].width(),
                tbl[1].width(),
                tbl.iter().filter(|l| l.is_empty()).count()
            ),
            (tbl[1].width(), tbl[2].width(), 1)
        );
        let san = sanitize_terminal_text("\x1b[31mred\x1b[0m\t\x1b]0;title\x07ok\r\n\x07");
        assert_eq!(san, "red    ok\n");
        let trail = flat(&render_markdown(
            "  ▣ 1/1 steps\n  ├─ ❖ [Scout] — done\n  > READ src/main.rs\n  $ EXEC cargo test",
            "  ",
            60,
        ));
        assert_eq!(
            trail,
            vec![
                "  ▣ 1/1 steps",
                "  ├─ ❖ [Scout] — done",
                "  > READ src/main.rs",
                "  $ EXEC cargo test",
            ]
        );
    }
}
