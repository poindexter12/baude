use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

use baude_core::meta::{
    human_tokens, human_until, now_unix_ms, short_mode, short_model, HookEvent, RateWindow,
};
use baude_core::pty::now_ms;
use baude_core::repository::{
    CheckoutHealth, CheckoutRole, RepositoryHealth, StandaloneLifecycle, UnavailableCause,
};
use baude_core::session::{human_duration, Session, StateSource, Status};
use baude_core::vt100;

use crate::app::{
    inner, pane_rects, remote_removal_kind_label, App, Focus, Modal, RemoteRemovalStage,
    RemovalOrigin, SelId,
};
use crate::hierarchy::{
    ActionKind, ActionView, LocalCheckoutRow, LocalPendingDefaultRow, LocalRepositoryRow, LocalRow,
    LocalStandaloneRow, LocalStatus,
};
use crate::remote::{RemoteInfo, REMOVAL_TIMEOUT};
use crate::usage::human_cost;

pub const SIDEBAR_WIDTH: u16 = 42;
const EMPTY_HEADING: &str = "no sessions yet";
const EMPTY_BODY: &str = "press n to open a repository or folder, or c to clone";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResponsiveMode {
    Wide,
    Medium,
    Compact,
    SinglePane,
}

pub struct LayoutRects {
    pub sidebar: Rect,
    pub content: Rect,
    pub status: Rect,
    pub mode: ResponsiveMode,
    pub sidebar_visible: bool,
    pub content_visible: bool,
    pub shell_visible: bool,
}

pub fn layout(area: Rect, focus: Focus) -> LayoutRects {
    let status = Rect {
        y: area.y.saturating_add(area.height.saturating_sub(1)),
        height: u16::from(area.height > 0),
        ..area
    };
    let body_h = area.height.saturating_sub(1);
    let (mode, sidebar_width) = match area.width {
        120.. => (ResponsiveMode::Wide, SIDEBAR_WIDTH.min(area.width)),
        80..=119 => (ResponsiveMode::Medium, (area.width / 3).clamp(28, 38)),
        60..=79 => (ResponsiveMode::Compact, 26.min(area.width)),
        _ => (ResponsiveMode::SinglePane, area.width),
    };
    let single_sidebar = mode == ResponsiveMode::SinglePane && focus == Focus::Sidebar;
    let single_content = mode == ResponsiveMode::SinglePane && focus != Focus::Sidebar;
    let sidebar_visible = area.width > 0 && body_h > 0 && !single_content;
    let content_visible = area.width > 0 && body_h > 0 && !single_sidebar;
    let sidebar = if sidebar_visible {
        Rect::new(area.x, area.y, sidebar_width, body_h)
    } else {
        Rect::new(area.x, area.y, 0, 0)
    };
    let content = if content_visible {
        let x = if mode == ResponsiveMode::SinglePane {
            area.x
        } else {
            area.x.saturating_add(sidebar_width)
        };
        Rect::new(
            x,
            area.y,
            if mode == ResponsiveMode::SinglePane {
                area.width
            } else {
                area.width.saturating_sub(sidebar_width)
            },
            body_h,
        )
    } else {
        Rect::new(area.x, area.y, 0, 0)
    };
    LayoutRects {
        sidebar,
        content,
        status,
        mode,
        sidebar_visible,
        content_visible,
        shell_visible: content_visible && area.height >= 13,
    }
}

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let rects = layout(area, app.focus);
    if rects.sidebar_visible {
        draw_sidebar(
            frame,
            app,
            rects.sidebar,
            area.height < 20 || (rects.mode == ResponsiveMode::Compact && area.height < 24),
        );
    }
    if rects.content_visible {
        draw_content(frame, app, rects.content);
    }
    if rects.status.height > 0 {
        draw_status_bar(frame, app, rects.status);
    }
    draw_modal(frame, app);
}

fn border_style(focused: bool) -> Style {
    if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    }
}

/// Normalized row status for rendering; adapts from `session::Status` (+ archived override) and `hierarchy::LocalStatus`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UiRowStatus {
    Waiting,
    Busy,
    Completed,
    Exited,
    Closed,
    Archived,
    Unavailable,
}

/// UX-02: static single-character code + its color. The ONLY place status glyphs are defined.
fn status_code(status: UiRowStatus) -> (&'static str, Style) {
    match status {
        UiRowStatus::Waiting => (
            "?",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        UiRowStatus::Busy => ("B", Style::default().fg(Color::Blue)),
        UiRowStatus::Completed => ("✓", Style::default().fg(Color::Green)),
        UiRowStatus::Exited => ("✗", Style::default().fg(Color::DarkGray)),
        UiRowStatus::Closed => ("-", Style::default().fg(Color::Gray)),
        UiRowStatus::Archived => ("A", Style::default().fg(Color::DarkGray)),
        UiRowStatus::Unavailable => ("!", Style::default().fg(Color::Yellow)),
    }
}

/// Adapt Status (+ archived override) to UiRowStatus.
fn session_status_to_ui(status: Status, archived: bool) -> UiRowStatus {
    if archived {
        return UiRowStatus::Archived;
    }
    match status {
        Status::Waiting => UiRowStatus::Waiting,
        Status::Busy => UiRowStatus::Busy,
        Status::Completed => UiRowStatus::Completed,
        Status::Exited => UiRowStatus::Exited,
    }
}

/// Adapt hierarchy::LocalStatus to UiRowStatus.
fn checkout_status_to_ui(status: LocalStatus) -> UiRowStatus {
    match status {
        LocalStatus::Waiting => UiRowStatus::Waiting,
        LocalStatus::Working => UiRowStatus::Busy,
        LocalStatus::Completed => UiRowStatus::Completed,
        LocalStatus::Exited => UiRowStatus::Exited,
        LocalStatus::Closed => UiRowStatus::Closed,
        LocalStatus::Archived => UiRowStatus::Archived,
        LocalStatus::Unavailable => UiRowStatus::Unavailable,
    }
}

/// UX-02 legend, one entry per status code, in display order.
const LEGEND: [(UiRowStatus, &str); 7] = [
    (UiRowStatus::Waiting, "waiting"),
    (UiRowStatus::Busy, "busy"),
    (UiRowStatus::Completed, "done"),
    (UiRowStatus::Exited, "exited"),
    (UiRowStatus::Closed, "closed"),
    (UiRowStatus::Archived, "archived"),
    (UiRowStatus::Unavailable, "unavailable"),
];

/// Full legend text (also quoted in README and asserted by tests).
#[cfg(test)]
const LEGEND_TEXT: &str =
    "? waiting  B busy  ✓ done  ✗ exited  - closed  A archived  ! unavailable";

/// Render the UX-02 legend as a single line, stopping before the first entry that would overflow.
fn legend_line(width: usize) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for (i, (status, label)) in LEGEND.iter().enumerate() {
        let (code, style) = status_code(*status);
        let code_span = Span::styled(code, style);
        let label_span = Span::styled(format!(" {}", label), Style::default().fg(Color::DarkGray));

        // Cell width: code (1) + space (1) + label, plus the gap to the next entry.
        let entry_width = 1 + 1 + cell_width(label) + if i < LEGEND.len() - 1 { 2 } else { 0 };

        if spans.iter().map(|s| cell_width(&s.content)).sum::<usize>() + entry_width > width {
            break;
        }

        spans.push(code_span);
        spans.push(label_span);

        if i < LEGEND.len() - 1 {
            spans.push(Span::raw("  "));
        }
    }
    Line::from(spans)
}

/// 2-column left gutter: an accent bar on the selected session, blank
/// otherwise. Keeps every row aligned whether selected or not. The bar is
/// cyan while the sidebar has focus and dims to gray when attention has
/// moved to the content pane (inactive-selection convention).
fn gutter(selected: bool, focused: bool) -> Span<'static> {
    if selected {
        let c = if focused {
            Color::Cyan
        } else {
            Color::DarkGray
        };
        Span::styled("▌ ", Style::default().fg(c))
    } else {
        Span::raw("  ")
    }
}

/// Background band painted across both lines of the selected session. A
/// shared background is the strongest grouping cue a terminal offers: it
/// marks the selection *and* binds the name line to its meta line.
fn selection_bg() -> Style {
    Style::default().bg(Color::Indexed(237))
}

fn cell_width(s: &str) -> usize {
    Line::raw(s).width()
}

fn cell_clusters(s: &str) -> Vec<String> {
    let mut clusters: Vec<String> = Vec::new();
    for ch in s.chars() {
        let text = ch.to_string();
        if cell_width(&text) == 0 {
            if let Some(cluster) = clusters.last_mut() {
                cluster.push(ch);
            } else {
                clusters.push(text);
            }
        } else {
            clusters.push(text);
        }
    }
    clusters
}

fn truncate(s: &str, max: usize) -> String {
    if cell_width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    if max == 1 {
        return "…".into();
    }
    let clusters = cell_clusters(s);
    let leaf_start = clusters
        .iter()
        .rposition(|cluster| cluster == "/")
        .unwrap_or(0);
    let preferred = &clusters[leaf_start..];
    let mut suffix: Vec<&str> = Vec::new();
    let mut used = 1;
    for cluster in preferred
        .iter()
        .rev()
        .chain(clusters[..leaf_start].iter().rev())
    {
        let width = cell_width(cluster);
        if used + width > max {
            break;
        }
        suffix.push(cluster);
        used += width;
    }
    suffix.reverse();
    format!("…{}", suffix.concat())
}

/// Break `text` into lines of at most `width` cells, at spaces where it can
/// and mid-word where a word alone is too long, so the head of a message is
/// never the part that gives way. Past `max_lines`, the last line keeps what
/// fits and ends in `…`.
fn wrap_text(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    if width == 0 || max_lines == 0 {
        return Vec::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    let mut overflow = false;
    'words: for (index, word) in text.split(' ').enumerate() {
        let word_width = cell_width(word);
        let gap = usize::from(index > 0 && used > 0);
        if used > 0 && used + gap + word_width > width {
            lines.push(std::mem::take(&mut line));
            used = 0;
        } else if gap == 1 {
            line.push(' ');
            used += 1;
        }
        for cluster in cell_clusters(word) {
            let w = cell_width(&cluster);
            if used + w > width {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            if lines.len() == max_lines {
                overflow = true;
                break 'words;
            }
            line.push_str(&cluster);
            used += w;
        }
    }
    if !overflow && !line.is_empty() {
        lines.push(line);
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        overflow = true;
    }
    if overflow {
        if let Some(last) = lines.last_mut() {
            let mut kept: Vec<String> = cell_clusters(last);
            while !kept.is_empty() && cell_width(&kept.concat()) + 1 > width {
                kept.pop();
            }
            *last = format!("{}…", kept.concat());
        }
    }
    lines
}

/// Width inside the border of the `D` confirmation. The key handler measures
/// the scroll window with it, so it must match what the renderer draws.
pub(crate) const REMOVE_MODAL_INNER_WIDTH: usize = 74;

/// The most lines a removal error may take in the `D` confirmation.
const REMOVE_MODAL_ERROR_LINES: usize = 4;

fn draw_sidebar(frame: &mut Frame, app: &App, area: Rect, compact_rows: bool) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style(app.focus == Focus::Sidebar))
        .title(format!(
            " baude v{} — {} ",
            env!("CARGO_PKG_VERSION"),
            baude_core::workspace::active().title_label()
        ));
    let list_area = block.inner(area);
    frame.render_widget(block, area);

    // Carve a usage footer off the bottom of the sidebar when there's room.
    const FOOTER_H: u16 = 6;
    let (list_area, legend_area, footer_area) =
        if area.height >= 20 && list_area.height >= FOOTER_H + 5 {
            // Legend (1 row) + footer (6 rows) when both fit
            let legend = Rect {
                y: list_area.y + list_area.height - FOOTER_H - 1,
                height: 1,
                ..list_area
            };
            let footer = Rect {
                y: list_area.y + list_area.height - FOOTER_H,
                height: FOOTER_H,
                ..list_area
            };
            let list = Rect {
                height: list_area.height - FOOTER_H - 1,
                ..list_area
            };
            (list, Some(legend), Some(footer))
        } else if area.height >= 19 && list_area.height >= FOOTER_H + 4 {
            // Just footer when there's no room for legend
            let footer = Rect {
                y: list_area.y + list_area.height - FOOTER_H,
                height: FOOTER_H,
                ..list_area
            };
            let list = Rect {
                height: list_area.height - FOOTER_H,
                ..list_area
            };
            (list, None, Some(footer))
        } else {
            (list_area, None, None)
        };
    if let Some(la) = legend_area {
        let legend = legend_line(la.width as usize);
        frame.render_widget(legend, la);
    }
    if let Some(fa) = footer_area {
        draw_usage_footer(frame, app, fa);
    }

    let hierarchy = app.visible_hierarchy_rows();
    let remote_ids: Vec<_> = app
        .ordered_ids()
        .into_iter()
        .filter(|id| matches!(id, SelId::Remote(_)))
        .collect();
    let archived_count = app.archived_count();
    let pending_adds = app.pending_add_names();
    if hierarchy.is_empty()
        && remote_ids.is_empty()
        && archived_count == 0
        && pending_adds.is_empty()
    {
        let dim = Style::default().fg(Color::DarkGray);
        frame.render_widget(
            Paragraph::new(vec![
                Line::raw(""),
                Line::from(Span::styled(format!("  {EMPTY_HEADING}"), dim)),
                Line::from(Span::styled(format!("  {EMPTY_BODY}"), dim)),
            ]),
            list_area,
        );
        return;
    }

    let width = list_area.width as usize;
    let focused = app.focus == Focus::Sidebar;
    let mut lines: Vec<Line> = Vec::new();
    let mut selected_line = None;
    let mut selected_parent_line = None;
    let mut current_parent_line = None;
    for row in &hierarchy {
        match row {
            LocalRow::Repository(parent) => {
                current_parent_line = Some(lines.len());
                let selected = app.selected_id == Some(SelId::Repository(parent.key));
                if selected {
                    selected_line = Some((lines.len(), lines.len()));
                    selected_parent_line = current_parent_line;
                }
                repository_row(
                    &mut lines,
                    parent,
                    selected,
                    focused,
                    width,
                    app.show_archived,
                    app.default_resolution_pending(parent.key),
                )
            }
            LocalRow::Checkout(child) => {
                let selected = app.selected_id == Some(SelId::Checkout(child.key));
                let start = lines.len();
                checkout_row(
                    &mut lines,
                    app,
                    child,
                    selected,
                    focused,
                    width,
                    compact_rows,
                );
                if selected {
                    selected_line = Some((start, lines.len().saturating_sub(1)));
                    selected_parent_line = current_parent_line;
                }
            }
            LocalRow::PendingDefault(pending) => {
                let selected =
                    app.selected_id == Some(SelId::PendingDefault(pending.repository_key));
                if selected {
                    selected_line = Some((lines.len(), lines.len()));
                    selected_parent_line = current_parent_line;
                }
                pending_default_row(&mut lines, pending, selected, focused, width);
            }
            LocalRow::Standalone(standalone) => {
                current_parent_line = None;
                let selected = app.selected_id == Some(SelId::Standalone(standalone.key));
                let start = lines.len();
                let suspended = standalone
                    .runtime_id
                    .and_then(|id| app.session(id))
                    .is_some_and(|s| s.child_suspended);
                standalone_row(
                    &mut lines,
                    standalone,
                    selected,
                    focused,
                    width,
                    compact_rows,
                    suspended,
                );
                if selected {
                    selected_line = Some((start, lines.len().saturating_sub(1)));
                    selected_parent_line = None;
                }
            }
        }
    }
    // A repository being added is not in state yet, so it has no row: it is
    // drawn here, outside the hierarchy and its folder scoping, and is never
    // selectable.
    for name in &pending_adds {
        pending_add_row(&mut lines, name, focused, width);
    }
    if app.remote.is_some() {
        lines.push(remote_header(app, width));
    }
    for id in remote_ids {
        let SelId::Remote(rid) = id else { continue };
        let Some(r) = app.remote_info(rid) else {
            continue;
        };
        let selected = app.selected_id == Some(id);
        let status = remote_status(r);
        let waiting_ms = r
            .waiting_for_ms
            .map(|ms| ms + now_ms().saturating_sub(app.remote_snap.fetched_ms));
        session_row(
            &mut lines,
            selected,
            focused,
            status,
            &r.name,
            waiting_ms.unwrap_or(0),
            width,
            r.archived,
        );
        lines.push(remote_meta_line(r, selected, focused, width));
    }
    let context_footer = app.context_footer();
    if (context_footer.is_some() || archived_count > 0) && !lines.is_empty() {
        lines.push(Line::raw(""));
    }
    if let Some(footer) = context_footer {
        let copy = match footer {
            crate::app::ContextFooter::Scoped { dir, more } => {
                format!("  {dir} · {more} more · f to show")
            }
            crate::app::ContextFooter::RevealedAll { dir: _ } => {
                "  showing all · f to scope".to_string()
            }
        };
        lines.push(Line::from(Span::styled(
            copy,
            Style::default().fg(Color::DarkGray),
        )));
    }
    if archived_count > 0 {
        let verb = if app.show_archived { "hide" } else { "show" };
        lines.push(Line::from(Span::styled(
            format!("  {archived_count} archived · z to {verb}"),
            Style::default().fg(Color::DarkGray),
        )));
    }
    let visible = list_area.height as usize;
    let scroll = selected_line
        .filter(|_| lines.len() > visible && visible > 0)
        .map(|(_start, end)| {
            let mut offset = end.saturating_add(2).saturating_sub(visible);
            if let Some(parent) = selected_parent_line {
                if end.saturating_sub(parent) < visible {
                    offset = offset.min(parent);
                }
            }
            offset.min(lines.len().saturating_sub(visible)) as u16
        })
        .unwrap_or(0);
    frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), list_area);
}

/// `resolving` is a refresh of this repository waiting on its remote: the
/// aggregate then reads `resolving…`, ahead of every other aggregate, in the
/// style and width reservation of the pending-add line.
#[allow(clippy::too_many_arguments)]
fn repository_row(
    lines: &mut Vec<Line<'static>>,
    row: &LocalRepositoryRow,
    selected: bool,
    focused: bool,
    width: usize,
    show_archived: bool,
    resolving: bool,
) {
    // No textual "repo" label: the italic dim name plus the indented children
    // beneath it carry the repository-parent meaning.
    let name_style = if selected {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::ITALIC)
    };
    let fully_archived =
        row.child_count > 0 && row.archived_count == row.child_count && !show_archived;
    let aggregate = if resolving {
        RESOLVING.to_string()
    } else if !matches!(row.health, RepositoryHealth::Available) {
        "unavailable".to_string()
    } else if row.waiting_count == 1 {
        "1 waiting".to_string()
    } else if row.waiting_count > 1 {
        format!("{} waiting", row.waiting_count)
    } else if fully_archived {
        // Every child is hidden: the parent row is all that remains, so it
        // carries the hidden count until `z` reveals the children.
        format!("{} archived", row.archived_count)
    } else {
        String::new()
    };
    let reserve = if aggregate.is_empty() {
        0
    } else {
        cell_width(&aggregate) + 1
    };
    // The prefix is the 2-cell gutter. Reserving less lets a maximal name
    // push the right-aligned aggregate past the row width at narrow sidebars.
    let name = truncate(&row.display_name, width.saturating_sub(2 + reserve).max(1));
    let mut spans = vec![gutter(selected, focused), Span::styled(name, name_style)];
    let used = Line::from(spans.clone()).width() + cell_width(&aggregate);
    if !aggregate.is_empty() {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
        let aggregate_style = if resolving || matches!(row.health, RepositoryHealth::Available) {
            Style::default().fg(Color::DarkGray)
        } else {
            Style::default().fg(Color::Yellow)
        };
        spans.push(Span::styled(aggregate, aggregate_style));
    } else if selected {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    }
    let line = Line::from(spans);
    lines.push(if selected {
        line.style(selection_bg())
    } else {
        line
    });
}

/// The aggregate a repository row shows while its default branch is asked.
const RESOLVING: &str = "resolving…";

/// The transient line for a repository whose add is waiting on its remote:
/// the name in the repository-row style and a right-aligned `resolving…`
/// aggregate, with the same width reservation as [`repository_row`].
fn pending_add_row(lines: &mut Vec<Line<'static>>, name: &str, focused: bool, width: usize) {
    let name_style = Style::default()
        .fg(Color::DarkGray)
        .add_modifier(Modifier::ITALIC);
    let reserve = cell_width(RESOLVING) + 1;
    let name = truncate(name, width.saturating_sub(2 + reserve).max(1));
    let mut spans = vec![gutter(false, focused), Span::styled(name, name_style)];
    let used = Line::from(spans.clone()).width() + cell_width(RESOLVING);
    spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    spans.push(Span::styled(
        RESOLVING,
        Style::default().fg(Color::DarkGray),
    ));
    lines.push(Line::from(spans));
}

/// The text after `default · ` on a pending default line: the dim state
/// text for a not-created default, else the held or unresolved reason.
const PENDING_NOT_CREATED: &str = "not created · enter to create";

/// A repository's pending default line (plan 24-05): the gutter, `default`
/// in the default role's style, the default branch when one is known, then
/// dim state text, `not created · enter to create` for a not-created default
/// or the reason for a held or unresolved one. The reason keeps its head when
/// the line truncates it; `i` shows it whole.
fn pending_default_row(
    lines: &mut Vec<Line<'static>>,
    row: &LocalPendingDefaultRow,
    selected: bool,
    focused: bool,
    width: usize,
) {
    let dim = Style::default().fg(Color::DarkGray);
    let label_style = if selected {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Cyan)
    };
    let mut spans = vec![
        gutter(selected, focused),
        Span::styled("default", label_style),
        Span::styled(" · ", dim),
    ];
    if let Some(branch) = &row.branch {
        let room = width.saturating_sub(Line::from(spans.clone()).width() + 4);
        spans.push(Span::styled(
            truncate(branch, room.max(1)),
            Style::default().fg(Color::White),
        ));
        spans.push(Span::styled(" · ", dim));
    }
    let state = match row.state {
        baude_core::default_row::DefaultState::NotCreated => PENDING_NOT_CREATED.to_string(),
        _ => row.reason.clone().unwrap_or_default(),
    };
    let room = width.saturating_sub(Line::from(spans.clone()).width());
    if let Some(text) = head_of(&state, room) {
        spans.push(Span::styled(text, dim));
    }
    let mut line = Line::from(spans);
    if selected {
        let used = line.width();
        line.spans
            .push(Span::raw(" ".repeat(width.saturating_sub(used))));
        line = line.style(selection_bg());
    }
    lines.push(line);
}

/// `text` cut to `room` cells keeping its head, with `…` marking the cut;
/// `None` when nothing fits.
fn head_of(text: &str, room: usize) -> Option<String> {
    if room == 0 || text.is_empty() {
        return None;
    }
    wrap_text(text, room, 1).into_iter().next()
}

