// SPDX-License-Identifier: GPL-3.0-or-later
use gpui::{AnyElement, App, Div, FontWeight, Hsla, ParentElement, SharedString, Styled, div, px, relative, rgb};
use gpui_kit::component::theme::{Theme, ThemeMode};

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub paper: Hsla,
    pub paper_2: Hsla,
    pub track: Hsla,
    pub titlebar: Hsla,
    pub sidebar: Hsla,
    pub selected: Hsla,
    pub rule: Hsla,
    pub rule_strong: Hsla,
    pub ink: Hsla,
    pub body: Hsla,
    pub ink_2: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_pressed: Hsla,
    pub on_accent: Hsla,
    pub iris: Hsla,
    pub iris_soft: Hsla,
    pub iris_ink: Hsla,
    pub rose_soft: Hsla,
    pub rose_ink: Hsla,
    pub segment_fat_used: Hsla,
    pub segment_fat_relocate: Hsla,
    pub segment_fat_free: Hsla,
    pub segment_other: Hsla,
    pub danger_ink: Hsla,
}

impl Palette {
    pub fn light() -> Self {
        Self {
            paper: rgb(0xF8F5FE).into(),
            paper_2: rgb(0xFFFFFF).into(),
            track: rgb(0xEAE4F6).into(),
            titlebar: rgb(0xF2EEFA).into(),
            sidebar: rgb(0xEFEAF9).into(),
            selected: rgb(0xEFE5FC).into(),
            rule: rgb(0xDDD4EE).into(),
            rule_strong: rgb(0x8D72E4).into(),
            ink: rgb(0x18112D).into(),
            body: rgb(0x322750).into(),
            ink_2: rgb(0x5B4E7C).into(),
            accent: rgb(0x6D4ED8).into(),
            accent_hover: rgb(0x5D3FC6).into(),
            accent_pressed: rgb(0x4F33B2).into(),
            on_accent: rgb(0xFFFFFF).into(),
            iris: rgb(0x7C5EDB).into(),
            iris_soft: rgb(0xEAE2FC).into(),
            iris_ink: rgb(0x4E31AE).into(),
            rose_soft: rgb(0xFDEAF7).into(),
            rose_ink: rgb(0x8B2D70).into(),
            segment_fat_used: rgb(0x7F6DC0).into(),
            segment_fat_relocate: rgb(0xC984C0).into(),
            segment_fat_free: rgb(0xEAE4F6).into(),
            segment_other: rgb(0xBEB4D8).into(),
            danger_ink: rgb(0xB42848).into(),
        }
    }

    pub fn dark() -> Self {
        Self {
            paper: rgb(0x141028).into(),
            paper_2: rgb(0x1D173A).into(),
            track: rgb(0x0C091A).into(),
            titlebar: rgb(0x0E0B1E).into(),
            sidebar: rgb(0x0F0C20).into(),
            selected: rgb(0x271E4D).into(),
            rule: rgb(0x2D2454).into(),
            rule_strong: rgb(0xA67BC8).into(),
            ink: rgb(0xF7F4FF).into(),
            body: rgb(0xDFD8F5).into(),
            ink_2: rgb(0xAA9ED0).into(),
            accent: rgb(0xF2A7DC).into(),
            accent_hover: rgb(0xFABCE7).into(),
            accent_pressed: rgb(0xE292CB).into(),
            on_accent: rgb(0x191033).into(),
            iris: rgb(0x9D84F6).into(),
            iris_soft: rgb(0x2A2052).into(),
            iris_ink: rgb(0xDCD0FF).into(),
            rose_soft: rgb(0x341E42).into(),
            rose_ink: rgb(0xFFD6F2).into(),
            segment_fat_used: rgb(0x5E4D99).into(),
            segment_fat_relocate: rgb(0xA66BB0).into(),
            segment_fat_free: rgb(0x1E183B).into(),
            segment_other: rgb(0x3E3369).into(),
            danger_ink: rgb(0xFF9BB3).into(),
        }
    }

    pub fn for_mode(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }
}

pub fn apply_installer_theme(dark: bool, cx: &mut App) {
    let mode = if dark { ThemeMode::Dark } else { ThemeMode::Light };
    Theme::change(mode, None, cx);
    let p = Palette::for_mode(dark);

    Theme::update(cx, |theme| {
        theme.radius = px(10.0);
        theme.radius_lg = px(12.0);
        theme.shadow = false;
        theme.font_size = px(14.0);
        theme.mono_font_size = px(12.5);

        let c = &mut theme.colors;
        c.background = p.paper;
        c.foreground = p.ink;
        c.border = p.rule;
        c.input = p.ink_2;
        c.ring = p.accent;
        c.caret = p.accent;
        c.selection = p.iris.alpha(0.32);

        c.muted = p.paper_2;
        c.muted_foreground = p.ink_2;
        c.secondary = p.paper_2;
        c.secondary_hover = p.selected;
        c.secondary_active = p.rule;
        c.secondary_foreground = p.ink;

        c.primary = p.accent;
        c.primary_hover = p.accent_hover;
        c.primary_active = p.accent_pressed;
        c.primary_foreground = p.on_accent;

        c.button_primary = p.accent;
        c.button_primary_hover = p.accent_hover;
        c.button_primary_active = p.accent_pressed;
        c.button_primary_foreground = p.on_accent;

        c.button = p.paper_2;
        c.button_hover = p.selected;
        c.button_active = p.rule;
        c.button_foreground = p.ink;

        c.accent = p.selected;
        c.accent_foreground = p.ink;

        c.slider_bar = p.accent;
        c.slider_thumb = p.ink;
        c.progress_bar = p.accent;

        c.title_bar = p.titlebar;
        c.title_bar_border = p.rule;
        c.sidebar = p.sidebar;
        c.sidebar_border = p.rule;
        c.sidebar_foreground = p.ink;
        c.scrollbar = p.paper;
        c.scrollbar_thumb = p.rule;
        c.scrollbar_thumb_hover = p.iris;
    });
}

