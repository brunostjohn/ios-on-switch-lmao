// SPDX-License-Identifier: GPL-3.0-or-later
use gpui::{Context, FontWeight, IntoElement, ParentElement, ScrollHandle, SharedString, Styled, div, px, relative};
use gpui_kit::component::ActiveTheme;
use switch_session::{ActiveRunState, RunOutcome, SessionSnapshot, StageState, StageStatus, format_duration};

use crate::theme::{
    BalloonState, Palette, StatusMark, complete_plate, pill_badge, status_mark, step_balloon, warning_plate,
};

use super::InstallerApp;
use super::log_console::render_console;

pub(crate) fn render_progress(
    state: &SessionSnapshot,
    log_scroll: &ScrollHandle,
    log_copied: bool,
    p: &Palette,
    cx: &mut Context<InstallerApp>,
) -> impl IntoElement {
    let mono = cx.theme().mono_font_family.clone();
    let Some(run) = state.run.as_ref() else {
        return div().child("No installation active.");
    };

    let status_block = match &run.outcome {
        RunOutcome::Running => render_live_card(run, &mono, p).into_any_element(),
        RunOutcome::Done {
            ejected,
            preserved_note,
            next_steps,
            log_path,
        } => render_done_plate(*ejected, preserved_note, next_steps, log_path.as_deref(), &mono, p).into_any_element(),
        RunOutcome::Failed {
            title,
            message,
            failed_stage,
            card_state,
            log_path,
        } => render_failed_plate(title, message, failed_stage, card_state, log_path.as_deref(), &mono, p)
            .into_any_element(),
        RunOutcome::Cancelled { message, log_path } => {
            let mut body = div().w_full().min_w_0().flex().flex_col().gap(px(8.0)).child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(p.body)
                    .child(message.clone()),
            );
            if let Some(path) = log_path.as_deref() {
                body = body.child(render_log_path_box(path, &mono, p));
            }
            warning_plate("Installation Cancelled", body.into_any_element(), p).into_any_element()
        }
    };

    div()
        .w_full()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(div().w_full().min_w_0().flex_shrink_0().child(status_block))
        .child(render_console(run, log_scroll, log_copied, &mono, p, cx))
}

fn render_live_card(run: &ActiveRunState, mono: &SharedString, p: &Palette) -> impl IntoElement {
    let pct = (run.overall_fraction() * 100.0).round() as u32;
    let active = run.active_stage();
    let stage_title = active.map_or("Starting installation", |s| s.label.as_str());
    let substage = active.and_then(|s| s.substage.as_deref());
    let detail = active
        .map(|s| s.detail.as_str())
        .filter(|d| !d.is_empty())
        .unwrap_or("Preparing...");
    let stats = active.map_or_else(String::new, StageState::progress_summary);
    let elapsed = format_duration(run.total_elapsed());

    let mut title_row = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .whitespace_normal()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(stage_title.to_owned()),
        );
    if let Some(sub) = substage {
        title_row = title_row.child(pill_badge(sub.to_owned(), p.iris_soft, p.iris_ink));
    }

    let stage_rows = run.stages.chunks(2).map(|pair| {
        let mut row = div().w_full().min_w_0().flex().gap(px(6.0));
        for stage in pair {
            row = row.child(render_stage_tile(stage, mono, p));
        }
        if pair.len() == 1 {
            row = row.child(div().flex_1().min_w_0());
        }
        row
    });

    let mut card = div()
        .w_full()
        .min_w_0()
        .px(px(16.0))
        .py(px(14.0))
        .bg(p.selected)
        .border_1()
        .border_color(p.rule_strong)
        .rounded(px(10.0))
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(12.0))
                .child(title_row)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_baseline()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(p.ink_2)
                                .child(elapsed),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_family(mono.clone())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.accent)
                                .child(format!("{pct}%")),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(8.0))
                .bg(p.track)
                .border_1()
                .border_color(p.rule)
                .rounded_full()
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .w(relative(run.overall_fraction().clamp(0.0, 1.0)))
                        .bg(p.accent),
                ),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(p.body)
                        .child(detail.to_owned()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(p.ink_2)
                        .child(stats),
                ),
        );

    if !run.stages.is_empty() {
        let pipeline = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .children(stage_rows);
        card = card.child(div().w_full().h(px(1.0)).bg(p.rule)).child(pipeline);
    }

    card
}