#[allow(clippy::too_many_arguments)]
fn checkout_row(
    lines: &mut Vec<Line<'static>>,
    app: &App,
    row: &LocalCheckoutRow,
    selected: bool,
    focused: bool,
    width: usize,
    compact: bool,
) {
    let ui_status = checkout_status_to_ui(row.status);
    let (icon, icon_style) = status_code(ui_status);
    let default_state_text = match row.status {
        LocalStatus::Waiting => "waiting",
        LocalStatus::Working => "working",
        LocalStatus::Completed => "completed",
        LocalStatus::Exited => "exited",
        LocalStatus::Closed => "closed",
        LocalStatus::Archived => "archived",
        LocalStatus::Unavailable => "unavailable",
    };
    let state_text = match (&row.health, row.actions.capability) {
        (_, Some(baude_core::lifecycle::LifecycleCapability::RetryRecovery)) => "recovery",
        (CheckoutHealth::Unavailable(UnavailableCause::Missing), _) => "missing",
        (CheckoutHealth::Unavailable(UnavailableCause::IdentityChanged), _) => "changed",
        (CheckoutHealth::Unavailable(UnavailableCause::BranchChanged { .. }), _) => "branch moved",
        (CheckoutHealth::Unavailable(UnavailableCause::Detached), _) => "detached",
        (CheckoutHealth::Unavailable(UnavailableCause::PathChanged), _) => "moved",
        (CheckoutHealth::Unavailable(UnavailableCause::LockedOrPrunable), _) => "locked",
        (CheckoutHealth::Unavailable(_), _) => "unavailable",
        _ => default_state_text,
    };
    let name_style = if selected {
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD)
    } else {
        match row.status {
            LocalStatus::Waiting => Style::default().fg(Color::White),
            LocalStatus::Working => Style::default().fg(Color::Cyan),
            LocalStatus::Completed => Style::default().fg(Color::Green),
            LocalStatus::Unavailable => Style::default().fg(Color::Yellow),
            LocalStatus::Closed => Style::default().fg(Color::Gray),
            LocalStatus::Archived | LocalStatus::Exited => Style::default().fg(Color::DarkGray),
        }
    };
    let suffix = if matches!(row.status, LocalStatus::Waiting | LocalStatus::Completed) {
        human_duration(row.waiting_for_ms)
    } else {
        String::new()
    };
    let reserve = if suffix.is_empty() {
        0
    } else {
        cell_width(&suffix) + 1
    };
    let has_suffix = !suffix.is_empty();
    let name = truncate(&row.name, width.saturating_sub(5 + reserve).max(1));
    let mut spans = vec![
        gutter(selected, focused),
        Span::styled(icon.to_string(), icon_style),
        Span::raw(" "),
        Span::styled(name, name_style),
    ];
    let used = Line::from(spans.clone()).width() + cell_width(&suffix);
    if has_suffix {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
        spans.push(Span::styled(suffix, Style::default().fg(Color::DarkGray)));
    }
    if selected && !has_suffix {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    }
    let line = Line::from(spans);
    lines.push(if selected {
        line.style(selection_bg())
    } else {
        line
    });

    if compact {
        return;
    }
    // The shared render rule (`default_row::DefaultDescription`): only the
    // checkout the default description names is labelled `default`, and it
    // shows the description's branch, nothing when that is None, and its
    // reason. A PrimaryDefault row the description does not name reads
    // `main` at the main path and `worktree` elsewhere, so two default
    // labels can never render.
    let (role, role_style) = match (&row.default_detail, row.role) {
        (Some(_), _) => ("default", Style::default().fg(Color::Cyan)),
        (None, CheckoutRole::Main) => ("main", Style::default().fg(Color::Blue)),
        (None, CheckoutRole::PrimaryDefault) if row.at_main_path => {
            ("main", Style::default().fg(Color::Blue))
        }
        (None, CheckoutRole::PrimaryDefault | CheckoutRole::ManagedBranch) => {
            ("worktree", Style::default().fg(Color::Magenta))
        }
    };
    let reason = row
        .default_detail
        .as_ref()
        .and_then(|detail| detail.reason.clone());
    // A usable default's branch is its own, shown on the status line; a
    // retained default with a reason shows the description's branch here,
    // since its saved branch can be stale (review 24-07 cycle 2 HIGH).
    let label = match (
        row.default_detail
            .as_ref()
            .and_then(|d| d.branch.as_deref()),
        &reason,
    ) {
        (Some(branch), Some(_)) => format!("{role} · {branch} · "),
        _ => format!("{role} · "),
    };
    let dim = Style::default().fg(Color::DarkGray);
    // A default with a reason shows the reason in place of the session
    // chips: the user has to act on it before the default can be used.
    if let (Some(runtime_id), None) = (row.runtime_id, &reason) {
        if let Some(session) = app.session(runtime_id) {
            let mut meta = meta_line(session, selected, focused, width);
            meta.spans.insert(2, Span::styled(label, role_style));
            lines.push(meta);
            return;
        }
    }
    let mut spans = vec![
        gutter(selected, focused),
        Span::styled("  ↳ ", dim),
        Span::styled(label, role_style),
    ];
    match &reason {
        // The description's reason stands in for the row's own state text.
        Some(reason) => {
            let room = width.saturating_sub(Line::from(spans.clone()).width());
            if let Some(text) = head_of(reason, room) {
                spans.push(Span::styled(text, dim));
            }
        }
        None => spans.push(Span::styled(state_text.to_string(), dim)),
    }
    let mut meta = Line::from(spans);
    if selected {
        let used = Line::from(meta.spans.clone()).width();
        meta.spans
            .push(Span::raw(" ".repeat(width.saturating_sub(used))));
        meta = meta.style(selection_bg());
    }
    lines.push(meta);
}

#[allow(clippy::too_many_arguments)]
fn standalone_row(
    lines: &mut Vec<Line<'static>>,
    row: &LocalStandaloneRow,
    selected: bool,
    focused: bool,
    width: usize,
    compact: bool,
    suspended: bool,
) {
    let ui_status = checkout_status_to_ui(row.status);
    let (icon, style) = status_code(ui_status);
    let state = match row.status {
        LocalStatus::Waiting => "waiting",
        LocalStatus::Working => "working",
        LocalStatus::Completed => "completed",
        LocalStatus::Exited => "exited",
        LocalStatus::Closed => "closed",
        LocalStatus::Archived => "archived",
        LocalStatus::Unavailable => match row.lifecycle {
            StandaloneLifecycle::Missing => "missing",
            StandaloneLifecycle::ProtectedTeardown(_) => "teardown protected",
            _ => "unavailable",
        },
    };
    // PERF-07: an archived row whose child is SIGSTOPped says so.
    let state = if suspended { "suspended" } else { state };
    let name_style = if selected {
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD)
    } else if matches!(row.status, LocalStatus::Unavailable) {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::Gray)
    };
    let name = truncate(&row.name, width.saturating_sub(4).max(1));
    let mut first = Line::from(vec![
        gutter(selected, focused),
        Span::styled(icon.to_string(), style),
        Span::raw(" "),
        Span::styled(name, name_style),
    ]);
    if selected {
        let used = first.width();
        first
            .spans
            .push(Span::raw(" ".repeat(width.saturating_sub(used))));
        first = first.style(selection_bg());
    }
    lines.push(first);
    if compact {
        return;
    }
    let dim = Style::default().fg(Color::DarkGray);
    let metadata = format!("folder · {} · {state}", tilde_path(&row.path));
    let mut second = Line::from(vec![
        gutter(selected, focused),
        Span::styled("  ↳ ", dim),
        Span::styled(truncate(&metadata, width.saturating_sub(6)), dim),
    ]);
    if selected {
        let used = second.width();
        second
            .spans
            .push(Span::raw(" ".repeat(width.saturating_sub(used))));
        second = second.style(selection_bg());
    }
    lines.push(second);
}

/// Map a daemon status word onto the local status enum for shared styling.
/// The `_ => Waiting` fallback is deliberate back-compat: an unknown word from
/// a newer daemon degrades to the urgent-idle state (never silently "calm").
fn remote_status(r: &RemoteInfo) -> Status {
    match r.status.as_str() {
        "busy" => Status::Busy,
        "completed" => Status::Completed,
        "exited" => Status::Exited,
        _ => Status::Waiting,
    }
}

fn remote_header(app: &App, width: usize) -> Line<'static> {
    let dim = Style::default().fg(Color::DarkGray);
    let mut label = if app.remote_snap.ok {
        // Display daemon workspace with source label, matching local title format
        match (
            &app.remote_snap.daemon_workspace,
            &app.remote_snap.daemon_workspace_source,
        ) {
            (Some(ws), Some(source)) => {
                // "(blank)" for default source, otherwise "name (source)"
                if source == "blank" {
                    format!("⇄ remote: {} (blank)", ws)
                } else {
                    format!("⇄ remote: {} ({})", ws, source)
                }
            }
            (Some(ws), None) => format!("⇄ remote: {}", ws),
            _ => "⇄ remote".to_string(),
        }
    } else {
        "⇄ remote (offline)".to_string()
    };

    // Append collision warning if count > 0
    if app.remote_snap.daemon_collision_count > 0 {
        label.push_str(&format!(
            " ⚠ {} collisions",
            app.remote_snap.daemon_collision_count
        ));
    }

    let label = truncate(&label, width.saturating_sub(3).max(1));
    Line::from(vec![Span::raw("  "), Span::styled(label, dim)])
}

/// Assemble a meta line from chips: a dim `↳` connector sits under the
/// status icon so every meta line visibly hangs off the session name above
/// it (an unadorned second line reads as ambiguous between neighbors),
/// `·` separators bind the chips into one annotation, and the selected row
/// gets the selection band + padding.
fn chips_line(
    chips: Vec<(String, Style)>,
    selected: bool,
    focused: bool,
    width: usize,
) -> Line<'static> {
    let sep = Style::default().fg(Color::DarkGray);
    // Same 4-cell connector indent as the runtime-less meta line: the row
    // anatomy must not shift when a runtime appears or goes away.
    let mut spans: Vec<Span> = vec![gutter(selected, focused), Span::styled("  ↳ ", sep)];
    let mut used = 6usize;
    for (i, (text, style)) in chips.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" · ", sep));
            used += 3;
        }
        used += cell_width(&text);
        spans.push(Span::styled(text, style));
    }
    if selected {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
        Line::from(spans).style(selection_bg())
    } else {
        Line::from(spans)
    }
}

/// Baseline chip style: a whisper. Slightly brighter on the selected row so
/// it stays readable on the selection band.
fn chip_base(selected: bool) -> Style {
    Style::default().fg(if selected {
        Color::Gray
    } else {
        Color::DarkGray
    })
}

fn remote_meta_line(r: &RemoteInfo, selected: bool, focused: bool, width: usize) -> Line<'static> {
    let base = chip_base(selected);
    let mut chips: Vec<(String, Style)> = Vec::new();
    if let Some(m) = &r.model {
        chips.push((short_model(m), base));
    }
    if let Some(pct) = r.context_used_pct {
        let style = if pct >= 80 {
            Style::default().fg(Color::Red)
        } else if pct >= 60 {
            Style::default().fg(Color::Yellow)
        } else {
            base
        };
        chips.push((format!("{pct}%"), style));
    }
    // The 5h window is account-global (the footer gauge owns it); surface it
    // per-row only once it's hot enough to warrant attention.
    if let Some(pct) = r.rate_5h_used_pct {
        if pct >= 60 {
            let (text, style) = rate_5h_chip(pct, r.rate_5h_resets_at_unix_s, base);
            chips.push((text, style));
        }
    }
    if let Some(mode) = &r.permission_mode {
        let style = if mode == "bypassPermissions" {
            Style::default().fg(Color::Red)
        } else {
            base
        };
        chips.push((short_mode(mode).to_string(), style));
    }
    if let Some(phase) = &r.gsd_active_phase {
        // Identity metadata, not status — styled like the model name so
        // saturated color on this line always means "alarm".
        chips.push((format!("ph{phase}"), base));
    }
    if r.suspended {
        // PERF-07: the daemon parked this child under idle_child_policy=suspend.
        chips.push(("suspended".into(), Style::default().fg(Color::DarkGray)));
    }
    if chips.is_empty() {
        chips.push(("—".into(), base));
    }
    chips_line(chips, selected, focused, width)
}

/// One sidebar session row: status icon, name, and (when waiting) a
/// right-aligned wait timer. Shared by local and remote sessions.
#[allow(clippy::too_many_arguments)]
fn session_row(
    lines: &mut Vec<Line<'static>>,
    selected: bool,
    focused: bool,
    status: Status,
    name: &str,
    waiting_ms: u64,
    width: usize,
    archived: bool,
) {
    let ui_status = session_status_to_ui(status, archived);
    let (icon, icon_style) = status_code(ui_status);

    // The name stays plain: the yellow `?` and the timer already carry the
    // needs-input signal, and a colored name would drown out the selection
    // cue once a few sessions are waiting. A selected dead session caps at
    // Gray — findable, but never as alive-looking as a running one.
    let name_style = if archived || matches!(status, Status::Exited) {
        if selected {
            Style::default()
                .fg(Color::Gray)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        }
    } else if selected {
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Gray)
    };

    // Both a needs-input (`Waiting`) and a finished (`Completed`) session show
    // how long they've been idle; the color below tells them apart (urgent
    // yellow vs. calm gray "done Xm ago").
    let suffix = if status == Status::Waiting || status == Status::Completed {
        human_duration(waiting_ms)
    } else {
        String::new()
    };
    let suffix_w = cell_width(&suffix);
    // gutter(2) + icon(1) + space(1) = 4; reserve a space before the timer.
    let reserve = if suffix.is_empty() { 0 } else { suffix_w + 1 };
    let name = truncate(name, width.saturating_sub(4 + reserve).max(1));
    let used = 4 + cell_width(&name) + suffix_w;
    let pad = width.saturating_sub(used);

    let mut spans = vec![
        gutter(selected, focused),
        Span::styled(icon.to_string(), icon_style),
        Span::raw(" "),
        Span::styled(name, name_style),
    ];
    if !suffix.is_empty() {
        spans.push(Span::raw(" ".repeat(pad)));
        // Timer: yellow for waiting (needs input), gray for other states.
        spans.push(Span::styled(
            suffix,
            Style::default().fg(if status == Status::Waiting {
                Color::Yellow
            } else {
                Color::DarkGray
            }),
        ));
    } else if selected {
        // Pad so the selection band spans the full sidebar width.
        spans.push(Span::raw(" ".repeat(pad)));
    }
    let line = Line::from(spans);
    lines.push(if selected {
        line.style(selection_bg())
    } else {
        line
    });
}

/// Color a usage percentage: green → yellow (60%) → red (85%).
fn pct_style(pct: f64) -> Style {
    if pct >= 85.0 {
        Style::default().fg(Color::Red)
    } else if pct >= 60.0 {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::Green)
    }
}

/// `label ▓▓▓▓░░░░░░ 47%` gauge row for a rate-limit window.
fn rate_line(label: &str, w: Option<RateWindow>, width: usize) -> Line<'static> {
    let dim = Style::default().fg(Color::DarkGray);
    let Some(pct) = w.and_then(|w| w.used_pct) else {
        return Line::from(vec![
            Span::styled(format!(" {label} "), dim),
            Span::styled("—", dim),
        ]);
    };
    let bar_w = width.saturating_sub(label.len() + 7).clamp(4, 12);
    let filled = ((pct / 100.0) * bar_w as f64).round() as usize;
    Line::from(vec![
        Span::styled(format!(" {label} "), dim),
        Span::styled("▓".repeat(filled.min(bar_w)), pct_style(pct)),
        Span::styled("░".repeat(bar_w - filled.min(bar_w)), dim),
        Span::styled(format!(" {:>3.0}%", pct), pct_style(pct)),
    ])
}

/// Sidebar footer: session/today/week cost + account rate-limit gauges.
fn draw_usage_footer(frame: &mut Frame, app: &App, area: Rect) {
    let dim = Style::default().fg(Color::DarkGray);
    let val = Style::default().fg(Color::Gray);
    let width = area.width as usize;

    let cost_row = |label: &str, cost: String| {
        let pad = width.saturating_sub(2 + label.len() + cost.len());
        Line::from(vec![
            Span::styled(format!(" {label}"), dim),
            Span::raw(" ".repeat(pad)),
            Span::styled(cost, val),
        ])
    };

    let costs = app.usage_costs();
    let session_cost = app.selected().and_then(|s| s.meta.session_cost_usd);
    let (r5h, rweek) = app.rate_limits();

    // PERF-08: `usage_poll_secs = 0` never spawns the poller, so the
    // today/week rows would stay blank forever. Say so instead; `sess` and
    // the rate windows come from per-session metadata and still work.
    let lines = if app.usage_poll_disabled() {
        vec![
            Line::from(Span::styled("─".repeat(width), dim)),
            cost_row("sess", human_cost(session_cost)),
            Line::from(Span::styled(" usage: off", dim)),
            Line::from(Span::styled(" (usage_poll_secs = 0)", dim)),
            rate_line("5h", r5h, width),
            rate_line("wk", rweek, width),
        ]
    } else {
        vec![
            Line::from(Span::styled("─".repeat(width), dim)),
            cost_row("sess", human_cost(session_cost)),
            cost_row("today", human_cost(costs.today_usd)),
            cost_row("week", human_cost(costs.week_usd)),
            rate_line("5h", r5h, width),
            rate_line("wk", rweek, width),
        ]
    };
    frame.render_widget(Paragraph::new(lines), area);
}

/// Per-session 5h rate-limit chip: `5h 47% in 2h12m` (reset countdown dropped
/// when unknown). Colors the chip like context% — red ≥80, yellow ≥60, else
/// dim — so a near-exhausted window stands out in the sidebar. Shared by the
/// local and remote second-line builders so both render the window identically.
fn rate_5h_chip(pct: u8, resets_at: Option<u64>, dim: Style) -> (String, Style) {
    let text = match resets_at {
        Some(t) => format!("5h {pct}% {}", human_until(t)),
        None => format!("5h {pct}%"),
    };
    let style = if pct >= 80 {
        Style::default().fg(Color::Red)
    } else if pct >= 60 {
        Style::default().fg(Color::Yellow)
    } else {
        dim
    };
    (text, style)
}

/// Compact second sidebar line: model · context% · permission mode · gsd phase.
/// Deliberately a whisper: the baseline is dim and saturated color is reserved
/// for alarms (red bypass, hot context/rate windows), so color here always
/// means "look at me".
fn meta_line(s: &Session, selected: bool, focused: bool, width: usize) -> Line<'static> {
    let base = chip_base(selected);
    let mut chips: Vec<(String, Style)> = Vec::new();
    if let Some(m) = &s.meta.model {
        chips.push((short_model(m), base));
    }
    if let Some(pct) = s.meta.context_used_pct {
        let style = if pct >= 80 {
            Style::default().fg(Color::Red)
        } else if pct >= 60 {
            Style::default().fg(Color::Yellow)
        } else {
            base
        };
        chips.push((format!("{pct}%"), style));
    }
    // The 5h window is account-global (the footer gauge owns it); surface it
    // per-row only once it's hot enough to warrant attention.
    if let Some(w) = s.meta.rate_5h {
        if let Some(p) = w.used_pct {
            let pct = (p.round() as u64).min(100) as u8;
            if pct >= 60 {
                let (text, style) = rate_5h_chip(pct, w.resets_at_unix_s, base);
                chips.push((text, style));
            }
        }
    }
    // BL-02: fall back to baude's spawn-intended mode (skip→bypassPermissions)
    // when the transcript hasn't reported one yet, so every local session shows
    // its mode. A transcript-reported mode always wins.
    let mode = s
        .meta
        .permission_mode
        .clone()
        .or_else(|| baude_core::permission::spawn_permission_mode().map(str::to_string));
    if let Some(mode) = mode {
        let style = if mode == "bypassPermissions" {
            Style::default().fg(Color::Red)
        } else {
            base
        };
        chips.push((short_mode(&mode).to_string(), style));
    }
    if let Some(gsd) = &s.meta.gsd {
        if let Some(phase) = &gsd.active_phase {
            // Identity metadata, not status — styled like the model name so
            // saturated color on this line always means "alarm".
            chips.push((format!("ph{phase}"), base));
        }
    }
    if s.child_suspended {
        // PERF-07: the child is SIGSTOPped under idle_child_policy=suspend;
        // a live-runtime row renders chips, so the state rides here.
        chips.push(("suspended".into(), Style::default().fg(Color::DarkGray)));
    }
    if chips.is_empty() {
        chips.push(("—".into(), base));
    }
    chips_line(chips, selected, focused, width)
}

fn draw_content(frame: &mut Frame, app: &App, area: Rect) {
    if let Some(r) = app.selected_remote() {
        draw_remote_content(frame, app, area, r);
        return;
    }
    let Some(s) = app.selected() else {
        let welcome = Paragraph::new(vec![
            Line::raw(""),
            Line::from(Span::styled(
                "  baude — multiple claude sessions, one terminal",
                Style::default().add_modifier(Modifier::BOLD),
            )),
            Line::raw(""),
            Line::raw("  n  start a session in a repo folder"),
            Line::raw("  c  clone a github repo and start there"),
            Line::raw("  ?  help"),
        ])
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(border_style(false)),
        );
        frame.render_widget(welcome, area);
        return;
    };

    let (claude_rect, shell_rect) = pane_rects(area, s.shell_open);

    let scroll_hint = if app.claude_scroll > 0 {
        format!(" ↑{} ", app.claude_scroll)
    } else {
        String::new()
    };
    let status_word = match s.status() {
        Status::Waiting => " waiting ",
        Status::Busy => " working ",
        Status::Completed => " completed ",
        Status::Exited => " exited — r to restart ",
    };
    let mode_word = s
        .meta
        .permission_mode
        .as_deref()
        .map(|m| format!("· {} ", short_mode(m)))
        .unwrap_or_default();
    let title = format!(" {} ·{}{}{}", s.name, status_word, mode_word, scroll_hint);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style(app.focus == Focus::Claude))
        .title(title);
    frame.render_widget(block, claude_rect);

    let claude_sel = app.selection.as_ref().filter(|s| !s.is_shell);
    draw_term(
        frame,
        inner(claude_rect),
        &s.claude.parser,
        app.focus == Focus::Claude,
        app.claude_scroll,
        claude_sel,
    );

    if let Some(sr) = shell_rect {
        let shell_scroll_hint = if app.shell_scroll > 0 {
            format!(" ↑{} ", app.shell_scroll)
        } else {
            String::new()
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(border_style(app.focus == Focus::Shell))
            .title(format!(
                " shell @ {} {}",
                s.cwd.display(),
                shell_scroll_hint
            ));
        frame.render_widget(block, sr);
        if let Some(shell) = &s.shell {
            let shell_sel = app.selection.as_ref().filter(|s| s.is_shell);
            draw_term(
                frame,
                inner(sr),
                &shell.parser,
                app.focus == Focus::Shell,
                app.shell_scroll,
                shell_sel,
            );
        }
    }
}

