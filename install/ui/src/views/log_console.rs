// SPDX-License-Identifier: GPL-3.0-or-later
use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::component::button::Button;
use gpui_kit::component::scroll::ScrollableElement;
use switch_session::{ActiveRunState, LogEntry, LogLevel, RunOutcome};

use crate::theme::{Palette, StatusMark, status_mark};

use super::InstallerApp;

pub(crate) fn render_console(
    run: &ActiveRunState,
    log_scroll: &ScrollHandle,
    log_copied: bool,
    mono: &SharedString,
    p: &Palette,
    cx: &mut Context<InstallerApp>,
) -> impl IntoElement {
    let console_mark = match run.outcome {
        RunOutcome::Running => StatusMark::Active,
        RunOutcome::Done { .. } => StatusMark::Filled,
        RunOutcome::Failed { .. } => StatusMark::Failed,
        RunOutcome::Cancelled { .. } => StatusMark::Open,
    };

    let header = div()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .rounded_t(px(9.0))
        .px(px(14.0))
        .py(px(8.0))
        .bg(p.paper_2)
        .border_b_1()
        .border_color(p.rule)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(status_mark(console_mark, p))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink_2)
                        .child("CONSOLE OUTPUT"),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(p.ink_2)
                        .child(format!("· {}", run.device_path)),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(p.ink_2)
                        .child(format!("{} lines", run.logs.len())),
                )
                .child(
                    Button::new("copy-log-btn")
                        .outline()
                        .compact()
                        .label(if log_copied { "Copied" } else { "Copy log" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.copy_logs(cx);
                        })),
                ),
        );

    let rows = run.logs.iter().map(|entry| render_log_entry(entry, mono, p));

    div()
        .w_full()
        .flex_1()
        .min_h(px(160.0))
        .min_w_0()
        .bg(p.track)
        .border_1()
        .border_color(p.rule)
        .rounded(px(10.0))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(header)
        .child(
            div()
                .relative()
                .w_full()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(
                    div()
                        .id("install-console-log")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(log_scroll)
                        .px(px(14.0))
                        .py(px(10.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(rows),
                )
                .vertical_scrollbar(log_scroll),
        )
}

fn render_log_entry(entry: &LogEntry, mono: &SharedString, p: &Palette) -> impl IntoElement {
    let line = entry.message.as_str();
    let base = div()
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .gap(px(8.0))
        .font_family(mono.clone())
        .text_xs()
        .line_height(px(17.0));

    if let Some(cmd) = line.strip_prefix("$ ") {
        return base
            .child(
                div()
                    .flex_shrink_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.accent)
                    .child("$"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink)
                    .child(cmd.to_owned()),
            );
    }

    let (prefix, rest, prefix_color, body_color) = if let Some(msg) = line.strip_prefix("[ok] ") {
        ("[ok]", msg, p.iris_ink, p.body)
    } else if let Some(msg) = line.strip_prefix("[err] ") {
        ("[err]", msg, p.danger_ink, p.ink)
    } else if let Some(msg) = line.strip_prefix("[info] ") {
        ("[info]", msg, p.ink_2, p.body)
    } else {
        let mut text = div().flex_1().min_w_0().whitespace_normal().child(line.to_owned());
        text = match entry.level {
            LogLevel::Error => text.text_color(p.danger_ink),
            LogLevel::Warn => text.text_color(p.accent),
            LogLevel::Milestone => text.font_weight(FontWeight::SEMIBOLD).text_color(p.ink),
            LogLevel::Info => text.text_color(p.body),
        };
        return base.child(text);
    };

    let body_text = div()
        .flex_1()
        .min_w_0()
        .whitespace_normal()
        .text_color(match entry.level {
            LogLevel::Error => p.danger_ink,
            LogLevel::Warn => p.accent,
            LogLevel::Milestone => p.ink,
            LogLevel::Info => body_color,
        })
        .font_weight(if entry.level == LogLevel::Milestone {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .child(rest.to_owned());

    base.child(
        div()
            .flex_shrink_0()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(prefix_color)
            .child(prefix),
    )
    .child(body_text)
}
