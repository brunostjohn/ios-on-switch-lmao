// SPDX-License-Identifier: GPL-3.0-or-later
use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::button::Button;
use switch_session::{GateRejection, HardmodStatus, SessionSnapshot, SwitchModel};

use crate::theme::{Palette, StatusMark, pill_badge, status_mark, warning_plate};

use super::InstallerApp;

pub(crate) fn render_model_step(
    state: &SessionSnapshot,
    p: &Palette,
    cx: &mut Context<InstallerApp>,
) -> impl IntoElement {
    let mono = cx.theme().mono_font_family.clone();

    if let Some(GateRejection::UnsupportedModel { model }) = state.rejection {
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
                        "You selected {} ({}). This port runs on the Nintendo Switch OLED (HEG-001) only. \
                         Switch V1, Switch V2, and Switch Lite are not supported and none are planned.",
                        model.label(),
                        model.code()
                    )),
            )
            .child(
                div().pt(px(2.0)).flex().items_center().gap(px(8.0)).child(
                    Button::new("model-reject-back")
                        .outline()
                        .label("Choose a different model")
                        .on_click(cx.listener(|this, _, window, cx| this.dismiss_rejection(window, cx))),
                ),
            )
            .into_any_element();

        return div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(warning_plate("Sorry, not supported", body, p));
    }

    let rows = SwitchModel::ALL.chunks(2).enumerate().map(|(row_idx, pair)| {
        div()
            .w_full()
            .flex()
            .gap(px(10.0))
            .children(pair.iter().enumerate().map(|(col_idx, &model)| {
                let idx = row_idx * 2 + col_idx;
                let selected = state.selected_model == Some(model);
                let mut card = div()
                    .id(("switch-model-card", idx))
                    .flex_1()
                    .min_w_0()
                    .px(px(14.0))
                    .py(px(14.0))
                    .rounded(px(10.0))
                    .bg(if selected { p.selected } else { p.paper_2 })
                    .border_1()
                    .border_color(if selected { p.rule_strong } else { p.rule })
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, window, cx| this.select_model(model, window, cx)));

                if !selected {
                    card = card.hover(|s| s.border_color(p.iris));
                }

                card.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(status_mark(
                                    if selected { StatusMark::Active } else { StatusMark::Open },
                                    p,
                                ))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.ink)
                                        .child(model.label()),
                                ),
                        )
                        .child(div().font_family(mono.clone()).child(pill_badge(
                            model.code(),
                            if selected { p.iris_soft } else { p.track },
                            if selected { p.iris_ink } else { p.ink_2 },
                        ))),
                )
                .child(
                    div()
                        .pl(px(18.0))
                        .text_xs()
                        .whitespace_normal()
                        .line_height(px(17.0))
                        .text_color(if selected { p.body } else { p.ink_2 })
                        .child(model.summary()),
                )
            }))
    });

    div().w_full().flex().flex_col().gap(px(10.0)).children(rows)
}

pub(crate) fn render_hardmod_step(
    state: &SessionSnapshot,
    p: &Palette,
    cx: &mut Context<InstallerApp>,
) -> impl IntoElement {
    if state.rejection == Some(GateRejection::NotHardmodded) {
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
                    .child(
                        "An unmodified Switch OLED cannot boot hekate or iPadOS. A hardware modchip is required, \
                         and there is no software-only method for this model.",
                    ),
            )
            .child(
                div().pt(px(2.0)).child(
                    Button::new("hardmod-reject-back")
                        .outline()
                        .label("Go back")
                        .on_click(cx.listener(|this, _, window, cx| this.dismiss_rejection(window, cx))),
                ),
            )
            .into_any_element();

        return div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(warning_plate("Sorry, not supported", body, p));
    }

    let choices = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(HardmodStatus::ALL.iter().enumerate().map(|(idx, &status)| {
            let selected = state.hardmod == Some(status);
            let mut card = div()
                .id(("hardmod-choice", idx))
                .w_full()
                .min_w_0()
                .px(px(14.0))
                .py(px(13.0))
                .rounded(px(10.0))
                .bg(if selected { p.selected } else { p.paper_2 })
                .border_1()
                .border_color(if selected { p.rule_strong } else { p.rule })
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .on_click(cx.listener(move |this, _, window, cx| this.select_hardmod(status, window, cx)));

            if !selected {
                card = card.hover(|s| s.border_color(p.iris));
            }

            let left = div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_start()
                .gap(px(10.0))
                .child(div().flex_shrink_0().pt(px(4.0)).child(status_mark(
                    if selected { StatusMark::Active } else { StatusMark::Open },
                    p,
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.ink)
                                .child(status.label()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .whitespace_normal()
                                .line_height(px(17.0))
                                .text_color(if selected { p.body } else { p.ink_2 })
                                .child(status.summary()),
                        ),
                );

            card.child(left)
        }));

    choices
}