fn draw_remote_content(frame: &mut Frame, app: &App, area: Rect, r: &RemoteInfo) {
    let status_word = match r.status.as_str() {
        "busy" => " working ",
        "completed" => " completed ",
        "exited" => " exited — r to restart ",
        _ => " waiting ",
    };
    let title = format!(" {} @ remote ·{status_word}", r.name);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style(app.focus == Focus::Claude))
        .title(title);
    frame.render_widget(block, area);

    let attached = app
        .attach
        .as_ref()
        .filter(|a| a.remote_id == r.id && !a.is_closed());
    match attached {
        Some(a) => {
            let sel = app.selection.as_ref().filter(|s| !s.is_shell);
            draw_term(
                frame,
                inner(area),
                &a.parser,
                app.focus == Focus::Claude,
                app.claude_scroll,
                sel,
            );
        }
        None => {
            let dim = Style::default().fg(Color::DarkGray);
            let hint = Paragraph::new(vec![
                Line::raw(""),
                Line::from(Span::styled("  press enter to attach", dim)),
            ]);
            frame.render_widget(hint, inner(area));
        }
    }
}

fn vt_color(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn draw_term(
    frame: &mut Frame,
    area: Rect,
    parser: &std::sync::Mutex<vt100::Parser>,
    focused: bool,
    scroll_offset: usize,
    selection: Option<&crate::app::Selection>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let Ok(mut parser) = parser.lock() else {
        return;
    };
    parser.set_scrollback(scroll_offset);
    {
        let screen = parser.screen();
        let (srows, scols) = screen.size();
        let rows = area.height.min(srows);
        let cols = area.width.min(scols);
        let buf = frame.buffer_mut();

        for row in 0..rows {
            let mut col = 0u16;
            while col < cols {
                let x = area.x + col;
                let y = area.y + row;
                let Some(cell) = screen.cell(row, col) else {
                    col += 1;
                    continue;
                };
                if cell.is_wide_continuation() {
                    col += 1;
                    continue;
                }
                let target = &mut buf[(x, y)];
                let contents = cell.contents();
                if contents.is_empty() {
                    target.set_symbol(" ");
                } else {
                    target.set_symbol(&contents);
                }
                target.set_fg(vt_color(cell.fgcolor()));
                target.set_bg(vt_color(cell.bgcolor()));
                let mut mods = Modifier::empty();
                if cell.bold() {
                    mods |= Modifier::BOLD;
                }
                if cell.italic() {
                    mods |= Modifier::ITALIC;
                }
                if cell.underline() {
                    mods |= Modifier::UNDERLINED;
                }
                if cell.inverse() {
                    mods |= Modifier::REVERSED;
                }
                if selection.map(|s| s.contains(row, col)) == Some(true) {
                    mods ^= Modifier::REVERSED;
                }
                target.modifier = mods;
                col += if cell.is_wide() { 2 } else { 1 };
            }
        }

        if scroll_offset == 0 && focused && !screen.hide_cursor() {
            let (crow, ccol) = screen.cursor_position();
            if crow < rows && ccol < cols {
                let cell = &mut buf[(area.x + ccol, area.y + crow)];
                cell.modifier ^= Modifier::REVERSED;
            }
        }
    }
    parser.set_scrollback(0);
}

/// Shorten a path for display: home → `~`.
///
/// Display-only, and still routed through the guarded resolver: containment is
/// a property of the compiled binary, so a render inside an unredirected test
/// aborts rather than quietly reading the developer's real HOME.
fn tilde_path(p: &std::path::Path) -> String {
    let s = p.display().to_string();
    let home = baude_core::persist::home_dir();
    // `/` is the resolver's terminal fallback for "no home at all". Stripping
    // it would abbreviate every absolute path to nonsense; the pre-guard code
    // reached the same outcome by matching `dirs::home_dir()`'s `None`.
    if home == std::path::Path::new("/") {
        return s;
    }
    let home = home.display().to_string();
    s.strip_prefix(&home)
        .map(|rest| format!("~{rest}"))
        .unwrap_or(s)
}

/// Status bar: `hints │ ~/path ⎇ branch` with right-aligned session counts
/// and rate-limit reset times. Transient messages take over the whole bar.
fn draw_status_bar(frame: &mut Frame, app: &App, area: Rect) {
    if let Some(msg) = app.status_text() {
        let line = Line::from(Span::styled(
            format!(" {msg}"),
            Style::default().fg(Color::Black).bg(Color::Yellow),
        ));
        frame.render_widget(Paragraph::new(line), area);
        return;
    }

    let dim = Style::default().fg(Color::DarkGray);
    let val = Style::default().fg(Color::Gray);
    let width = area.width as usize;

    let hints = status_hint(app, width);

    let mut spans: Vec<Span> = vec![Span::styled(format!(" {hints}"), dim)];
    let mut used = cell_width(hints) + 1;

    // Selected session's full path + branch — too wide for the sidebar.
    if let Some(s) = app.selected() {
        let mut loc = format!(" │ {}", tilde_path(&s.cwd));
        // The default row shows the description's branch in place of its
        // own session branch, nothing when the description names none.
        let default_branch = match app.selected_id {
            Some(SelId::Checkout(key)) => {
                app.hierarchy_rows().into_iter().find_map(|row| match row {
                    LocalRow::Checkout(child) if child.key == key => {
                        child.default_detail.map(|detail| detail.branch)
                    }
                    _ => None,
                })
            }
            _ => None,
        };
        let branch = match default_branch {
            Some(branch) => branch,
            None => s.branch.clone().or_else(|| s.meta.git_branch.clone()),
        };
        if let Some(b) = branch {
            loc.push_str(&format!(" ⎇ {b}"));
        }
        if used + cell_width(&loc) <= width {
            used += cell_width(&loc);
            spans.push(Span::styled(loc, val));
        }
    } else if let Some(saved) = app.selected_standalone() {
        let loc = format!(" │ {}", tilde_path(&saved.canonical_path.to_path_buf()));
        if used + cell_width(&loc) <= width {
            used += cell_width(&loc);
            spans.push(Span::styled(loc, val));
        }
    }

    // Right side: which workspace this is, who needs you, and when the
    // limits refill. The workspace chip is the always-visible answer to
    // "which session pool am I in?" — load-bearing when a claude and an
    // opencode baude run side by side.
    let (waiting, busy, completed) = app.status_counts();
    let mut right: Vec<String> = Vec::new();
    right.push(format!(
        "⬢ {}",
        baude_core::workspace::active().display_label()
    ));
    if app.persistence_blocked() {
        right.push("⚠ state blocked".into());
    } else if app.persistence_dirty() {
        right.push("⚠ state unsaved".into());
    }
    if waiting > 0 {
        right.push(format!("? {waiting} waiting"));
    }
    if busy > 0 {
        right.push(format!("B {busy} busy"));
    }
    if completed > 0 {
        right.push(format!("✓ {completed} done"));
    }
    let (r5h, rweek) = app.rate_limits();
    if let Some(t) = r5h.and_then(|w| w.resets_at_unix_s) {
        right.push(format!("5h resets {}", human_until(t)));
    }
    if let Some(t) = rweek.and_then(|w| w.resets_at_unix_s) {
        right.push(format!("wk {}", human_until(t)));
    }
    let right = right.join(" · ");
    if !right.is_empty() && used + cell_width(&right) + 2 <= width {
        let pad = width - used - cell_width(&right) - 1;
        spans.push(Span::raw(" ".repeat(pad)));
        spans.push(Span::styled(right, dim));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn status_hint(app: &App, width: usize) -> &'static str {
    action_status_hint(app.focus, app.selected_action_view(), width)
}

fn action_status_hint(focus: Focus, view: Option<ActionView>, width: usize) -> &'static str {
    match focus {
        Focus::Claude => "ctrl+q sidebar · ctrl+\\ shell · alt+←/→ cycle",
        Focus::Shell => "ctrl+q sidebar · ctrl+\\ close shell · alt+←/→ cycle",
        Focus::Sidebar => {
            let Some(view) = view else {
                return "n open · c clone · ? help";
            };
            if view.kind == ActionKind::Remote {
                return "enter attach · r restart · x close · D remove* · ? help";
            }
            if view.kind == ActionKind::PendingDefault {
                return match (view.creatable_default, width < 80) {
                    (true, false) => "enter create default · ? help",
                    (true, true) => "enter create · ? more",
                    (false, false) => "i why · ? help",
                    (false, true) => "i why · ? more",
                };
            }
            // `r` on a repository parent, available or not, refreshes the
            // default branch (plan 23-06), ahead of any retry capability an
            // unavailable parent's kind carries.
            if view.repository_parent {
                let available = view.kind == ActionKind::Repository;
                return match (available, width < 80) {
                    (true, true) => "enter open · w branch · r refresh · D rm · ? more",
                    (true, false) => {
                        "enter open default · w branch · r refresh · e edit · i info · D remove* · ? help"
                    }
                    (false, true) => "i details · r refresh · D rm · ? more",
                    (false, false) => "i details · r refresh default · D remove* · ? help",
                };
            }
            if width < 80 {
                return match view.kind {
                    ActionKind::Repository => "enter open · w branch · D rm · ? more",
                    ActionKind::Unavailable => match view.capability {
                        Some(baude_core::lifecycle::LifecycleCapability::RetryReopen) => {
                            "i details · r reopen · D rm · ? more"
                        }
                        Some(baude_core::lifecycle::LifecycleCapability::RetryRecovery) => {
                            "i details · r recovery · D rm · ? more"
                        }
                        None => "i details · D remove* · ? help",
                    },
                    ActionKind::Standalone => {
                        if view.has_runtime {
                            "enter attach · x close · D rm · ? more"
                        } else {
                            "enter reopen · e edit · D rm · ? more"
                        }
                    }
                    _ if view.has_runtime => "enter attach · x close · D rm · ? more",
                    _ if view.can_remove => "enter reopen · X remove · D rm · ? more",
                    _ => "enter reopen · e edit · D rm · ? more",
                };
            }
            match view.kind {
                ActionKind::Repository => {
                    "enter open default · w branch · e edit · i info · D remove* · ? help"
                }
                ActionKind::Unavailable => match view.capability {
                    Some(baude_core::lifecycle::LifecycleCapability::RetryReopen) => {
                        "i details · r recheck and reopen · D remove* · ? help"
                    }
                    Some(baude_core::lifecycle::LifecycleCapability::RetryRecovery) => {
                        "i details · r continue recovery · D remove* · ? help"
                    }
                    None => "i details · D remove* · ? help",
                },
                ActionKind::Standalone if view.has_runtime => {
                    "enter attach · x close · D remove* · t shell · e edit · a archive · ? help"
                }
                ActionKind::Standalone => "enter reopen · e edit · i info · g gsd · D remove* · ? help",
                _ if view.has_runtime && view.can_remove => {
                    "enter attach · x close · X remove* · D remove* · t shell · e edit · a archive · ? help"
                }
                _ if view.has_runtime => {
                    "enter attach · x close · D remove* · t shell · e edit · a archive · ? help"
                }
                _ if view.can_remove => "enter reopen · X remove* · D remove* · e edit · i info · ? help",
                _ => "enter reopen · e edit · i info · D remove* · ? help",
            }
        }
    }
}

fn repository_runtime_summary(count: usize, width: usize) -> String {
    if width >= 28 {
        format!("{count} checkouts · none running")
    } else {
        "no running sessions".into()
    }
}

/// Left-truncate an input buffer so its tail — where the cursor sits — stays
/// visible within `width` cells (one reserved for the cursor block), with a
/// leading `…` marking the cut.
fn input_tail(buf: &str, width: usize) -> String {
    let avail = width.saturating_sub(1);
    let n = buf.chars().count();
    if n <= avail {
        return buf.to_string();
    }
    let keep = avail.saturating_sub(1);
    let tail: String = buf.chars().skip(n - keep).collect();
    format!("…{tail}")
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

/// Pick an icon for a hook event by kind/tool so the activity overlay reads at
/// a glance (mirrors the PWA strip's icon convention).
fn activity_icon(ev: &HookEvent) -> &'static str {
    match ev.event.as_str() {
        "PostToolUse" => "⚙",
        "UserPromptSubmit" => "›",
        "Stop" => "■",
        "Notification" => "🔔",
        _ => "·",
    }
}

/// Short human label for one activity event: the tool name for tool uses, the
/// notification type for notifications, else the event kind itself.
fn activity_label(ev: &HookEvent) -> String {
    match ev.event.as_str() {
        "PostToolUse" => ev.tool.clone().unwrap_or_else(|| "tool".into()),
        "Notification" => ev
            .notification_type
            .clone()
            .unwrap_or_else(|| "notification".into()),
        other => other.to_string(),
    }
}

/// Compact relative age (e.g. `now`, `12s`, `4m`, `2h`) for an event timestamp
/// in unix ms, matching the at-a-glance tone of the overlay.
fn activity_age(ts_ms: u64) -> String {
    let secs = now_unix_ms().saturating_sub(ts_ms) / 1000;
    if secs == 0 {
        "now".into()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

/// Build the activity overlay body for a slice of events, newest-at-bottom.
/// Render-last-N-that-fit: clip to the most recent events that fit the box
/// (RESEARCH Open Q1 first-cut). Paging the full ~200 is deferred to the GET
/// `/sessions/{id}/activity` endpoint — no scroll-offset widget this phase.
fn activity_lines<'a, I>(events: I, max_rows: usize) -> Vec<Line<'a>>
where
    I: ExactSizeIterator<Item = &'a HookEvent>,
{
    let dim = Style::default().fg(Color::DarkGray);
    let val = Style::default().fg(Color::White);
    let total = events.len();
    if total == 0 {
        return vec![Line::from(Span::styled("  no activity yet", dim))];
    }
    // Take the last `max_rows` events (newest), then render oldest→newest so the
    // newest sits at the bottom (chronological, matches the chat view).
    let skip = total.saturating_sub(max_rows);
    let mut lines: Vec<Line> = events
        .skip(skip)
        .map(|ev| {
            Line::from(vec![
                Span::styled(format!("  {} ", activity_icon(ev)), val),
                Span::styled(format!("{:<14}", activity_label(ev)), val),
                Span::styled(format!("  {}", activity_age(ev.ts)), dim),
            ])
        })
        .collect();
    if skip > 0 {
        lines.insert(
            0,
            Line::from(Span::styled(format!("  … {skip} earlier"), dim)),
        );
    }
    lines
}

fn draw_modal(frame: &mut Frame, app: &App) {
    let area = frame.area();
    match &app.modal {
        Modal::None => {}
        Modal::Input {
            title,
            buf,
            candidates,
            ..
        } => {
            const MAX_SHOWN: usize = 6;
            let dim = Style::default().fg(Color::DarkGray);
            // Keep the tail (where the cursor sits) visible for long buffers.
            let inner_w = 64u16.min(area.width).saturating_sub(2) as usize;
            let mut lines = vec![Line::from(vec![
                Span::raw(input_tail(buf, inner_w)),
                Span::styled("█", Style::default().fg(Color::Cyan)),
            ])];
            for c in candidates.iter().take(MAX_SHOWN) {
                lines.push(Line::from(Span::styled(format!("  {c}/"), dim)));
            }
            if candidates.len() > MAX_SHOWN {
                lines.push(Line::from(Span::styled(
                    format!("  … {} more", candidates.len() - MAX_SHOWN),
                    dim,
                )));
            }
            let rect = centered(area, 64, lines.len() as u16 + 2);
            frame.render_widget(Clear, rect);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::Cyan))
                .title(format!(" {title} "));
            frame.render_widget(Paragraph::new(lines).block(block), rect);
        }
        Modal::ConfirmKill { id } => {
            let name = match id {
                SelId::Repository(_) | SelId::PendingDefault(_) => None,
                SelId::Checkout(key) => app
                    .selected_id
                    .filter(|selected| selected == id)
                    .and_then(|_| app.selected())
                    .or_else(|| {
                        app.hierarchy_rows().iter().find_map(|row| match row {
                            LocalRow::Checkout(child) if child.key == *key => {
                                child.runtime_id.and_then(|runtime| app.session(runtime))
                            }
                            _ => None,
                        })
                    })
                    .map(|session| session.name.clone()),
                SelId::Standalone(key) => app.hierarchy_rows().iter().find_map(|row| match row {
                    LocalRow::Standalone(row) if row.key == *key => Some(row.name.clone()),
                    _ => None,
                }),
                SelId::Remote(rid) => app
                    .remote_info(*rid)
                    .map(|r| format!("{} (remote)", r.name)),
            }
            .unwrap_or_default();
            let rect = centered(area, 50, 4);
            frame.render_widget(Clear, rect);
            let p = Paragraph::new(vec![
                Line::raw(format!("close session \"{name}\"?")),
                Line::from(Span::styled(
                    "y close · n cancel",
                    Style::default().fg(Color::DarkGray),
                )),
            ])
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Red))
                    .title(" close session "),
            );
            frame.render_widget(p, rect);
        }
        Modal::ConfirmCloseWorktree { id } => {
            let name = app
                .session(*id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| app.selected_target_label());
            let lines = if app.selected_standalone().is_some() {
                [
                    format!("Close session “{name}” and keep its folder for reopening?"),
                    "y/enter close · n/esc keep session open".into(),
                ]
            } else {
                close_confirmation_lines(&name)
            };
            let rect = centered(area, 76, 7);
            frame.render_widget(Clear, rect);
            let p = Paragraph::new(vec![
                Line::raw(lines[0].clone()),
                Line::from(Span::styled(
                    lines[1].clone(),
                    Style::default().fg(Color::DarkGray),
                )),
            ])
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Cyan))
                    .title(" close local session "),
            );
            frame.render_widget(p, rect);
        }
        Modal::ConfirmRemoveWorktree { confirmation } => {
            let target = app
                .hierarchy_rows()
                .into_iter()
                .find_map(|row| match row {
                    LocalRow::Checkout(child) if child.key == confirmation.checkout() => {
                        Some(child.name)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| app.selected_target_label());
            let rect = centered(area, 76, 8);
            let inner_width = rect.width.saturating_sub(2) as usize;
            let lines = remove_confirmation_lines(
                &target,
                confirmation.path(),
                confirmation.branch_ref(),
                inner_width,
            );
            frame.render_widget(Clear, rect);
            let p = Paragraph::new(lines.into_iter().map(Line::raw).collect::<Vec<Line<'_>>>())
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(Color::Red))
                        .title(" remove managed worktree "),
                );
            frame.render_widget(p, rect);
        }
        Modal::ConfirmRemove {
            target,
            report,
            scroll,
            error,
            origin,
        } => {
            // A remote confirmation is named from the daemon's own index and
            // nothing else: the local hierarchy gives the same key numbers
            // to different rows (D-16).
            let kind_label = match origin {
                RemovalOrigin::Local => app.removal_kind_label(*target),
                RemovalOrigin::Remote(_) => remote_removal_kind_label(*target),
            };
            let row_name = |key: &baude_core::removal::RowKey| match origin {
                RemovalOrigin::Local => app.removal_row_label(key),
                RemovalOrigin::Remote(confirm) => confirm.row_label(key),
            };
            let title = match origin {
                RemovalOrigin::Local => format!(" remove {kind_label} "),
                RemovalOrigin::Remote(_) => format!(" remove remote {kind_label} "),
            };
            // D-07: the modal grows to at most 80% of the screen; the
            // dropped-row list gets whatever that leaves after the fixed
            // sections, and the hidden remainder renders as "+N more". The
            // budget is measured against the line generator itself, so a
            // section added there cannot clip the legend here.
            let max_height = remove_project_modal_max_height(area.height);
            // The stored error stays as it was received; only what is drawn
            // has its row keys replaced by the names this origin gives them.
            let shown_error = error
                .as_deref()
                .map(|text| removal_text_for_user(text, &removal_report_keys(report), &row_name));
            let error = shown_error.as_deref();
            let max_rows = remove_project_modal_max_rows(report, error, area.height);
            let inner_width = REMOVE_MODAL_INNER_WIDTH;
            let width = u16::try_from(inner_width + 2).unwrap_or(u16::MAX);
            let lines = match origin {
                RemovalOrigin::Local => remove_project_confirmation_lines(
                    report,
                    kind_label,
                    &row_name,
                    error,
                    *scroll,
                    max_rows,
                    inner_width,
                ),
                RemovalOrigin::Remote(confirm) => remote_removal_confirmation_lines(
                    report,
                    kind_label,
                    &row_name,
                    error,
                    *scroll,
                    max_rows,
                    inner_width,
                    confirm.unknown_outcome,
                ),
            };
            let height = u16::try_from(lines.len() + 2)
                .unwrap_or(u16::MAX)
                .min(max_height);
            let rect = centered(area, width, height);
            frame.render_widget(Clear, rect);
            let p = Paragraph::new(lines.into_iter().map(Line::raw).collect::<Vec<Line<'_>>>())
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(Color::Red))
                        .title(title),
                );
            frame.render_widget(p, rect);
        }
        Modal::RemoteRemovePending { label, stage } => {
            let width: u16 = 76;
            let inner_width = usize::from(width.saturating_sub(2));
            let lines = remote_removal_pending_lines(label, *stage, inner_width);
            let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
            let rect = centered(area, width, height);
            frame.render_widget(Clear, rect);
            let p = Paragraph::new(lines.into_iter().map(Line::raw).collect::<Vec<Line<'_>>>())
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(Color::Yellow))
                        .title(" remote removal "),
                );
            frame.render_widget(p, rect);
        }
        Modal::Info => {
            if let Some(r) = app.selected_remote() {
                let dim = Style::default().fg(Color::DarkGray);
                let val = Style::default().fg(Color::White);
                let row = |label: &str, value: String| {
                    Line::from(vec![
                        Span::styled(format!("  {label:<16}"), dim),
                        Span::styled(value, val),
                    ])
                };
                let opt = |v: &Option<String>| v.clone().unwrap_or_else(|| "—".into());
                let mut lines = vec![
                    row("session", format!("{} (remote)", r.name)),
                    row("title", opt(&r.title)),
                    row("status", r.status.clone()),
                    row("state", opt(&r.state_source)),
                    row(
                        "model",
                        r.model
                            .as_deref()
                            .map(short_model)
                            .unwrap_or_else(|| "—".into()),
                    ),
                    row(
                        "permissions",
                        r.permission_mode
                            .as_deref()
                            .map(|p| format!("{p} ({})", short_mode(p)))
                            .unwrap_or_else(|| "—".into()),
                    ),
                    row(
                        "context used",
                        r.context_used_pct
                            .map(|p| format!("{p}%"))
                            .unwrap_or_else(|| "—".into()),
                    ),
                    row("branch", opt(&r.branch)),
                    row(
                        "session cost",
                        r.session_cost_usd
                            .map(|c| format!("${c:.2}"))
                            .unwrap_or_else(|| "—".into()),
                    ),
                ];
                if let Some(tool) = &r.last_tool {
                    lines.push(row("tool", tool.clone()));
                }
                if r.suspended {
                    lines.push(row("child", "suspended".into()));
                }
                // PERM-04: surface *why* the session is waiting ("permission"
                // flags a pending approve/deny request handled from the phone).
                if let Some(reason) = &r.waiting_reason {
                    lines.push(row("waiting", reason.clone()));
                }
                let rect = centered(frame.area(), 64, lines.len() as u16 + 2);
                frame.render_widget(Clear, rect);
                let p = Paragraph::new(lines).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(Color::Cyan))
                        .title(" remote session info "),
                );
                frame.render_widget(p, rect);
                return;
            }
            if let Some(repository) = app.selected_repository() {
                let dim = Style::default().fg(Color::DarkGray);
                let val = Style::default().fg(Color::White);
                let row = |label: &str, value: String| {
                    Line::from(vec![
                        Span::styled(format!("  {label:<16}"), dim),
                        Span::styled(value, val),
                    ])
                };
                let parent = app
                    .hierarchy_rows()
                    .into_iter()
                    .find_map(|item| match item {
                        LocalRow::Repository(parent) if parent.key == repository.key => {
                            Some(parent)
                        }
                        _ => None,
                    });
                let child_count = parent
                    .as_ref()
                    .map(|parent| parent.child_count)
                    .unwrap_or(0);
                let running = app
                    .hierarchy_rows()
                    .into_iter()
                    .filter_map(|item| match item {
                        LocalRow::Checkout(child) if child.repository_key == repository.key => {
                            child.runtime_id
                        }
                        _ => None,
                    })
                    .count();
                let runtime_summary = if running == 0 {
                    repository_runtime_summary(child_count, 76)
                } else {
                    format!("{child_count} checkouts · {running} running")
                };
                let mut lines = vec![
                    row(
                        "repository",
                        parent
                            .as_ref()
                            .map(|parent| parent.display_name.clone())
                            .unwrap_or_else(|| app.selected_target_label()),
                    ),
                    row(
                        "main checkout",
                        repository
                            .observed_main_worktree
                            .to_path_buf()
                            .display()
                            .to_string(),
                    ),
                    row("sessions", runtime_summary),
                    row("health", format!("{:?}", repository.health)),
                ];
                // The default slot as every surface describes it; `i` on a
                // pending default shows its whole reason here.
                if let Some(description) = app.default_description(repository.key) {
                    use baude_core::default_row::DefaultState;
                    let state = match description.state {
                        DefaultState::Checkout => "checkout",
                        DefaultState::NotCreated => "not created · enter to create",
                        DefaultState::Held => "held",
                        DefaultState::Unresolved => "unresolved",
                        DefaultState::Removed => "removed from baude",
                    };
                    let value = match &description.branch {
                        Some(branch) => format!("{branch} · {state}"),
                        None => state.to_string(),
                    };
                    lines.push(row("default", value));
                    if let Some(reason) = &description.reason {
                        for (index, text) in wrap_text(reason, 56, 6).into_iter().enumerate() {
                            lines.push(row(if index == 0 { "why" } else { "" }, text));
                        }
                    }
                }
                // Whether the v3 migration demoted this repository or left
                // it as it was, and why, until its default changes. It sits
                // on its own row whether or not a default line exists: a
                // repository whose facts could not be gathered has none, and
                // the one-row status bar cannot hold every reason (MIGR-03,
                // D-IN01).
                if let Some((kind, reason)) = app.migration_note(repository.key) {
                    lines.push(row("migration", kind.label().to_string()));
                    for (index, text) in wrap_text(reason, 56, 6).into_iter().enumerate() {
                        lines.push(row(if index == 0 { "why" } else { "" }, text));
                    }
                }
                lines.push(Line::raw(""));
                lines.push(Line::from(Span::styled("  press any key to close", dim)));
                let rect = centered(area, 76, lines.len() as u16 + 2);
                frame.render_widget(Clear, rect);
                frame.render_widget(
                    Paragraph::new(lines).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_type(BorderType::Rounded)
                            .border_style(Style::default().fg(Color::Cyan))
                            .title(" repository info "),
                    ),
                    rect,
                );
                return;
            }
            if app.selected().is_none() {
                if let Some(saved) = app.selected_standalone() {
                    let dim = Style::default().fg(Color::DarkGray);
                    let val = Style::default().fg(Color::White);
                    let row = |label: &str, value: String| {
                        Line::from(vec![
                            Span::styled(format!("  {label:<16}"), dim),
                            Span::styled(value, val),
                        ])
                    };
                    let lines = vec![
                        row("folder session", saved.session.name.clone()),
                        row(
                            "folder",
                            saved.canonical_path.to_path_buf().display().to_string(),
                        ),
                        row("state", format!("{:?}", saved.lifecycle())),
                        row(
                            "resume id",
                            saved
                                .session
                                .resume_id
                                .clone()
                                .unwrap_or_else(|| "—".into()),
                        ),
                        Line::raw(""),
                        Line::from(Span::styled("  press any key to close", dim)),
                    ];
                    let rect = centered(area, 76, lines.len() as u16 + 2);
                    frame.render_widget(Clear, rect);
                    frame.render_widget(
                        Paragraph::new(lines).block(
                            Block::default()
                                .borders(Borders::ALL)
                                .border_type(BorderType::Rounded)
                                .border_style(Style::default().fg(Color::Cyan))
                                .title(" standalone folder info "),
                        ),
                        rect,
                    );
                    return;
                }
            }
            let Some(s) = app.selected() else {
                let Some(checkout) = app.selected_checkout() else {
                    return;
                };
                let dim = Style::default().fg(Color::DarkGray);
                let val = Style::default().fg(Color::White);
                let row = |label: &str, value: String| {
                    Line::from(vec![
                        Span::styled(format!("  {label:<16}"), dim),
                        Span::styled(value, val),
                    ])
                };
                let cause = match checkout.health() {
                    CheckoutHealth::Available => format!("{:?}", checkout.lifecycle()),
                    CheckoutHealth::Unavailable(cause) => format!("unavailable: {cause:?}"),
                };
                let lines = vec![
                    row("checkout", checkout.session.name.clone()),
                    row(
                        "cwd",
                        checkout.observed_path.to_path_buf().display().to_string(),
                    ),
                    row(
                        "branch",
                        checkout
                            .observed_branch
                            .clone()
                            .unwrap_or_else(|| "—".into()),
                    ),
                    row("role", format!("{:?}", checkout.role)),
                    row("state", cause),
                    Line::raw(""),
                    Line::from(Span::styled("  press any key to close", dim)),
                ];
                let rect = centered(area, 76, lines.len() as u16 + 2);
                frame.render_widget(Clear, rect);
                frame.render_widget(
                    Paragraph::new(lines).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_type(BorderType::Rounded)
                            .border_style(Style::default().fg(Color::Cyan))
                            .title(" checkout info "),
                    ),
                    rect,
                );
                return;
            };
            let dim = Style::default().fg(Color::DarkGray);
            let val = Style::default().fg(Color::White);
            let row = |label: &str, value: String| {
                Line::from(vec![
                    Span::styled(format!("  {label:<16}"), dim),
                    Span::styled(value, val),
                ])
            };
            let m = &s.meta;
            let opt = |v: &Option<String>| v.clone().unwrap_or_else(|| "—".into());
            let mut lines = vec![
                row("session", s.name.clone()),
                row("cwd", s.cwd.display().to_string()),
                row(
                    "model",
                    m.model
                        .as_deref()
                        .map(short_model)
                        .unwrap_or_else(|| "—".into()),
                ),
                row(
                    "permissions",
                    m.permission_mode
                        .as_deref()
                        .map(|p| format!("{p} ({})", short_mode(p)))
                        .unwrap_or_else(|| "—".into()),
                ),
                row(
                    "context used",
                    m.context_used_pct
                        .map(|p| format!("{p}%"))
                        .unwrap_or_else(|| "—".into()),
                ),
                row("claude session", opt(&m.session_id)),
                Line::raw(""),
            ];
            // Capture-but-render-lightly: surface which source decided the
            // state so a regression to the silence fallback is observable, and
            // the last tool Claude ran when the hook stream reported one.
            let source_label = match s.status_with_source().1 {
                StateSource::Hook => "hook",
                StateSource::SessionFile => "session-file",
                StateSource::Silence => "silence",
            };
            lines.push(row("state", source_label.into()));
            if let Some((tool, _)) = &m.last_tool {
                lines.push(row("tool", tool.clone()));
            }
            if let Some(e) = &m.effort {
                lines.push(row("effort", e.clone()));
            }
            if let Some(t) = m.thinking {
                lines.push(row("thinking", if t { "on".into() } else { "off".into() }));
            }
            if let Some(pr) = &m.pr {
                let n = pr
                    .number
                    .map(|n| format!("#{n}"))
                    .unwrap_or_else(|| "?".into());
                let st = pr.review_state.clone().unwrap_or_else(|| "—".into());
                lines.push(row("pr", format!("{n} ({st})")));
            }
            if let Some(u) = &m.last_usage {
                lines.push(row(
                    "last turn",
                    format!(
                        "in {} · out {} · cache r {} / w {}",
                        human_tokens(u.input),
                        human_tokens(u.output),
                        human_tokens(u.cache_read),
                        human_tokens(u.cache_create)
                    ),
                ));
            }
            let t = &m.totals;
            lines.push(row(
                "session total",
                format!(
                    "in {} · out {} · cache r {} / w {}",
                    human_tokens(t.input),
                    human_tokens(t.output),
                    human_tokens(t.cache_read),
                    human_tokens(t.cache_create)
                ),
            ));
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled("  press any key to close", dim)));
            let rect = centered(area, 76, lines.len() as u16 + 2);
            frame.render_widget(Clear, rect);
            frame.render_widget(
                Paragraph::new(lines).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(Color::Cyan))
                        .title(" session info "),
                ),
                rect,
            );
        }
        Modal::Activity => {
            let dim = Style::default().fg(Color::DarkGray);
            // Render-last-N-that-fit: cap rows to a fixed window; the box height
            // follows the rendered line count. Paging the full retained set is
            // deferred to the GET /sessions/{id}/activity endpoint (RESEARCH Q1).
            const MAX_ROWS: usize = 24;
            const WIDTH: u16 = 48;
            // Remote first (mirrors Modal::Info): read the bounded RemoteInfo
            // .activity bundled into the /sessions poll — no extra round-trip.
            if let Some(r) = app.selected_remote() {
                let mut lines = activity_lines(r.activity.iter(), MAX_ROWS);
                lines.push(Line::raw(""));
                lines.push(Line::from(Span::styled("  press any key to close", dim)));
                let rect = centered(frame.area(), WIDTH, lines.len() as u16 + 2);
                frame.render_widget(Clear, rect);
                frame.render_widget(
                    Paragraph::new(lines).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_type(BorderType::Rounded)
                            .border_style(Style::default().fg(Color::Cyan))
                            .title(format!(" activity — {} (remote) ", r.name)),
                    ),
                    rect,
                );
                return;
            }
            // Local: read the ClaudeMeta ring directly.
            let (title, mut lines) = if let Some(s) = app.selected() {
                (
                    s.name.clone(),
                    activity_lines(s.meta.activity().iter(), MAX_ROWS),
                )
            } else if let Some(checkout) = app.selected_checkout() {
                (
                    checkout.session.name.clone(),
                    vec![Line::from(Span::styled("  no activity yet", dim))],
                )
            } else if let Some(saved) = app.selected_standalone() {
                (
                    saved.session.name.clone(),
                    vec![Line::from(Span::styled("  no activity yet", dim))],
                )
            } else {
                return;
            };
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled("  press any key to close", dim)));
            let rect = centered(area, WIDTH, lines.len() as u16 + 2);
            frame.render_widget(Clear, rect);
            frame.render_widget(
                Paragraph::new(lines).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(Color::Cyan))
                        .title(format!(" activity — {title} ")),
                ),
                rect,
            );
        }
        Modal::Gsd => {
            let dim = Style::default().fg(Color::DarkGray);
            let val = Style::default().fg(Color::White);
            let row = |label: &str, value: String| {
                Line::from(vec![
                    Span::styled(format!("  {label:<16}"), dim),
                    Span::styled(value, val),
                ])
            };
            let (repo_root, title, gsd) = if let Some(s) = app.selected() {
                (s.repo_root.clone(), s.name.clone(), s.meta.gsd.clone())
            } else if let Some(repository) = app.selected_repository() {
                let root = repository.observed_main_worktree.to_path_buf();
                (
                    root.clone(),
                    app.selected_target_label(),
                    baude_core::meta::parse_gsd(&root),
                )
            } else if let Some(checkout) = app.selected_checkout() {
                let root = checkout.session.repo_root.to_path_buf();
                (
                    root.clone(),
                    checkout.session.name.clone(),
                    baude_core::meta::parse_gsd(&root),
                )
            } else if let Some(saved) = app.selected_standalone() {
                let root = saved.canonical_path.to_path_buf();
                (
                    root.clone(),
                    saved.session.name.clone(),
                    baude_core::meta::parse_gsd(&root),
                )
            } else {
                return;
            };
            let lines = match &gsd {
                Some(g) => {
                    let opt = |v: &Option<String>| v.clone().unwrap_or_else(|| "—".into());
                    let mut lines = vec![
                        row("milestone", opt(&g.milestone)),
                        row("status", opt(&g.status)),
                        row("active phase", opt(&g.active_phase)),
                        row("next action", opt(&g.next_action)),
                        row(
                            "progress",
                            g.percent
                                .map(|p| {
                                    let filled = (p as usize) / 10;
                                    format!(
                                        "[{}{}] {p}%",
                                        "█".repeat(filled),
                                        "░".repeat(10 - filled)
                                    )
                                })
                                .unwrap_or_else(|| "—".into()),
                        ),
                    ];
                    if let Some(pl) = &g.phase_line {
                        lines.push(row("state", pl.clone()));
                    }
                    lines
                }
                None => vec![Line::from(Span::styled(
                    "  no .planning/STATE.md in this folder",
                    dim,
                ))],
            };
            let mut lines = lines;
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled("  press any key to close", dim)));
            let rect = centered(area, 72, lines.len() as u16 + 2);
            frame.render_widget(Clear, rect);
            frame.render_widget(
                Paragraph::new(lines).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(Color::Green))
                        .title(format!(
                            " gsd — {} ",
                            repo_root
                                .file_name()
                                .map(|f| f.to_string_lossy().to_string())
                                .unwrap_or(title)
                        )),
                ),
                rect,
            );
        }
        Modal::LinkHints { links, selected } => {
            // Bottom-anchored list panel (RESEARCH Pattern 3). Each row is
            // `[a] destination` — always the link's ACTUAL destination, never
            // its label (LINK-01/LINK-05); the destination is middle-truncated
            // for width ONLY (scheme+host always visible, T-10-15) while the
            // model, copy, and open all keep the full URL.
            let list_rows = links.len().clamp(1, 10);
            let height = ((list_rows as u16) + 3).min(area.height);
            let rect = Rect {
                x: area.x,
                y: area.y + area.height.saturating_sub(height),
                width: area.width,
                height,
            };
            frame.render_widget(Clear, rect);
            let dim = Style::default().fg(Color::DarkGray);
            // Viewport scrolling: the selected row is always visible, even
            // past 26 entries (rows beyond `z` carry no letter and are
            // reached with j/k).
            let visible = (rect.height.saturating_sub(3) as usize).max(1);
            let first = (*selected + 1).saturating_sub(visible);
            // "[a] " prefix (4) + borders (2)
            let url_width = rect.width.saturating_sub(6) as usize;
            let mut lines = Vec::with_capacity(visible + 1);
            for (i, link) in links.iter().enumerate().skip(first).take(visible) {
                let label = if i < 26 {
                    format!("[{}] ", (b'a' + i as u8) as char)
                } else {
                    "    ".to_string()
                };
                let text = format!(
                    "{label}{}",
                    crate::app::display_truncated_width(&link.destination, url_width)
                );
                if i == *selected {
                    lines.push(Line::from(Span::styled(
                        text,
                        Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED),
                    )));
                } else {
                    lines.push(Line::raw(text));
                }
            }
            lines.push(Line::from(Span::styled(
                format!(
                    "enter opens · c/y copies · j/k moves · esc closes — {} links",
                    links.len()
                ),
                dim,
            )));
            let p = Paragraph::new(lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Cyan))
                    .title(" links "),
            );
            frame.render_widget(p, rect);
        }
        Modal::Help => {
            // 43 paragraph lines + 2 border rows; keep in sync when adding
            // rows or `help_overlay_lists_shift_enter`'s closing-line assert
            // fails on the clip.
            let rect = centered(area, 60, 45);
            frame.render_widget(Clear, rect);
            let dim = Style::default().fg(Color::DarkGray);
            let p = Paragraph::new(vec![
                Line::from(Span::styled(
                    "select repository or checkout",
                    Style::default().add_modifier(Modifier::BOLD),
                )),
                Line::raw("  j/k ↑/↓     select repository or checkout"),
                Line::raw("  enter       open, attach, or reopen"),
                Line::raw("  x           close session; keep checkout"),
                Line::raw("  X removes verified clean managed worktree"),
                Line::raw("              local branch is retained"),
                Line::raw("  D removes row, kills runtime, deletes managed worktrees"),
                Line::raw("              repository parents remove every child"),
                Line::raw("  t           open shell pane (focuses it)"),
                Line::raw("  e           open folder in editor"),
                Line::raw("  i           session info (model, tokens, context)"),
                Line::raw("  v           activity timeline (recent tools)"),
                Line::raw("  g           gsd project state"),
                Line::raw("  n           new session (repo path; clones if missing)"),
                Line::raw("  c           clone a repo (github url) into a new session"),
                Line::raw("  w           new worktree session for selected repo"),
                Line::raw("  r           restart/retry; repo: refresh default branch"),
                Line::raw("  a           archive/unarchive (auto after idle timeout)"),
                Line::raw("  z           show/hide archived sessions"),
                Line::raw("  f           show all sessions / scope to this folder"),
                Line::raw("  q           quit (sessions resume next launch)"),
                Line::raw(""),
                Line::from(Span::styled(
                    "global (any pane)",
                    Style::default().add_modifier(Modifier::BOLD),
                )),
                Line::raw("  ctrl+q      back to sidebar"),
                Line::raw("  ctrl+\\      toggle shell pane (focuses it)"),
                Line::raw("  ctrl+e      open folder in editor"),
                Line::raw("  ctrl+n      new session"),
                Line::raw("  ctrl+o      link hints (inspect/copy/open urls)"),
                Line::raw("  ctrl+q, x   close session"),
                Line::raw("  alt+←/→     cycle sessions (skips archived + closed)"),
                Line::raw("  alt+↑/↓     move focus between claude and shell panes"),
                Line::raw("  shift+enter  newline in claude pane"),
                Line::raw("               (kitty-capable terminals; see README)"),
                Line::raw(""),
                Line::from(Span::styled(
                    "status codes",
                    Style::default().add_modifier(Modifier::BOLD),
                )),
                Line::raw("  ? waiting for your input"),
                Line::raw("  B busy — claude is working"),
                Line::raw("  ✓ completed — turn finished, your move"),
                Line::raw("  ✗ exited (r to restart)"),
                Line::raw("  - closed checkout, no live session"),
                Line::raw("  A archived (z shows, a toggles)"),
                Line::raw("  ! unavailable or missing checkout"),
                Line::from(Span::styled("press any key to close", dim)),
            ])
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Cyan))
                    .title(" help "),
            );
            frame.render_widget(p, rect);
        }
    }
}

