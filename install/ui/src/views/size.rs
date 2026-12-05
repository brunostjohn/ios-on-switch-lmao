// SPDX-License-Identifier: GPL-3.0-or-later
use gpui::{Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, px};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::{ActiveTheme, Disableable};
use switch_session::{COARSE_STEP_BYTES, FINE_STEP_BYTES, GIB, SessionSnapshot, format_bytes, format_gib};

use crate::theme::{Palette, section_header, segmented_bar};

use super::InstallerApp;

const PRESET_GIBS: [u64; 4] = [32, 64, 128, 256];

pub(crate) fn render_size_config(
    state: &SessionSnapshot,
    slider: &Entity<SliderState>,
    p: &Palette,
    cx: &mut Context<InstallerApp>,
) -> impl IntoElement {
    let mono = cx.theme().mono_font_family.clone();
    let Some(card) = state.selected_card() else {
        return div().child("Select a card first.");
    };
    let Some(constraints) = card.size_constraints.as_ref() else {
        return div().child("Selected card cannot be partitioned.");
    };

    let seg = constraints.segments(state.ios_size_bytes);
    let total = seg.total_bytes as f32;
    let frac = |bytes: u64| -> f32 { (bytes as f32 / total).clamp(0.0, 1.0) };

    let bar = segmented_bar(
        26.0,
        9.0,
        &[
            (frac(seg.fat_kept_bytes), p.segment_fat_used),
            (frac(seg.fat_relocated_bytes), p.segment_fat_relocate),
            (frac(seg.fat_free_bytes), p.segment_fat_free),
            (frac(seg.ios_new_bytes), p.accent),
            (frac(seg.other_bytes), p.segment_other),
        ],
        p,
    );

    let legend = div()
        .w_full()
        .flex()
        .flex_wrap()
        .gap(px(14.0))
        .child(legend_swatch(
            "FAT32 kept",
            format_bytes(seg.fat_kept_bytes),
            p.segment_fat_used,
            false,
            &mono,
            p,
        ))
        .child(legend_swatch(
            "Relocated tail",
            format_bytes(seg.fat_relocated_bytes),
            p.segment_fat_relocate,
            false,
            &mono,
            p,
        ))
        .child(legend_swatch(
            "FAT32 free",
            format_bytes(seg.fat_free_bytes),
            p.segment_fat_free,
            false,
            &mono,
            p,
        ))
        .child(legend_swatch(
            "New iOS APFS",
            format_gib(seg.ios_new_bytes),
            p.accent,
            true,
            &mono,
            p,
        ))
        .child(legend_swatch(
            "emuMMC / other",
            format_bytes(seg.other_bytes),
            p.segment_other,
            false,
            &mono,
            p,
        ));

    let metrics = div()
        .w_full()
        .flex()
        .gap(px(10.0))
        .child(metric_plate(
            "New iOS container",
            format_gib(seg.ios_new_bytes),
            "16 MiB AU aligned",
            true,
            &mono,
            p,
        ))
        .child(metric_plate(
            "Horizon FAT32 after resizing",
            format_bytes(seg.remaining_fat_bytes()),
            &format!("{} free remaining", format_bytes(seg.fat_free_bytes)),
            false,
            &mono,
            p,
        ))
        .child(metric_plate(
            "Data to relocate",
            format_bytes(seg.fat_relocated_bytes),
            "Journaled before shrink",
            false,
            &mono,
            p,
        ));

    let presets = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .children(PRESET_GIBS.iter().map(|&gib| {
            let bytes = gib * GIB;
            let in_range = bytes >= constraints.min_bytes && bytes <= constraints.max_bytes;
            let active = state.ios_size_bytes == bytes;
            let mut btn = Button::new(("preset-gib", gib as usize))
                .compact()
                .label(format!("{gib} GiB"))
                .disabled(!in_range)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_ios_size(bytes, window, cx);
                }));
            btn = if active { btn.primary() } else { btn.outline() };
            btn
        }));

    let steppers = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            Button::new("step-minus-1g")
                .outline()
                .compact()
                .label("-1 GiB")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.adjust_ios_size(-(COARSE_STEP_BYTES as i64), window, cx);
                })),
        )
        .child(
            Button::new("step-minus-16m")
                .outline()
                .compact()
                .label("-16 MiB")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.adjust_ios_size(-(FINE_STEP_BYTES as i64), window, cx);
                })),
        )
        .child(
            Button::new("step-plus-16m")
                .outline()
                .compact()
                .label("+16 MiB")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.adjust_ios_size(FINE_STEP_BYTES as i64, window, cx);
                })),
        )
        .child(
            Button::new("step-plus-1g")
                .outline()
                .compact()
                .label("+1 GiB")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.adjust_ios_size(COARSE_STEP_BYTES as i64, window, cx);
                })),
        );

    let slider_panel = div()
        .w_full()
        .p(px(16.0))
        .bg(p.paper_2)
        .border_1()
        .border_color(p.rule)
        .rounded(px(10.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink)
                        .child("Allocation"),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(p.ink_2)
                        .child(format!(
                            "min {} · max {}",
                            format_gib(constraints.min_bytes),
                            format_gib(constraints.max_bytes)
                        )),
                ),
        )
        .child(Slider::new(slider))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(presets)
                .child(steppers),
        );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(section_header(
                    "Card layout",
                    Some(format!("{} · {}", card.name, card.device_path).into()),
                    p,
                ))
                .child(bar)
                .child(legend),
        )
        .child(metrics)
        .child(slider_panel)
}

fn legend_swatch(
    label: &str,
    value: String,
    color: gpui::Hsla,
    emphasize: bool,
    mono: &SharedString,
    p: &Palette,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .w(px(9.0))
                .h(px(9.0))
                .rounded_full()
                .bg(color)
                .border_1()
                .border_color(if emphasize { p.accent } else { p.rule }),
        )
        .child(
            div()
                .text_xs()
                .font_weight(if emphasize {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if emphasize { p.ink } else { p.body })
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_xs()
                .font_family(mono.clone())
                .text_color(if emphasize { p.accent } else { p.ink_2 })
                .child(value),
        )
}

fn metric_plate(
    label: &str,
    value: String,
    note: &str,
    highlight: bool,
    mono: &SharedString,
    p: &Palette,
) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .bg(if highlight { p.selected } else { p.paper_2 })
        .border_1()
        .border_color(if highlight { p.rule_strong } else { p.rule })
        .rounded(px(10.0))
        .px(px(13.0))
        .py(px(12.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .whitespace_normal()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if highlight { p.body } else { p.ink_2 })
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_lg()
                .font_family(mono.clone())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if highlight { p.accent } else { p.ink })
                .child(value),
        )
        .child(
            div()
                .whitespace_normal()
                .text_xs()
                .text_color(p.ink_2)
                .child(note.to_owned()),
        )
}