pub fn pill_badge(label: impl Into<SharedString>, bg: Hsla, fg: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusMark {
    Filled,
    Open,
    Active,
    Failed,
}

pub fn status_mark(mark: StatusMark, p: &Palette) -> Div {
    let dot = div().size(px(10.0)).flex_shrink_0().rounded_full();
    match mark {
        StatusMark::Filled => dot.bg(p.iris),
        StatusMark::Open => dot.border_1().border_color(p.ink_2),
        StatusMark::Active => dot.border(px(3.0)).border_color(p.accent).bg(p.paper),
        StatusMark::Failed => dot.bg(p.danger_ink),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BalloonState {
    Done,
    Current,
    Upcoming,
}

pub fn step_balloon(number: usize, state: BalloonState, p: &Palette) -> Div {
    let base = div()
        .w(px(26.0))
        .h(px(26.0))
        .flex_shrink_0()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD);

    match state {
        BalloonState::Current => base.bg(p.accent).text_color(p.on_accent).child(format!("{number}")),
        BalloonState::Done => base.bg(p.iris).text_color(p.on_accent).child(format!("{number}")),
        BalloonState::Upcoming => base
            .bg(p.paper)
            .border_1()
            .border_color(p.rule)
            .text_color(p.ink_2)
            .child(format!("{number}")),
    }
}

pub fn section_header(title: impl Into<SharedString>, right_note: Option<SharedString>, p: &Palette) -> Div {
    let mut row = div()
        .w_full()
        .min_w_0()
        .pb(px(6.0))
        .flex()
        .items_baseline()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.ink_2)
                .child(title.into().to_uppercase()),
        );
    if let Some(note) = right_note {
        row = row.child(div().min_w_0().text_xs().text_right().text_color(p.ink_2).child(note));
    }
    row
}

pub fn warning_plate(title: impl Into<SharedString>, body: AnyElement, p: &Palette) -> Div {
    div()
        .w_full()
        .min_w_0()
        .px(px(16.0))
        .py(px(14.0))
        .bg(p.rose_soft)
        .border_1()
        .border_color(p.rule_strong)
        .rounded(px(11.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .whitespace_normal()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(title.into()),
        )
        .child(body)
}

pub fn complete_plate(title: impl Into<SharedString>, body: AnyElement, p: &Palette) -> Div {
    div()
        .w_full()
        .min_w_0()
        .px(px(16.0))
        .py(px(14.0))
        .bg(p.iris_soft)
        .border_1()
        .border_color(p.iris)
        .rounded(px(11.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .whitespace_normal()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(title.into()),
        )
        .child(body)
}

pub fn segmented_bar(height_px: f32, radius_px: f32, segments: &[(f32, Hsla)], p: &Palette) -> Div {
    let visible: Vec<(f32, Hsla)> = segments.iter().copied().filter(|(frac, _)| *frac > 0.0005).collect();
    let total: f32 = visible.iter().map(|(f, _)| *f).sum();
    let inner_r = (radius_px - 1.0).max(0.0);
    let last_idx = visible.len().saturating_sub(1);

    // GPUI clips `overflow_hidden` to a rectangle, not a rounded rect, so end segments
    // must carry the matching inner corner radii themselves.
    let children = visible.into_iter().enumerate().map(|(idx, (frac, color))| {
        let mut cell = div().h_full().bg(color);
        if total >= 0.995 && idx == last_idx {
            cell = cell.flex_1();
        } else {
            cell = cell.w(relative(frac.clamp(0.0, 1.0)));
        }
        if idx == 0 {
            cell = cell.rounded_l(px(inner_r));
        }
        if idx == last_idx && (total >= 0.995 || visible_fills_right(total)) {
            cell = cell.rounded_r(px(inner_r));
        }
        cell
    });

    div()
        .w_full()
        .h(px(height_px))
        .bg(p.track)
        .border_1()
        .border_color(p.rule)
        .rounded(px(radius_px))
        .flex()
        .children(children)
}

fn visible_fills_right(total: f32) -> bool {
    total >= 0.98
}
