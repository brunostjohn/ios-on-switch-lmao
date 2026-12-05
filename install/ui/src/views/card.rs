// SPDX-License-Identifier: GPL-3.0-or-later
use gpui::{
    Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::button::{Button, ButtonVariants};
use switch_session::{CardOption, GateRejection, SessionSnapshot, format_bytes};

use crate::theme::{Palette, StatusMark, pill_badge, segmented_bar, status_mark, warning_plate};

use super::InstallerApp;

pub(crate) fn render_card_picker(
    state: &SessionSnapshot,
    p: &Palette,
    cx: &mut Context<InstallerApp>,
) -> impl IntoElement {
    let mono = cx.theme().mono_font_family.clone();

    if let Some(GateRejection::HekateNotFound {
        card_name, device_path, ..
    }) = &state.rejection
    {
        let body = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .whitespace_normal()
                    .text_sm()
                    .text_color(p.body)
                    .line_height(px(20.0))
                    .child(format!(
                        "hekate was not found on {} ({}). You need hekate already installed on your \
                         microSD card before installing iPadOS. Cards without hekate are not supported.",
                        card_name, device_path
                    )),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .p(px(10.0))
                    .bg(p.track)
                    .border_1()
                    .border_color(p.rule)
                    .rounded(px(8.0))
                    .font_family(mono)
                    .text_xs()
                    .text_color(p.ink_2)
                    .child("Expected on FAT32 root: bootloader/hekate_ipl.ini and bootloader/payloads/"),
            )
            .child(
                div().pt(px(2.0)).flex().items_center().gap(px(8.0)).child(
                    Button::new("hekate-reject-back")
                        .outline()
                        .label("Choose a different card")
                        .on_click(cx.listener(|this, _, window, cx| this.dismiss_rejection(window, cx))),
                ),
            )
            .into_any_element();

        return div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(warning_plate("hekate not found", body, p));
    }

    let mut root = div().w_full().flex().flex_col().gap(px(14.0));

    if let Some((card_id, device_path, journal)) = state.cards.iter().find_map(|c| {
        c.pending_journal
            .as_ref()
            .map(|j| (c.id.clone(), c.device_path.clone(), j.clone()))
    }) {
        let body = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(p.body)
                            .child(format!("{} ({}% complete)", journal.stage, journal.progress_pct)),
                    )
                    .child(
                        div()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(p.ink_2)
                            .child(journal.detail),
                    ),
            )
            .child(
                div().flex_shrink_0().child(
                    Button::new("resume-journal-btn")
                        .primary()
                        .label("Resume Journal")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.choose_resume_journal(&card_id, window, cx);
                        })),
                ),
            )
            .into_any_element();

        root = root.child(warning_plate(
            format!("Interrupted partitioning journal detected on {device_path}"),
            body,
            p,
        ));
    }

    if state.cards.is_empty() {
        let empty = div()
            .w_full()
            .py(px(32.0))
            .px(px(20.0))
            .bg(p.paper_2)
            .border_1()
            .border_color(p.rule)
            .rounded(px(10.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(status_mark(StatusMark::Open, p))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.ink)
                            .child("No Nintendo Switch microSD card detected"),
                    ),
            )
            .child(
                div()
                    .whitespace_normal()
                    .text_center()
                    .text_xs()
                    .text_color(p.ink_2)
                    .child("Insert a microSD card formatted by hekate. It will appear here automatically."),
            );
        return root.child(empty);
    }

    let list = div().w_full().flex().flex_col().gap(px(7.0)).children(
        state
            .cards
            .iter()
            .enumerate()
            .map(|(idx, card)| render_card_row(idx, card, state, &mono, p, cx)),
    );

    root.child(list)
}

fn render_card_row(
    idx: usize,
    card: &CardOption,
    state: &SessionSnapshot,
    mono: &SharedString,
    p: &Palette,
    cx: &mut Context<InstallerApp>,
) -> Stateful<Div> {
    let pickable = card.selectable_for_picker();
    let usable = pickable.is_ok();
    let selected = state.selected_card_id.as_deref() == Some(card.id.as_str()) && usable;
    let card_id = card.id.clone();

    let mut plate = div()
        .id(("sd-card-row", idx))
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .bg(if selected { p.selected } else { p.paper_2 })
        .border_1()
        .border_color(if selected { p.rule_strong } else { p.rule })
        .rounded(px(10.0))
        .flex()
        .flex_col()
        .gap(px(7.0));

    if usable {
        plate = plate.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
            this.select_card(&card_id, window, cx);
        }));
        if !selected {
            plate = plate.hover(|s| s.border_color(p.iris));
        }
    } else {
        plate = plate.opacity(0.68);
    }

    let badge_text = if card.has_hekate || card.is_image_file {
        card.slot.label()
    } else {
        "FAT32".to_owned()
    };

    let top = div()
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
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if usable { p.ink } else { p.ink_2 })
                        .child(card.name.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(p.ink_2)
                        .child(card.device_path.clone()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(pill_badge(
                    badge_text,
                    if selected { p.iris_soft } else { p.track },
                    if selected { p.iris_ink } else { p.ink_2 },
                ))
                .child(
                    div()
                        .text_xs()
                        .font_family(mono.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink)
                        .child(format_bytes(card.capacity_bytes)),
                ),
        );

    let sub = div()
        .whitespace_normal()
        .text_xs()
        .text_color(if selected { p.body } else { p.ink_2 })
        .child(format!("{} · {}", card.scheme, card.layout_summary));

    let mut out = plate.child(top).child(sub);

    if let Some(constraints) = &card.size_constraints {
        let total = constraints.total_card_bytes.max(1) as f32;
        let used_w = (constraints.fat_used_bytes as f32 / total).clamp(0.02, 1.0);
        let free_bytes = constraints.fat_total_bytes.saturating_sub(constraints.fat_used_bytes);
        let free_w = (free_bytes as f32 / total).clamp(0.0, 1.0);
        let other_w = (constraints.other_partitions_bytes as f32 / total).clamp(0.0, 1.0);

        out = out.child(segmented_bar(
            7.0,
            3.5,
            &[
                (used_w, p.segment_fat_used),
                (free_w, p.segment_fat_free),
                (other_w, p.segment_other),
            ],
            p,
        ));
    }

    if let Err(reason) = pickable {
        out = out.child(
            div()
                .whitespace_normal()
                .text_xs()
                .text_color(p.danger_ink)
                .child(reason),
        );
    }

    out
}
