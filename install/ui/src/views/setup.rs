// SPDX-License-Identifier: GPL-3.0-or-later
use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, px,
};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::button::Button;
use switch_session::{HostSpaceShortfall, Mode, SessionSnapshot, format_bytes, format_gib};

use crate::theme::{Palette, section_header, warning_plate};

use super::InstallerApp;

pub(crate) fn render_setup(state: &SessionSnapshot, p: &Palette, cx: &mut Context<InstallerApp>) -> impl IntoElement {
    let mono = cx.theme().mono_font_family.clone();
    let card_note = state
        .selected_card()
        .map(|c| format!("{} · {}", c.name, c.device_path).into());

    let modes = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .children(Mode::ALL.iter().enumerate().map(|(idx, &mode)| {
            let usability = state.selected_card().map_or(Ok(()), |c| c.usable_for_mode(mode));
            let available = usability.is_ok();
            let selected = state.mode == mode && available;

            let mut card = div()
                .id(("mode-card", idx))
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(9.0))
                .rounded(px(10.0))
                .bg(if selected { p.selected } else { p.paper_2 })
                .border_1()
                .border_color(if selected { p.rule_strong } else { p.rule });

            if available {
                card = card
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.select_mode(mode, window, cx)));
                if !selected {
                    card = card.hover(|s| s.border_color(p.iris));
                }
            } else {
                card = card.opacity(0.62);
            }

            let detail = match usability {
                Ok(()) => mode.summary().to_owned(),
                Err(reason) => reason,
            };

            card = card.child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if available { p.ink } else { p.ink_2 })
                            .child(mode.label()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .whitespace_normal()
                            .text_color(if selected { p.body } else { p.ink_2 })
                            .child(detail),
                    ),
            );

            if !available {
                card = card.child(
                    div()
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_full()
                        .border_1()
                        .border_color(p.rule)
                        .text_color(p.ink_2)
                        .text_xs()
                        .child("Unavailable"),
                );
            }
            card
        }));

    let mut content = div().w_full().flex().flex_col().gap(px(16.0)).child(
        div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(section_header("Operation", card_note, p))
            .child(modes),
    );

    if state.mode.needs_build() {
        let builds_block = if state.builds.is_empty() {
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .p(px(14.0))
                .bg(p.paper_2)
                .border_1()
                .border_color(p.rule)
                .rounded(px(10.0))
                .text_xs()
                .text_color(p.ink_2)
                .child("No iPadOS releases loaded. Check your catalog configuration or switch to Partition microSD.")
                .into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(state.builds.iter().enumerate().map(|(idx, build)| {
                    let supported = build.is_supported();
                    let selected = state.selected_build_id.as_deref() == Some(build.id.as_str()) && supported;
                    let build_id = build.id.clone();

                    let mut row = div()
                        .id(("build-row", idx))
                        .w_full()
                        .px(px(14.0))
                        .py(px(9.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(if selected { p.rule_strong } else { p.rule })
                        .bg(if selected { p.selected } else { p.paper_2 })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0));

                    if supported {
                        row = row.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                            this.select_build(build_id.clone(), window, cx);
                        }));
                        if !selected {
                            row = row.hover(|s| s.border_color(p.iris));
                        }
                    } else {
                        row = row.opacity(0.68);
                    }

                    let left = div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_baseline()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if supported { p.ink } else { p.ink_2 })
                                        .child(build.label.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(p.ink_2)
                                        .child(format!("{} · {}", build.id, build.product)),
                                ),
                        )
                        .child(
                            div().whitespace_normal().text_xs().text_color(p.ink_2).child(
                                build
                                    .unsupported_reason
                                    .clone()
                                    .unwrap_or_else(|| build.download_summary.clone()),
                            ),
                        );

                    let right_badge = if !supported {
                        div()
                            .flex_shrink_0()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded_full()
                            .border_1()
                            .border_color(p.rule)
                            .text_color(p.ink_2)
                            .text_xs()
                            .child("Incompatible")
                    } else {
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .font_family(mono.clone())
                            .text_color(if selected { p.body } else { p.ink_2 })
                            .child(build.release_tag.clone())
                    };

                    row.child(left).child(right_badge)
                }))
                .into_any_element()
        };

        content = content.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(section_header("iPadOS release", None, p))
                .child(builds_block),
        );
    } else {
        content = content.child(
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .p(px(14.0))
                .bg(p.paper_2)
                .border_1()
                .border_color(p.rule)
                .rounded(px(10.0))
                .text_xs()
                .text_color(p.body)
                .child(
                    "Partition-only mode creates a 16 MiB-aligned iOS-setup partition without downloading an IPSW. \
                     Run Install iPadOS afterwards to populate it.",
                ),
        );
    }

    if let Some(shortfall) = state.host_space_shortfall() {
        content = content.child(render_host_space_warning(state, shortfall, &mono, p, cx));
    }

    content
}

pub(crate) fn render_host_space_warning(
    state: &SessionSnapshot,
    shortfall: HostSpaceShortfall,
    mono: &SharedString,
    p: &Palette,
    cx: &mut Context<InstallerApp>,
) -> impl IntoElement {
    let build_label = state.selected_build().map_or("this release", |b| b.label.as_str());
    let detail = format!(
        "Preparing {build_label} needs about {} of temporary disk space on this computer for IPSW decoding, \
         binary pretranslation, and GPU shaders. Only {} is available ({} more needed).",
        format_gib(shortfall.required_bytes),
        format_bytes(shortfall.available_bytes),
        format_bytes(shortfall.deficit_bytes()),
    );

    let mut body = div().w_full().min_w_0().flex().flex_col().gap(px(10.0)).child(
        div()
            .whitespace_normal()
            .text_xs()
            .text_color(p.body)
            .line_height(px(17.0))
            .child(detail),
    );

    if !state.host_space.cache_path.is_empty() {
        body = body.child(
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
                .child(format!("Cache folder: {}", state.host_space.cache_path)),
        );
    }

    body = body.child(
        div().pt(px(2.0)).flex().items_center().gap(px(8.0)).child(
            Button::new("recheck-host-space-btn")
                .outline()
                .compact()
                .label("Check again")
                .on_click(cx.listener(|this, _, _, _| this.refresh_host_space())),
        ),
    );

    warning_plate("Not enough space on this computer", body.into_any_element(), p)
}