fn close_confirmation_lines(target: &str) -> [String; 2] {
    [
        format!("Close session “{target}” and keep its checkout for reopening?"),
        "y/enter close · n/esc keep session open".into(),
    ]
}

fn remove_confirmation_lines(
    target: &str,
    path: &std::path::Path,
    branch_ref: &str,
    width: usize,
) -> Vec<String> {
    let labeled = |label: &str, value: &str| {
        let prefix = format!("{label}: ");
        format!(
            "{prefix}{}",
            truncate(value, width.saturating_sub(cell_width(&prefix)))
        )
    };
    vec![
        truncate("Remove this clean baude-managed linked worktree?", width),
        labeled("target", target),
        labeled("branch", branch_ref),
        labeled("path", &path.display().to_string()),
        truncate(
            "The local branch is retained. The repository parent and siblings are unchanged.",
            width,
        ),
        truncate("y/enter remove · n/esc keep worktree", width),
    ]
}

/// D-07: the tallest the `D` confirmation may grow on a screen of
/// `area_height` rows, borders included: 80% of the screen, never under six.
fn remove_project_modal_max_height(area_height: u16) -> u16 {
    u16::try_from(u32::from(area_height) * 80 / 100)
        .unwrap_or(u16::MAX)
        .max(6)
}

/// D-07: how many dropped rows the confirmation window shows on a screen of
/// `area_height` rows. The fixed sections are measured by asking
/// `remove_project_confirmation_lines` for the whole list (nothing hidden, so
/// no `+N more` line), which keeps this budget true to whatever the generator
/// emits; when the list overflows, one line is reserved for `+N more`. The key
/// handler and the renderer both clamp the scroll offset with this value.
pub(crate) fn remove_project_modal_max_rows(
    report: &baude_core::removal::RemovalReport,
    error: Option<&str>,
    area_height: u16,
) -> usize {
    let inner_height = usize::from(remove_project_modal_max_height(area_height)).saturating_sub(2);
    // Labels are truncated to one line, so only the wrapped error depends
    // on text, and it is measured at the width the renderer draws.
    // Ten cells of padding cover the remote `unknown outcome: ` heading,
    // which is that much longer than the shared `error: `.
    let padded = error.map(|text| format!("{:10}{text}", ""));
    let unwindowed = remove_project_confirmation_lines(
        report,
        "",
        &|_| String::new(),
        padded.as_deref(),
        0,
        usize::MAX,
        REMOVE_MODAL_INNER_WIDTH,
    );
    let rows = report.rows_removed.len();
    let fixed = unwindowed.len().saturating_sub(rows);
    let available = inner_height.saturating_sub(fixed);
    if rows <= available {
        available.max(1)
    } else {
        available.saturating_sub(1).max(1)
    }
}