fn render_stage_tile(stage: &StageState, mono: &SharedString, p: &Palette) -> impl IntoElement {
    let active = stage.status == StageStatus::Active;
    let skipped = stage.status == StageStatus::Skipped;
    let mark = match stage.status {
        StageStatus::Done => StatusMark::Filled,
        StageStatus::Active => StatusMark::Active,
        StageStatus::Pending | StageStatus::Skipped => StatusMark::Open,
        StageStatus::Failed => StatusMark::Failed,
    };

    let content = div()
        .w_full()
        .min_w_0()
        .px(px(10.0))
        .py(if active { px(4.0) } else { px(7.0) })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(status_mark(mark, p))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if matches!(stage.status, StageStatus::Pending | StageStatus::Skipped) {
                            p.ink_2
                        } else {
                            p.ink
                        })
                        .child(stage.short_label.clone()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .font_family(mono.clone())
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if stage.status == StageStatus::Failed {
                    p.danger_ink
                } else if active {
                    p.accent
                } else {
                    p.ink_2
                })
                .child(stage.compact_metric()),
        );

    let mut tile = div()
        .flex_1()
        .min_w_0()
        .min_h(px(32.0))
        .rounded(px(8.0))
        .bg(if active { p.paper_2 } else { p.paper })
        .border_1()
        .border_color(if active { p.rule_strong } else { p.rule })
        .flex()
        .flex_col()
        .justify_center()
        .child(content);

    if skipped {
        tile = tile.opacity(0.62);
    }

    if active {
        tile = tile.child(
            div().w_full().px(px(10.0)).pb(px(4.0)).child(
                div()
                    .w_full()
                    .h(px(2.0))
                    .rounded_full()
                    .bg(p.track)
                    .child(div().h_full().rounded_full().w(relative(stage.fraction())).bg(p.accent)),
            ),
        );
    }

    tile
}

fn render_done_plate(
    ejected: bool,
    preserved_note: &str,
    next_steps: &[String],
    log_path: Option<&str>,
    mono: &SharedString,
    p: &Palette,
) -> impl IntoElement {
    let steps = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .children(next_steps.iter().enumerate().map(|(idx, step)| {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(step_balloon(idx + 1, BalloonState::Current, p))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(p.ink)
                        .child(step.clone()),
                )
        }));

    let mut body = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(status_mark(StatusMark::Filled, p))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(p.body)
                        .child(if ejected {
                            format!("{preserved_note} Safe to eject.")
                        } else {
                            preserved_note.to_owned()
                        }),
                ),
        )
        .child(div().w_full().h(px(1.0)).bg(p.rule))
        .child(steps);

    if let Some(path) = log_path {
        body = body.child(render_log_path_box(path, mono, p));
    }

    complete_plate("Installation Complete", body.into_any_element(), p)
}

fn render_failed_plate(
    title: &str,
    message: &str,
    failed_stage: &str,
    card_state: &str,
    log_path: Option<&str>,
    mono: &SharedString,
    p: &Palette,
) -> impl IntoElement {
    let mut body = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .whitespace_normal()
                .text_xs()
                .text_color(p.body)
                .child(message.to_owned()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(div().text_xs().text_color(p.ink_2).child("Failed stage:"))
                .child(
                    div()
                        .text_xs()
                        .font_family(mono.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink)
                        .child(failed_stage.to_owned()),
                ),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .p(px(9.0))
                .bg(p.paper_2)
                .border_1()
                .border_color(p.rule)
                .rounded(px(8.0))
                .text_xs()
                .text_color(p.body)
                .child(format!("Card state: {card_state}")),
        );

    if let Some(path) = log_path {
        body = body.child(render_log_path_box(path, mono, p));
    }

    warning_plate(title.to_owned(), body.into_any_element(), p)
}

fn render_log_path_box(path: &str, mono: &SharedString, p: &Palette) -> impl IntoElement {
    div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .px(px(10.0))
        .py(px(7.0))
        .bg(p.track)
        .border_1()
        .border_color(p.rule)
        .rounded(px(8.0))
        .font_family(mono.clone())
        .text_xs()
        .text_color(p.ink_2)
        .child(format!("Log file: {path}"))
}
