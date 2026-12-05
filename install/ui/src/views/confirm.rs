// SPDX-License-Identifier: GPL-3.0-or-later
use gpui::{Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, px};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{Input, InputState};
use switch_session::{SessionSnapshot, format_bytes, format_gib};

use crate::theme::{Palette, StatusMark, section_header, status_mark, warning_plate};

use super::InstallerApp;
use super::setup::render_host_space_warning;

pub(crate) fn render_confirm(
    state: &SessionSnapshot,
    confirm_input: &Entity<InputState>,
    p: &Palette,
    cx: &mut Context<InstallerApp>,
) -> impl IntoElement {
    let mono = cx.theme().mono_font_family.clone();
    let Some(card) = state.selected_card() else {
        return div().child("No card selected.");
    };

    let build_text = if state.mode.needs_build() {
        state
            .selected_build()
            .map(|b| format!("{} ({} · {})", b.label, b.id, b.product))
            .unwrap_or_else(|| "None".to_owned())
    } else {
        "None (partition only)".to_owned()
    };

    let size_text = if state.resume_journal {
        match card.pending_journal.as_ref().and_then(|j| j.ios_bytes) {
            Some(bytes) => format!("Resume existing {} journal", format_gib(bytes)),
            None => "Resume existing journal".to_owned(),
        }
    } else if state.mode.needs_size() {
        format_gib(state.ios_size_bytes)
    } else {
        card.slot.label()
    };

    let plan_hash = state.plan.as_ref().map(|plan| plan.plan_hash.as_str());
    let mut summary_rows = div()
        .w_full()
        .bg(p.paper_2)
        .border_1()
        .border_color(p.rule)
        .rounded(px(10.0))
        .px(px(14.0))
        .flex()
        .flex_col()
        .child(spec_row(
            "Console",
            "Switch OLED (HEG-001) · Hardmodded",
            false,
            &mono,
            p,
        ))
        .child(spec_row("Operation", state.mode.label(), false, &mono, p))
        .child(spec_row("iPadOS Build", &build_text, false, &mono, p))
        .child(spec_row(
            "Target microSD",
            &format!(
                "{} ({} · {})",
                card.name,
                card.device_path,
                format_bytes(card.capacity_bytes)
            ),
            false,
            &mono,
            p,
        ))
        .child(spec_row(
            "Partition Allocation",
            &size_text,
            plan_hash.is_none(),
            &mono,
            p,
        ));

    if let Some(hash) = plan_hash {
        summary_rows = summary_rows.child(spec_row("Plan hash", hash, true, &mono, p));
    }

    let preserved = state.plan.as_ref().map_or(&[][..], |plan| plan.preserved.as_slice());
    let overwritten = state.plan.as_ref().map_or(&[][..], |plan| plan.overwritten.as_slice());

    let columns = div()
        .w_full()
        .min_w_0()
        .flex()
        .gap(px(12.0))
        .child(checklist_plate("Preserved", StatusMark::Filled, preserved, p))
        .child(checklist_plate(
            "Modified or overwritten",
            StatusMark::Active,
            overwritten,
            p,
        ));

    let mut warn_body = div().w_full().min_w_0().flex().flex_col().gap(px(10.0)).child(
        div()
            .whitespace_normal()
            .text_xs()
            .text_color(p.body)
            .line_height(px(17.0))
            .child(
                "Starting writes directly to raw sectors on the selected microSD card. \
                     Existing Horizon OS files, saves, and emuMMC partitions are preserved.",
            ),
    );

    if cfg!(target_os = "windows") && !switch_disk::is_elevated() && !card.is_image_file {
        warn_body = warn_body.child(
            div()
                .whitespace_normal()
                .text_xs()
                .text_color(p.ink_2)
                .line_height(px(17.0))
                .child(
                    "Starting the install will prompt Windows User Account Control (UAC) for raw microSD write access.",
                ),
        );
    }

    warn_body = warn_body.child(
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().text_xs().text_color(p.ink).child("Type"))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .bg(p.track)
                            .border_1()
                            .border_color(p.rule_strong)
                            .rounded(px(6.0))
                            .font_family(mono.clone())
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent)
                            .child(card.id.clone()),
                    )
                    .child(div().text_xs().text_color(p.ink).child("to unlock:")),
            )
            .child(div().w(px(240.0)).child(Input::new(confirm_input).cleanable(true))),
    );

    let mut root = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(section_header("Installation plan", None, p))
                .child(summary_rows),
        )
        .child(columns);

    if let Some(shortfall) = state.host_space_shortfall() {
        root = root.child(render_host_space_warning(state, shortfall, &mono, p, cx));
    }

    root.child(warning_plate("Confirm Target Device", warn_body.into_any_element(), p))
}

fn spec_row(key: &str, val: &str, last: bool, mono: &SharedString, p: &Palette) -> impl IntoElement {
    let mut row = div()
        .w_full()
        .min_w_0()
        .py(px(7.0))
        .flex()
        .items_baseline()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(p.ink_2)
                .child(key.to_owned()),
        )
        .child(
            div()
                .min_w_0()
                .whitespace_normal()
                .text_right()
                .text_xs()
                .font_family(mono.clone())
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(val.to_owned()),
        );
    if !last {
        row = row.border_b_1().border_color(p.rule);
    }
    row
}

fn checklist_plate(title: &str, mark: StatusMark, items: &[String], p: &Palette) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .p(px(12.0))
        .bg(p.paper_2)
        .border_1()
        .border_color(p.rule)
        .rounded(px(10.0))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(title.to_owned()),
        )
        .children(items.iter().map(|item| {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_start()
                .gap(px(8.0))
                .child(div().flex_shrink_0().pt(px(3.0)).child(status_mark(mark, p)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(p.body)
                        .line_height(px(16.0))
                        .child(item.clone()),
                )
        }))
}