/// Modal lines while a remote removal round trip is running: the row, what
/// is being waited for, and the one key that does anything. A preview asks
/// the daemon to change nothing, so only that wait offers a cancel. A sent
/// removal cannot be recalled, so its wait says so and how long it lasts.
pub(crate) fn remote_removal_pending_lines(
    label: &str,
    stage: RemoteRemovalStage,
    width: usize,
) -> Vec<String> {
    let mut lines = vec![truncate(&format!("“{label}”"), width), String::new()];
    match stage {
        RemoteRemovalStage::Preview => {
            lines.push(truncate(
                "Asking the daemon what removing this row would do.",
                width,
            ));
            lines.push(String::new());
            lines.push(truncate("esc cancel", width));
        }
        RemoteRemovalStage::Execute => {
            lines.push(truncate(
                "The removal was sent to the daemon and cannot be recalled.",
                width,
            ));
            lines.push(truncate(
                &format!(
                    "Waiting up to {} seconds for its answer.",
                    REMOVAL_TIMEOUT.as_secs()
                ),
                width,
            ));
        }
    }
    lines
}

/// Modal lines for a remote `D` confirmation. The shared builder does the
/// work. The one difference is a removal that was sent and never answered:
/// that is not an error and offers no retry, so its line is headed
/// `unknown outcome` and Enter is offered as a new preview. The line count
/// is the shared builder's, so the scroll window needs no second measure.
#[allow(clippy::too_many_arguments)]
pub(crate) fn remote_removal_confirmation_lines(
    report: &baude_core::removal::RemovalReport,
    kind_label: &str,
    row_name: &dyn Fn(&baude_core::removal::RowKey) -> String,
    error: Option<&str>,
    scroll: usize,
    max_rows: usize,
    width: usize,
    unknown_outcome: bool,
) -> Vec<String> {
    if !unknown_outcome {
        return remove_project_confirmation_lines(
            report, kind_label, row_name, error, scroll, max_rows, width,
        );
    }
    // The shared builder ends with the error lines, when there are any, and
    // then the legend. Build it without the error and put the outcome lines
    // in their place. `remove_project_modal_max_rows` measures the error
    // with padding for this longer heading, so the window still fits.
    let mut lines = remove_project_confirmation_lines(
        report, kind_label, row_name, None, scroll, max_rows, width,
    );
    lines.pop();
    if let Some(text) = error {
        lines.extend(wrap_text(
            &format!("unknown outcome: {text}"),
            width,
            REMOVE_MODAL_ERROR_LINES,
        ));
    }
    lines.push(truncate("enter preview again · esc close", width));
    lines
}

/// Removal error text as the user reads it. Core and the daemon name a row
/// by its key in Rust debug form; here each of `keys` reads as `row_name` of
/// it, and a key-shaped token for any other row reads `unknown row`. The
/// word `row` core puts before a key goes with the key. Nothing else is
/// touched: a path stays exactly as it was sent.
///
/// The text is read once, left to right, and a label put in is never read
/// again, so a row whose name looks like a key cannot be rewritten twice.
pub(crate) fn removal_text_for_user(
    text: &str,
    keys: &[baude_core::removal::RowKey],
    row_name: &dyn Fn(&baude_core::removal::RowKey) -> String,
) -> String {
    /// How every key-shaped token starts, whatever number it carries.
    const KEY_OPENINGS: [&str; 3] = [
        "Repository(RepositoryKey(",
        "Checkout(CheckoutKey(",
        "Standalone(StandaloneKey(",
    ];
    const KEY_CLOSING: &str = "))";
    const ROW_WORD: &str = "row ";

    // The needle is the key's own debug text, so this stays right whatever
    // core's derive prints.
    let known: Vec<(String, &baude_core::removal::RowKey)> =
        keys.iter().map(|key| (format!("{key:?}"), key)).collect();

    let mut out = String::with_capacity(text.len());
    // Where the text copied since the last label starts in `out`.
    let mut copied_from = 0;
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let token = known
            .iter()
            .find(|(needle, _)| rest.starts_with(needle.as_str()))
            .map(|(needle, key)| (needle.len(), row_name(key)))
            .or_else(|| {
                let opening = KEY_OPENINGS
                    .iter()
                    .find(|opening| rest.starts_with(**opening))?;
                let close = rest[opening.len()..].find(KEY_CLOSING)?;
                Some((
                    opening.len() + close + KEY_CLOSING.len(),
                    crate::app::REMOVAL_UNKNOWN_ROW.to_string(),
                ))
            });
        match token {
            Some((length, label)) => {
                let copied = &out[copied_from..];
                if let Some(before) = copied.strip_suffix(ROW_WORD) {
                    let whole_word = !before
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_');
                    if whole_word {
                        out.truncate(out.len() - ROW_WORD.len());
                    }
                }
                out.push_str(&label);
                copied_from = out.len();
                rest = &rest[length..];
            }
            None => {
                out.push(first);
                rest = &rest[first.len_utf8()..];
            }
        }
    }
    out
}

/// The key a report names as its target, as it appears among its rows.
pub(crate) fn removal_target_row_key(
    target: baude_core::removal::RemovalTarget,
) -> baude_core::removal::RowKey {
    use baude_core::removal::{RemovalTarget, RowKey};
    match target {
        RemovalTarget::Repository(key) => RowKey::Repository(key),
        RemovalTarget::Checkout(key) => RowKey::Checkout(key),
        RemovalTarget::Standalone(key) => RowKey::Standalone(key),
    }
}

/// Every key a report can name in its error text: the rows it drops, the
/// rows whose runtime it kills, and its target.
fn removal_report_keys(
    report: &baude_core::removal::RemovalReport,
) -> Vec<baude_core::removal::RowKey> {
    let mut keys = report.rows_removed.clone();
    keys.extend(report.runtimes_killed.iter().map(|killed| killed.row));
    keys.push(removal_target_row_key(report.target));
    keys
}

/// Modal lines for the `D` confirmation. A pure transform over the
/// `RemovalReport` that `preview_removal` produced: every section is read
/// from a report field, so the confirmation cannot promise less than the real
/// run performs (D-05). `scroll`/`max_rows` window the dropped-row list; the
/// hidden remainder renders as `+N more` (D-07). An `error` switches the
/// legend to retry (D-06).
#[allow(clippy::too_many_arguments)]
pub(crate) fn remove_project_confirmation_lines(
    report: &baude_core::removal::RemovalReport,
    kind_label: &str,
    row_name: &dyn Fn(&baude_core::removal::RowKey) -> String,
    error: Option<&str>,
    scroll: usize,
    max_rows: usize,
    width: usize,
) -> Vec<String> {
    use baude_core::removal::ClearingKind;

    let mut lines: Vec<String> = Vec::new();
    let heading = |lines: &mut Vec<String>, label: &str, count: usize| {
        lines.push(truncate(&format!("{label} ({count})"), width));
    };
    let entry = |text: &str| truncate(&format!("  {text}"), width);

    lines.push(truncate(&format!("Remove this {kind_label}?"), width));

    // rows dropped: the whole list is counted in the heading; the window is
    // what fits, and the remainder is named so a long list cannot hide a row.
    let rows = &report.rows_removed;
    heading(&mut lines, "rows dropped", rows.len());
    let scroll = scroll.min(rows.len().saturating_sub(max_rows));
    let shown = rows.iter().skip(scroll).take(max_rows);
    for key in shown {
        lines.push(entry(&row_name(key)));
    }
    let hidden = rows.len().saturating_sub(scroll + max_rows);
    if hidden > 0 {
        lines.push(entry(&format!("+{hidden} more")));
    }

    // Removing the repository's default writes `suppress_primary`, which
    // the rows and paths above cannot tell apart from an ordinary worktree
    // removal, so it is said in its own section (review 24 iteration 2
    // WR-01). `removal.js` shows the same words.
    if !report.primary_suppressed.is_empty() {
        heading(
            &mut lines,
            baude_core::removal::PRIMARY_SUPPRESSED_HEADING,
            report.primary_suppressed.len(),
        );
        for key in &report.primary_suppressed {
            lines.push(entry(&row_name(key)));
        }
        lines.push(entry(baude_core::removal::PRIMARY_SUPPRESSED_NOTE));
    }

    heading(&mut lines, "runtimes killed", report.runtimes_killed.len());
    if report.runtimes_killed.is_empty() {
        lines.push(entry("none"));
    }
    for killed in &report.runtimes_killed {
        let pids = match killed.shell_pid {
            Some(shell) => format!("pid {} shell {shell}", killed.agent_pid),
            None => format!("pid {}", killed.agent_pid),
        };
        lines.push(entry(&format!("{} ({pids})", row_name(&killed.row))));
    }

    heading(&mut lines, "paths deleted", report.paths_deleted.len());
    if report.paths_deleted.is_empty() {
        lines.push(entry("none"));
    }
    for path in &report.paths_deleted {
        lines.push(entry(&path.display().to_string()));
    }
    if !report.paths_deleted.is_empty() {
        lines.push(entry(
            "everything in them is lost: uncommitted work, submodules",
        ));
    }

    heading(&mut lines, "paths kept", report.paths_kept.len());
    if report.paths_kept.is_empty() {
        lines.push(entry("none"));
    }
    for path in &report.paths_kept {
        lines.push(entry(&path.display().to_string()));
    }

    if !report.already_removed.is_empty() {
        heading(&mut lines, "already removed", report.already_removed.len());
        for path in &report.already_removed {
            lines.push(entry(&path.display().to_string()));
        }
    }

    if !report.cleared.is_empty() {
        let count = |kinds: &[ClearingKind]| {
            report
                .cleared
                .iter()
                .filter(|item| kinds.contains(&item.kind))
                .count()
        };
        let plural = |n: usize, one: &str, many: &str| {
            if n == 1 {
                format!("{n} {one}")
            } else {
                format!("{n} {many}")
            }
        };
        let mut parts: Vec<String> = Vec::new();
        let bindings = count(&[ClearingKind::Binding]);
        if bindings > 0 {
            parts.push(plural(bindings, "binding", "bindings"));
        }
        let markers = count(&[ClearingKind::Marker, ClearingKind::RepositoryDir]);
        if markers > 0 {
            parts.push(plural(markers, "marker", "markers"));
        }
        let suppression = count(&[
            ClearingKind::SuppressionAdded,
            ClearingKind::SuppressionDropped,
        ]);
        if suppression > 0 {
            parts.push(plural(
                suppression,
                "suppression entry",
                "suppression entries",
            ));
        }
        lines.push(truncate(&format!("cleared: {}", parts.join(", ")), width));
    }

    if let Some(text) = error {
        lines.extend(wrap_text(
            &format!("error: {text}"),
            width,
            REMOVE_MODAL_ERROR_LINES,
        ));
    }

    let legend = if error.is_some() {
        "enter retry · esc cancel"
    } else {
        "y/enter remove · n/esc cancel"
    };
    lines.push(truncate(legend, width));
    lines
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use baude_core::repository::{
        CheckoutLifecycle, CheckoutRole, PersistedPath, RepositoryHealth, RepositoryState,
        RetainedSessionState, RetainedStandaloneSessionState, SavedCheckout, SavedRepository,
        SavedStandaloneSession, StandaloneLifecycle,
    };
    use ratatui::backend::TestBackend;
    use ratatui::style::{Color, Modifier, Style};
    use ratatui::Terminal;

    use crate::app::{App, Focus, Modal, SelId};

    use super::{
        close_confirmation_lines, rate_5h_chip, remove_confirmation_lines,
        remove_project_confirmation_lines, tilde_path,
    };

    fn persisted_path(value: &str) -> PersistedPath {
        PersistedPath::from_path(Path::new(value))
    }

    /// `tilde_path` runs on every sidebar row and every status-bar draw. It
    /// reads a home rather than writing one, but the phase's invariant is that
    /// containment is a property of the compiled binary — so the display path
    /// aborts on an unredirected resolution like every other resolver.
    #[test]
    #[should_panic(expected = "resolved to the real user path")]
    fn unguarded_display_abbreviation_panics() {
        let _no_root = baude_core::testing::NoFixtureRoot::new();
        let _escaped = tilde_path(Path::new("/anywhere"));
    }

    /// And under a redirect it abbreviates against the FIXTURE's home, so the
    /// guard is usable rather than merely a tripwire.
    #[test]
    fn a_redirected_abbreviation_uses_the_fixture_home() {
        let root = std::path::PathBuf::from("/nonexistent/baude-ui-tilde");
        let _redirect = baude_core::testing::TestRedirect::new(&root);
        assert_eq!(
            tilde_path(&root.join("home").join("Code").join("baude")),
            "~/Code/baude"
        );
        assert_eq!(
            tilde_path(Path::new("/elsewhere/baude")),
            "/elsewhere/baude",
            "a path outside the home is shown in full"
        );
    }

    /// Owns everything a UI case needs to resolve paths and identity on its own
    /// terms: a unique synthetic root, the redirect that pins every resolved
    /// path inside it, and the literal workspace identity resolved under that
    /// root.
    ///
    /// `App::new` reads `config.json` from the redirected config dir and
    /// resolves the active workspace, so a case that renders without holding
    /// this reads the developer's real config and real workspace. The guards
    /// are thread-local and drop with this value, so every caller must bind it
    /// to a NAMED local that outlives the App's final render — returning only
    /// the App would compile and leave the whole case unredirected.
    struct UiFixture {
        /// Struct fields drop in DECLARATION order, the reverse of locals, so
        /// the identity is declared first and therefore restored while its own
        /// root is still installed — mirroring the acquisition order below
        /// (root first, identity second).
        _identity: baude_core::testing::TestRedirect,
        _redirect: baude_core::testing::TestRedirect,
        /// Declared last so it drops last: the tree is removed only after
        /// both guards above have been restored.
        root: baude_core::testing::FixtureRoot,
    }

    impl UiFixture {
        #[must_use = "the returned UiFixture owns this case's root and identity; bind it to a \
                      named local that outlives the App's final render"]
        fn new(label: &str) -> Self {
            Self::with_config(label, label, None)
        }

        /// The same owner with an explicit literal workspace and an optional
        /// synthetic `config.json` sentinel written before the redirect is
        /// installed, so `App::new`'s own config read observes it.
        #[must_use = "the returned UiFixture owns this case's root and identity; bind it to a \
                      named local that outlives the App's final render"]
        fn with_config(label: &str, workspace: &str, auto_archive_minutes: Option<u64>) -> Self {
            let root = baude_core::testing::FixtureRoot::new(&format!("baude-ui-{label}"));
            std::fs::create_dir_all(root.join("config")).unwrap();
            if let Some(minutes) = auto_archive_minutes {
                std::fs::write(
                    root.join("config").join("config.json"),
                    format!("{{\"auto_archive_minutes\":{minutes}}}"),
                )
                .unwrap();
            }
            let redirect = baude_core::testing::TestRedirect::new(&root);
            let identity = baude_core::workspace::override_for_test(
                &baude_core::persist::Config {
                    workspace: Some(workspace.to_string()),
                    ..baude_core::persist::Config::default()
                },
                None,
            );
            Self {
                _identity: identity,
                _redirect: redirect,
                root,
            }
        }

        #[allow(dead_code)]
        fn root(&self) -> &Path {
            &self.root
        }

        fn config_path(&self) -> std::path::PathBuf {
            self.root.join("config").join("config.json")
        }
    }

    #[must_use = "the leading UiFixture owns this case's root and identity; bind it to a named \
                  local that outlives the App's final render"]
    fn hierarchy_fixture() -> (UiFixture, App, baude_core::repository::RepositoryKey) {
        let mut state = RepositoryState::default();
        let repository = state.allocate_repository_key().unwrap();
        let repository_order = state.allocate_first_seen_order().unwrap();
        state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: persisted_path("/tmp/viewport/repository/.git"),
            observed_main_worktree: persisted_path("/tmp/viewport/repository"),
            first_seen_order: repository_order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        for (index, (name, branch, role, managed, lifecycle, archived)) in [
            (
                "repository:develop",
                "develop",
                CheckoutRole::Main,
                false,
                CheckoutLifecycle::Inactive,
                false,
            ),
            (
                "repository:feature/界e\u{301}-leaf",
                "feature/界e\u{301}-leaf",
                CheckoutRole::ManagedBranch,
                true,
                CheckoutLifecycle::Inactive,
                false,
            ),
            (
                "repository:archived",
                "archived",
                CheckoutRole::ManagedBranch,
                true,
                CheckoutLifecycle::Inactive,
                true,
            ),
            (
                "repository:missing",
                "missing",
                CheckoutRole::ManagedBranch,
                true,
                CheckoutLifecycle::Protected(baude_core::repository::UnavailableCause::Missing),
                false,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let key = state.allocate_checkout_key().unwrap();
            let order = state.allocate_first_seen_order().unwrap();
            let path = format!("/tmp/viewport/repository worktrees/{index}-{branch}");
            state.checkouts.push(SavedCheckout::new(
                key,
                repository,
                role,
                managed,
                persisted_path(&path),
                Some(format!("refs/heads/{branch}")),
                order,
                lifecycle,
                RetainedSessionState {
                    name: name.into(),
                    cwd: persisted_path(&path),
                    repo_root: persisted_path("/tmp/viewport/repository"),
                    branch: Some(branch.into()),
                    is_worktree: role != CheckoutRole::Main,
                    shell_open: false,
                    archived,
                    archived_by_user: archived,
                    resume_id: None,
                },
            ));
        }
        let selected = state.checkouts[1].key;
        // Root and identity before construction: App::new reads config.json
        // from the redirected config dir and resolves the active workspace.
        let fixture = UiFixture::new("hierarchy");
        let mut app = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
        app.install_hierarchy_state_for_test(state, HashMap::new());
        app.selected_id = Some(SelId::Checkout(selected));
        (fixture, app, repository)
    }

    fn render(app: &App, width: u16, height: u16) -> (String, ratatui::buffer::Buffer) {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| super::draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let rendered = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        (rendered, buffer)
    }

    #[test]
    fn hierarchy_viewport_matrix_renders_without_panic_and_preserves_semantics() {
        let (_fixture, mut app, repository) = hierarchy_fixture();
        for (width, height) in [(160, 40), (100, 30), (79, 24), (59, 20), (40, 12)] {
            app.focus = Focus::Sidebar;
            let (rendered, buffer) = render(&app, width, height);
            // The repository parent renders label-free: gutter + italic name.
            assert!(
                rendered.contains("  repository"),
                "{width}x{height}: {rendered}"
            );
            assert!(
                buffer
                    .content
                    .iter()
                    .any(|cell| cell.modifier.contains(Modifier::ITALIC)),
                "{width}x{height}: no italic repository name"
            );
            // The archived child stays hidden behind the z toggle.
            assert!(
                !rendered.contains("repository:archived"),
                "{width}x{height}: {rendered}"
            );
            assert!(
                rendered.contains("! repository:missing"),
                "{width}x{height}: {rendered}"
            );
            assert!(
                rendered.contains("? more") || width >= 80,
                "{width}x{height}: {rendered}"
            );
            assert!(buffer
                .content
                .iter()
                .any(|cell| cell.bg == Color::Indexed(237)));
            let expected_sidebar_right = match width {
                120.. => 41,
                80..=119 => (width / 3).clamp(28, 38) - 1,
                60..=79 => 25,
                _ => width - 1,
            };
            assert_eq!(
                buffer[(expected_sidebar_right, 0)].symbol(),
                "╮",
                "{width}x{height}"
            );
        }

        app.selected_id = Some(SelId::Repository(repository));
        app.focus = Focus::Claude;
        let (rendered, buffer) = render(&app, 59, 20);
        assert!(
            !rendered.contains("! repository:missing"),
            "single content pane leaked sidebar"
        );
        assert_eq!(buffer[(58, 0)].symbol(), "╮");

        app.focus = Focus::Sidebar;
        app.modal = Modal::Help;
        let (rendered, _) = render(&app, 40, 12);
        assert!(rendered.contains("repository or checkout"), "{rendered}");
        assert!(rendered.contains("X removes"), "{rendered}");
        assert!(rendered.contains("D removes"), "{rendered}");
    }

    /// D-12/TKEY-03: the help overlay's global section documents the
    /// shift+enter newline binding and points at the README for terminal
    /// support detail. The tall backend lets the overlay render at its full
    /// fixed height, so a missing closing line means the paragraph outgrew
    /// the `centered()` height argument (clipping regression guard).
    #[test]
    fn help_overlay_lists_shift_enter() {
        let (_fixture, mut app, _) = hierarchy_fixture();
        app.focus = Focus::Sidebar;
        app.modal = Modal::Help;
        let (rendered, _) = render(&app, 80, 45);
        assert!(rendered.contains("shift+enter"), "{rendered}");
        assert!(rendered.contains("see README"), "{rendered}");
        assert!(rendered.contains("press any key to close"), "{rendered}");
    }

    /// Plan 23-07: the help modal names `r` on repository rows. The r line is
    /// rewritten in place, so the modal keeps its 45 rows; rendering at the
    /// modal's own height catches a vertical clip through the closing line,
    /// and asserting the whole r line catches a horizontal one.
    #[test]
    fn help_modal_names_r_on_repository_rows() {
        let (_fixture, mut app, _) = hierarchy_fixture();
        app.focus = Focus::Sidebar;
        app.modal = Modal::Help;
        let (rendered, _) = render(&app, 80, 45);
        assert!(
            rendered.contains("r           restart/retry; repo: refresh default branch"),
            "{rendered}"
        );
        assert!(rendered.contains("press any key to close"), "{rendered}");
    }

    /// Plan 23-07: a repository parent, available or not, names `r refresh`
    /// at both widths, ahead of whatever retry capability its kind carries,
    /// because `r` there refreshes the default branch (plan 23-06). Checkout
    /// and remote rows keep their hints byte for byte.
    #[test]
    fn repository_parent_status_hint_names_r_refresh() {
        use crate::hierarchy::{action_view, ActionSelection};
        use baude_core::lifecycle::LifecycleCapability;

        let available = action_view(ActionSelection::Repository { available: true }, false, None);
        let unavailable = action_view(
            ActionSelection::Repository { available: false },
            false,
            None,
        );
        let unavailable_with_capability = action_view(
            ActionSelection::Repository { available: false },
            false,
            Some(LifecycleCapability::RetryReopen),
        );
        for (view, wide, narrow) in [
            (
                available,
                "enter open default · w branch · r refresh · e edit · i info · D remove* · ? help",
                "enter open · w branch · r refresh · D rm · ? more",
            ),
            (
                unavailable,
                "i details · r refresh default · D remove* · ? help",
                "i details · r refresh · D rm · ? more",
            ),
            (
                unavailable_with_capability,
                "i details · r refresh default · D remove* · ? help",
                "i details · r refresh · D rm · ? more",
            ),
        ] {
            assert_eq!(
                super::action_status_hint(Focus::Sidebar, Some(view), 160),
                wide
            );
            assert_eq!(
                super::action_status_hint(Focus::Sidebar, Some(view), 80),
                wide
            );
            assert_eq!(
                super::action_status_hint(Focus::Sidebar, Some(view), 79),
                narrow
            );
            assert_eq!(
                super::action_status_hint(Focus::Sidebar, Some(view), 59),
                narrow
            );
        }

        // An unavailable checkout is not a repository parent: no refresh.
        let unavailable_checkout = action_view(
            ActionSelection::Checkout {
                role: CheckoutRole::Main,
                managed_by_baude: false,
                available: false,
            },
            false,
            None,
        );
        assert_eq!(
            super::action_status_hint(Focus::Sidebar, Some(unavailable_checkout), 160),
            "i details · D remove* · ? help"
        );
        assert_eq!(
            super::action_status_hint(Focus::Sidebar, Some(unavailable_checkout), 59),
            "i details · D remove* · ? help"
        );
        let retry_checkout = action_view(
            ActionSelection::Checkout {
                role: CheckoutRole::ManagedBranch,
                managed_by_baude: true,
                available: false,
            },
            false,
            Some(LifecycleCapability::RetryReopen),
        );
        assert_eq!(
            super::action_status_hint(Focus::Sidebar, Some(retry_checkout), 160),
            "i details · r recheck and reopen · D remove* · ? help"
        );
        assert_eq!(
            super::action_status_hint(Focus::Sidebar, Some(retry_checkout), 59),
            "i details · r reopen · D rm · ? more"
        );
        let remote = action_view(ActionSelection::Remote, true, None);
        assert_eq!(
            super::action_status_hint(Focus::Sidebar, Some(remote), 59),
            "enter attach · r restart · x close · D remove* · ? help"
        );
    }

    #[test]
    fn archived_rows_hide_behind_z_and_fully_archived_repository_collapses() {
        // Mixed repository: the archived child hides, the footer counts it,
        // and no per-parent chip appears while a live sibling is visible.
        let (_fixture, mut app, _) = hierarchy_fixture();
        app.remote = None;
        app.focus = Focus::Sidebar;
        let (rendered, _) = render(&app, 100, 30);
        assert!(!rendered.contains("repository:archived"), "{rendered}");
        assert!(rendered.contains("1 archived · z to show"), "{rendered}");
        assert!(!rendered.contains("1 archived│"), "{rendered}");

        app.show_archived = true;
        let (rendered, _) = render(&app, 100, 30);
        assert!(rendered.contains("repository:archived"), "{rendered}");
        assert!(rendered.contains("1 archived · z to hide"), "{rendered}");

        // Fully archived repository: children hide, the parent row carries
        // the hidden count chip, and revealing dissolves the chip into rows.
        let mut state = RepositoryState::default();
        let repository = state.allocate_repository_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: persisted_path("/tmp/collapse/quiet/.git"),
            observed_main_worktree: persisted_path("/tmp/collapse/quiet"),
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        for branch in ["one", "two"] {
            let key = state.allocate_checkout_key().unwrap();
            let order = state.allocate_first_seen_order().unwrap();
            let path = format!("/tmp/collapse/quiet worktrees/{branch}");
            state.checkouts.push(SavedCheckout::new(
                key,
                repository,
                CheckoutRole::ManagedBranch,
                true,
                persisted_path(&path),
                Some(format!("refs/heads/{branch}")),
                order,
                CheckoutLifecycle::Inactive,
                RetainedSessionState {
                    name: format!("quiet:{branch}"),
                    cwd: persisted_path(&path),
                    repo_root: persisted_path("/tmp/collapse/quiet"),
                    branch: Some(branch.to_string()),
                    is_worktree: true,
                    shell_open: false,
                    archived: true,
                    archived_by_user: true,
                    resume_id: None,
                },
            ));
        }
        let _fixture = UiFixture::new("collapsed-archive");
        let mut app = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
        app.remote = None;
        app.install_hierarchy_state_for_test(state, HashMap::new());
        app.focus = Focus::Sidebar;
        let (rendered, _) = render(&app, 100, 30);
        assert!(rendered.contains("2 archived│"), "{rendered}");
        assert!(!rendered.contains("quiet:one"), "{rendered}");
        assert!(rendered.contains("2 archived · z to show"), "{rendered}");

        app.show_archived = true;
        let (rendered, _) = render(&app, 100, 30);
        assert!(!rendered.contains("2 archived│"), "{rendered}");
        assert!(rendered.contains("quiet:one"), "{rendered}");
        assert!(rendered.contains("quiet:two"), "{rendered}");
        assert!(rendered.contains("2 archived · z to hide"), "{rendered}");
    }

    #[test]
    fn hierarchy_unicode_width_scroll_and_selection_band_are_cell_correct() {
        use ratatui::text::Line;

        let clipped = super::truncate("feature/界e\u{301}", 6);
        assert!(Line::raw(clipped.clone()).width() <= 6, "{clipped:?}");
        assert!(clipped.ends_with("界e\u{301}"), "{clipped:?}");

        let (_fixture, mut app, _) = hierarchy_fixture();
        app.selected_id = app.hierarchy_rows().into_iter().find_map(|row| match row {
            crate::hierarchy::LocalRow::Checkout(child)
                if child.status == crate::hierarchy::LocalStatus::Unavailable =>
            {
                Some(SelId::Checkout(child.key))
            }
            _ => None,
        });
        let (rendered, buffer) = render(&app, 26, 13);
        assert!(
            rendered.contains(":missing"),
            "selected row was not scrolled into view: {rendered}"
        );
        for y in 1..12 {
            assert_ne!(
                buffer[(25, y)].bg,
                Color::Indexed(237),
                "selection overwrote border at row {y}"
            );
        }
        assert!(buffer
            .content
            .iter()
            .any(|cell| cell.bg == Color::Indexed(237)));
    }

    #[test]
    fn hierarchy_modals_name_exact_targets_and_distinguish_close_from_remove() {
        let (_fixture, mut app, _) = hierarchy_fixture();
        app.modal = Modal::ConfirmCloseWorktree { id: u64::MAX };
        let (wide, wide_buffer) = render(&app, 100, 30);
        assert!(wide.contains("close local session"), "{wide}");
        assert_eq!(
            close_confirmation_lines("repository:feature/界e\u{301}-leaf")[0],
            "Close session “repository:feature/界e\u{301}-leaf” and keep its checkout for reopening?"
        );
        assert!(wide.contains("repository:feature/界"), "{wide}");
        assert!(
            wide.contains("y/enter close · n/esc keep session open"),
            "{wide}"
        );
        assert!(wide_buffer
            .content
            .iter()
            .any(|cell| cell.fg == Color::Cyan));
        assert!(!wide_buffer
            .content
            .iter()
            .any(|cell| { cell.fg == Color::Red && cell.symbol().contains("close checkout") }));
        let (tiny, _) = render(&app, 40, 12);
        assert!(tiny.contains("界"), "{tiny}");
        assert!(tiny.contains("y/enter close"), "{tiny}");

        let lines = remove_confirmation_lines(
            "repository:feature/safe-remove",
            std::path::Path::new("/tmp/repository worktrees/safe-remove"),
            "refs/heads/feature/safe-remove",
            100,
        );
        assert_eq!(
            lines,
            vec![
                "Remove this clean baude-managed linked worktree?",
                "target: repository:feature/safe-remove",
                "branch: refs/heads/feature/safe-remove",
                "path: /tmp/repository worktrees/safe-remove",
                "The local branch is retained. The repository parent and siblings are unchanged.",
                "y/enter remove · n/esc keep worktree",
            ]
        );
        let tiny_lines = remove_confirmation_lines(
            "repository:feature/safe-remove",
            std::path::Path::new("/tmp/repository worktrees/safe-remove"),
            "refs/heads/feature/safe-remove",
            38,
        );
        assert_eq!(tiny_lines.len(), 6);
        assert!(tiny_lines[1].ends_with("safe-remove"), "{tiny_lines:?}");
        assert_eq!(tiny_lines[5], "y/enter remove · n/esc keep worktree");
        assert!(tiny_lines
            .iter()
            .all(|line| ratatui::text::Line::raw(line).width() <= 38));
    }

    #[test]
    fn hierarchy_copy_contract_matches_ui_spec_for_empty_pending_success_and_hints() {
        let _fixture = UiFixture::new("empty-copy");
        let mut empty = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
        empty.remote = None;
        let (rendered, _) = render(&empty, 100, 30);
        assert_eq!(super::EMPTY_HEADING, "no sessions yet");
        assert_eq!(
            super::EMPTY_BODY,
            "press n to open a repository or folder, or c to clone"
        );
        assert!(rendered.contains(super::EMPTY_HEADING), "{rendered}");

        let (_fixture, mut app, repository) = hierarchy_fixture();
        app.selected_id = Some(SelId::Repository(repository));
        assert_eq!(
            super::status_hint(&app, 160),
            "enter open default · w branch · r refresh · e edit · i info · D remove* · ? help"
        );
        assert_eq!(
            super::status_hint(&app, 59),
            "enter open · w branch · r refresh · D rm · ? more"
        );
        app.selected_id = app.hierarchy_rows().into_iter().find_map(|row| match row {
            crate::hierarchy::LocalRow::Checkout(child) if child.managed_by_baude => {
                Some(SelId::Checkout(child.key))
            }
            _ => None,
        });
        assert_eq!(
            super::status_hint(&app, 160),
            "enter reopen · X remove* · D remove* · e edit · i info · ? help"
        );
        assert_eq!(
            super::status_hint(&app, 59),
            "enter reopen · X remove · D rm · ? more"
        );
        app.selected_id = app.hierarchy_rows().into_iter().find_map(|row| match row {
            crate::hierarchy::LocalRow::Checkout(child) if !child.managed_by_baude => {
                Some(SelId::Checkout(child.key))
            }
            _ => None,
        });
        assert_eq!(
            super::status_hint(&app, 59),
            "enter reopen · e edit · D rm · ? more"
        );
        app.focus = Focus::Claude;
        assert_eq!(
            super::status_hint(&app, 160),
            "ctrl+q sidebar · ctrl+\\ shell · alt+←/→ cycle"
        );
        app.focus = Focus::Shell;
        assert_eq!(
            super::status_hint(&app, 160),
            "ctrl+q sidebar · ctrl+\\ close shell · alt+←/→ cycle"
        );

        use crate::hierarchy::{action_view, ActionSelection};
        use baude_core::lifecycle::LifecycleCapability;
        let repository = action_view(ActionSelection::Repository { available: true }, false, None);
        let live = action_view(
            ActionSelection::Checkout {
                role: CheckoutRole::ManagedBranch,
                managed_by_baude: true,
                available: true,
            },
            true,
            None,
        );
        let retained = action_view(
            ActionSelection::Checkout {
                role: CheckoutRole::ManagedBranch,
                managed_by_baude: true,
                available: true,
            },
            false,
            Some(LifecycleCapability::RetryReopen),
        );
        let retry_reopen = action_view(
            ActionSelection::Checkout {
                role: CheckoutRole::ManagedBranch,
                managed_by_baude: true,
                available: false,
            },
            false,
            Some(LifecycleCapability::RetryReopen),
        );
        let retry_recovery = action_view(
            ActionSelection::Checkout {
                role: CheckoutRole::ManagedBranch,
                managed_by_baude: true,
                available: false,
            },
            false,
            Some(LifecycleCapability::RetryRecovery),
        );
        let unavailable = action_view(
            ActionSelection::Checkout {
                role: CheckoutRole::ManagedBranch,
                managed_by_baude: true,
                available: false,
            },
            false,
            None,
        );
        // D-12: a remote row lists D like every local row; the daemon that
        // owns the row previews and performs the removal. One hint at every
        // width.
        let remote = action_view(ActionSelection::Remote, true, None);
        let remote_hint = super::action_status_hint(Focus::Sidebar, Some(remote), 160);
        assert_eq!(
            remote_hint,
            "enter attach · r restart · x close · D remove* · ? help"
        );
        assert_eq!(
            super::action_status_hint(Focus::Sidebar, Some(remote), 59),
            "enter attach · r restart · x close · D remove* · ? help"
        );
        for (focus, view, expected) in [
            (
                Focus::Sidebar,
                Some(repository),
                "enter open default · w branch · r refresh · e edit · i info · D remove* · ? help",
            ),
            (
                Focus::Sidebar,
                Some(live),
                "enter attach · x close · X remove* · D remove* · t shell · e edit · a archive · ? help",
            ),
            (
                Focus::Sidebar,
                Some(retained),
                "enter reopen · X remove* · D remove* · e edit · i info · ? help",
            ),
            (
                Focus::Sidebar,
                Some(retry_reopen),
                "i details · r recheck and reopen · D remove* · ? help",
            ),
            (
                Focus::Sidebar,
                Some(retry_recovery),
                "i details · r continue recovery · D remove* · ? help",
            ),
            (Focus::Sidebar, Some(unavailable), "i details · D remove* · ? help"),
            (
                Focus::Claude,
                None,
                "ctrl+q sidebar · ctrl+\\ shell · alt+←/→ cycle",
            ),
            (
                Focus::Shell,
                None,
                "ctrl+q sidebar · ctrl+\\ close shell · alt+←/→ cycle",
            ),
        ] {
            assert_eq!(super::action_status_hint(focus, view, 160), expected);
        }
        assert_eq!(
            super::action_status_hint(Focus::Sidebar, Some(retained), 59),
            "enter reopen · X remove · D rm · ? more"
        );
        let retained_main = action_view(
            ActionSelection::Checkout {
                role: CheckoutRole::Main,
                managed_by_baude: false,
                available: true,
            },
            false,
            Some(LifecycleCapability::RetryReopen),
        );
        assert_eq!(
            super::action_status_hint(Focus::Sidebar, Some(retained_main), 59),
            "enter reopen · e edit · D rm · ? more"
        );

        let source = include_str!("app.rs");
        for literal in [
            "State is not safely saved. Repair the named state file, save, then retry; no lifecycle action was started.",
            "reopening “{target}”…",
            "session closed — checkout kept",
            "created worktree for {value}",
            "activated {value}",
            "focused existing {value}",
            "worktree removed — local branch {branch_ref} retained",
            "{count} archived shown",
            "{count} archived hidden",
            "{more} more shown",
            "scoped to {dir}",
            "folder context is disabled (config folder_context / BAUDE_FOLDER_CONTEXT)",
            "nothing is hidden — this folder's context covers the sidebar",
        ] {
            assert!(source.contains(literal), "missing exact copy: {literal}");
        }
        assert_eq!(
            super::repository_runtime_summary(3, 80),
            "3 checkouts · none running"
        );
        assert_eq!(
            super::repository_runtime_summary(3, 20),
            "no running sessions"
        );
    }

    #[test]
    fn context_footer_names_the_folder_and_composes_with_the_archived_line() {
        let (_fixture, mut app, _repository) = hierarchy_fixture();
        app.remote = None;
        app.enable_folder_context_for_test(Path::new("/tmp/viewport/launch"));

        // Unpopulated context: fail open, no context footer, archived line only.
        let (rendered, _) = render(&app, 120, 34);
        assert!(!rendered.contains("context:"), "{rendered}");
        assert!(rendered.contains("1 archived · z to show"), "{rendered}");

        // Record the develop checkout: the two other visible checkouts hide
        // behind the context and the footer says so.
        let develop = app
            .hierarchy_rows()
            .into_iter()
            .find_map(|row| match row {
                crate::hierarchy::LocalRow::Checkout(child)
                    if child.branch.as_deref() == Some("develop") =>
                {
                    Some(child.key)
                }
                _ => None,
            })
            .unwrap();
        app.selected_id = Some(SelId::Checkout(develop));
        app.record_context_use(SelId::Checkout(develop));
        let (rendered, _) = render(&app, 120, 34);
        assert!(
            rendered.contains("…/launch · 2 more · f to show"),
            "{rendered}"
        );
        assert!(rendered.contains("1 archived · z to show"), "{rendered}");
        assert!(rendered.contains("repository:develop"), "{rendered}");
        assert!(!rendered.contains("repository:missing"), "{rendered}");

        // Revealed: everything renders and the footer flips to the scope hint.
        app.show_all_context = true;
        let (rendered, _) = render(&app, 120, 34);
        assert!(rendered.contains("showing all · f to scope"), "{rendered}");
        assert!(rendered.contains("repository:missing"), "{rendered}");
    }

    #[test]
    fn standalone_root_row_and_overlays_use_folder_language() {
        let mut state = RepositoryState::default();
        let key = state.allocate_standalone_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        state.standalone_sessions.push(SavedStandaloneSession::new(
            key,
            persisted_path("/t/plain folder"),
            order,
            StandaloneLifecycle::Missing,
            None,
            RetainedStandaloneSessionState {
                name: "plain folder".into(),
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: Some("resume-folder".into()),
                ever_launched: true,
            },
        ));
        let _fixture = UiFixture::new("standalone-folder");
        let mut app = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
        app.install_hierarchy_state_for_test(state, HashMap::new());
        app.selected_id = Some(SelId::Standalone(key));

        let (sidebar, _) = render(&app, 120, 30);
        assert!(sidebar.contains("plain folder"), "{sidebar}");
        assert!(
            sidebar.contains("folder · /t/plain folder · missing"),
            "{sidebar}"
        );
        assert!(
            sidebar.contains("enter reopen · e edit · i info · g gsd"),
            "{sidebar}"
        );
        assert!(!sidebar.contains("X remove"), "{sidebar}");

        app.modal = Modal::Info;
        let (info, _) = render(&app, 120, 30);
        assert!(info.contains("standalone folder info"), "{info}");
        assert!(info.contains("resume-folder"), "{info}");
        app.modal = Modal::Gsd;
        let (gsd, _) = render(&app, 120, 30);
        assert!(
            gsd.contains("no .planning/STATE.md in this folder"),
            "{gsd}"
        );
    }

    #[test]
    fn hierarchy_tracer_renders_real_app_parent_and_child() {
        let mut state = RepositoryState::default();
        let repository = state.allocate_repository_key().unwrap();
        let repository_order = state.allocate_first_seen_order().unwrap();
        state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: persisted_path("/tmp/tracer/repo/.git"),
            observed_main_worktree: persisted_path("/tmp/tracer/repo"),
            first_seen_order: repository_order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        for (role, managed, checkout_path, branch) in [
            (CheckoutRole::Main, false, "/tmp/tracer/repo", "develop"),
            (
                CheckoutRole::PrimaryDefault,
                true,
                "/tmp/tracer/default",
                "main",
            ),
        ] {
            let key = state.allocate_checkout_key().unwrap();
            let order = state.allocate_first_seen_order().unwrap();
            state.checkouts.push(SavedCheckout::new(
                key,
                repository,
                role,
                managed,
                persisted_path(checkout_path),
                Some(format!("refs/heads/{branch}")),
                order,
                CheckoutLifecycle::Inactive,
                RetainedSessionState {
                    name: format!("repo:{branch}"),
                    cwd: persisted_path(checkout_path),
                    repo_root: persisted_path("/tmp/tracer/repo"),
                    branch: Some(branch.into()),
                    is_worktree: checkout_path != "/tmp/tracer/repo",
                    shell_open: false,
                    archived: false,
                    archived_by_user: false,
                    resume_id: None,
                },
            ));
        }

        let selected = state.checkouts[0].key;
        let default = state.checkouts[1].key;
        let _fixture = UiFixture::new("tracer-render");
        let mut app = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
        app.install_hierarchy_state_for_test(state, HashMap::new());
        // The default a transition decided: since review 24 WR-02 a role
        // alone names no default.
        app.set_default_row_for_test(
            repository,
            baude_core::default_row::DefaultRow::Checkout(default),
        );
        app.selected_id = Some(SelId::Checkout(selected));

        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let buffer = terminal.backend().buffer();
        let rendered = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(rendered.contains("  repo "), "{rendered}");
        assert!(rendered.contains("▌ - repo:develop"), "{rendered}");
        assert!(rendered.contains("  - repo:main"), "{rendered}");
        assert!(rendered.contains("main · closed"), "{rendered}");
        assert!(rendered.contains("default · closed"), "{rendered}");
        assert!(buffer
            .content
            .iter()
            .any(|cell| cell.bg == Color::Indexed(237)));
        assert!(buffer.content.iter().any(|cell| cell.fg == Color::Cyan));
    }

    #[test]
    fn usage_footer_says_off_when_poller_disabled() {
        // PERF-08: with `usage_poll_secs = 0` the poller never starts, so the
        // footer must say so instead of showing permanently blank cost rows.
        let (_fixture, mut app, _repository) = hierarchy_fixture();
        let (rendered, _) = render(&app, 100, 30);
        assert!(rendered.contains(" today"), "{rendered}");
        assert!(!rendered.contains("usage: off"), "{rendered}");
        app.disable_usage_poller_for_test();
        let (rendered, _) = render(&app, 100, 30);
        assert!(rendered.contains("usage: off"), "{rendered}");
        assert!(rendered.contains("usage_poll_secs = 0"), "{rendered}");
        assert!(!rendered.contains(" today"), "{rendered}");
    }

    #[test]
    fn rate_5h_chip_formats_and_colors() {
        let dim = Style::default().fg(Color::DarkGray);
        // No reset known -> bare "5h N%" with the dim color below 60%.
        let (text, style) = rate_5h_chip(47, None, dim);
        assert_eq!(text, "5h 47%");
        assert_eq!(style, dim);
        // >=60% is yellow, >=80% is red (mirrors context% thresholds).
        assert_eq!(
            rate_5h_chip(60, None, dim).1,
            Style::default().fg(Color::Yellow)
        );
        assert_eq!(
            rate_5h_chip(80, None, dim).1,
            Style::default().fg(Color::Red)
        );
        // A known reset appends the countdown ("in …" / "now").
        let (text, _) = rate_5h_chip(10, Some(0), dim);
        assert!(text.starts_with("5h 10% "), "got: {text}");
    }

    #[test]
    fn input_tail_shows_cursor_end() {
        use super::input_tail;
        // Fits (with room for the cursor cell): unchanged.
        assert_eq!(input_tail("short", 10), "short");
        assert_eq!(input_tail("123456789", 10), "123456789");
        // Too long: keep the tail, mark the cut, total = width - 1 cells.
        assert_eq!(input_tail("0123456789", 10), "…23456789");
        assert_eq!(input_tail("/very/long/path/to/repo", 10), "…/to/repo");
        // Degenerate widths never panic.
        assert_eq!(input_tail("abc", 0), "…");
        assert_eq!(input_tail("abc", 1), "…");
    }

    #[test]
    fn remove_confirmation_names_exact_branch_and_path() {
        let lines = remove_confirmation_lines(
            "repo:feature/safe-remove",
            std::path::Path::new("/tmp/repo worktree"),
            "refs/heads/feature/safe-remove",
            100,
        );
        assert!(lines
            .iter()
            .any(|line| line.contains("refs/heads/feature/safe-remove")));
        assert!(lines.iter().any(|line| line.contains("/tmp/repo worktree")));
        assert!(lines.iter().any(|line| line.contains("branch is retained")));
    }

    // ---- remove_project_confirmation_lines (plan 20-01) -------------------

    mod remove_project {
        use std::path::PathBuf;

        use baude_core::removal::{
            ClearedItem, ClearingKind, KilledRuntime, PersistenceOutcome, RemovalReport,
            RemovalTarget, RowKey,
        };
        use baude_core::repository::{CheckoutKey, RepositoryKey};

        /// The key newtypes keep their field private; serde is the one public
        /// road to a value without building a repository graph on disk.
        pub(super) fn checkout(n: u64) -> CheckoutKey {
            serde_json::from_value(serde_json::json!(n)).expect("checkout key")
        }

        pub(super) fn repository(n: u64) -> RepositoryKey {
            serde_json::from_value(serde_json::json!(n)).expect("repository key")
        }

        pub(super) fn report(target: RemovalTarget, rows: Vec<RowKey>) -> RemovalReport {
            RemovalReport {
                target,
                planned: true,
                rows_removed: rows,
                runtimes_killed: Vec::new(),
                paths_deleted: Vec::new(),
                paths_kept: Vec::new(),
                already_removed: Vec::new(),
                readers_parked: Vec::new(),
                persistence: PersistenceOutcome::Planned,
                cleared: Vec::new(),
                clearing_failures: Vec::new(),
                primary_suppressed: Vec::new(),
            }
        }

        pub(super) fn killed(row: RowKey, agent_pid: u32) -> KilledRuntime {
            KilledRuntime {
                row,
                agent_pid,
                shell_pid: None,
            }
        }

        pub(super) fn cleared(kind: ClearingKind, path: &str) -> ClearedItem {
            ClearedItem {
                kind,
                path: PathBuf::from(path),
            }
        }

        /// Names rows the way the hierarchy would: `repo:child-<n>` for a
        /// checkout, `repo` for the parent.
        pub(super) fn name(key: &RowKey) -> String {
            match key {
                RowKey::Repository(_) => "repo".to_string(),
                RowKey::Checkout(key) => format!("repo:child-{}", key.get()),
                RowKey::Standalone(key) => format!("folder-{}", key.get()),
            }
        }

        /// The entry lines under a heading: everything indented that follows
        /// the first line starting with `heading`, up to the next unindented
        /// line. Empty when the heading is absent.
        pub(super) fn section<'a>(lines: &'a [String], heading: &str) -> Vec<&'a str> {
            let Some(start) = lines.iter().position(|l| l.starts_with(heading)) else {
                return Vec::new();
            };
            lines[start + 1..]
                .iter()
                .take_while(|l| l.starts_with(' '))
                .map(|l| l.trim())
                .collect()
        }
    }

    #[test]
    fn remove_project_lines_sections_come_from_report_fields() {
        use baude_core::removal::{ClearingKind, RemovalTarget, RowKey};
        use remove_project::{cleared, killed, name, report, section};

        let child = RowKey::Checkout(remove_project::checkout(7));
        let mut r = report(
            RemovalTarget::Checkout(remove_project::checkout(7)),
            vec![child],
        );
        r.runtimes_killed = vec![killed(child, 4242)];
        r.paths_deleted = vec!["/tmp/wt/feature".into()];
        r.paths_kept = vec!["/tmp/wt/main".into()];
        r.cleared = vec![cleared(ClearingKind::Binding, "/tmp/wt/feature")];

        let lines =
            remove_project_confirmation_lines(&r, "managed worktree", &name, None, 0, 10, 100);

        assert!(
            lines[0].contains("managed worktree"),
            "title names the kind: {:?}",
            lines[0]
        );
        assert!(lines.iter().any(|l| l.starts_with("rows dropped (1)")));
        assert_eq!(section(&lines, "rows dropped"), vec!["repo:child-7"]);
        assert!(lines.iter().any(|l| l.starts_with("runtimes killed (1)")));
        assert!(section(&lines, "runtimes killed")
            .iter()
            .any(|l| l.contains("repo:child-7")));
        let deleted = section(&lines, "paths deleted");
        assert!(deleted.iter().any(|l| l.contains("/tmp/wt/feature")));
        assert!(
            !deleted.iter().any(|l| l.contains("/tmp/wt/main")),
            "a kept path must never be promised as deleted: {deleted:?}"
        );
        assert!(section(&lines, "paths kept")
            .iter()
            .any(|l| l.contains("/tmp/wt/main")));
        assert!(lines
            .iter()
            .any(|l| l.starts_with("cleared") && l.contains("binding")));
        assert_eq!(
            lines.last().map(String::as_str),
            Some("y/enter remove · n/esc cancel")
        );
    }

    #[test]
    fn remove_project_lines_repository_parent_lists_every_child_and_scrolls() {
        use baude_core::removal::{RemovalTarget, RowKey};
        use remove_project::{name, report, section};

        let rows: Vec<RowKey> = (1..=6)
            .map(|n| RowKey::Checkout(remove_project::checkout(n)))
            .collect();
        let r = report(
            RemovalTarget::Repository(remove_project::repository(1)),
            rows,
        );

        let top = remove_project_confirmation_lines(&r, "repository", &name, None, 0, 3, 100);
        assert!(top.iter().any(|l| l.starts_with("rows dropped (6)")));
        assert_eq!(
            section(&top, "rows dropped"),
            vec!["repo:child-1", "repo:child-2", "repo:child-3", "+3 more"]
        );

        let mid = remove_project_confirmation_lines(&r, "repository", &name, None, 2, 3, 100);
        assert!(mid.iter().any(|l| l.starts_with("rows dropped (6)")));
        assert_eq!(
            section(&mid, "rows dropped"),
            vec!["repo:child-3", "repo:child-4", "repo:child-5", "+1 more"]
        );

        let past = remove_project_confirmation_lines(&r, "repository", &name, None, 99, 3, 100);
        assert!(past.iter().any(|l| l.starts_with("rows dropped (6)")));
        assert_eq!(
            section(&past, "rows dropped"),
            vec!["repo:child-4", "repo:child-5", "repo:child-6"],
            "scroll past the end clamps so the last child stays visible"
        );
    }

    #[test]
    fn wrap_text_breaks_at_spaces_and_inside_long_words() {
        assert_eq!(super::wrap_text("a bb ccc", 4, 5), vec!["a bb", "ccc"]);
        assert_eq!(
            super::wrap_text("x /abcdefghij", 5, 5),
            vec!["x", "/abcd", "efghi", "j"]
        );
        assert_eq!(super::wrap_text("", 5, 5), Vec::<String>::new());
    }

    #[test]
    fn wrap_text_ellipsizes_the_last_allowed_line() {
        let lines = super::wrap_text("aaaa bbbb cccc dddd", 4, 2);
        assert_eq!(lines, vec!["aaaa", "bbb…"]);
        assert!(lines.iter().all(|l| super::cell_width(l) <= 4));
    }

    /// A refusal names its reason after a long path; the modal wraps the
    /// error so the reason is read, where truncation kept only the path's
    /// tail.
    #[test]
    fn remove_project_lines_wrap_a_long_error_head_first() {
        use baude_core::removal::{RemovalTarget, RowKey};
        use remove_project::{name, report};

        let child = RowKey::Checkout(remove_project::checkout(3));
        let r = report(
            RemovalTarget::Checkout(remove_project::checkout(3)),
            vec![child],
        );
        let error = "could not remove /Users/someone/.local/share/baude/worktrees/ws/repository-19/primary-76: Postcondition: the directory is still there";
        let lines =
            remove_project_confirmation_lines(&r, "repository", &name, Some(error), 0, 10, 40);

        let start = lines
            .iter()
            .position(|l| l.starts_with("error: could not remove"))
            .unwrap_or_else(|| panic!("the error head is shown: {lines:?}"));
        let shown: String = lines[start..lines.len() - 1].concat();
        assert!(
            shown.contains("Postcondition"),
            "the reason is shown: {lines:?}"
        );
        assert!(
            lines.iter().all(|l| super::cell_width(l) <= 40),
            "{lines:?}"
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some("enter retry · esc cancel")
        );
    }

    #[test]
    fn remove_project_lines_warn_that_deleted_paths_lose_their_contents() {
        use baude_core::removal::{RemovalTarget, RowKey};
        use remove_project::{name, report};

        let child = RowKey::Checkout(remove_project::checkout(3));
        let mut r = report(
            RemovalTarget::Checkout(remove_project::checkout(3)),
            vec![child],
        );
        let warns = |r: &baude_core::removal::RemovalReport| {
            remove_project_confirmation_lines(r, "repository", &name, None, 0, 10, 100)
                .iter()
                .any(|l| l.contains("everything in them is lost"))
        };
        r.paths_deleted.clear();
        assert!(!warns(&r), "nothing deleted, nothing to warn about");
        r.paths_deleted
            .push(std::path::PathBuf::from("/managed/wt"));
        assert!(warns(&r));
    }

    #[test]
    fn remove_project_lines_error_switches_legend_to_retry() {
        use baude_core::removal::{RemovalTarget, RowKey};
        use remove_project::{name, report};

        let child = RowKey::Checkout(remove_project::checkout(3));
        let r = report(
            RemovalTarget::Checkout(remove_project::checkout(3)),
            vec![child],
        );

        let failed = remove_project_confirmation_lines(
            &r,
            "managed worktree",
            &name,
            Some("runtime survived: pid 123"),
            0,
            10,
            100,
        );
        assert!(failed
            .iter()
            .any(|l| l.contains("runtime survived: pid 123")));
        assert_eq!(
            failed.last().map(String::as_str),
            Some("enter retry · esc cancel")
        );

        let clean =
            remove_project_confirmation_lines(&r, "managed worktree", &name, None, 0, 10, 100);
        assert!(
            !clean.iter().any(|l| l.contains("retry")),
            "no retry legend without an error: {clean:?}"
        );
        assert_eq!(
            clean.last().map(String::as_str),
            Some("y/enter remove · n/esc cancel")
        );
    }

    #[test]
    fn remove_project_lines_already_removed_and_empty_sections() {
        use baude_core::removal::{RemovalTarget, RowKey};
        use remove_project::{name, report, section};

        let child = RowKey::Checkout(remove_project::checkout(5));
        let mut r = report(
            RemovalTarget::Checkout(remove_project::checkout(5)),
            vec![child],
        );
        r.already_removed = vec!["/tmp/wt/gone".into()];

        let lines =
            remove_project_confirmation_lines(&r, "unavailable worktree", &name, None, 0, 10, 100);

        assert!(section(&lines, "already removed")
            .iter()
            .any(|l| l.contains("/tmp/wt/gone")));
        let deleted = section(&lines, "paths deleted");
        assert!(
            !deleted.iter().any(|l| l.contains('/')),
            "nothing may be listed as deleted when the report deletes nothing: {deleted:?}"
        );
    }

    // ---- D confirmation modal render ------------------------------------

    /// A repository with `children` managed worktrees, selected on the parent
    /// and sitting in `Modal::ConfirmRemove` for the whole repository. Returns
    /// the row keys the report lists so tests can name the row at any scroll.
    #[must_use = "the leading UiFixture owns this case's root and identity; bind it to a named \
                  local that outlives the App's final render"]
    fn confirm_remove_fixture(
        children: u64,
        error: Option<&str>,
    ) -> (UiFixture, App, Vec<baude_core::removal::RowKey>) {
        use baude_core::removal::{RemovalTarget, RowKey};

        let mut state = RepositoryState::default();
        let repository = state.allocate_repository_key().unwrap();
        let repository_order = state.allocate_first_seen_order().unwrap();
        state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: persisted_path("/tmp/removal/repository/.git"),
            observed_main_worktree: persisted_path("/tmp/removal/repository"),
            first_seen_order: repository_order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        let mut rows = vec![RowKey::Repository(repository)];
        for index in 0..children {
            let key = state.allocate_checkout_key().unwrap();
            let order = state.allocate_first_seen_order().unwrap();
            let branch = format!("child-{index:02}");
            let path = format!("/tmp/removal/repository worktrees/{branch}");
            state.checkouts.push(SavedCheckout::new(
                key,
                repository,
                CheckoutRole::ManagedBranch,
                true,
                persisted_path(&path),
                Some(format!("refs/heads/{branch}")),
                order,
                CheckoutLifecycle::Inactive,
                RetainedSessionState {
                    name: format!("repository:{branch}"),
                    cwd: persisted_path(&path),
                    repo_root: persisted_path("/tmp/removal/repository"),
                    branch: Some(branch),
                    is_worktree: true,
                    shell_open: false,
                    archived: false,
                    archived_by_user: false,
                    resume_id: None,
                },
            ));
            rows.push(RowKey::Checkout(key));
        }
        let fixture = UiFixture::new("confirm-remove");
        let mut app = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
        app.install_hierarchy_state_for_test(state, HashMap::new());
        app.selected_id = Some(SelId::Repository(repository));
        app.focus = Focus::Sidebar;
        let target = RemovalTarget::Repository(repository);
        app.modal = Modal::ConfirmRemove {
            target,
            report: remove_project::report(target, rows.clone()),
            scroll: 0,
            error: error.map(str::to_string),
            origin: crate::app::RemovalOrigin::Local,
        };
        (fixture, app, rows)
    }

    /// Rows of the rendered screen that the 76-wide centred modal occupies:
    /// those whose cells at the modal's left and right border columns are
    /// both box-drawing glyphs. The sidebar and panes draw their borders at
    /// other columns, so this isolates the modal's height.
    fn modal_rows(buffer: &ratatui::buffer::Buffer) -> Vec<u16> {
        let left = (buffer.area.width - 76) / 2;
        let right = left + 75;
        let is_border =
            |x: u16, y: u16| matches!(buffer[(x, y)].symbol(), "│" | "╭" | "╮" | "╰" | "╯");
        (0..buffer.area.height)
            .filter(|&y| is_border(left, y) && is_border(right, y))
            .collect()
    }

    /// The trimmed text of the line directly under the `rows dropped` heading.
    fn first_dropped_row(rendered: &str) -> String {
        let lines: Vec<&str> = rendered.lines().collect();
        let heading = lines
            .iter()
            .position(|l| l.contains("rows dropped ("))
            .unwrap_or_else(|| panic!("no rows dropped heading in:\n{rendered}"));
        // Columns inside the 76-wide centred modal on a 100-column screen; the
        // sidebar text left of the border is not part of the modal.
        lines[heading + 1]
            .chars()
            .skip(13)
            .take(74)
            .collect::<String>()
            .trim()
            .to_string()
    }

    /// D-07: a repository with twenty children on a 30-row screen fills the
    /// 24-row budget (80%) exactly, names the hidden remainder as `+N more`,
    /// and scrolling moves the window without changing the heading count
    /// that keeps the full row set visible. The fixed sections are nine
    /// lines (prompt, four headings, three `none` entries, legend), so with
    /// the `+N more` line the window shows twelve of twenty-one rows.
    #[test]
    fn confirm_remove_modal_renders_report_lines_within_80_percent_height() {
        let (_fixture, mut app, rows) = confirm_remove_fixture(20, None);

        let (rendered, buffer) = render(&app, 100, 30);
        assert!(rendered.contains(" remove repository "), "{rendered}");
        assert!(rendered.contains("Remove this repository?"), "{rendered}");
        assert!(rendered.contains("rows dropped (21)"), "{rendered}");
        assert!(
            rendered.contains("y/enter remove · n/esc cancel"),
            "{rendered}"
        );
        let occupied = modal_rows(&buffer);
        assert_eq!(
            occupied.len(),
            24,
            "modal fills its 80% budget of 30 rows: {rendered}"
        );
        let more = rendered
            .lines()
            .find(|l| l.contains(" more"))
            .unwrap_or_else(|| panic!("no +N more line in:\n{rendered}"));
        assert!(more.contains("+9 more"), "{more}");
        let first_at_top = first_dropped_row(&rendered);
        assert_eq!(first_at_top, app.removal_row_label(&rows[0]));

        if let Modal::ConfirmRemove { scroll, .. } = &mut app.modal {
            *scroll = 5;
        } else {
            panic!("fixture did not leave the app in ConfirmRemove");
        }
        let (scrolled, buffer) = render(&app, 100, 30);
        assert!(scrolled.contains("rows dropped (21)"), "{scrolled}");
        assert!(scrolled.contains("+4 more"), "{scrolled}");
        let first_scrolled = first_dropped_row(&scrolled);
        assert_eq!(first_scrolled, app.removal_row_label(&rows[5]));
        assert_ne!(first_scrolled, first_at_top);
        assert_eq!(modal_rows(&buffer).len(), occupied.len());
    }

    /// D-07: `j` held past the end of the list cannot bank an invisible
    /// surplus; one `k` afterwards moves the window up by exactly one row.
    #[test]
    fn confirm_remove_modal_scroll_past_end_then_up_moves_one_row() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let (_fixture, mut app, rows) = confirm_remove_fixture(20, None);
        // The main loop lays the frame out before any key arrives.
        app.sync_sizes(ratatui::layout::Rect::new(0, 0, 100, 30));
        let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);

        for _ in 0..(rows.len() * 3) {
            app.handle_modal_key(key(KeyCode::Char('j')));
        }
        let (at_end, _) = render(&app, 100, 30);
        let last_page_top = first_dropped_row(&at_end);
        assert!(
            !at_end.contains(" more"),
            "the last page hides nothing: {at_end}"
        );

        app.handle_modal_key(key(KeyCode::Char('k')));
        let (after_k, _) = render(&app, 100, 30);
        let moved_top = first_dropped_row(&after_k);
        assert_ne!(
            moved_top, last_page_top,
            "one k after over-scrolling moves the window: {after_k}"
        );
        let last_index = rows
            .iter()
            .position(|key| app.removal_row_label(key) == last_page_top)
            .expect("last page top is a report row");
        assert_eq!(moved_top, app.removal_row_label(&rows[last_index - 1]));
        assert!(after_k.contains("+1 more"), "{after_k}");
    }

    /// D-06: a failed run leaves the modal open with the error text and the
    /// retry legend in place of the remove legend.
    #[test]
    fn confirm_remove_modal_renders_error_and_retry_legend() {
        let (_fixture, app, _rows) = confirm_remove_fixture(2, Some("state file is locked"));

        let (rendered, _) = render(&app, 100, 30);
        assert!(
            rendered.contains("error: state file is locked"),
            "{rendered}"
        );
        assert!(rendered.contains("enter retry · esc cancel"), "{rendered}");
        assert!(!rendered.contains("y/enter remove"), "{rendered}");

        // Narrow screen with a longer list: the modal shrinks to the
        // 59-column width and the 80% cap of 16 rows (14 inside the border,
        // ten of them fixed once the error line is counted) still leaves the
        // prompt, the error, the legend and the hidden-row count visible.
        let (_tall, tall_app, _) = confirm_remove_fixture(6, Some("state file is locked"));
        let (narrow, _) = render(&tall_app, 59, 20);
        assert!(narrow.contains("Remove this repository?"), "{narrow}");
        assert!(narrow.contains("error: state file is locked"), "{narrow}");
        assert!(narrow.contains("enter retry · esc cancel"), "{narrow}");
        assert!(narrow.contains("+4 more"), "{narrow}");
    }

    // ---- remote removal modals (plan 21-06) -----------------------------

    /// An App with nothing in it but the modal under test.
    #[must_use = "the leading UiFixture owns this case's root and identity; bind it to a named \
                  local that outlives the App's final render"]
    fn modal_only_fixture(name: &str, modal: Modal) -> (UiFixture, App) {
        let fixture = UiFixture::new(name);
        let mut app = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
        app.focus = Focus::Sidebar;
        app.modal = modal;
        (fixture, app)
    }

    // ---- removal error-text register (plan 21-06) ------------------------

    /// A daemon rows index, parsed from a `/rows` body in the field list the
    /// 21-08 client tests send: one repository with key 1 whose checkouts are
    /// the given ones, each `(key, display name, branch, session id)`.
    fn daemon_rows(checkouts: &[(u64, &str, &str, Option<u64>)]) -> crate::remote::RemoteRows {
        let checkouts: Vec<serde_json::Value> = checkouts
            .iter()
            .map(|(key, name, branch, session_id)| {
                serde_json::json!({
                    "checkout_key": key,
                    "repository_key": 1,
                    "display_name": name,
                    "branch": branch,
                    "path": format!("/srv/daemon/.baude-worktrees/{name}"),
                    "role": "managed_branch",
                    "managed_by_baude": true,
                    "archived": false,
                    "session_id": session_id
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "repositories": [{
                "repository_key": 1,
                "display_name": "daemon-repo",
                "path": "/srv/daemon/repo",
                "health": {"status": "available"},
                "checkouts": checkouts
            }],
            "standalone": []
        }))
        .expect("the /rows body parses")
    }

    /// The part of a rendered screen row that lies inside the modal: the
    /// sidebar shows through on both sides of it.
    fn modal_line<'a>(rendered: &'a str, needle: &str) -> &'a str {
        rendered
            .lines()
            .flat_map(|line| line.split('│'))
            .find(|segment| segment.contains(needle))
            .unwrap_or_else(|| panic!("no modal line with {needle:?} in:\n{rendered}"))
    }

    /// Register rule 2: a key the caller can name reads as that row's label,
    /// and the word `row` core puts before it goes with it.
    #[test]
    fn removal_text_replaces_known_key_with_row_label() {
        use baude_core::removal::RowKey;

        let key = RowKey::Checkout(remove_project::checkout(3));
        let name = |_: &RowKey| "active-zeta (feat/zeta)".to_string();
        assert_eq!(
            super::removal_text_for_user(
                "row Checkout(CheckoutKey(3)): runtime survived the kill stage: still running",
                &[key],
                &name,
            ),
            "active-zeta (feat/zeta): runtime survived the kill stage: still running"
        );
        assert_eq!(
            super::removal_text_for_user(
                "removal target Checkout(CheckoutKey(3)) is not in the saved state",
                &[key],
                &name,
            ),
            "removal target active-zeta (feat/zeta) is not in the saved state"
        );
    }

    /// Register rule 2: a key nothing can name reads `unknown row`, for every
    /// kind of key, and the namer is never asked about it.
    #[test]
    fn removal_text_unknown_key_reads_unknown_row() {
        use baude_core::removal::RowKey;

        let name = |key: &RowKey| panic!("no key was handed over, yet {key:?} was looked up");
        assert_eq!(
            super::removal_text_for_user(
                "row Checkout(CheckoutKey(3)): runtime survived the kill stage: still running",
                &[],
                &name,
            ),
            "unknown row: runtime survived the kill stage: still running"
        );
        let both = super::removal_text_for_user(
            "repository is busy: Repository(RepositoryKey(4)) and row Standalone(StandaloneKey(12)) are in use",
            &[],
            &name,
        );
        assert!(!both.contains("Key("), "{both}");
        assert_eq!(
            both,
            "repository is busy: unknown row and unknown row are in use"
        );
    }

    /// Register rule 3: a path in the text is shown exactly as sent, and text
    /// with no key in it is not touched at all.
    #[test]
    fn removal_text_leaves_paths_and_plain_text_alone() {
        use baude_core::removal::RowKey;

        const PATH: &str = "/home/dev/.baude/worktrees/zeta";
        let key = RowKey::Checkout(remove_project::checkout(3));
        let name = |_: &RowKey| "active-zeta".to_string();
        let shown = super::removal_text_for_user(
            &format!("row Checkout(CheckoutKey(3)): could not remove {PATH}: Permission denied"),
            &[key],
            &name,
        );
        assert_eq!(
            shown,
            format!("active-zeta: could not remove {PATH}: Permission denied")
        );
        assert!(!shown.contains('~'), "{shown}");
        assert_eq!(
            super::removal_text_for_user(
                "repository busy: another removal is running",
                &[key],
                &name
            ),
            "repository busy: another removal is running"
        );
        assert_eq!(super::removal_text_for_user("", &[key], &name), "");
    }

    /// A local confirmation shows a stored error in core's `row {key:?}`
    /// shape with the local row's name in place of the key.
    #[test]
    fn removal_text_local_modal_error_line_shows_row_label() {
        let (_fixture, mut app, rows) = confirm_remove_fixture(2, None);
        let named = rows[1];
        let label = app.removal_row_label(&named);
        assert!(
            label != crate::app::REMOVAL_UNKNOWN_ROW && !label.contains("Key("),
            "the local hierarchy names the row: {label}"
        );
        if let Modal::ConfirmRemove { error, .. } = &mut app.modal {
            *error = Some(format!("row {named:?}: still running"));
        }

        let (rendered, _) = render(&app, 100, 30);
        assert_eq!(
            modal_line(&rendered, "error: ").trim_end(),
            format!("error: {label}: still running"),
            "{rendered}"
        );
        assert!(!rendered.contains("Key("), "{rendered}");
    }

    /// D-16: a remote confirmation names the key in its error line from the
    /// daemon's index, although a local row carries the same key number.
    #[test]
    fn remote_removal_modal_error_line_shows_row_label_not_key_text() {
        use crate::app::{RemoteConfirm, RemovalOrigin};
        use baude_core::removal::{RemovalTarget, RowKey};

        let (_fixture, mut app, rows) = confirm_remove_fixture(2, None);
        let named = rows[1];
        let RowKey::Checkout(checkout) = named else {
            panic!("the fixture's second row is a checkout, got {named:?}");
        };
        let local = app.removal_row_label(&named);
        assert_ne!(
            local,
            crate::app::REMOVAL_UNKNOWN_ROW,
            "a local row has the key"
        );
        let target = RemovalTarget::Checkout(checkout);
        app.modal = Modal::ConfirmRemove {
            target,
            report: remove_project::report(target, vec![named]),
            scroll: 0,
            error: Some(format!("row {named:?}: still running")),
            origin: RemovalOrigin::Remote(Box::new(RemoteConfirm {
                rows: daemon_rows(&[(checkout.get(), "active-zeta", "feat/zeta", Some(41))]),
                label: "active-zeta".into(),
                unknown_outcome: false,
            })),
        };

        let (rendered, _) = render(&app, 100, 30);
        let error_line = modal_line(&rendered, "error: ").trim_end();
        assert_eq!(
            error_line, "error: active-zeta (feat/zeta): still running",
            "{rendered}"
        );
        assert!(!error_line.contains(&local), "{rendered}");
        assert!(!rendered.contains("Key("), "{rendered}");
    }

    /// D-16 at any size: a remote repository confirmation names every row the
    /// daemon's index knows, with or without a live session, and says
    /// `unknown row` for the one it does not.
    #[test]
    fn remote_removal_modal_names_every_row_from_the_daemon_index() {
        use crate::app::{RemoteConfirm, RemovalOrigin};
        use baude_core::removal::{RemovalTarget, RowKey};

        let repository = remove_project::repository(1);
        let target = RemovalTarget::Repository(repository);
        let mut rows = vec![RowKey::Repository(repository)];
        rows.extend((2..=5).map(|n| RowKey::Checkout(remove_project::checkout(n))));
        let (_fixture, app) = modal_only_fixture(
            "remote-remove-every-row",
            Modal::ConfirmRemove {
                target,
                report: remove_project::report(target, rows),
                scroll: 0,
                error: None,
                origin: RemovalOrigin::Remote(Box::new(RemoteConfirm {
                    rows: daemon_rows(&[
                        (2, "active-zeta", "feat/zeta", Some(41)),
                        (3, "idle-eta", "feat/eta", None),
                        (4, "idle-theta", "fix/theta", None),
                    ]),
                    label: "active-zeta".into(),
                    unknown_outcome: false,
                })),
            },
        );

        let (rendered, _) = render(&app, 100, 40);
        for named in [
            "daemon-repo",
            "active-zeta (feat/zeta)",
            "idle-eta (feat/eta)",
            "idle-theta (fix/theta)",
        ] {
            assert!(rendered.contains(named), "{named} is named: {rendered}");
        }
        assert_eq!(
            rendered.matches("unknown row").count(),
            1,
            "only the checkout the index does not list: {rendered}"
        );
        assert!(
            rendered.contains(" remove remote repository "),
            "{rendered}"
        );
        assert!(!rendered.contains("Key("), "{rendered}");
    }

    /// The wait for a daemon's preview names the row and can be cancelled.
    #[test]
    fn remote_removal_modal_pending_renders_row_name() {
        use crate::app::RemoteRemovalStage;

        let (_fixture, app) = modal_only_fixture(
            "remote-remove-pending-preview",
            Modal::RemoteRemovePending {
                label: "active-zeta".into(),
                stage: RemoteRemovalStage::Preview,
            },
        );

        let (rendered, _) = render(&app, 100, 30);
        assert!(rendered.contains("active-zeta"), "{rendered}");
        assert!(rendered.contains("esc cancel"), "{rendered}");
    }

    /// A removal that was sent and never answered is shown as an unknown
    /// outcome with a way to look again. It is never called a failure and
    /// never offers to send the same removal again.
    #[test]
    fn remote_removal_modal_unknown_outcome_never_says_failed() {
        use crate::app::{RemoteConfirm, RemovalOrigin};
        use baude_core::removal::{RemovalTarget, RowKey};

        let checkout: baude_core::repository::CheckoutKey =
            serde_json::from_value(serde_json::json!(7)).expect("checkout key");
        let target = RemovalTarget::Checkout(checkout);
        let (_fixture, app) = modal_only_fixture(
            "remote-remove-unknown-outcome",
            Modal::ConfirmRemove {
                target,
                report: remove_project::report(target, vec![RowKey::Checkout(checkout)]),
                scroll: 0,
                error: Some(
                    "the daemon did not answer; “active-zeta” may or may not have been removed"
                        .into(),
                ),
                origin: RemovalOrigin::Remote(Box::new(RemoteConfirm {
                    rows: crate::remote::RemoteRows::default(),
                    label: "active-zeta".into(),
                    unknown_outcome: true,
                })),
            },
        );

        let (rendered, _) = render(&app, 100, 30);
        assert!(rendered.contains("unknown outcome"), "{rendered}");
        assert!(rendered.contains("enter preview again"), "{rendered}");
        assert!(!rendered.contains("failed"), "{rendered}");
        assert!(!rendered.contains("retry"), "{rendered}");
    }

    /// The wait for a sent removal says it cannot be recalled and how long
    /// the TUI waits, and offers no cancel.
    #[test]
    fn remote_removal_modal_pending_execute_says_cannot_be_recalled() {
        use crate::app::RemoteRemovalStage;

        let (_fixture, app) = modal_only_fixture(
            "remote-remove-pending-execute",
            Modal::RemoteRemovePending {
                label: "active-zeta".into(),
                stage: RemoteRemovalStage::Execute,
            },
        );

        let (rendered, _) = render(&app, 100, 30);
        assert!(rendered.contains("active-zeta"), "{rendered}");
        assert!(rendered.contains("cannot be recalled"), "{rendered}");
        let seconds = crate::remote::REMOVAL_TIMEOUT.as_secs().to_string();
        assert!(rendered.contains(&seconds), "{seconds}: {rendered}");
        assert!(!rendered.contains("esc cancel"), "{rendered}");
    }

    // ---- UI fixture ownership regressions -------------------------------
    //
    // Authored `#[ignore]`d by plan 08-03 so the ownership contract was pinned
    // alongside the migration it guards, and un-ignored by plan 08-08 task 1:
    // both cases run an App, and an App's `UsagePoller` was not inert — and its
    // remote selection not disabled — until that plan compiled those workers
    // out of test builds. Running them before that would have read the
    // developer's real Claude transcripts through `ccusage`.

    /// The guard must still be held AFTER the helper returned: the sentinel
    /// config the fixture wrote, the identity it resolved and the config path
    /// it redirected all have to survive into the caller's renders. A helper
    /// that returned only the App would restore the developer's real config dir
    /// the instant it returned, and every assertion here would read the real
    /// machine while still rendering green.
    #[test]
    fn ui_fixture_isolation_after_helper_return() {
        let fixture = UiFixture::with_config("after-return", "ui-after-return", Some(7));
        let mut app = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
        app.remote = None;

        // The raw loaded field, not auto_archive_ms(): that folds in an
        // environment override and would answer the developer's environment.
        assert_eq!(
            app.config_for_test().auto_archive_minutes,
            Some(7),
            "the App must have loaded the fixture's synthetic config.json"
        );
        assert_eq!(baude_core::workspace::active().name, "ui-after-return");
        assert_eq!(
            baude_core::persist::config_dir().join("config.json"),
            fixture.config_path(),
            "the config path must still point inside the fixture root"
        );

        // Two widths: the wide layout and the narrow one, both after the
        // helper returned and with the owner still bound.
        let (wide, _) = render(&app, 100, 30);
        let (narrow, _) = render(&app, 40, 12);
        assert!(!wide.is_empty());
        assert!(!narrow.is_empty());
        assert_eq!(baude_core::workspace::active().name, "ui-after-return");
        assert_eq!(app.config_for_test().auto_archive_minutes, Some(7));
    }

    /// Nesting a second fixture must restore the first one exactly — root,
    /// identity and config path — once the inner owner drops, including for a
    /// directly constructed App.
    #[test]
    fn ui_fixture_isolation_nested_restore() {
        let outer = UiFixture::with_config("nested-outer", "ui-nested-outer", Some(7));
        let mut outer_app = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
        outer_app.remote = None;
        assert_eq!(outer_app.config_for_test().auto_archive_minutes, Some(7));
        assert_eq!(baude_core::workspace::active().name, "ui-nested-outer");

        {
            let inner = UiFixture::with_config("nested-inner", "ui-nested-inner", Some(11));
            // Direct construction inside the inner scope, same owner contract.
            let mut inner_app = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
            inner_app.remote = None;
            assert_eq!(
                inner_app.config_for_test().auto_archive_minutes,
                Some(11),
                "the inner App must read the inner fixture's config.json"
            );
            assert_eq!(baude_core::workspace::active().name, "ui-nested-inner");
            assert_eq!(
                baude_core::persist::config_dir().join("config.json"),
                inner.config_path()
            );
            let (rendered, _) = render(&inner_app, 40, 12);
            assert!(!rendered.is_empty());
            // The inner App is dropped before the outer one is used again.
        }

        assert_eq!(
            baude_core::workspace::active().name,
            "ui-nested-outer",
            "dropping the inner fixture must restore the outer identity"
        );
        assert_eq!(
            baude_core::persist::config_dir().join("config.json"),
            outer.config_path(),
            "dropping the inner fixture must restore the outer root"
        );
        let (wide, _) = render(&outer_app, 100, 30);
        let (narrow, _) = render(&outer_app, 40, 12);
        assert!(!wide.is_empty());
        assert!(!narrow.is_empty());
        assert_eq!(outer_app.config_for_test().auto_archive_minutes, Some(7));
    }

    #[test]
    fn title_rendering_shows_workspace_with_explicit_source() {
        let _fixture = UiFixture::new("title-explicit");
        // Override with Explicit source
        let config = baude_core::persist::Config::default();
        let ws = baude_core::workspace::resolve(Some("explicit-ws"), None, &config, |_| {});
        let _override = baude_core::workspace::override_for_test(&config, None);
        // The workspace name and "(explicit)" label should be in the title
        assert_eq!(ws.display_hint(), "(explicit)");
        assert!(ws.title_label().contains("explicit"));
    }

    #[test]
    fn title_rendering_shows_workspace_with_bound_source() {
        let _fixture = UiFixture::new("title-bound");
        // Override with Bound source (via hint)
        let config = baude_core::persist::Config::default();
        let ws =
            baude_core::workspace::resolve_with_hint(None, None, Some("bound-ws"), &config, |_| {});
        assert_eq!(ws.source, baude_core::workspace::WorkspaceSource::Bound);
        assert!(ws.title_label().contains("folder binding"));
    }

    #[test]
    fn title_rendering_shows_workspace_with_derived_source() {
        let _fixture = UiFixture::new("title-derived");
        // Override with Derived source (via repo_root context)
        let config = baude_core::persist::Config::default();
        let ctx = baude_core::workspace::WorkspaceLaunchContext {
            hint: None,
            repo_root: Some("/repos/test-repo".into()),
        };
        let ws = baude_core::workspace::resolve_with_context(None, None, &ctx, &config, |_| {});
        assert_eq!(ws.source, baude_core::workspace::WorkspaceSource::Derived);
        assert!(ws.title_label().contains("derived"));
    }

    #[test]
    fn title_rendering_with_default_source_shows_blank() {
        let _fixture = UiFixture::new("title-default");
        // Override with Default source
        let config = baude_core::persist::Config::default();
        let ws = baude_core::workspace::resolve(None, None, &config, |_| {});
        assert_eq!(ws.source, baude_core::workspace::WorkspaceSource::Default);
        assert_eq!(ws.title_label(), "(blank)");
        assert_ne!(ws.title_label(), ws.name);
    }

    #[test]
    fn status_code_table_matches_ux_02() {
        use super::{status_code, UiRowStatus};
        use ratatui::style::{Color, Modifier};

        // Waiting: ? yellow bold
        let (code, style) = status_code(UiRowStatus::Waiting);
        assert_eq!(code, "?");
        assert_eq!(style.fg, Some(Color::Yellow));
        assert!(style.add_modifier.contains(Modifier::BOLD));
        assert!(!style.add_modifier.contains(Modifier::DIM));

        // Busy: B blue
        let (code, style) = status_code(UiRowStatus::Busy);
        assert_eq!(code, "B");
        assert_eq!(style.fg, Some(Color::Blue));
        assert!(!style.add_modifier.contains(Modifier::BOLD));
        assert!(!style.add_modifier.contains(Modifier::DIM));

        // Completed: ✓ green
        let (code, style) = status_code(UiRowStatus::Completed);
        assert_eq!(code, "✓");
        assert_eq!(style.fg, Some(Color::Green));
        assert!(!style.add_modifier.contains(Modifier::DIM));

        // Exited: ✗ dark gray
        let (code, style) = status_code(UiRowStatus::Exited);
        assert_eq!(code, "✗");
        assert_eq!(style.fg, Some(Color::DarkGray));

        // Closed: - gray
        let (code, style) = status_code(UiRowStatus::Closed);
        assert_eq!(code, "-");
        assert_eq!(style.fg, Some(Color::Gray));

        // Archived: A dark gray
        let (code, style) = status_code(UiRowStatus::Archived);
        assert_eq!(code, "A");
        assert_eq!(style.fg, Some(Color::DarkGray));

        // Unavailable: ! yellow
        let (code, style) = status_code(UiRowStatus::Unavailable);
        assert_eq!(code, "!");
        assert_eq!(style.fg, Some(Color::Yellow));
    }

    #[test]
    fn session_status_adapter_archived_wins() {
        use super::{session_status_to_ui, UiRowStatus};
        use baude_core::session::Status;

        // Archived=true always maps to Archived, regardless of status
        assert_eq!(
            session_status_to_ui(Status::Waiting, true),
            UiRowStatus::Archived
        );
        assert_eq!(
            session_status_to_ui(Status::Busy, true),
            UiRowStatus::Archived
        );
        assert_eq!(
            session_status_to_ui(Status::Completed, true),
            UiRowStatus::Archived
        );
        assert_eq!(
            session_status_to_ui(Status::Exited, true),
            UiRowStatus::Archived
        );

        // Archived=false maps 1:1
        assert_eq!(
            session_status_to_ui(Status::Waiting, false),
            UiRowStatus::Waiting
        );
        assert_eq!(session_status_to_ui(Status::Busy, false), UiRowStatus::Busy);
        assert_eq!(
            session_status_to_ui(Status::Completed, false),
            UiRowStatus::Completed
        );
        assert_eq!(
            session_status_to_ui(Status::Exited, false),
            UiRowStatus::Exited
        );
    }

    #[test]
    fn checkout_status_adapter_is_one_to_one() {
        use super::{checkout_status_to_ui, UiRowStatus};
        use crate::hierarchy::LocalStatus;

        assert_eq!(
            checkout_status_to_ui(LocalStatus::Waiting),
            UiRowStatus::Waiting
        );
        assert_eq!(
            checkout_status_to_ui(LocalStatus::Working),
            UiRowStatus::Busy
        );
        assert_eq!(
            checkout_status_to_ui(LocalStatus::Completed),
            UiRowStatus::Completed
        );
        assert_eq!(
            checkout_status_to_ui(LocalStatus::Exited),
            UiRowStatus::Exited
        );
        assert_eq!(
            checkout_status_to_ui(LocalStatus::Closed),
            UiRowStatus::Closed
        );
        assert_eq!(
            checkout_status_to_ui(LocalStatus::Archived),
            UiRowStatus::Archived
        );
        assert_eq!(
            checkout_status_to_ui(LocalStatus::Unavailable),
            UiRowStatus::Unavailable
        );
    }

    #[test]
    fn rendered_rows_use_static_codes() {
        // UX-02: closed checkouts render `-`, archived rows `A`, and two idle
        // renders half a second apart are byte-identical (nothing animates).
        let (_fixture, mut app, _repository) = hierarchy_fixture();
        app.remote = None;
        app.focus = Focus::Sidebar;
        let (rendered, _) = render(&app, 100, 30);
        assert!(rendered.contains("- repository:develop"), "{rendered}");
        assert!(rendered.contains("! repository:missing"), "{rendered}");
        for glyph in ["◐", "◓", "◑", "◒", "●", "○"] {
            assert!(!rendered.contains(glyph), "{glyph} remains: {rendered}");
        }
        app.show_archived = true;
        let (first, _) = render(&app, 100, 30);
        assert!(first.contains("A repository:archived"), "{first}");
        std::thread::sleep(std::time::Duration::from_millis(500));
        let (second, _) = render(&app, 100, 30);
        assert_eq!(first, second, "idle renders must not change over time");
    }

    #[test]
    fn legend_line_includes_all_codes() {
        use super::legend_line;

        let legend = legend_line(80);
        let content = legend.to_string();
        assert!(content.contains("?"), "legend should contain waiting code");
        assert!(content.contains("B"), "legend should contain busy code");
        assert!(
            content.contains("✓"),
            "legend should contain completed code"
        );
        assert!(content.contains("✗"), "legend should contain exited code");
        assert!(content.contains("-"), "legend should contain closed code");
        assert!(content.contains("A"), "legend should contain archived code");
        assert!(
            content.contains("!"),
            "legend should contain unavailable code"
        );
    }

    #[test]
    fn legend_line_stops_before_overflow() {
        use super::legend_line;
        // Entries are dropped whole from the right; nothing is clipped mid-word.
        let narrow = legend_line(30).to_string();
        assert!(narrow.contains("? waiting"), "{narrow}");
        assert!(narrow.contains("B busy"), "{narrow}");
        assert!(!narrow.contains("!"), "{narrow}");
        assert!(!narrow.contains("unavailable"), "{narrow}");
        assert!(super::cell_width(&narrow) <= 30, "{narrow}");
        let wide = legend_line(80).to_string();
        assert!(wide.contains("! unavailable"), "{wide}");
        assert_eq!(wide.trim(), super::LEGEND_TEXT);
    }

    #[test]
    fn legend_text_matches_constant() {
        // The README quotes LEGEND_TEXT; derive it from LEGEND so they cannot drift.
        use super::{status_code, LEGEND, LEGEND_TEXT};
        let derived = LEGEND
            .iter()
            .map(|(status, label)| format!("{} {label}", status_code(*status).0))
            .collect::<Vec<_>>()
            .join("  ");
        assert_eq!(derived, LEGEND_TEXT);
    }

    #[test]
    fn legend_rendered_when_height_allows() {
        let (_fixture, app, _repository) = hierarchy_fixture();
        // 30 rows: legend row above the usage footer, all entries fit at 160 cols.
        let (rendered, _) = render(&app, 160, 30);
        assert!(rendered.contains("? waiting  B busy  ✓ done"), "{rendered}");
        assert!(rendered.contains(" today "), "{rendered}");
        // The sidebar block sits above the one-row status bar, so a 21-row
        // terminal is the smallest that carries the legend.
        let (rendered, _) = render(&app, 160, 21);
        assert!(rendered.contains("? waiting"), "{rendered}");
        assert!(rendered.contains(" today "), "{rendered}");
    }

    #[test]
    fn legend_omitted_below_threshold() {
        let (_fixture, app, _repository) = hierarchy_fixture();
        // 20 rows keeps today's layout exactly: usage footer, no legend row.
        let (rendered, _) = render(&app, 160, 20);
        assert!(rendered.contains(" today "), "{rendered}");
        assert!(!rendered.contains("? waiting"), "{rendered}");
        // 19 rows: neither footer nor legend.
        let (rendered, _) = render(&app, 160, 19);
        assert!(!rendered.contains(" today "), "{rendered}");
        assert!(!rendered.contains("? waiting"), "{rendered}");
    }

    #[test]
    fn help_overlay_lists_status_codes() {
        let _fixture = UiFixture::new("help-codes");
        let mut app = App::new(Path::new("/tmp/not-a-repository").to_path_buf());
        app.modal = Modal::Help;
        app.remote = None;

        let (rendered, _) = render(&app, 80, 45);
        assert!(
            rendered.contains("? waiting for your input"),
            "help should list ? for waiting"
        );
        assert!(rendered.contains("B busy"), "help should list B for busy");
        assert!(
            rendered.contains("✓ completed"),
            "help should list ✓ for completed"
        );
        assert!(
            rendered.contains("✗ exited"),
            "help should list ✗ for exited"
        );
        assert!(
            rendered.contains("- closed"),
            "help should list - for closed"
        );
        assert!(
            rendered.contains("A archived"),
            "help should list A for archived"
        );
        assert!(
            rendered.contains("! unavailable"),
            "help should list ! for unavailable"
        );
    }
}
